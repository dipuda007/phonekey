package com.phonekey.server;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.util.Arrays;

/**
 * Keeps the phone's display at its fast refresh rate while the PC is connected.
 *
 * Xiaomi's HyperOS / MIUI drops the display to 60 Hz when a game is in front. The game still draws 60 frames a
 * second, but each one then waits in a full queue: on a Redmi Note 12 Pro with the test game a frame was shown
 * 48 ms after the game finished it. With the display at 120 Hz the queue stays empty and the same frame is shown
 * after 19 ms (measured 2026-11-10 with dumpsys SurfaceFlinger --latency).
 *
 * The system keeps its choice in the secure setting miui_refresh_rate (HyperOS PowerKeeper writes it on every change
 * of the app or activity in front, research/v29/display.md) and the setting is put back whenever it differs. Phones
 * without that setting get the standard Android one (system min_refresh_rate). Stopping restores the system's own
 * choice: the last value it wrote during the session (else what was there at the start).
 *
 * v25: v24 checked every 2.5 s, which forked a shell from the server process (the one injecting the touches) 24 times
 * a minute; and a second "1" from the PC while the boost ran was taken as the rate itself (hz = 1), so the setting was
 * written as 1 until the next connection.
 *
 * v29: the tester's display fell to 60 Hz mid-session (X-ray 2026-11-28 23:36:47: scan 8.33 -> 16.7 ms, queue 29 ms)
 * and v28 looked again only every 10 s. Now:
 *  - settings are read and written through the settings service's binder in this process (SettingsShell: what
 *    `cmd settings` does, without a fork); while that works the regular check runs every fastCheckMs (1 s), and the
 *    server nudges a check on every rotation and change of the app in front, and the frame sampler on a slow
 *    SurfaceFlinger refresh period (slowSeen);
 *  - where that route fails, `cmd` runs directly (one process start per call, no `sh -c`), the regular check is every
 *    checkMs (3 s) and slowSeen does nothing (review: its nudges forked about once a second while the display stayed
 *    slow for another reason, e.g. heat);
 *  - a settings observer (SettingsShell.Watch) is asked to tell the loop at once when the setting changes; the change
 *    is then put back immediately (no extra checks after it); more than GUARD_WRITES rewrites within GUARD_WINDOW_MS
 *    wait GUARD_WAIT_MS before the next (something fighting the rate). The regular check stays as the safety net.
 */
class DisplayBoost {
    /** Value of {@link #set}: the fastest rate (on Xiaomi, the one the tester picked in Settings). */
    static final int FASTEST = 1;

    static final long SLOW_NUDGE_EVERY_MS = 3000;
    static final int GUARD_WRITES = 5;
    static final long GUARD_WINDOW_MS = 1000;
    static final long GUARD_WAIT_MS = 250;
    private static final int LOGGED_REWRITES = 5;

    private final long checkMs;
    private final long fastCheckMs;   // v29: the regular check while the settings binder route works (0: never faster)
    private volatile boolean inProcess; // v29: the last settings call went through the binder (no fork)
    private long lastSlowNudgeMs = Long.MIN_VALUE / 2; // v29: slowSeen() rate limit (guarded by wake)
    private final long[] afterNudgeMs;
    private final Object wake = new Object();
    private Thread thread;
    private volatile boolean running;
    private volatile int hz;          // the rate to keep (resolved: never FASTEST while the loop runs)
    private int nudges;               // nudge() calls not yet handled (guarded by wake)
    private int changes;              // v29: observer calls not yet handled (guarded by wake)
    private long changeNs;            // v29: nanoTime of the first unhandled observer call, 0: none (guarded by wake)
    private String key;               // "secure miui_refresh_rate" or "system min_refresh_rate"
    private volatile String original; // restored at stop: the value before the boost, then the system's latest choice
    private String lastWritten;       // v29: what this loop wrote last (never taken for the system's choice)
    private final long[] recentWriteMs = new long[GUARD_WRITES]; // v29: loop guard ring (loop thread)
    private int recentWrite;
    private volatile SettingsShell.Watch watcher; // v29: the default watch()
    private volatile boolean watching;
    private long echoPutNs;           // v29: nanoTime of the first write while watching (its own change call is timed)
    long writes;                      // settings put by the loop (tests, the log)
    long observerWrites;              // v29: writes that answered an observer call
    long observerLagUsSum;
    long observerLagUsMax;
    long guardWaits;                  // v29: loop guard pauses
    long echoMs = -1;                 // v29: how late our own first write came back as an observer call (-1: never)

    private final Runnable changed = new Runnable() {
        @Override
        public void run() {
            changed();
        }
    };

    /**
     * v29: every second through the settings binder (a fraction of a millisecond of system_server time); every 3 s
     * where only `cmd` works (one process start each, v24 had two every 2.5 s); at once on an observer call; and after
     * the app in front or the rotation changed (nudge), or SurfaceFlinger's refresh rate (slowSeen, binder route only).
     * v28: every 10 s by fork.
     */
    DisplayBoost() {
        this(3000, new long[] {300, 1500, 4000}, 1000);
    }

    /** checkMs: the regular check; afterNudgeMs: extra checks this long after the app in front changed. */
    DisplayBoost(long checkMs, long[] afterNudgeMs) {
        this(checkMs, afterNudgeMs, 0);
    }

    /** fastCheckMs (v29): the regular check while settings go through the binder (cheap); 0 keeps checkMs always. */
    DisplayBoost(long checkMs, long[] afterNudgeMs, long fastCheckMs) {
        this.checkMs = checkMs;
        this.afterNudgeMs = afterNudgeMs.clone();
        this.fastCheckMs = fastCheckMs;
        Arrays.fill(recentWriteMs, Long.MIN_VALUE / 2);
    }

    /** The regular check interval now: fastCheckMs while the binder route works, else checkMs. */
    long regularCheckMs() {
        return fastCheckMs > 0 && inProcess ? Math.min(checkMs, fastCheckMs) : checkMs;
    }

    /** For run() overrides (tests): whether the last settings call went through the binder. */
    void setInProcess(boolean on) {
        inProcess = on;
    }

    /**
     * v29: SurfaceFlinger reports a refresh period slower than the rate being kept (the frame sampler, ~2 a second):
     * check the setting now (and a few times after), at most every SLOW_NUDGE_EVERY_MS. True when it nudged. Only
     * while settings go through the binder: through `cmd` every check is a fork from this process (review: about one a
     * second while the display stays slow for a reason the setting does not fix).
     */
    boolean slowSeen(double refreshHz, long nowMs) {
        int want = hz;
        if (!running || !inProcess || want <= FASTEST || refreshHz <= 0 || refreshHz >= want * 0.9) {
            return false;
        }
        synchronized (wake) {
            if (nowMs - lastSlowNudgeMs < SLOW_NUDGE_EVERY_MS) {
                return false;
            }
            lastSlowNudgeMs = nowMs;
        }
        nudge();
        return true;
    }

    /** wantedHz 0 stops the boost; FASTEST (1) keeps the fastest rate; anything else keeps that rate. */
    synchronized void set(int wantedHz) {
        if (wantedHz <= 0) {
            stop();
            return;
        }
        if (thread != null) {
            // Already running: FASTEST was resolved to a real rate when it started; only a real rate replaces it.
            if (wantedHz != FASTEST) {
                hz = wantedHz;
                nudge();
            }
            return;
        }
        hz = wantedHz;
        running = true;
        thread = new Thread(new Runnable() {
            @Override
            public void run() {
                loop();
            }
        }, "display-boost");
        thread.setDaemon(true);
        thread.start();
    }

    /** The app in front changed (the system may just have rewritten the rate): check now and a few times after. */
    void nudge() {
        synchronized (wake) {
            nudges++;
            wake.notifyAll();
        }
    }

    /** v29: the settings observer saw the setting change (a binder thread): check it now, once. */
    void changed() {
        synchronized (wake) {
            if (changeNs == 0) {
                changeNs = System.nanoTime();
            }
            changes++;
            wake.notifyAll();
        }
    }

    synchronized void stop() {
        if (thread == null) {
            return;
        }
        running = false;
        thread.interrupt();
        try {
            thread.join(1500);
        } catch (InterruptedException ignored) {
            Thread.currentThread().interrupt();
        }
        thread = null;
        // v29: the observer goes first, so the restore below is not taken for the system's change and put back
        boolean watched = watching;
        watching = false;
        unwatch();
        if (key != null && original != null) {
            run("settings put " + key + " " + original);
            Ln.i("display: " + key + " back to " + original + summary(watched));
        }
        key = null;
        original = null;
        lastWritten = null;
    }

    /** The rate being kept (0 before the loop resolved it). For tests. */
    int keptHz() {
        return hz == FASTEST ? 0 : hz;
    }

    /** For tests: the settings observer is registered. */
    boolean watching() {
        return watching;
    }

    /**
     * v29: has onChange run (on a binder thread) whenever the setting changes; false when this phone cannot (the
     * regular check then does the work). Logs one line either way. Tests replace it (with unwatch).
     */
    boolean watch(String settingKey, Runnable onChange) {
        String[] k = settingKey.split(" ");
        try {
            watcher = SettingsShell.Watch.start(k[0], k[1], onChange);
            Ln.i("display: settings observer on " + settingKey + ": a change is put back at once (regular check every "
                    + regularCheckMs() + " ms stays as the safety net)");
            return true;
        } catch (Throwable t) {
            Ln.i("display: settings observer unavailable (" + t + "): checking every " + regularCheckMs() + " ms");
            return false;
        }
    }

    /** v29: undoes watch(); never throws. */
    void unwatch() {
        SettingsShell.Watch w = watcher;
        watcher = null;
        if (w != null) {
            w.close();
        }
    }

    private void loop() {
        try {
            String miui = run("settings get secure miui_refresh_rate");
            if (isNumber(miui)) {
                key = "secure miui_refresh_rate";
                original = miui;
            } else {
                key = "system min_refresh_rate";
                String min = run("settings get system min_refresh_rate");
                original = isNumber(min) ? min : "0";
            }
            if (hz == FASTEST) {
                // "the fastest": on Xiaomi the rate the tester picked in Settings (the system only lowers it for games)
                String user = run("settings get secure user_refresh_rate");
                hz = isNumber(user) && Float.parseFloat(user) >= 60 ? Math.round(Float.parseFloat(user)) : 120;
            }
            Ln.i("display: keeping " + key + " at " + hz + " (was " + original + ")");
            watching = running && watch(key, changed); // v29: before the first check, so no change falls between
            int extra = afterNudgeMs.length; // extra checks left after the last nudge (none pending at start)
            long extraBase = 0;
            while (running) {
                check();
                long waitMs = regularCheckMs();
                if (extra < afterNudgeMs.length) {
                    long due = extraBase + afterNudgeMs[extra] - System.currentTimeMillis();
                    waitMs = Math.max(0, Math.min(waitMs, due));
                }
                synchronized (wake) {
                    if (nudges == 0 && changes == 0 && waitMs > 0) {
                        wake.wait(waitMs);
                    }
                    if (nudges > 0) {
                        nudges = 0;
                        changes = 0;
                        extra = 0;
                        extraBase = System.currentTimeMillis();
                        continue; // check at once, then at each afterNudgeMs
                    }
                    if (changes > 0) {
                        changes = 0;
                        continue; // v29: the observer saw a change: check at once (it will report the next one too)
                    }
                }
                if (extra < afterNudgeMs.length && System.currentTimeMillis() >= extraBase + afterNudgeMs[extra]) {
                    extra++;
                }
            }
        } catch (InterruptedException ignored) {
            // stopping
        } catch (Throwable t) {
            Ln.i("display: cannot keep the fast refresh rate: " + t);
        }
    }

    /** Puts the rate back if the system changed it (loop thread). */
    private void check() throws InterruptedException {
        int want = hz;
        if (want <= FASTEST) {
            return; // never write "1" (or less) as a refresh rate
        }
        long callNs;
        synchronized (wake) {
            callNs = changeNs; // the observer call this check answers (0: a regular check or a nudge)
            changeNs = 0;
        }
        if (callNs != 0 && echoPutNs != 0) {
            // v29: the first call after our first write is (normally) that write coming back: how late calls arrive
            echoMs = (callNs - echoPutNs) / 1000000;
            echoPutNs = 0;
            Ln.i("display: settings observer: our own write came back " + echoMs + " ms later"
                    + (echoMs >= 5000 ? " (Android delays calls to background processes: the regular check does the work)" : ""));
        }
        String w = String.valueOf(want);
        String now = run("settings get " + key);
        if (same(w, now)) {
            return;
        }
        long nowMs = System.nanoTime() / 1000000;
        if (nowMs - recentWriteMs[recentWrite] < GUARD_WINDOW_MS) {
            // v29 loop guard: GUARD_WRITES rewrites within GUARD_WINDOW_MS already: something fights the rate
            if (++guardWaits <= 3) {
                Ln.i("display: " + key + " rewritten " + GUARD_WRITES + " times within " + GUARD_WINDOW_MS
                        + " ms: waiting " + GUARD_WAIT_MS + " ms before the next");
            }
            Thread.sleep(GUARD_WAIT_MS);
            now = run("settings get " + key);
            if (same(w, now)) {
                return;
            }
            nowMs = System.nanoTime() / 1000000;
        }
        if (isNumber(now) && !same(lastWritten, now)) {
            original = now; // the system's own choice now (PowerKeeper's per-app rate): what stop() restores
        }
        run("settings put " + key + " " + w);
        long lagUs = callNs != 0 ? (System.nanoTime() - callNs) / 1000 : -1;
        lastWritten = w;
        recentWriteMs[recentWrite] = nowMs;
        recentWrite = (recentWrite + 1) % GUARD_WRITES;
        if (writes > 0 && writes <= LOGGED_REWRITES) {
            Ln.i("display: " + key + " was " + now + ": put back to " + w + (lagUs >= 0
                    ? ", " + lagUs / 1000.0 + " ms after the observer call" : " (found by a check)"));
        }
        if (watching && writes == 0) {
            echoPutNs = System.nanoTime();
        }
        writes++;
        if (lagUs >= 0) {
            observerWrites++;
            observerLagUsSum += lagUs;
            observerLagUsMax = Math.max(observerLagUsMax, lagUs);
        }
    }

    /** v29: the session's rewrites for the log line at stop. */
    private String summary(boolean watched) {
        StringBuilder s = new StringBuilder(" (").append(writes).append(" writes");
        if (watched) {
            s.append("; observer: ").append(observerWrites).append(" answered at once");
            if (observerWrites > 0) {
                s.append(" (mean ").append(observerLagUsSum / observerWrites / 1000.0).append(" ms, max ")
                        .append(observerLagUsMax / 1000.0).append(" ms)");
            }
            s.append(echoMs >= 0 ? ", own write came back after " + echoMs + " ms" : ", no call seen");
        } else {
            s.append("; no observer");
        }
        if (guardWaits > 0) {
            s.append("; loop guard waited ").append(guardWaits).append(" times");
        }
        return s.append(")").toString();
    }

    /** "120" and "120.0" are the same rate. */
    private static boolean same(String want, String now) {
        return want != null && now != null && (want.equals(now) || (want + ".0").equals(now));
    }

    private static boolean isNumber(String s) {
        if (s == null || s.isEmpty()) {
            return false;
        }
        try {
            Float.parseFloat(s);
            return true;
        } catch (NumberFormatException e) {
            return false;
        }
    }

    /**
     * Output of `cmd <command>` (first line, trimmed), "" on failure. Tests replace it. v29: through the settings
     * binder in this process when the command is a settings one (SettingsShell), else (or when that fails) by running
     * `cmd` directly: no `sh -c` (one process instead of two). Never forks once this thread was interrupted (stopping).
     */
    String run(String command) {
        String[] words = command.trim().split(" +");
        if (words.length > 1 && "settings".equals(words[0])) {
            String r = SettingsShell.run(java.util.Arrays.copyOfRange(words, 1, words.length));
            if (r != null) {
                inProcess = true;
                return r;
            }
            if (Thread.currentThread().isInterrupted()) {
                return ""; // stopping (the read was interrupted, the binder route itself is fine)
            }
            inProcess = false;
        }
        try {
            String[] argv = new String[words.length + 1];
            argv[0] = "cmd";
            System.arraycopy(words, 0, argv, 1, words.length);
            Process p = Runtime.getRuntime().exec(argv);
            String line;
            BufferedReader r = new BufferedReader(new InputStreamReader(p.getInputStream()));
            try {
                line = r.readLine();
            } finally {
                r.close();
            }
            p.waitFor();
            return line == null ? "" : line.trim();
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return "";
        } catch (Throwable t) {
            return "";
        }
    }
}

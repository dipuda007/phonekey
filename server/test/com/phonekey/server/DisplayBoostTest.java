package com.phonekey.server;

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/**
 * DisplayBoost against a fake phone (its settings in a map, every "settings put" recorded). Plain main, no JUnit; exit
 * code 1 when a check fails. Run by v25/server/test_jvm.py.
 *
 * The v24 bug it guards: the PC sent the boost's "1" (the fastest rate) again while the boost ran, and the running boost
 * took it as the rate itself, writing miui_refresh_rate 1 until the next connection.
 */
public final class DisplayBoostTest {
    private static int failures;

    private static void check(boolean ok, String what) {
        System.out.println((ok ? "ok   " : "FAIL ") + what);
        if (!ok) {
            failures++;
        }
    }

    /** A phone whose settings are a map. */
    static class FakePhone extends DisplayBoost {
        private final Map<String, String> settings = new HashMap<String, String>();
        final List<String> puts = Collections.synchronizedList(new ArrayList<String>());

        FakePhone(long checkMs, long[] afterNudgeMs) {
            super(checkMs, afterNudgeMs);
        }

        @Override
        String run(String command) {
            // "settings get secure miui_refresh_rate" or "settings put secure miui_refresh_rate 120"
            String[] p = command.split(" ");
            String key = p[2] + " " + p[3];
            synchronized (settings) {
                if (p[1].equals("get")) {
                    String v = settings.get(key);
                    return v == null ? "null" : v;
                }
                if (p[1].equals("put")) {
                    settings.put(key, p[4]);
                    puts.add(key + "=" + p[4]);
                }
            }
            return "";
        }

        String get(String key) {
            synchronized (settings) {
                return settings.get(key);
            }
        }

        /** What HyperOS does when the app in front changes. */
        void systemSets(String key, String value) {
            synchronized (settings) {
                settings.put(key, value);
            }
        }

        boolean wroteValue(String value) {
            synchronized (puts) {
                for (String put : puts) {
                    if (put.endsWith("=" + value)) {
                        return true;
                    }
                }
            }
            return false;
        }
    }

    /** v29: a phone whose settings service announces every change to the observer, like Android's content service. */
    static final class ObservablePhone extends FakePhone {
        volatile Runnable observer;
        final List<String> events = Collections.synchronizedList(new ArrayList<String>());
        volatile String fightWith; // set: the system writes this right after each of our puts (a fight)

        ObservablePhone(long checkMs, long[] afterNudgeMs) {
            super(checkMs, afterNudgeMs);
        }

        @Override
        boolean watch(String key, Runnable onChange) {
            events.add("watch " + key);
            observer = onChange;
            return true;
        }

        @Override
        void unwatch() {
            events.add("unwatch");
            observer = null;
        }

        @Override
        String run(String command) {
            String r = super.run(command);
            String[] p = command.split(" ");
            if (p[1].equals("put")) {
                events.add("put " + p[4]);
                announce(); // our own write is announced too
                String f = fightWith;
                if (f != null) {
                    systemSets(p[2] + " " + p[3], f);
                }
            }
            return r;
        }

        @Override
        void systemSets(String key, String value) {
            super.systemSets(key, value);
            announce();
        }

        private void announce() {
            Runnable r = observer;
            if (r != null) {
                r.run();
            }
        }
    }

    private static final String MIUI = "secure miui_refresh_rate";

    /** Waits up to ms for the setting to read want. */
    private static boolean becomes(FakePhone ph, String want, long ms) throws InterruptedException {
        long end = System.currentTimeMillis() + ms;
        while (System.currentTimeMillis() < end) {
            if (want.equals(ph.get(MIUI))) {
                return true;
            }
            Thread.sleep(2);
        }
        return want.equals(ph.get(MIUI));
    }

    private static FakePhone xiaomi(long checkMs, long[] afterNudgeMs) {
        FakePhone ph = new FakePhone(checkMs, afterNudgeMs);
        ph.systemSets(MIUI, "60");                        // a game is in front: the system lowered it
        ph.systemSets("secure user_refresh_rate", "120"); // the tester's choice in Settings
        return ph;
    }

    /** v29: the settings observer puts a change back at once; stop unwatches first, then restores the system's choice. */
    private static void v29Observer() throws InterruptedException {
        // the real watch() on this JVM (no Android): false, nothing thrown, the boost keeps its regular check
        check(!new DisplayBoost(40, new long[0]).watch(MIUI, new Runnable() {
            @Override
            public void run() {
            }
        }), "observer: unavailable off-phone (returns false, throws nothing)");

        ObservablePhone ob = new ObservablePhone(60000, new long[0]); // regular check 60 s, no extra checks
        ob.systemSets(MIUI, "60");
        ob.systemSets("secure user_refresh_rate", "120");
        ob.set(DisplayBoost.FASTEST);
        check(becomes(ob, "120", 2000), "observer: 120 at start");
        check(ob.watching() && ob.events.contains("watch " + MIUI), "observer: registered on " + MIUI);
        long t0 = System.nanoTime();
        ob.systemSets(MIUI, "60"); // PowerKeeper: the game came to the front
        boolean back = becomes(ob, "120", 500);
        check(back, "observer: the system's 60 is put back at once (" + (System.nanoTime() - t0) / 100000 / 10.0
                + " ms; the regular check is 60 s)");
        Thread.sleep(50);
        int before = ob.puts.size();
        ob.systemSets(MIUI, "120"); // PowerKeeper: the launcher (the kept rate already)
        Thread.sleep(100);
        check(ob.puts.size() == before, "observer: the system writing the kept rate itself needs no write");
        ob.systemSets(MIUI, "90"); // another app's rate
        check(becomes(ob, "120", 500), "observer: 90 is put back too");
        Thread.sleep(50);
        check(ob.observerWrites >= 2, "observer: " + ob.observerWrites + " writes answered an observer call");
        check(ob.echoMs >= 0 && ob.echoMs < 1000, "observer: our own first write came back (" + ob.echoMs + " ms) and was timed");
        ob.stop();
        check("90".equals(ob.get(MIUI)), "stop restores the system's latest choice (90), not the 60 seen at start");
        int unwatch = ob.events.indexOf("unwatch");
        int restore = ob.events.lastIndexOf("put 90");
        check(unwatch >= 0 && restore > unwatch, "stop: the observer is removed before the restore");
        check(!ob.watching(), "stop: not watching any more");
        int puts = ob.puts.size();
        ob.systemSets(MIUI, "60");
        Thread.sleep(100);
        check(ob.puts.size() == puts && ob.observer == null, "after stop a change is left alone");
    }

    /** v29: a system that answers every write with its own: at most GUARD_WRITES quick writes, then one per 250 ms. */
    private static void v29Guard() throws InterruptedException {
        ObservablePhone ph = new ObservablePhone(60000, new long[0]);
        ph.systemSets(MIUI, "60");
        ph.set(120);
        check(becomes(ph, "120", 2000), "guard: 120 at start");
        ph.fightWith = "60";
        ph.systemSets(MIUI, "60");
        Thread.sleep(1500);
        int n = ph.puts.size();
        ph.fightWith = null;
        long waits = ph.guardWaits;
        ph.stop();
        check(n >= DisplayBoost.GUARD_WRITES && n <= 15 && waits > 0, "guard: a fighting system got " + n
                + " writes in 1.5 s, " + waits + " pauses (no guard: thousands)");
    }

    /** v29 review: slowSeen nudges only while settings go through the binder (through `cmd` each check forks). */
    private static void v29SlowSeenNeedsBinder() throws InterruptedException {
        FakePhone ph = xiaomi(60000, new long[0]);
        ph.set(120);
        check(becomes(ph, "120", 2000), "slowSeen: 120 at start");
        ph.setInProcess(false);
        check(!ph.slowSeen(60, 1000000), "slowSeen: no nudge while settings need a fork");
        ph.setInProcess(true);
        check(ph.slowSeen(60, 1000000), "slowSeen: nudges while settings go through the binder");
        ph.stop();
    }

    public static void main(String[] args) throws Exception {
        // the fastest: the tester's rate, kept
        FakePhone ph = xiaomi(40, new long[] {5, 20});
        ph.set(DisplayBoost.FASTEST);
        check(becomes(ph, "120", 2000), "\"fastest\" keeps the tester's 120 Hz");
        check(ph.keptHz() == 120, "the kept rate is 120, not 1");

        // v24 bug: a second "fastest" while it runs
        ph.set(DisplayBoost.FASTEST);
        Thread.sleep(250); // several regular checks
        check("120".equals(ph.get(MIUI)), "a second \"fastest\" keeps 120 (v24 wrote 1)");
        check(!ph.wroteValue("1"), "never writes 1 as a refresh rate");
        check(ph.keptHz() == 120, "still keeping 120");

        // the system lowers it again: the regular check puts it back
        ph.systemSets(MIUI, "60");
        check(becomes(ph, "120", 1000), "the regular check puts 120 back");

        // a real rate replaces the kept one
        ph.set(90);
        check(becomes(ph, "90", 1000), "a real rate (90) replaces it");
        ph.set(DisplayBoost.FASTEST);
        Thread.sleep(150);
        check("90".equals(ph.get(MIUI)), "\"fastest\" while running leaves the rate alone");

        // stop: what was there before comes back
        ph.stop();
        check("60".equals(ph.get(MIUI)), "stop restores the 60 that was there");
        int puts = ph.puts.size();
        Thread.sleep(150);
        check(ph.puts.size() == puts, "nothing is written after stop");

        // with a slow regular check, the app-in-front nudge puts it back quickly, and checks again a little later
        FakePhone slow = xiaomi(60000, new long[] {20, 120});
        slow.set(DisplayBoost.FASTEST);
        check(becomes(slow, "120", 2000), "slow phone: 120 at start");
        slow.systemSets(MIUI, "60");
        Thread.sleep(100);
        check("60".equals(slow.get(MIUI)), "slow phone: no regular check within 100 ms (it would fork a shell)");
        slow.nudge();
        check(becomes(slow, "120", 500), "the nudge (app in front changed) puts 120 back at once");
        Thread.sleep(60);
        slow.systemSets(MIUI, "60"); // the system rewrites it a moment after the switch
        check(becomes(slow, "120", 1000), "an extra check after the nudge catches a late rewrite");
        slow.stop();

        // a phone without miui_refresh_rate: the standard setting
        FakePhone plain = new FakePhone(40, new long[] {5});
        plain.set(DisplayBoost.FASTEST);
        long end = System.currentTimeMillis() + 2000;
        while (!"120".equals(plain.get("system min_refresh_rate")) && System.currentTimeMillis() < end) {
            Thread.sleep(2);
        }
        check("120".equals(plain.get("system min_refresh_rate")), "no MIUI setting: system min_refresh_rate 120");
        plain.stop();
        check("0".equals(plain.get("system min_refresh_rate")), "and stop puts the default (0) back");

        v29Observer();
        v29Guard();
        v29SlowSeenNeedsBinder();

        System.out.println(failures == 0 ? "DisplayBoostTest: all passed" : "DisplayBoostTest: " + failures + " FAILED");
        System.exit(failures == 0 ? 0 : 1);
    }
}

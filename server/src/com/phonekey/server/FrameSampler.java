package com.phonekey.server;

import java.util.List;

/**
 * Samples the frames of the game in front from SurfaceFlinger (v28): S_FRAMES for the PC's latency X-ray and line 1 of
 * the phone HUD. Runs while the PC asks for S_FRAMES (TUNE_FRAMES) or the HUD is shown.
 *
 * Each sample is one `--latency` dump of the game's layer through SurfaceFlinger's binder (BinderDump: no fork).
 * SurfaceFlinger takes its state lock for a dump (Android 14 even runs it on its main thread), so every sample makes
 * exactly one dump, and samples are at least MIN_PERIOD_MS apart. Finding the layer takes a few samples (one dump
 * each): `--list`, then a `--latency` of each candidate (FrameStats.layerCandidates, best first) until one has frames
 * of the last 2 s; if none has, the first one that exists. The search runs when the app in front changes, when the
 * layer is gone (every REDISCOVER_MS until one is found), and every IDLE_REDISCOVER_MS while the chosen layer shows
 * no new frames (a container picked while the app was idle). For the game it is two dumps: the list and its
 * SurfaceView(BLAST) layer.
 *
 * FrameTracker keeps 127 frames: 1.06 s at 120 fps. The sample period is held under 80 % of what one dump covers at
 * the measured frame rate, so no frame falls between two dumps (FrameStats merges them), whatever period was asked.
 */
final class FrameSampler {
    static final long MIN_PERIOD_MS = 250;
    static final long HUD_PERIOD_MS = 500;
    static final long REDISCOVER_MS = 2000;
    static final long IDLE_REDISCOVER_MS = 5000;
    static final int MAX_PROBES = 6;
    private static final String NO_LAYER = "PhoneKey-no-such-layer"; // a --latency of it prints just the period line
    private static final String[] LIST = {"--list"};

    interface Listener {
        /** A sample: stats (reused, valid during the call), the layer ("" when none), whether S_FRAMES is due. */
        void onFrames(FrameStats.Stats stats, String layer, boolean sendDue);
    }

    private final Listener listener;
    private final Object lock = new Object();
    private Thread thread;
    private volatile boolean running;
    private int sendMs;        // TUNE_FRAMES: ms between S_FRAMES, 0 = off (guarded by lock)
    private boolean hud;       // the HUD is shown: sample at least every HUD_PERIOD_MS (guarded by lock)
    private volatile String foreground = "";

    // sampler thread only
    private final FrameStats frames = new FrameStats();
    private final FrameStats.Stats stats = new FrameStats.Stats();
    private final FrameStats.Dump dump = new FrameStats.Dump();
    private final BinderDump.Buf buf = new BinderDump.Buf();
    private String layer;              // null: none chosen
    private String[] layerArgs;        // {"--latency", layer}
    private String layerPkg = "";      // the app the layer belongs to
    private List<String> candidates;   // non-null while a search runs (after its --list)
    private boolean searching;
    private int probe;                 // next candidate to dump
    private String firstExisting;      // first candidate that exists (no frames yet)
    private long lastSearchMs = -REDISCOVER_MS;
    private long lastFrameMs;          // when the layer last had a new frame
    private long lastSentMs;
    private long lastPeriodMs = -REDISCOVER_MS;
    private long coverMs = 800;        // what one dump covers at the measured frame rate; caps the period
    long samples;
    long searches;

    FrameSampler(Listener listener) {
        this.listener = listener;
    }

    /** TUNE_FRAMES: milliseconds between S_FRAMES messages, 0 = off. */
    void setSendMs(int ms) {
        synchronized (lock) {
            sendMs = Math.max(0, ms);
            update();
        }
    }

    /** The HUD is shown (or not): it needs line 1 twice a second even when the PC asks for no S_FRAMES. */
    void setHud(boolean on) {
        synchronized (lock) {
            hud = on;
            update();
        }
    }

    /** The app in front (Server's foreground watcher, about once a second). */
    void setForeground(String pkg) {
        foreground = pkg == null ? "" : pkg;
    }

    void stop() {
        synchronized (lock) {
            running = false;
            lock.notifyAll();
        }
    }

    /** Starts the thread when there is something to do; it waits (no dumps) while there is not. Holds lock. */
    private void update() {
        if (thread == null && (sendMs > 0 || hud)) {
            running = true;
            thread = new Thread(new Runnable() {
                @Override
                public void run() {
                    loop();
                }
            }, "frame-sampler");
            thread.setDaemon(true);
            thread.start();
        }
        lock.notifyAll();
    }

    /** Milliseconds between samples for these settings, 0 = no sampling. */
    static long periodMs(int sendMs, boolean hud, long coverMs) {
        if (sendMs <= 0 && !hud) {
            return 0;
        }
        long p = sendMs > 0 ? sendMs : HUD_PERIOD_MS;
        if (hud) {
            p = Math.min(p, HUD_PERIOD_MS);
        }
        p = Math.min(p, coverMs);
        return Math.max(MIN_PERIOD_MS, p);
    }

    private void loop() {
        try {
            android.os.Process.setThreadPriority(android.os.Process.THREAD_PRIORITY_BACKGROUND);
        } catch (Throwable ignored) {
            // stays at the default priority
        }
        long next = 0;
        while (true) {
            int send;
            boolean showHud;
            synchronized (lock) {
                while (running && periodMs(sendMs, hud, coverMs) == 0) {
                    try {
                        lock.wait();
                    } catch (InterruptedException e) {
                        return;
                    }
                }
                if (!running) {
                    return;
                }
                long now = System.currentTimeMillis();
                if (next > now) {
                    try {
                        lock.wait(next - now);
                    } catch (InterruptedException e) {
                        return;
                    }
                    continue; // settings may have changed: look again
                }
                send = sendMs;
                showHud = hud;
            }
            long now = System.currentTimeMillis();
            try {
                sample(now);
            } catch (Throwable t) {
                Ln.e("frame sampler", t);
            }
            boolean due = send > 0 && now - lastSentMs >= send - MIN_PERIOD_MS / 2;
            if (due) {
                lastSentMs = now;
            }
            try {
                listener.onFrames(stats, layer != null ? layer : "", due);
            } catch (Throwable t) {
                Ln.e("frame listener", t);
            }
            // never sooner than MIN_PERIOD_MS after this sample's dump, even if the settings change meanwhile
            next = now + periodMs(send, showHud, coverMs);
        }
    }

    /** One sample: exactly one SurfaceFlinger dump (at most), then the statistics. */
    private void sample(long nowMs) {
        samples++;
        String pkg = foreground;
        if (!pkg.equals(layerPkg)) {
            setLayer(null); // another app: its layer, not the last one's
            layerPkg = pkg;
            searching = false;
            lastSearchMs = -REDISCOVER_MS;
        }
        if (!searching && !pkg.isEmpty()
                && (layer == null ? nowMs - lastSearchMs >= REDISCOVER_MS
                : nowMs - lastFrameMs >= IDLE_REDISCOVER_MS && nowMs - lastSearchMs >= IDLE_REDISCOVER_MS)) {
            searching = true; // this sample makes the --list dump
            candidates = null;
            probe = 0;
            firstExisting = null;
            lastSearchMs = nowMs;
            searches++;
        }
        if (searching) {
            searchStep(pkg, nowMs);
        } else if (layer != null) {
            readLayer(nowMs);
        } else if (nowMs - lastPeriodMs >= REDISCOVER_MS) {
            // no game surface: still tell the display's refresh rate (one small dump every 2 s)
            lastPeriodMs = nowMs;
            if (BinderDump.dump("SurfaceFlinger", new String[] {"--latency", NO_LAYER}, buf)
                    && FrameStats.parse(buf.b, buf.len, dump)) {
                dump.rows = 0;
                frames.add(dump, System.nanoTime());
            }
        }
        long nowNs = System.nanoTime();
        frames.compute(nowNs, stats);
        if (layer == null) {
            stats.frames = 0;
            stats.fpsX100 = 0;
        }
        coverMs = stats.p50Us > 0 ? Math.max(MIN_PERIOD_MS, (long) (0.8 * 127 * stats.p50Us / 1000)) : 800;
    }

    private void readLayer(long nowMs) {
        if (!BinderDump.dump("SurfaceFlinger", layerArgs, buf) || !FrameStats.parse(buf.b, buf.len, dump)) {
            return; // a failed dump says nothing about the layer: try again next time
        }
        long nowNs = System.nanoTime();
        if (dump.rows == 0) {
            Ln.i("frames: layer " + layer + " is gone");
            setLayer(null);
            frames.add(dump, nowNs); // the period line
            return;
        }
        long newest = frames.newestNs();
        frames.add(dump, nowNs);
        if (frames.newestNs() != newest) {
            lastFrameMs = nowMs;
        }
    }

    /** One step of the layer search: the --list dump, or one candidate's --latency dump. */
    private void searchStep(String pkg, long nowMs) {
        if (candidates == null) {
            candidates = FrameStats.layerCandidates(BinderDump.dump("SurfaceFlinger", LIST, buf) ? buf.text() : null, pkg);
            if (candidates.isEmpty()) {
                endSearch(pkg, null, nowMs, false);
            }
            return;
        }
        String name = candidates.get(probe++);
        if (BinderDump.dump("SurfaceFlinger", new String[] {"--latency", name}, buf)
                && FrameStats.parse(buf.b, buf.len, dump) && dump.rows > 0) {
            long nowNs = System.nanoTime();
            if (FrameStats.recentRows(dump, nowNs - FrameStats.WINDOW_NS) > 0) {
                endSearch(pkg, name, nowMs, true);
                frames.add(dump, nowNs); // this dump already has its frames
                return;
            }
            if (firstExisting == null) {
                firstExisting = name;
            }
        }
        if (probe >= candidates.size() || probe >= MAX_PROBES) {
            endSearch(pkg, firstExisting, nowMs, false);
        }
    }

    private void endSearch(String pkg, String chosen, long nowMs, boolean drawing) {
        searching = false;
        int n = candidates != null ? candidates.size() : 0;
        candidates = null;
        if (chosen == null) {
            if (layer == null) {
                Ln.i("frames: no surface of " + pkg + " found (" + n + " candidates)");
            }
            return; // a layer chosen before (idle) stays
        }
        if (!chosen.equals(layer)) {
            Ln.i("frames: " + pkg + " draws into " + chosen + (drawing ? "" : " (no frames yet)") + " (" + n
                    + " candidates)");
            setLayer(chosen);
        }
        lastFrameMs = nowMs;
    }

    private void setLayer(String name) {
        if (name == null ? layer == null : name.equals(layer)) {
            return;
        }
        layer = name;
        layerArgs = name != null ? new String[] {"--latency", name} : null;
        long period = frames.periodNs();
        frames.reset();
        if (period > 0) {
            FrameStats.Dump d = new FrameStats.Dump();
            d.periodNs = period;
            frames.add(d, System.nanoTime()); // keep the refresh rate across the change
        }
    }

    /** One line for the log when the client leaves (null when it never ran). */
    String summary() {
        if (samples == 0) {
            return null;
        }
        return "frames: " + samples + " samples, " + searches + " layer searches" + (frames.gaps > 0 ? ", " + frames.gaps
                + " gaps between dumps" : "");
    }
}

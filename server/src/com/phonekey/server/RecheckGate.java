package com.phonekey.server;

import java.io.IOException;

/**
 * When the virtual touchscreen may re-check itself after a rotation (v29). Pure Java: tested on the desktop JVM (V29Test).
 *
 * v28 re-ran the check the moment the display watcher saw a new rotation (tester's log 2026-11-28 23:36:51: the game
 * left for the home screen, rotation 0): the full-screen check window came up while the tester was using the phone, the
 * first touch it caught was the tester's own finger (device 3, the real panel), and the engine fell back to injection for
 * the rest of the session. v29 rules:
 *  - the rotation must have held for SETTLE_US (a launcher or a game turning the screen twice in a row does not count);
 *  - PhoneKey must have been used in this rotation (a touch after the rotation: the tester plays through PhoneKey here;
 *    someone using the phone by hand gets no window over what they do), and no PhoneKey finger may be down, and none
 *    may have moved for QUIET_US;
 *  - the phone's own screen must have been left alone for REAL_QUIET_US (RealScreen, and the touches the last check
 *    window swallowed);
 *  - until the rotation passes, PhoneKey's touches are injected (useVirtual), as before the engine was on;
 *  - a test touch caught from another device (someone touched the real screen) proves nothing: the engine stays on and
 *    the check is tried again later (at most MAX_FOREIGN times per rotation; then the rotation stays unchecked and
 *    touches stay injected in it);
 *  - only a test touch from PhoneKey's own device that lands in the wrong place (or no touch at all) turns it off.
 */
final class RecheckGate {
    static final long SETTLE_US = 1500000;
    static final long QUIET_US = 1500000;
    static final long REAL_QUIET_US = 3000000;
    static final long POLL_MS = 250;
    static final int MAX_FOREIGN = 3;
    /** The test touch's wait is cut into slices this long, so an abort (a PhoneKey touch) is seen at once. */
    static final long AWAIT_SLICE_MS = 20;

    /** Verdicts of one test touch. */
    static final int PASS = 0;
    static final int FOREIGN = 1;   // the window caught a touch from another device: inconclusive, try again later
    static final int FAIL = 2;      // our own touch landed in the wrong place

    private RecheckGate() {
    }

    /**
     * May the re-check run now? rotatedAtUs: when this rotation was first seen; lastTouchUs: last PhoneKey touch (play
     * time); lastRealUs: last sign of a finger on the phone's own screen. One clock (TouchPacer.nowUs).
     */
    static boolean mayRun(long nowUs, long rotatedAtUs, long lastTouchUs, boolean fingersDown, long lastRealUs) {
        return !fingersDown && nowUs - rotatedAtUs >= SETTLE_US
                && lastTouchUs > rotatedAtUs              // PhoneKey is in use in this rotation
                && nowUs - lastTouchUs >= QUIET_US
                && nowUs - lastRealUs >= REAL_QUIET_US;   // nobody is using the phone by hand
    }

    /** Touches go to the virtual touchscreen only in a rotation it passed its check in; else they are injected. */
    static boolean useVirtual(boolean engineOn, int checkedRotations, int rotation) {
        return engineOn && (checkedRotations & (1 << (rotation & 3))) != 0;
    }

    /** The verdict of a test touch caught by the check window: from device `from`, `offPx` from where it was aimed. */
    static int verdict(int from, int dev, double offPx) {
        if (from != dev) {
            return FOREIGN;
        }
        return offPx <= 6 ? PASS : FAIL;
    }

    // ---------------------------------------------------------------- the test touch

    /** What the test touch needs from the check window (Injector.ProbeHost extends it; CursorOverlay.probe*). */
    interface Probe {
        /** From now on only a DOWN from this input device is the hit (others are counted, see foreign()). */
        void expect(int deviceId);

        /** The first DOWN the window got: {rawX, rawY, deviceId}, or null after timeoutMs. */
        float[] await(long timeoutMs);

        /** DOWNs from other devices (fingers on the real screen) the window swallowed since it was shown. */
        int foreign();
    }

    /** Asked between the steps of a test touch: stop now (a PhoneKey touch came in, the engine or rotation changed). */
    interface Abort {
        boolean now();
    }

    static final Abort NEVER = new Abort() {
        @Override
        public boolean now() {
            return false;
        }
    };

    /** out[] of testTouch. */
    static final int OUT_FOREIGN = 0;   // touches from other devices the window swallowed
    static final int OUT_DOWN = 1;      // 1: the test finger is still down (nothing showed up at all): close the device
    static final int OUT_ABORTED = 2;   // 1: stopped by `abort` (no verdict)

    /**
     * One test touch: slot 0 of `t` down at raw (rawX, rawY) from device `dev`, then up to waitMs for the check window to
     * catch it (in AWAIT_SLICE_MS slices; `abort` ends the wait). The reports go out under `lock` (the Injector's: the
     * window work around them does not hold it). Returns the hit {rawX, rawY, deviceId} or null.
     *
     * The finger is lifted again before this returns (the window is still up, so the UP goes wherever the DOWN went: our
     * window), on every way out but one: nothing showed up at all, neither our touch nor anyone else's (out[OUT_DOWN] =
     * 1). Then the caller closes the device, and Android cancels the touch rather than finishing a tap wherever it went.
     * v29 review fix: the inconclusive way out (real-screen touches, ours missing) used to return with slot 0 still down
     * while the device stayed open: the kernel and UinputTouch.State kept a phantom finger at the test point that
     * releaseAll could not lift (not a PhoneKey pointer), it rode along in every later report, and the retry's identical
     * DOWN changed nothing, so the retry timed out and turned the engine off.
     */
    static float[] testTouch(VirtualTouch t, Probe probe, Object lock, Abort abort, int dev, int rawX, int rawY,
            long waitMs, int[] out) throws IOException {
        out[OUT_FOREIGN] = 0;
        out[OUT_DOWN] = 0;
        out[OUT_ABORTED] = 0;
        int[] ids = {0};
        boolean[] tip = new boolean[UhidTouch.MAX_CONTACTS];
        int[] rx = new int[UhidTouch.MAX_CONTACTS];
        int[] ry = new int[UhidTouch.MAX_CONTACTS];
        rx[0] = rawX;
        ry[0] = rawY;
        synchronized (lock) {
            if (abort.now()) {
                out[OUT_ABORTED] = 1;
                return null; // nothing sent
            }
            probe.expect(dev); // a finger on the real screen meanwhile is not the test touch
            tip[0] = true;
            t.send(ids, 1, tip, rx, ry);
        }
        float[] hit = null;
        boolean aborted = false;
        for (long left = waitMs; hit == null && left > 0; left -= AWAIT_SLICE_MS) {
            if (abort.now()) {
                aborted = true;
                break;
            }
            hit = probe.await(Math.min(AWAIT_SLICE_MS, left));
        }
        out[OUT_FOREIGN] = probe.foreign();
        if (hit == null && !aborted && out[OUT_FOREIGN] == 0) {
            out[OUT_DOWN] = 1; // missing without any explanation: left down, the caller closes the device
            return null;
        }
        out[OUT_ABORTED] = hit == null && aborted ? 1 : 0;
        synchronized (lock) {
            tip[0] = false;
            t.send(ids, 1, tip, rx, ry);
        }
        return hit;
    }

    // ---------------------------------------------------------------- the phone's own screen

    /**
     * v29 review: when a finger was last on the phone's own touch panel. Daemon threads read the panel's evdev nodes
     * (what `getevent` reads; the shell user may, group input), never grab them, and only note the time of each report.
     * A panel is a /dev/input node whose device has INPUT_PROP_DIRECT and ABS_MT_POSITION_X and is not PhoneKey's own.
     * Nothing found or nothing readable: lastUs() stays far in the past, and only the other rules hold the check off.
     */
    static final class RealScreen {
        private static volatile long lastUs = Long.MIN_VALUE / 2;
        private static boolean started;

        private RealScreen() {
        }

        static long lastUs() {
            return lastUs;
        }

        /** For tests and for the check window's own count of swallowed touches. */
        static void touched(long nowUs) {
            lastUs = nowUs;
        }

        /**
         * sysfs "properties" and "capabilities/abs" (hex words, the highest first, as the kernel prints bitmaps): a
         * direct (on-screen) multi-touch panel?
         */
        static boolean isPanel(String props, String abs) {
            return bit(props, 1) && bit(abs, 0x35);
        }

        private static boolean bit(String bitmap, int n) {
            if (bitmap == null) {
                return false;
            }
            String[] words = bitmap.trim().split("\\s+");
            int perWord = 64; // arm64 and x86_64 kernels: unsigned long
            int w = words.length - 1 - n / perWord;
            if (w < 0 || words[w].isEmpty()) {
                return false;
            }
            try {
                return new java.math.BigInteger(words[w], 16).testBit(n % perWord);
            } catch (NumberFormatException e) {
                return false;
            }
        }

        /**
         * Do these evdev records (struct input_event, `rec` bytes each, little-endian: time, u16 type, u16 code, s32
         * value) hold a finger: BTN_TOUCH, ABS_MT_TRACKING_ID or ABS_MT_POSITION_X? Anything else a panel may send on
         * its own (timestamps, gestures with the screen off) does not hold the check off.
         */
        static boolean touchIn(byte[] b, int len, int rec) {
            for (int o = 0; o + rec <= len; o += rec) {
                int at = o + rec - 8;
                int type = (b[at] & 0xFF) | (b[at + 1] & 0xFF) << 8;
                int code = (b[at + 2] & 0xFF) | (b[at + 3] & 0xFF) << 8;
                if ((type == UinputTouch.EV_KEY && code == UinputTouch.BTN_TOUCH) || (type == UinputTouch.EV_ABS
                        && (code == UinputTouch.ABS_MT_TRACKING_ID || code == UinputTouch.ABS_MT_POSITION_X))) {
                    return true;
                }
            }
            return false;
        }

        /** Starts watching (once per process). Returns the panels watched now; their names go to the log. */
        static synchronized int start(String ownName) {
            if (started) {
                return -1;
            }
            started = true;
            java.io.File[] nodes = new java.io.File("/sys/class/input").listFiles();
            if (nodes == null) {
                Ln.i("touch engine: real screen watch: /sys/class/input unreadable");
                return 0;
            }
            int n = 0;
            for (java.io.File f : nodes) {
                String node = f.getName();
                if (!node.startsWith("event")) {
                    continue;
                }
                String name = read(new java.io.File(f, "device/name"));
                if (name == null || name.equals(ownName)
                        || !isPanel(read(new java.io.File(f, "device/properties")), read(new java.io.File(f, "device/capabilities/abs")))) {
                    continue;
                }
                if (watch("/dev/input/" + node)) {
                    Ln.i("touch engine: watching the real screen '" + name + "' (/dev/input/" + node + ") for the re-check");
                    n++;
                }
            }
            if (n == 0) {
                Ln.i("touch engine: real screen watch: no readable touch panel found (the re-check relies on its other rules)");
            }
            return n;
        }

        private static boolean watch(final String path) {
            final java.io.FileInputStream in;
            try {
                in = new java.io.FileInputStream(path);
            } catch (Throwable e) {
                Ln.i("touch engine: real screen watch: cannot read " + path + " (" + e.getMessage() + ")");
                return false;
            }
            final int rec = System.getProperty("os.arch", "").contains("64") ? 24 : 16; // struct input_event
            Thread r = new Thread(new Runnable() {
                @Override
                public void run() {
                    byte[] buf = new byte[rec * 64];
                    try {
                        for (int n; (n = in.read(buf)) > 0; ) {
                            if (touchIn(buf, n, rec)) {
                                lastUs = TouchPacer.nowUs();
                            }
                        }
                    } catch (IOException ignored) {
                        // the device went away
                    }
                }
            }, "real-screen");
            r.setDaemon(true);
            r.start();
            return true;
        }

        private static String read(java.io.File f) {
            try {
                java.io.BufferedReader r = new java.io.BufferedReader(new java.io.FileReader(f));
                try {
                    String s = r.readLine();
                    return s == null ? null : s.trim();
                } finally {
                    r.close();
                }
            } catch (Throwable e) {
                return null;
            }
        }
    }
}

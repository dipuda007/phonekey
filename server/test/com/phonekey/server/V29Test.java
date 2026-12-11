package com.phonekey.server;

import java.lang.management.ManagementFactory;
import java.util.HashMap;
import java.util.Map;
import java.util.Random;

/**
 * v29 server checks on the desktop JVM (plain main, exit code 1 on a failure; run by test_jvm.py):
 *  1. RecheckGate: the rotation re-check waits for a settled rotation and an idle PhoneKey, and a test touch caught from
 *     another device (the tester's 2026-11-28 23:36:52 case: device 3) is inconclusive, not a failure.
 *  2. TouchPacer late accounting: at a 0 ms buffer, sub-millisecond USB jitter is no longer "late" (v28: most touches);
 *     real bunching still is; at a 1 ms+ buffer the count is v28's.
 *  3. UinputTouch.frameLine: byte-for-byte v28's JSON, and no allocation per report.
 *  4. DisplayBoost: the faster regular check while the settings binder route works, and slowSeen() (frame sampler saw
 *     a slow refresh) puts the rate back at once, rate limited.
 */
public final class V29Test {
    private static int failures;

    static void check(boolean ok, String what) {
        System.out.println((ok ? "ok   " : "FAIL ") + what);
        if (!ok) {
            failures++;
        }
    }

    public static void main(String[] args) throws Exception {
        recheckGate();
        lateAccounting();
        uinputEncoder();
        displayBoost();
        System.out.println(failures == 0 ? "V29Test: all passed" : "V29Test: " + failures + " FAILED");
        System.exit(failures == 0 ? 0 : 1);
    }

    // ------------------------------------------------------------------ 1

    static void recheckGate() throws Exception {
        long s = RecheckGate.SETTLE_US;
        long q = RecheckGate.QUIET_US;
        long rot = 100000000L;
        long noReal = Long.MIN_VALUE / 2;
        long used = rot + 100000;                // a PhoneKey touch 0.1 s after the rotation
        long beforeRot = rot - q - 1;            // the last PhoneKey touch came before the rotation
        check(!RecheckGate.mayRun(rot + 200000, rot, used, false, noReal), "re-check: not 0.2 s after the rotation (v28 ran it at once)");
        check(RecheckGate.mayRun(used + q, rot, used, false, noReal), "re-check: runs once PhoneKey was used in this rotation, then idle " + q / 1000 + " ms");
        // review #2: the tester left the game and uses the phone by hand: no PhoneKey touch since the rotation
        check(!RecheckGate.mayRun(rot + 60000000L, rot, beforeRot, false, noReal), "re-check: never in a rotation PhoneKey was not used in (owner on the phone by hand, 60 s)");
        check(!RecheckGate.mayRun(used + q, rot, used, true, noReal), "re-check: never while a PhoneKey finger is down");
        check(!RecheckGate.mayRun(used + 100000, rot, used, false, noReal), "re-check: never 0.1 s after a PhoneKey touch (mid-play)");
        check(!RecheckGate.mayRun(rot + s, rot, rot + s - 100000, false, noReal), "re-check: never 0.1 s after a PhoneKey touch, settled or not");
        // review #2: the real screen was touched recently
        check(!RecheckGate.mayRun(used + q, rot, used, false, used + q - 1000000), "re-check: holds off 1 s after a finger on the real screen");
        check(RecheckGate.mayRun(used + q + RecheckGate.REAL_QUIET_US, rot, used, false, used + q),
                "re-check: runs " + RecheckGate.REAL_QUIET_US / 1000 + " ms after the last real-screen touch");
        // the tester's case: the check window caught a touch from device 3 (the real panel) aimed from device 18
        check(RecheckGate.verdict(3, 18, 1000) == RecheckGate.FOREIGN, "re-check: a touch from another device is inconclusive (engine stays on)");
        check(RecheckGate.verdict(18, 18, 0.1) == RecheckGate.PASS, "re-check: our touch within 6 px passes");
        check(RecheckGate.verdict(18, 18, 40) == RecheckGate.FAIL, "re-check: our touch in the wrong place fails (back to injection)");
        // review #4: the route
        check(!RecheckGate.useVirtual(true, 1 << 0, 3), "route: an unchecked rotation is injected (engine on, rotation 3 not checked)");
        check(RecheckGate.useVirtual(true, (1 << 0) | (1 << 3), 3), "route: a checked rotation uses the virtual touchscreen");
        check(!RecheckGate.useVirtual(false, 0xF, 3), "route: engine off is injected");
        testTouchLift();
        testTouchLockFree();
        realScreenParse();
    }

    /** A virtual touchscreen on the real uinput encoder: what the kernel would hold, and every line written. */
    static final class FakeDevice implements VirtualTouch {
        final UinputTouch.State st = new UinputTouch.State();
        final java.util.List<String> lines = new java.util.ArrayList<String>();
        final Object lock;
        volatile boolean lockHeldAtSend = true;

        FakeDevice(Object lock) {
            this.lock = lock;
        }

        @Override
        public void send(int[] ids, int n, boolean[] tip, int[] rx, int[] ry) {
            lockHeldAtSend &= Thread.holdsLock(lock);
            String j = UinputTouch.frameJson(st, ids, n, tip, rx, ry);
            if (j != null) {
                lines.add(j);
            }
        }

        @Override
        public void close() {
        }

        @Override
        public long reports() {
            return lines.size();
        }

        @Override
        public String route() {
            return "fake";
        }

        @Override
        public String diagnostics() {
            return "";
        }

        boolean anyDown() {
            for (boolean d : st.down) {
                if (d) {
                    return true;
                }
            }
            return false;
        }
    }

    /** A check window: `hits` answers await (null: nothing), `foreign` the swallowed real-screen touches. */
    static final class FakeProbe implements RecheckGate.Probe {
        float[] hit;
        int foreign;
        int expected = -99;
        long awaitSleepMs;
        int awaits;
        Runnable onAwait;

        @Override
        public void expect(int deviceId) {
            expected = deviceId;
        }

        @Override
        public float[] await(long timeoutMs) {
            awaits++;
            if (onAwait != null) {
                onAwait.run();
            }
            if (awaitSleepMs > 0) {
                try {
                    Thread.sleep(Math.min(awaitSleepMs, timeoutMs));
                } catch (InterruptedException ignored) {
                    // test
                }
            }
            return hit;
        }

        @Override
        public int foreign() {
            return foreign;
        }
    }

    /** Review #1: the test finger never stays down on a device that stays open. */
    static void testTouchLift() throws Exception {
        Object lock = new Object();
        int[] out = new int[3];

        // the bug: real-screen touches, ours missing -> v29 returned with slot 0 down
        FakeDevice d = new FakeDevice(lock);
        FakeProbe p = new FakeProbe();
        p.foreign = 2;
        float[] hit = RecheckGate.testTouch(d, p, lock, RecheckGate.NEVER, 18, 8000, 9000, 60, out);
        check(hit == null && out[RecheckGate.OUT_FOREIGN] == 2 && out[RecheckGate.OUT_DOWN] == 0,
                "test touch: real-screen touches, ours missing -> inconclusive, not left down");
        check(!d.anyDown() && d.lines.size() == 2 && d.lines.get(1).contains(UinputTouch.ABS_MT_TRACKING_ID + ",-1"),
                "test touch: the inconclusive way out lifts slot 0 (kernel state clear: no phantom finger at the test point)");
        check(p.expected == 18, "test touch: the window counts only our device's DOWN as the hit");
        // the retry: a real DOWN again (v29: the same DOWN on a slot still down wrote nothing -> timeout -> engine off)
        p.foreign = 0;
        p.hit = new float[] {540, 720, 18};
        hit = RecheckGate.testTouch(d, p, lock, RecheckGate.NEVER, 18, 8000, 9000, 60, out);
        check(hit != null && d.lines.size() == 4 && d.lines.get(2).contains(UinputTouch.ABS_MT_TRACKING_ID + ",2")
                        && d.lines.get(2).contains(UinputTouch.BTN_TOUCH + ",1"),
                "test touch: the retry is a new DOWN (new tracking id, BTN_TOUCH 1), so the window can catch it");
        check(!d.anyDown(), "test touch: a hit is lifted (on our window: harmless)");
        // what v29 did: with slot 0 still down, the identical DOWN makes no report at all
        UinputTouch.State st = new UinputTouch.State();
        int[] ids = {0};
        boolean[] tip = new boolean[UhidTouch.MAX_CONTACTS];
        int[] rx = new int[UhidTouch.MAX_CONTACTS];
        int[] ry = new int[UhidTouch.MAX_CONTACTS];
        tip[0] = true;
        rx[0] = 8000;
        ry[0] = 9000;
        UinputTouch.frameJson(st, ids, 1, tip, rx, ry);
        check(UinputTouch.frameJson(st, ids, 1, tip, rx, ry) == null,
                "test touch: (v29 bug mechanism) a second DOWN on a slot left down writes nothing");

        // nothing at all showed up: left down for the caller to close the device (Android cancels it)
        FakeDevice d2 = new FakeDevice(lock);
        FakeProbe p2 = new FakeProbe();
        hit = RecheckGate.testTouch(d2, p2, lock, RecheckGate.NEVER, 18, 8000, 9000, 60, out);
        check(hit == null && out[RecheckGate.OUT_DOWN] == 1 && d2.anyDown() && d2.lines.size() == 1,
                "test touch: no touch at all -> left down, the caller closes the device (cancel, never a finished tap)");

        // aborted before the DOWN: nothing sent
        FakeDevice d3 = new FakeDevice(lock);
        hit = RecheckGate.testTouch(d3, new FakeProbe(), lock, new RecheckGate.Abort() {
            @Override
            public boolean now() {
                return true;
            }
        }, 18, 8000, 9000, 60, out);
        check(hit == null && out[RecheckGate.OUT_ABORTED] == 1 && d3.lines.isEmpty(), "test touch: aborted before it -> nothing sent");

        // aborted while waiting (a PhoneKey touch came in): lifted, stopped within one slice
        final FakeDevice d4 = new FakeDevice(lock);
        final FakeProbe p4 = new FakeProbe();
        final boolean[] flag = new boolean[1];
        p4.onAwait = new Runnable() {
            @Override
            public void run() {
                if (p4.awaits == 3) {
                    flag[0] = true;
                }
            }
        };
        hit = RecheckGate.testTouch(d4, p4, lock, new RecheckGate.Abort() {
            @Override
            public boolean now() {
                return flag[0];
            }
        }, 18, 8000, 9000, 500, out);
        check(hit == null && out[RecheckGate.OUT_ABORTED] == 1 && out[RecheckGate.OUT_DOWN] == 0 && !d4.anyDown() && p4.awaits == 3,
                "test touch: aborted while waiting -> lifted, stopped at the next slice (" + p4.awaits + " slices of "
                        + RecheckGate.AWAIT_SLICE_MS + " ms)");
        check(d.lockHeldAtSend && d2.lockHeldAtSend && d4.lockHeldAtSend, "test touch: every report goes out under the Injector lock");
    }

    /** Review #3: the wait for the test touch does not hold the lock (TouchPacer is not blocked through it). */
    static void testTouchLockFree() throws Exception {
        final Object lock = new Object();
        final FakeDevice d = new FakeDevice(lock);
        final FakeProbe p = new FakeProbe();
        p.awaitSleepMs = 20;
        p.foreign = 1;
        final int[] out = new int[3];
        Thread checker = new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    RecheckGate.testTouch(d, p, lock, RecheckGate.NEVER, 18, 8000, 9000, 400, out);
                } catch (Exception e) {
                    throw new RuntimeException(e);
                }
            }
        });
        checker.start();
        Thread.sleep(100); // well inside the 400 ms wait
        long t0 = System.nanoTime();
        long gotUs;
        synchronized (lock) {
            gotUs = (System.nanoTime() - t0) / 1000;
        }
        boolean stillWaiting = checker.isAlive();
        checker.join(2000);
        check(stillWaiting && gotUs < 30000, "test touch: the lock is free while the window waits (taken in " + gotUs + " us)");
        check(!d.anyDown(), "test touch: lifted after the wait");
    }

    /** Review #2: which input devices are the phone's own touch panel (sysfs bitmaps). */
    static void realScreenParse() {
        // ABS_X, ABS_Y, MT_SLOT, MT_TOUCH_MAJOR, MT_POSITION_X/Y, MT_TRACKING_ID: one 64-bit word
        String panelAbs = Long.toHexString((1L << 0x39) | (1L << 0x36) | (1L << 0x35) | (1L << 0x30) | (1L << 0x2f) | 3);
        check(RecheckGate.RealScreen.isPanel("2", panelAbs), "real screen: a direct multi-touch panel is watched (abs " + panelAbs + ")");
        check(!RecheckGate.RealScreen.isPanel("0", panelAbs), "real screen: not without INPUT_PROP_DIRECT (a touchpad)");
        check(!RecheckGate.RealScreen.isPanel("2", "3"), "real screen: not without ABS_MT_POSITION_X");
        check(!RecheckGate.RealScreen.isPanel("2", "0"), "real screen: not a device without abs axes");
        check(!RecheckGate.RealScreen.isPanel(null, null) && !RecheckGate.RealScreen.isPanel("2", "zz"), "real screen: unreadable or odd sysfs -> not watched");
        check(RecheckGate.RealScreen.isPanel("2", "1 " + panelAbs), "real screen: multi-word bitmaps (highest word first)");
        // evdev records (64-bit struct input_event: 16 bytes of time, u16 type, u16 code, s32 value, little-endian)
        byte[] b = new byte[24 * 3];
        evdev(b, 0, 4, 5, 123);   // EV_MSC MSC_TIMESTAMP: a panel ticking on its own
        evdev(b, 1, 0, 0, 0);     // SYN_REPORT
        check(!RecheckGate.RealScreen.touchIn(b, 48, 24), "real screen: timestamps / syncs alone are not a touch");
        evdev(b, 2, UinputTouch.EV_ABS, UinputTouch.ABS_MT_TRACKING_ID, 7);
        check(RecheckGate.RealScreen.touchIn(b, 72, 24), "real screen: a tracking id is a finger");
        byte[] k = new byte[16];
        k[8] = 1;
        k[10] = (byte) (UinputTouch.BTN_TOUCH & 0xFF);
        k[11] = (byte) (UinputTouch.BTN_TOUCH >> 8);
        check(RecheckGate.RealScreen.touchIn(k, 16, 16), "real screen: BTN_TOUCH in a 32-bit record");
    }

    private static void evdev(byte[] b, int i, int type, int code, int value) {
        int at = i * 24 + 16;
        b[at] = (byte) type;
        b[at + 1] = (byte) (type >> 8);
        b[at + 2] = (byte) code;
        b[at + 3] = (byte) (code >> 8);
        b[at + 4] = (byte) value;
    }

    // ------------------------------------------------------------------ 2

    static final class NullSink implements TouchPacer.Sink {
        @Override
        public void touch(int action, int pointer, float x, float y, long playUs) {
        }

        @Override
        public long pendingDeadlineUs() {
            return Long.MAX_VALUE;
        }

        @Override
        public void flushDue(long nowUs) {
        }
    }

    /** Feeds 5000 MOVEs 2 ms apart (PC clock) arriving with `jitterUs` of random extra transit; returns late share. */
    static double lateShare(long baseUs, long jitterUs, long stallEvery, long stallUs, long seed) {
        TouchPacer p = new TouchPacer(new NullSink());
        p.setBaseDelayUs(baseUs);
        Random r = new Random(seed);
        long pc = 1000;
        long phone0 = 50000000L;
        int n = 5000;
        for (int i = 0; i < n; i++) {
            pc += 2000;
            long extra = (long) (r.nextDouble() * jitterUs);
            if (stallEvery > 0 && i % stallEvery == stallEvery - 1) {
                extra += stallUs;
            }
            p.submitAt(1 /* MOVE */, 0, i, 0, pc & 0xFFFFFFFFL, phone0 + pc + 700 + extra);
        }
        long[] st = p.takeStats();
        p.stop();
        return st[2] / (double) st[3];
    }

    static void lateAccounting() {
        double calm0 = lateShare(0, 600, 0, 0, 1);
        check(calm0 < 0.01, "late: buffer 0, 0-0.6 ms USB jitter: " + pct(calm0) + " late (v28 counted most of these)");
        double stall0 = lateShare(0, 600, 100, 4000, 2);
        check(stall0 > 0.009 && stall0 < 0.05, "late: buffer 0, a 4 ms stall every 100 touches still counts: " + pct(stall0));
        // at a 1 ms+ buffer the count is v28's rule (excess transit above the delay)
        double b1 = lateShare(1000, 2500, 0, 0, 3);
        check(b1 > 0.2, "late: buffer 1 ms, 0-2.5 ms jitter is counted as before: " + pct(b1));
        double b2calm = lateShare(2000, 600, 0, 0, 4);
        check(b2calm == 0, "late: buffer 2 ms, 0-0.6 ms jitter: none late");
    }

    static String pct(double v) {
        return Math.round(v * 1000) / 10.0 + " %";
    }

    // ------------------------------------------------------------------ 3

    /** v28's encoder, verbatim, as the reference. */
    static String v28Frame(UinputTouch.State st, int[] ids, int n, boolean[] tip, int[] rx, int[] ry) {
        StringBuilder e = new StringBuilder(96);
        for (int k = 0; k < n; k++) {
            int id = ids[k];
            if (id < 0 || id >= UhidTouch.MAX_CONTACTS) {
                continue;
            }
            boolean was = st.down[id];
            if (tip[id]) {
                boolean moveX = !was || st.x[id] != rx[id];
                boolean moveY = !was || st.y[id] != ry[id];
                if (!was || moveX || moveY) {
                    v28Slot(e, st, id);
                }
                if (!was) {
                    v28Ev(e, UinputTouch.EV_ABS, UinputTouch.ABS_MT_TRACKING_ID, st.nextTracking);
                    st.nextTracking = st.nextTracking % 65535 + 1;
                }
                if (moveX) {
                    v28Ev(e, UinputTouch.EV_ABS, UinputTouch.ABS_MT_POSITION_X, rx[id]);
                }
                if (moveY) {
                    v28Ev(e, UinputTouch.EV_ABS, UinputTouch.ABS_MT_POSITION_Y, ry[id]);
                }
                st.down[id] = true;
                st.x[id] = rx[id];
                st.y[id] = ry[id];
            } else if (was) {
                v28Slot(e, st, id);
                v28Ev(e, UinputTouch.EV_ABS, UinputTouch.ABS_MT_TRACKING_ID, -1);
                st.down[id] = false;
            }
        }
        boolean any = false;
        for (boolean d : st.down) {
            any |= d;
        }
        if (any != st.anyDown) {
            v28Ev(e, UinputTouch.EV_KEY, UinputTouch.BTN_TOUCH, any ? 1 : 0);
            st.anyDown = any;
        }
        if (e.length() == 0) {
            return null;
        }
        v28Ev(e, UinputTouch.EV_SYN, UinputTouch.SYN_REPORT, 0);
        return "{\"id\":1,\"command\":\"inject\",\"events\":[" + e + "]}";
    }

    private static void v28Slot(StringBuilder e, UinputTouch.State st, int id) {
        if (st.slot != id) {
            v28Ev(e, UinputTouch.EV_ABS, UinputTouch.ABS_MT_SLOT, id);
            st.slot = id;
        }
    }

    private static void v28Ev(StringBuilder e, int type, int code, int value) {
        if (e.length() > 0) {
            e.append(',');
        }
        e.append(type).append(',').append(code).append(',').append(value);
    }

    static void uinputEncoder() throws Exception {
        UinputTouch.State a = new UinputTouch.State();
        UinputTouch.State b = new UinputTouch.State();
        UinputTouch.Line line = new UinputTouch.Line();
        Random r = new Random(7);
        int[] ids = new int[10];
        boolean[] tip = new boolean[10];
        int[] rx = new int[10];
        int[] ry = new int[10];
        int frames = 0;
        int same = 0;
        int nulls = 0;
        for (int f = 0; f < 20000; f++) {
            int n = 0;
            for (int i = 0; i < 10; i++) {
                if (r.nextInt(3) == 0 || tip[i]) {
                    ids[n++] = i;
                    if (r.nextInt(20) == 0) {
                        tip[i] = !tip[i];
                    } else if (!tip[i] && r.nextInt(4) == 0) {
                        tip[i] = true;
                    }
                    if (r.nextInt(3) > 0) {
                        rx[i] = r.nextInt(32768);
                        ry[i] = r.nextInt(32768);
                    }
                }
            }
            String ref = v28Frame(a, ids, n, tip, rx, ry);
            boolean got = UinputTouch.frameLine(b, ids, n, tip, rx, ry, line);
            String text = got ? new String(line.b, 0, line.len, "US-ASCII") : null;
            frames++;
            if (ref == null ? !got : got && text.equals(ref + "\n")) {
                same++;
            }
            if (ref == null) {
                nulls++;
            }
        }
        check(same == frames, "uinput: frameLine == v28 frameJson + newline on " + same + " of " + frames + " random frames ("
                + nulls + " with nothing to send)");
        check(UinputTouch.frameJson(new UinputTouch.State(), new int[] {0}, 1, new boolean[] {true, false, false, false, false,
                false, false, false, false, false}, new int[10], new int[10]) != null, "uinput: frameJson still works (tests)");

        // allocation per report on the touch path: a finger moving, 50000 reports
        java.lang.management.ThreadMXBean mx = ManagementFactory.getThreadMXBean();
        if (!(mx instanceof com.sun.management.ThreadMXBean)) {
            System.out.println("skip uinput allocation check (no com.sun.management.ThreadMXBean)");
            return;
        }
        com.sun.management.ThreadMXBean smx = (com.sun.management.ThreadMXBean) mx;
        long tid = Thread.currentThread().getId();
        UinputTouch.State st = new UinputTouch.State();
        int[] one = {0};
        boolean[] t1 = new boolean[10];
        t1[0] = true;
        int[] x1 = new int[10];
        int[] y1 = new int[10];
        for (int i = 0; i < 200000; i++) { // warm up (JIT)
            x1[0] = i & 32767;
            UinputTouch.frameLine(st, one, 1, t1, x1, y1, line);
            v28Frame(st, one, 1, t1, x1, y1);
        }
        long b0 = smx.getThreadAllocatedBytes(tid);
        for (int i = 0; i < 50000; i++) {
            x1[0] = (i * 7) & 32767;
            UinputTouch.frameLine(st, one, 1, t1, x1, y1, line);
        }
        long b1 = smx.getThreadAllocatedBytes(tid);
        int sink = 0;
        for (int i = 0; i < 50000; i++) {
            x1[0] = (i * 7) & 32767;
            String s = v28Frame(st, one, 1, t1, x1, y1);
            sink += s == null ? 0 : s.length();
            sink += s == null ? 0 : s.getBytes("UTF-8").length; // what v28's write() did next
        }
        long b2 = smx.getThreadAllocatedBytes(tid);
        double perNew = (b1 - b0) / 50000.0;
        double perOld = (b2 - b1) / 50000.0;
        check(perNew < 1, "uinput: " + Math.round(perNew * 10) / 10.0 + " bytes allocated per report (v28: "
                + Math.round(perOld) + " bytes; " + sink % 2 + ")");
    }

    // ------------------------------------------------------------------ 4

    static final class FakePhone extends DisplayBoost {
        final Map<String, String> settings = new HashMap<String, String>();
        volatile int puts;

        FakePhone(long checkMs, long[] after, long fast) {
            super(checkMs, after, fast);
        }

        @Override
        String run(String command) {
            String[] p = command.split(" ");
            String key = p[2] + " " + p[3];
            synchronized (settings) {
                if (p[1].equals("get")) {
                    String v = settings.get(key);
                    return v == null ? "null" : v;
                }
                if (p[1].equals("put")) {
                    settings.put(key, p[4]);
                    puts++;
                }
            }
            return "";
        }

        String get(String key) {
            synchronized (settings) {
                return settings.get(key);
            }
        }

        void systemSets(String key, String v) {
            synchronized (settings) {
                settings.put(key, v);
            }
        }
    }

    static void displayBoost() throws Exception {
        DisplayBoost d = new DisplayBoost(10000, new long[] {300}, 2000);
        check(d.regularCheckMs() == 10000, "display: regular check 10 s while settings need a fork");
        d.setInProcess(true);
        check(d.regularCheckMs() == 2000, "display: regular check 2 s while the settings binder route works");
        check(new DisplayBoost(10000, new long[] {300}).regularCheckMs() == 10000, "display: the v25 constructor keeps 10 s");
        DisplayBoost def = new DisplayBoost();
        check(def.regularCheckMs() == 3000, "display: default regular check 3 s when only cmd works (v28: 10 s)");
        def.setInProcess(true);
        check(def.regularCheckMs() == 1000, "display: default regular check 1 s through the settings binder");

        // regular check every 60 s, no extra checks: only slowSeen can put the rate back quickly
        FakePhone ph = new FakePhone(60000, new long[0], 0);
        ph.systemSets("secure miui_refresh_rate", "60");
        ph.set(120);
        long end = System.currentTimeMillis() + 2000;
        while (!"120".equals(ph.get("secure miui_refresh_rate")) && System.currentTimeMillis() < end) {
            Thread.sleep(10);
        }
        check("120".equals(ph.get("secure miui_refresh_rate")), "display: start puts 120");
        ph.systemSets("secure miui_refresh_rate", "60"); // HyperOS drops it mid-session
        ph.setInProcess(true); // slowSeen only nudges through the binder route (v29 review; DisplayBoostTest covers cmd)
        long t = 1000000;
        check(!ph.slowSeen(120, t), "display: slowSeen ignores a display at the kept rate");
        check(!ph.slowSeen(0, t), "display: slowSeen ignores an unknown rate");
        check(ph.slowSeen(60, t), "display: slowSeen(60 Hz) nudges a check");
        end = System.currentTimeMillis() + 2000;
        while (!"120".equals(ph.get("secure miui_refresh_rate")) && System.currentTimeMillis() < end) {
            Thread.sleep(10);
        }
        check("120".equals(ph.get("secure miui_refresh_rate")), "display: the nudge put 120 back within 2 s (regular check is 60 s)");
        check(!ph.slowSeen(60, t + 1000), "display: slowSeen at most every " + DisplayBoost.SLOW_NUDGE_EVERY_MS + " ms");
        check(ph.slowSeen(60, t + DisplayBoost.SLOW_NUDGE_EVERY_MS), "display: slowSeen again after the limit");
        ph.stop();
        check(!ph.slowSeen(60, t + 10 * DisplayBoost.SLOW_NUDGE_EVERY_MS), "display: slowSeen does nothing once stopped");
    }
}

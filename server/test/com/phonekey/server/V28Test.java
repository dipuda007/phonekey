package com.phonekey.server;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.util.ArrayList;
import java.util.List;
import java.util.Random;

/**
 * Desktop tests of the v28 server parts: the SurfaceFlinger latency parser and frame statistics (FrameStats), the layer
 * choice, the sampler's period, the HUD model (line 1, colours, corners, C_HUD), the S_FRAMES / S_PHONE bytes, the
 * phone-health parsers, and TouchPacer's auto buffer (TUNE 9) including "off = the v27 arithmetic exactly".
 * Plain main, no JUnit; exit code 1 when a check fails. test_jvm.py runs it (android.jar stubs on the class path, only
 * for compiling: nothing here calls into Android).
 */
public final class V28Test {
    static int checks;
    static int failures;

    static void check(boolean ok, String what) {
        checks++;
        if (!ok) {
            failures++;
            System.out.println("FAIL: " + what);
        }
    }

    static final long MS = 1000000L;
    static final long MAX = Long.MAX_VALUE;

    public static void main(String[] args) throws Exception {
        testParseFormats();
        testStatsSteady();
        testStatsMergeAndPending();
        testStatsStallAndEmpty();
        testNoPresentFences();
        testLayerCandidates();
        testSamplerPeriod();
        testHudLine1();
        testHudPlace();
        testHudCommand();
        testMessages();
        testHealthParsers();
        testAutoOffIsV27();
        testAutoBuffer();
        System.out.println("V28Test: " + checks + " checks, " + failures + " failed");
        System.exit(failures == 0 ? 0 : 1);
    }

    /** A dump in SurfaceFlinger's format: period, then rows (each {desired, actual, ready}), then empty records. */
    static String dump(long period, long[][] rows, int emptyBefore) {
        StringBuilder b = new StringBuilder();
        b.append(period).append('\n');
        for (int i = 0; i < emptyBefore; i++) {
            b.append("0\t0\t0\n");
        }
        for (long[] r : rows) {
            for (int c = 0; c < r.length; c++) {
                b.append(c > 0 ? "\t" : "").append(r[c]);
            }
            b.append('\n');
        }
        b.append('\n');
        return b.toString();
    }

    /** n frames of a game queued every gapNs (alternating gapA / gapB when given), shown queueNs later, ready gpuNs. */
    static long[][] frames(long t0, int n, long gapA, long gapB, long queueNs, long gpuNs) {
        long[][] r = new long[n][];
        long t = t0;
        for (int i = 0; i < n; i++) {
            r[i] = new long[] {t, t + queueNs, t + gpuNs};
            t += (i % 2 == 0) ? gapA : gapB;
        }
        return r;
    }

    static void testParseFormats() {
        FrameStats.Dump d = new FrameStats.Dump();
        // Android 9: period, 127 records, the unused ones first as 0 0 0, a blank line at the end
        long[][] rows = frames(1000 * MS, 100, 16 * MS, 17 * MS, 19 * MS, 3 * MS);
        check(FrameStats.parse(dump(16666666, rows, 27), d), "android 9 dump parses");
        check(d.periodNs == 16666666 && d.rows == 100, "android 9: period and 100 frames (" + d.periodNs + ", " + d.rows + ")");
        check(d.desired[0] == 1000 * MS && d.actual[0] == 1019 * MS && d.ready[0] == 1003 * MS, "android 9: first row");
        // Android 12/14: a lock note first, pending fences (INT64_MAX) in the newest rows
        String a14 = "Dumping without lock after timeout: Connection timed out (-110)\n" + dump(8333333,
                new long[][] {{5000 * MS, 5019 * MS, 5003 * MS}, {5016 * MS, MAX, MAX}, {5033 * MS, MAX, 5036 * MS}}, 124);
        check(FrameStats.parse(a14, d), "android 14 dump parses");
        check(d.periodNs == 8333333 && d.rows == 3, "android 14: period after a text line, 3 frames");
        check(d.actual[1] == MAX && d.ready[1] == MAX && d.ready[2] == 5036 * MS, "android 14: pending kept as INT64_MAX");
        // missing columns: a 2-column row has no ready time
        check(FrameStats.parse("16666666\n100\t200\n300\t400\t500\n", d) && d.rows == 2 && d.ready[0] == -1
                && d.ready[1] == 500, "missing ready column reads -1");
        // a layer that does not exist: only the period line
        check(FrameStats.parse("8333333\n", d) && d.rows == 0 && d.periodNs == 8333333, "period-only dump");
        // garbage
        check(!FrameStats.parse("Permission Denial: can't dump SurfaceFlinger\n", d), "permission text is not a dump");
        check(!FrameStats.parse("", d), "empty is not a dump");
        // numbers past INT64_MAX read as pending; -1 kept
        check(FrameStats.parse("1\n10\t99999999999999999999\t-1\n", d) && d.actual[0] == MAX && d.ready[0] == -1,
                "overflow -> pending, -1 kept");
        // windows line ends
        check(FrameStats.parse("8333333\r\n10\t20\t30\r\n", d) && d.rows == 1 && d.periodNs == 8333333, "CRLF");
        // a very long dump grows the arrays
        long[][] many = frames(1 * MS, 400, 4 * MS, 4 * MS, 10 * MS, 1 * MS);
        check(FrameStats.parse(dump(4166666, many, 0), d) && d.rows == 400, "400 rows");
    }

    static void testStatsSteady() {
        FrameStats fs = new FrameStats();
        FrameStats.Dump d = new FrameStats.Dump();
        FrameStats.Stats s = new FrameStats.Stats();
        // the tester's the game: queued 20 / 13 ms apart (16.5 ms mean, ~60.6 fps), shown 19 ms later at 120 Hz
        long t0 = 10000 * MS;
        long[][] rows = frames(t0, 127, 20 * MS, 13 * MS, 19 * MS, 3 * MS);
        FrameStats.parse(dump(8333333, rows, 0), d);
        long last = rows[126][1];
        fs.add(d, last + 5 * MS);
        fs.compute(last + 5 * MS, s);
        int inWindow = 0;
        for (long[] r : rows) {
            if (r[1] > last + 5 * MS - FrameStats.WINDOW_NS) {
                inWindow++;
            }
        }
        check(s.frames == inWindow, "frames in the 2 s window: " + s.frames + " want " + inWindow);
        check(Math.abs(s.fps() - 1000.0 / 16.5) < 0.3, "fps ~60.6: " + s.fps());
        check(s.p95Us == 20000, "p95 = the 20 ms gaps: " + s.p95Us);
        check(s.p50Us == 16500, "p50 16.5 ms for the 20 / 13 alternation, not 13 or 20: " + s.p50Us);
        check(s.queueUs == 19000 && s.gpuUs == 3000, "queue 19 ms, gpu 3 ms: " + s.queueUs + ", " + s.gpuUs);
        check(s.refreshX100 == 12000, "refresh 120 Hz: " + s.refreshX100);
        check(s.jankX100 == 0, "no jank in an even alternation: " + s.jankX100);

        // a steady 60 fps stream with 3 hitches of 50 ms among ~119 gaps
        fs.reset();
        long[][] j = new long[120][];
        long t = t0;
        for (int i = 0; i < 120; i++) {
            j[i] = new long[] {t, t + 20 * MS, t + 2 * MS};
            t += (i == 30 || i == 60 || i == 90) ? 50 * MS : 16666666;
        }
        FrameStats.parse(dump(16666666, j, 7), d);
        fs.add(d, j[119][1] + MS);
        fs.compute(j[119][1] + MS, s);
        check(s.p50Us == 16666, "p50 16.67 ms: " + s.p50Us);
        check(s.jankX100 == Math.round(3 * 10000.0 / (s.frames - 1)), "jank 3 of " + (s.frames - 1) + " gaps: " + s.jankX100);
        check(s.p95Us == 16666, "p95 still 16.67 (3 hitches are under 5 %): " + s.p95Us);
        check(s.refreshX100 == 6000, "refresh 60 Hz");
    }

    static void testStatsMergeAndPending() {
        FrameStats fs = new FrameStats();
        FrameStats.Dump d = new FrameStats.Dump();
        FrameStats.Stats s = new FrameStats.Stats();
        // 120 fps: one dump of 127 records covers 1.06 s; two dumps 0.5 s apart overlap and must merge
        long t0 = 50000 * MS;
        long[][] all = frames(t0, 300, 8333333, 8333333, 12 * MS, 2 * MS);
        long[][] first = java.util.Arrays.copyOfRange(all, 0, 127);
        first[126] = new long[] {first[126][0], MAX, MAX}; // the newest still pending
        FrameStats.parse(dump(8333333, first, 0), d);
        fs.add(d, first[125][1]);
        check(fs.size() == 127, "first dump: 127 frames");
        long[][] second = java.util.Arrays.copyOfRange(all, 60, 187);
        FrameStats.parse(dump(8333333, second, 0), d);
        long now = all[186][1] + MS;
        fs.add(d, now);
        check(fs.size() == 187, "merged without duplicates: " + fs.size());
        fs.compute(now, s);
        check(s.frames == 187, "all 187 frames (1.55 s) are in the window: " + s.frames);
        check(Math.abs(s.fps() - 120) < 0.5, "120 fps: " + s.fps());
        check(s.queueUs == 12000, "the pending frame got its present time from the second dump");
        check(fs.gaps == 0, "no gap");
        // a full dump that starts after everything seen: a gap between dumps
        long[][] late = java.util.Arrays.copyOfRange(all, 190, 300);
        long[][] full = new long[127][];
        System.arraycopy(late, 0, full, 0, 110);
        for (int i = 110; i < 127; i++) {
            long tt = late[109][0] + (i - 109) * 8333333L;
            full[i] = new long[] {tt, tt + 12 * MS, tt + 2 * MS};
        }
        FrameStats.parse(dump(8333333, full, 0), d);
        fs.add(d, full[126][1]);
        check(fs.gaps == 1, "a gap is counted: " + fs.gaps);
        // old frames are forgotten after KEEP_NS
        fs.add(new FrameStats.Dump(), full[126][0] + FrameStats.KEEP_NS + MS);
        check(fs.size() == 0, "frames older than 4 s are dropped: " + fs.size());
    }

    static void testStatsStallAndEmpty() {
        FrameStats fs = new FrameStats();
        FrameStats.Dump d = new FrameStats.Dump();
        FrameStats.Stats s = new FrameStats.Stats();
        fs.compute(1000 * MS, s);
        check(s.frames == 0 && s.fpsX100 == 0 && s.refreshX100 == 0, "nothing seen: zeros");
        long t0 = 2000 * MS;
        long[][] rows = frames(t0, 60, 16666666, 16666666, 20 * MS, 0);
        FrameStats.parse(dump(16666666, rows, 0), d);
        long last = rows[59][1];
        fs.add(d, last);
        fs.compute(last + 10 * MS, s);
        double steady = s.fps();
        check(Math.abs(steady - 60) < 0.3, "60 fps while drawing: " + steady);
        check(s.gpuUs == 0, "ready == desired: gpu 0");
        // The game stopped: 1 s later the rate counts the time since the first frame of the window
        fs.compute(last + 1000 * MS, s);
        check(s.fps() < steady * 0.7 && s.fps() > 0, "stopped 1 s ago: rate falls (" + s.fps() + ")");
        fs.compute(last + 3000 * MS, s);
        check(s.frames == 0 && s.fpsX100 == 0, "stopped 3 s ago: 0 fps");
    }

    static void testNoPresentFences() {
        FrameStats fs = new FrameStats();
        FrameStats.Dump d = new FrameStats.Dump();
        FrameStats.Stats s = new FrameStats.Stats();
        long t0 = 3000 * MS;
        long[][] rows = new long[50][];
        for (int i = 0; i < 50; i++) {
            long t = t0 + i * 16666666L;
            rows[i] = new long[] {t, -1, MAX};
        }
        FrameStats.parse(dump(16666666, rows, 0), d);
        fs.add(d, rows[49][0]);
        fs.compute(rows[49][0] + MS, s);
        check(s.frames == 50 && Math.abs(s.fps() - 60) < 0.3, "no present fences: desired times stand in (" + s + ")");
        check(s.queueUs == 0 && s.gpuUs == 0, "queue and gpu unknown: 0");
    }

    static void testLayerCandidates() {
        String a14 = "Display 0 name=\"Built-in Screen\"#1\n"
                + "com.example.shooter/com.example.shooter.game.GameActivity#4012\n"
                + "ActivityRecord{1a2b3c u0 com.example.shooter/com.example.shooter.game.GameActivity t77}#4010\n"
                + "8f3e21a com.example.shooter/com.example.shooter.game.GameActivity#4011\n"
                + "Background for SurfaceView[com.example.shooter/com.example.shooter.game.GameActivity]#4016\n"
                + "SurfaceView[com.example.shooter/com.example.shooter.game.GameActivity]#4014\n"
                + "SurfaceView[com.example.shooter/com.example.shooter.game.GameActivity](BLAST)#4015\n"
                + "PhoneKeyCrosshair#4100\n"
                + "com.example.shooter.other/x.Y#5000\n";
        List<String> c = FrameStats.layerCandidates(a14, "com.example.shooter");
        check(c.size() == 4, "android 14: 4 candidates " + c);
        check(c.get(0).equals("SurfaceView[com.example.shooter/com.example.shooter.game.GameActivity](BLAST)#4015"),
                "the BLAST SurfaceView first: " + c.get(0));
        check(c.get(1).startsWith("SurfaceView[") && !c.get(1).contains("BLAST"), "then the SurfaceView container");
        check(c.get(2).equals("com.example.shooter/com.example.shooter.game.GameActivity#4012"), "then the window");
        check(c.get(3).startsWith("8f3e21a "), "then the window container");
        String a9 = "com.android.systemui.ImageWallpaper#0\n"
                + "com.android.launcher3/com.android.launcher3.Launcher#0\n"
                + "SurfaceView - com.example.game/com.example.game.Main#0\n"
                + "Background for -SurfaceView - com.example.game/com.example.game.Main#0\n"
                + "com.example.game/com.example.game.Main#0\n"
                + "StatusBar#0\n";
        List<String> g = FrameStats.layerCandidates(a9, "com.example.game");
        check(g.size() == 2 && g.get(0).equals("SurfaceView - com.example.game/com.example.game.Main#0")
                && g.get(1).equals("com.example.game/com.example.game.Main#0"), "android 9 game: " + g);
        List<String> l = FrameStats.layerCandidates(a9, "com.android.launcher3");
        check(l.size() == 1 && l.get(0).equals("com.android.launcher3/com.android.launcher3.Launcher#0"),
                "android 9 app without SurfaceView: its window " + l);
        check(FrameStats.layerCandidates(a9, "").isEmpty() && FrameStats.layerCandidates(null, "x").isEmpty(),
                "no package / no list: none");
        FrameStats.Dump d = new FrameStats.Dump();
        FrameStats.parse(dump(1, new long[][] {{100, 110, 105}, {200, 210, 205}, {300, MAX, MAX}}, 0), d);
        check(FrameStats.recentRows(d, 150) == 2, "recent rows after a time");
    }

    static void testSamplerPeriod() {
        check(FrameSampler.periodMs(0, false, 800) == 0, "off: no sampling");
        check(FrameSampler.periodMs(500, false, 800) == 500, "TUNE 8 500: every 500 ms");
        check(FrameSampler.periodMs(0, true, 800) == 500, "HUD only: every 500 ms");
        check(FrameSampler.periodMs(2000, true, 800) == 500, "HUD shown: at least twice a second");
        check(FrameSampler.periodMs(2000, false, 800) == 800, "a long period is cut to what a dump covers");
        check(FrameSampler.periodMs(100, false, 800) == 250, "never more often than every 250 ms");
        check(FrameSampler.periodMs(500, false, 100) == 250, "coverage cap never under 250 ms");
    }

    static FrameStats.Stats stats(double fps, double p50ms, double hz, double queueMs, int frames) {
        FrameStats.Stats s = new FrameStats.Stats();
        s.fpsX100 = (int) Math.round(fps * 100);
        s.p50Us = (int) Math.round(p50ms * 1000);
        s.refreshX100 = (int) Math.round(hz * 100);
        s.queueUs = (int) Math.round(queueMs * 1000);
        s.frames = frames;
        return s;
    }

    static void testHudLine1() {
        List<HudModel.Run> r = HudModel.line1(stats(60.4, 16.6, 120, 19, 120), true);
        check(HudModel.text(r).equals("60 fps · 16.6 ms · 120 Hz · queue 19 ms"), "line 1: " + HudModel.text(r));
        check(r.get(0).color == HudModel.GOOD && r.get(3).color == HudModel.GOOD, "60 fps and 16.6 ms are good");
        check(colorOf(r, "120") == HudModel.GOOD && colorOf(r, "19") == HudModel.GOOD, "120 Hz, queue 19 good");
        List<HudModel.Run> bad = HudModel.line1(stats(31, 33.3, 60, 48, 60), true);
        check(colorOf(bad, "31") == HudModel.BAD && colorOf(bad, "33.3") == HudModel.BAD && colorOf(bad, "60") == HudModel.BAD
                && colorOf(bad, "48") == HudModel.BAD, "HyperOS 60 Hz case is red: " + HudModel.text(bad));
        List<HudModel.Run> warn = HudModel.line1(stats(45, 22, 90, 30, 90), true);
        check(colorOf(warn, "45") == HudModel.WARN && colorOf(warn, "22.0") == HudModel.WARN
                && colorOf(warn, "90") == HudModel.GOOD && colorOf(warn, "30") == HudModel.WARN, "warn colours");
        check(HudModel.text(HudModel.line1(stats(0, 0, 120, 0, 0), false)).equals("no game frames · 120 Hz"),
                "no game: " + HudModel.text(HudModel.line1(stats(0, 0, 120, 0, 0), false)));
        check(HudModel.text(HudModel.line1(stats(0, 0, 0, 0, 0), false)).equals("no game frames"), "nothing known");
        check(!HudModel.text(HudModel.line1(stats(60, 16.6, 120, 0, 100), true)).contains("queue"),
                "unknown queue left out");
    }

    static int colorOf(List<HudModel.Run> runs, String text) {
        for (HudModel.Run r : runs) {
            if (r.text.equals(text)) {
                return r.color;
            }
        }
        return 0;
    }

    static void testHudPlace() {
        // the tester's phone in the game: 2400 x 1080, rotation 3, the cutout on the right edge (94 px)
        int[] in = HudModel.defaultInsets(3);
        check(in[0] == 0 && in[1] == 0 && in[2] == 94 && in[3] == 0, "rotation 3: cutout on the right");
        check(HudModel.defaultInsets(0)[1] == 94 && HudModel.defaultInsets(1)[0] == 94 && HudModel.defaultInsets(2)[3] == 94,
                "rotations 0 / 1 / 2: top / left / bottom");
        int w = 600;
        int h = 90;
        int m = 16;
        int[] tc = HudModel.place(2400, 1080, in, HudModel.TOP_CENTER, w, h, m);
        check(tc[1] == 16 && tc[0] == (16 + (2400 - 94 - 16 - 16 - w) / 2), "top-center between the insets: " + tc[0]);
        int[] tr = HudModel.place(2400, 1080, in, HudModel.TOP_RIGHT, w, h, m);
        check(tr[0] + w == 2400 - 94 - 16 && tr[1] == 16, "top-right clear of the cutout: " + tr[0]);
        int[] tl = HudModel.place(2400, 1080, in, HudModel.TOP_LEFT, w, h, m);
        check(tl[0] == 16 && tl[1] == 16, "top-left");
        int[] bl = HudModel.place(2400, 1080, in, HudModel.BOTTOM_LEFT, w, h, m);
        check(bl[0] == 16 && bl[1] + h == 1080 - 16, "bottom-left");
        int[] br = HudModel.place(2400, 1080, in, HudModel.BOTTOM_RIGHT, w, h, m);
        check(br[0] + w == 2400 - 94 - 16 && br[1] + h == 1080 - 16, "bottom-right");
        // portrait: the cutout is at the top, top-center sits below it
        int[] p = HudModel.place(1080, 2400, HudModel.defaultInsets(0), HudModel.TOP_CENTER, w, h, m);
        check(p[1] == 94 + 16 && p[0] == (1080 - w) / 2, "portrait top-center below the cutout: " + p[0] + "," + p[1]);
        // a box wider than the screen stays on it
        int[] big = HudModel.place(500, 300, new int[4], HudModel.TOP_RIGHT, 800, 100, 10);
        check(big[0] == 0 && big[1] == 10, "too wide: clamped to x 0");
    }

    static byte[] hudBytes(int visible, int corner, int scale, byte[] text) throws Exception {
        ByteArrayOutputStream b = new ByteArrayOutputStream();
        DataOutputStream o = new DataOutputStream(b);
        o.writeByte(visible);
        o.writeByte(corner);
        o.writeByte(scale);
        o.writeShort(text.length);
        o.write(text);
        o.writeByte(0x04); // the next message's type: the reader must stay in step
        return b.toByteArray();
    }

    static void testHudCommand() throws Exception {
        DataInputStream in = new DataInputStream(new ByteArrayInputStream(hudBytes(1, 4, 100,
                "USB 1.3 ms · late 0.4%".getBytes("UTF-8"))));
        HudModel.Command c = HudModel.readCommand(in);
        check(c.visible && c.corner == 4 && c.scalePct == 100 && c.text.equals("USB 1.3 ms · late 0.4%"), "C_HUD parsed");
        check(in.readUnsignedByte() == 0x04, "stream in step after C_HUD");
        c = HudModel.readCommand(new DataInputStream(new ByteArrayInputStream(hudBytes(0, 9, 255, new byte[0]))));
        check(!c.visible && c.corner == HudModel.TOP_CENTER && c.scalePct == 200 && c.text.isEmpty(),
                "hidden, bad corner -> top-center, scale clamped to 200");
        c = HudModel.readCommand(new DataInputStream(new ByteArrayInputStream(hudBytes(1, 0, 10, new byte[0]))));
        check(c.scalePct == 50, "scale clamped to 50");
        // 300 bytes: kept to 240, cut on a character boundary (each '·' is 2 bytes)
        StringBuilder sb = new StringBuilder();
        while (sb.toString().getBytes("UTF-8").length < 300) {
            sb.append("a·");
        }
        byte[] longText = sb.toString().getBytes("UTF-8");
        in = new DataInputStream(new ByteArrayInputStream(hudBytes(1, 1, 150, longText)));
        c = HudModel.readCommand(in);
        int len = c.text.getBytes("UTF-8").length;
        check(len <= 240 && len >= 238 && !c.text.contains("�"), "long text cut to " + len + " bytes, whole chars");
        check(in.readUnsignedByte() == 0x04, "stream in step after a long C_HUD");
        check(c.sameLook(new HudModel.Command(true, 1, 150, "x")) && !c.sameLook(new HudModel.Command(true, 2, 150, "")),
                "sameLook compares visible / corner / scale");
    }

    static void testMessages() throws Exception {
        FrameStats.Stats s = stats(60.42, 16.5, 120, 19, 121);
        s.p95Us = 20100;
        s.jankX100 = 210;
        s.gpuUs = 3000;
        ByteArrayOutputStream b = new ByteArrayOutputStream();
        s.write(new DataOutputStream(b), 0x8A, "SurfaceView[x](BLAST)#1");
        DataInputStream in = new DataInputStream(new ByteArrayInputStream(b.toByteArray()));
        check(in.readUnsignedByte() == 0x8A, "S_FRAMES type");
        int[] want = {6042, 16500, 20100, 210, 19000, 3000, 12000, 121};
        boolean ok = true;
        for (int w : want) {
            ok &= in.readInt() == w;
        }
        check(ok, "S_FRAMES fields in contract order");
        int len = in.readUnsignedShort();
        byte[] name = new byte[len];
        in.readFully(name);
        check(new String(name, "UTF-8").equals("SurfaceView[x](BLAST)#1") && in.available() == 0, "S_FRAMES layer name");
        b.reset();
        new FrameStats.Stats().write(new DataOutputStream(b), 0x8A, "");
        check(b.size() == 1 + 32 + 2, "S_FRAMES without a layer: 35 bytes");
        b.reset();
        PhoneHealth.write(new DataOutputStream(b), 0x8B, new int[] {0, 375, 80, -1000});
        in = new DataInputStream(new ByteArrayInputStream(b.toByteArray()));
        check(in.readUnsignedByte() == 0x8B && in.readInt() == 0 && in.readInt() == 375 && in.readInt() == 80
                && in.readInt() == -1000 && in.available() == 0, "S_PHONE bytes");
    }

    static void testHealthParsers() {
        String battery = "Current Battery Service state:\n  AC powered: false\n  USB powered: true\n  status: 2\n"
                + "  health: 2\n  present: true\n  level: 80\n  scale: 100\n  voltage: 4213\n  temperature: 375\n"
                + "  technology: Li-poly\n";
        int[] v = PhoneHealth.parseBattery(battery);
        check(v[0] == 375 && v[1] == 80, "battery dump: 37.5 C, 80 %");
        v = PhoneHealth.parseBattery("level: 101\ntemperature: abc\n");
        check(v[0] == PhoneHealth.UNKNOWN_TEMP && v[1] == PhoneHealth.UNKNOWN, "bad values: unknown");
        v = PhoneHealth.parseBattery(null);
        check(v[0] == -1000 && v[1] == -1, "no dump: unknown");
        v = PhoneHealth.parseBattery("  level: 47\n  temperature: 380\n  level: 99\n  temperature: 200\n");
        check(v[0] == 380 && v[1] == 47, "the first of each counts");
        check(PhoneHealth.isCpuZone("mtktscpu") && PhoneHealth.isCpuZone("cpu-1-0-usr") && PhoneHealth.isCpuZone("CPU_BIG0\n")
                && !PhoneHealth.isCpuZone("gpu0") && !PhoneHealth.isCpuZone("battery") && !PhoneHealth.isCpuZone("gpu-cpu"),
                "CPU zone types");
        check(PhoneHealth.toDeciCelsius(45300) == 453 && PhoneHealth.toDeciCelsius(45) == 450
                && PhoneHealth.toDeciCelsius(453) == 453, "zone units: milli, degrees, tenths");
        check(PhoneHealth.toDeciCelsius(0) == -1000 && PhoneHealth.toDeciCelsius(-5) == -1000
                && PhoneHealth.toDeciCelsius(200000) == -1000 && PhoneHealth.toDeciCelsius(Long.MIN_VALUE) == -1000,
                "zone nonsense: unknown");
    }

    // ---------------------------------------------------------------- auto buffer

    /** TouchPacer.submitAt of v27, as it was (the reference the off path must match). */
    static final class V27Pacer {
        long lastRaw = -1;
        long client;
        long minTransit = Long.MAX_VALUE;
        long baseDelay = TouchPacer.BASE_DELAY_US;
        long delay = TouchPacer.BASE_DELAY_US;
        long lastSubmit;
        long lastPlay;
        long late;

        long submit(long clientUs32, long now) {
            if (lastRaw < 0) {
                client = clientUs32;
            } else {
                long pcGap = (int) (clientUs32 - lastRaw);
                if (Math.abs(pcGap - (now - lastSubmit)) > TouchPacer.RESYNC_US) {
                    client = clientUs32;
                    minTransit = Long.MAX_VALUE;
                } else {
                    client += pcGap;
                }
            }
            lastRaw = clientUs32;
            if (lastSubmit != 0) {
                long elapsed = Math.max(0, now - lastSubmit);
                minTransit = minTransit == Long.MAX_VALUE ? minTransit : minTransit + elapsed / 2000;
                delay = Math.max(baseDelay, delay - (long) (elapsed * 0.08));
            }
            lastSubmit = now;
            long transit = now - client;
            if (transit < minTransit) {
                minTransit = transit;
            }
            long play = client + minTransit + delay;
            if (play < now) {
                long needed = delay + (now - play);
                late++;
                if (needed > TouchPacer.MAX_DELAY_US) {
                    delay = TouchPacer.MAX_DELAY_US;
                    play = now;
                } else {
                    delay = needed;
                    play = client + minTransit + delay;
                }
            }
            if (play < lastPlay) {
                play = lastPlay;
            }
            lastPlay = play;
            return play;
        }
    }

    /** Arrival times (phone clock) of a 500 Hz stream: TCP keeps order; jitter from the given source. */
    interface Jitter {
        long next(Random r, long pcUs);
    }

    static long[][] stream(int n, long seed, Jitter j) {
        Random r = new Random(seed);
        long[][] ev = new long[n][2];
        long arrive = 0;
        long origin = 7000000;
        for (int i = 0; i < n; i++) {
            long pc = i * 2000L;
            arrive = Math.max(arrive, origin + pc + 3000 + j.next(r, pc));
            ev[i][0] = pc;
            ev[i][1] = arrive;
        }
        return ev;
    }

    /** USB jitter like the tester's link: mostly < 0.4 ms, 1.5 % 1-4 ms, a 25 ms stall every 10 s. */
    static final Jitter OWNER = new Jitter() {
        @Override
        public long next(Random r, long pcUs) {
            if (pcUs % 10000000 < 2000) {
                return 25000;
            }
            double u = r.nextDouble();
            if (u < 0.015) {
                return 1000 + r.nextInt(3000);
            }
            return (long) (Math.abs(r.nextGaussian()) * 150);
        }
    };

    static TouchPacer quietPacer(final List<Long> plays) {
        return new TouchPacer(new TouchPacer.Sink() {
            @Override
            public void touch(int action, int pointer, float x, float y, long playUs) {
                if (plays != null) {
                    synchronized (plays) {
                        plays.add(playUs);
                    }
                }
            }

            @Override
            public long pendingDeadlineUs() {
                return Long.MAX_VALUE;
            }

            @Override
            public void flushDue(long nowUs) {
            }
        });
    }

    static void testAutoOffIsV27() throws Exception {
        long[][] ev = stream(20000, 5, OWNER);
        // the pacer's own clock is far ahead of these phone times: every event plays at once, in order
        List<Long> plays = new ArrayList<Long>();
        TouchPacer p = quietPacer(plays);
        p.setBaseDelayUs(1000);
        p.setAutoBound(2000); // on and off again before any touch: must leave no trace
        p.setAutoBound(0);
        V27Pacer ref = new V27Pacer();
        ref.baseDelay = 1000;
        ref.delay = 2000; // v27: setBaseDelayUs(1000) leaves the initial 2 ms delay to decay
        long[] want = new long[ev.length];
        for (int i = 0; i < ev.length; i++) {
            p.submitAt(i == 0 ? 0 : 1, 0, 0, 0, ev[i][0] & 0xFFFFFFFFL, ev[i][1]);
            want[i] = ref.submit(ev[i][0] & 0xFFFFFFFFL, ev[i][1]);
        }
        long end = System.currentTimeMillis() + 10000;
        while (System.currentTimeMillis() < end) {
            synchronized (plays) {
                if (plays.size() == ev.length) {
                    break;
                }
            }
            Thread.sleep(5);
        }
        boolean same = plays.size() == ev.length;
        for (int i = 0; same && i < ev.length; i++) {
            same = plays.get(i) == want[i];
        }
        check(same, "auto buffer off: every play time equals v27's (" + plays.size() + " events)");
        check(p.lateEvents == ref.late, "auto buffer off: same late count (" + p.lateEvents + " / " + ref.late + ")");
        check(p.autoTargetUs() == 0 && p.baseDelayUs() == 1000, "off: the C_PACER base applies");
        p.stop();
    }

    /** Runs a stream through a pacer; returns {late events in the second half, events in it, mean base us there}. */
    static long[] run(long[][] ev, long fixedBase, long bound) {
        TouchPacer p = quietPacer(null);
        p.setBaseDelayUs(fixedBase);
        if (bound > 0) {
            p.setAutoBound(bound);
        }
        long late0 = 0;
        long events0 = 0;
        long baseSum = 0;
        long baseN = 0;
        for (int i = 0; i < ev.length; i++) {
            if (i == ev.length / 2) {
                late0 = p.lateEvents;
                events0 = p.events;
            }
            p.submitAt(1, 0, 0, 0, ev[i][0] & 0xFFFFFFFFL, ev[i][1]);
            if (i >= ev.length / 2) {
                baseSum += p.baseDelayUs();
                baseN++;
            }
        }
        long[] r = {p.lateEvents - late0, p.events - events0, baseSum / Math.max(1, baseN), p.autoTargetUs()};
        p.stop();
        return r;
    }

    static void testAutoBuffer() {
        long[][] ev = stream(60000, 11, OWNER); // 2 minutes at 500 Hz
        long[] fixed1 = run(ev, 1000, 0);
        long[] auto = run(ev, 1000, 2000);
        double fixedLate = 100.0 * fixed1[0] / fixed1[1];
        double autoLate = 100.0 * auto[0] / auto[1];
        System.out.printf(java.util.Locale.ROOT, "  auto buffer, player-like jitter: fixed 1 ms -> %.2f %% late; auto (bound 2 ms)"
                + " -> %.2f %% late at a mean base of %d us (target %d us)%n", fixedLate, autoLate, auto[2], auto[3]);
        check(autoLate <= 1.3, "auto: about 1 % late or fewer (" + autoLate + " %)");
        check(auto[2] < 2000, "auto: below the bound (" + auto[2] + " us)");
        // calm link: the base goes down to its floor
        long[][] calm = stream(30000, 3, new Jitter() {
            @Override
            public long next(Random r, long pcUs) {
                return r.nextInt(150);
            }
        });
        long[] c = run(calm, 1000, 4000);
        check(c[3] == TouchPacer.AUTO_MIN_US && c[1] > 0 && c[0] * 1000 <= c[1], "calm link: target 300 us, late "
                + c[0] + " of " + c[1] + " (base " + c[2] + ")");
        // rough link: the base stays at the bound
        long[][] rough = stream(30000, 4, new Jitter() {
            @Override
            public long next(Random r, long pcUs) {
                return r.nextDouble() < 0.1 ? 3000 + r.nextInt(3000) : r.nextInt(200);
            }
        });
        long[] h = run(rough, 1000, 2500);
        check(h[3] == 2500, "rough link: target stays at the bound (" + h[3] + ")");
        // the target moves the base gradually: never more than 8 % of the elapsed time per event
        TouchPacer p = quietPacer(null);
        p.setAutoBound(5000);
        long prev = p.baseDelayUs();
        boolean smooth = true;
        long t = 1000000;
        for (int i = 0; i < 5000; i++) {
            p.submitAt(1, 0, 0, 0, i * 2000L, t + i * 2000L);
            long b = p.baseDelayUs();
            smooth &= Math.abs(b - prev) <= 160 + 1;
            prev = b;
        }
        check(smooth, "base moves at most 8 % of 2 ms per event");
        check(p.autoTargetUs() == TouchPacer.AUTO_MIN_US && p.baseDelayUs() == TouchPacer.AUTO_MIN_US,
                "no jitter at all: base reaches 300 us (" + p.baseDelayUs() + ")");
        p.setAutoBound(0);
        check(p.baseDelayUs() == TouchPacer.BASE_DELAY_US && p.autoTargetUs() == 0, "off again: the C_PACER base");
        p.stop();
    }
}

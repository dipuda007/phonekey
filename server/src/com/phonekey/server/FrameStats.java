package com.phonekey.server;

import java.io.DataOutputStream;
import java.io.IOException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/**
 * Frame statistics of one surface, from SurfaceFlinger's `--latency` dump (v28: S_FRAMES and line 1 of the phone HUD).
 *
 * `dumpsys SurfaceFlinger --latency <layer>` prints the display's refresh period in nanoseconds on its first line and
 * then one line per frame record of the layer (FrameTracker keeps 127; the format is the same on Android 9 to 14):
 *   desiredPresentTime  actualPresentTime  frameReadyTime          (CLOCK_MONOTONIC ns, tab separated)
 * desired: when the app wanted the frame shown (the time it queued it, unless it set a presentation time), actual:
 * when the display showed it, ready: when the GPU finished drawing it. Unused records are "0 0 0"; a time that is not
 * known yet (its fence has not signalled) reads 9223372036854775807; -1 marks a fence that will never tell. A layer
 * that does not exist (any more) prints only the period line. Android 12+ may put a line like "Dumping without lock
 * after timeout" first; lines that are not numbers are skipped.
 *
 * 127 records are 2.1 s of a 60 fps game but only 1.06 s at 120 fps, so the frames of successive dumps are merged
 * here (by desired time, which is unique per frame) and the statistics are taken over the frames presented in the
 * last WINDOW_NS. Pending times are filled in by a later dump. Same numbers as v24/lab/sflat.py, which measured the
 * tester's phone (2026-11-10): the test game frames queued ~20 / 13 ms apart, queue to screen 48 ms at 60 Hz and 19 ms
 * at 120 Hz.
 *
 * One thread at a time (the frame sampler). No allocation per dump after the first ones: the sampler runs while a
 * game is played.
 */
final class FrameStats {
    static final long PENDING = Long.MAX_VALUE;
    static final long WINDOW_NS = 2000000000L;
    /** Frames older than this (by desired time) are forgotten. */
    static final long KEEP_NS = 4000000000L;
    static final int CAPACITY = 1024; // 2 s at 240 fps (the fastest display seen) with room to spare
    /** A game that has shown nothing for this long counts as stopped: its rate then falls as frames leave the window. */
    static final long STALL_NS = 100000000L;

    /** One parsed dump; the arrays are reused. */
    static final class Dump {
        long periodNs;  // the refresh period line; 0 when the dump had none
        int rows;       // frame records (empty "0 0 0" records are left out)
        long[] desired = new long[160];
        long[] actual = new long[160];
        long[] ready = new long[160];
        final long[] nums = new long[4]; // one line's numbers while parsing

        void add(long d, long a, long r) {
            if (rows == desired.length) {
                desired = Arrays.copyOf(desired, rows * 2);
                actual = Arrays.copyOf(actual, rows * 2);
                ready = Arrays.copyOf(ready, rows * 2);
            }
            desired[rows] = d;
            actual[rows] = a;
            ready[rows] = r;
            rows++;
        }
    }

    /** The S_FRAMES fields (protocol units). */
    static final class Stats {
        int fpsX100;
        int p50Us;
        int p95Us;
        int jankX100;
        int queueUs;
        int gpuUs;       // 0: unknown
        int refreshX100; // 0: unknown
        int frames;

        double fps() {
            return fpsX100 / 100.0;
        }

        double refreshHz() {
            return refreshX100 / 100.0;
        }

        /** S_FRAMES 0x8A: >iiiiiiii, then u16 length + UTF-8 layer name ("" when no game surface was found). */
        void write(DataOutputStream out, int type, String layer) throws IOException {
            out.writeByte(type);
            out.writeInt(fpsX100);
            out.writeInt(p50Us);
            out.writeInt(p95Us);
            out.writeInt(jankX100);
            out.writeInt(queueUs);
            out.writeInt(gpuUs);
            out.writeInt(refreshX100);
            out.writeInt(frames);
            byte[] name = (layer == null ? "" : layer).getBytes("UTF-8");
            int len = Math.min(name.length, 65535);
            out.writeShort(len);
            out.write(name, 0, len);
        }

        @Override
        public String toString() {
            return String.format(java.util.Locale.ROOT, "%.1f fps, frame p50 %.1f ms p95 %.1f ms, jank %.1f%%, queue %.1f ms,"
                            + " gpu %.1f ms, %.0f Hz, %d frames", fps(), p50Us / 1000.0, p95Us / 1000.0, jankX100 / 100.0,
                    queueUs / 1000.0, gpuUs / 1000.0, refreshHz(), frames);
        }
    }

    // ---------------------------------------------------------------- parsing

    private static boolean known(long t) {
        return t > 0 && t != PENDING;
    }

    /**
     * Parses a `--latency` dump (bytes as SurfaceFlinger wrote them) into out. False when it had neither a period line
     * nor a frame record (not a latency dump at all).
     */
    static boolean parse(byte[] b, int len, Dump out) {
        out.periodNs = 0;
        out.rows = 0;
        long[] nums = out.nums;
        boolean any = false;
        int i = 0;
        while (i < len) {
            int end = i;
            while (end < len && b[end] != '\n') {
                end++;
            }
            int n = numbers(b, i, end, nums);
            if (n == 1 && out.rows == 0 && out.periodNs == 0) {
                out.periodNs = Math.max(0, nums[0]);
                any = true;
            } else if (n >= 2) {
                any = true;
                long d = nums[0];
                if (d > 0 && d != PENDING) { // "0 0 0" is an unused record
                    out.add(d, nums[1], n >= 3 ? nums[2] : -1);
                }
            }
            i = end + 1;
        }
        return any;
    }

    static boolean parse(String s, Dump out) {
        byte[] b;
        try {
            b = s.getBytes("UTF-8");
        } catch (java.io.UnsupportedEncodingException e) {
            throw new IllegalStateException(e);
        }
        return parse(b, b.length, out);
    }

    /**
     * The whitespace-separated integers of one line into nums (at most nums.length); -1 when the line holds anything
     * else (text). Values past Long.MAX_VALUE read as PENDING.
     */
    private static int numbers(byte[] b, int from, int to, long[] nums) {
        int n = 0;
        int i = from;
        while (true) {
            while (i < to && (b[i] == ' ' || b[i] == '\t' || b[i] == '\r')) {
                i++;
            }
            if (i >= to) {
                return n;
            }
            boolean neg = false;
            if (b[i] == '-') {
                neg = true;
                i++;
            }
            if (i >= to || b[i] < '0' || b[i] > '9') {
                return -1;
            }
            long v = 0;
            boolean overflow = false;
            while (i < to && b[i] >= '0' && b[i] <= '9') {
                int digit = b[i] - '0';
                if (v > (Long.MAX_VALUE - digit) / 10) {
                    overflow = true;
                } else {
                    v = v * 10 + digit;
                }
                i++;
            }
            if (i < to && b[i] != ' ' && b[i] != '\t' && b[i] != '\r') {
                return -1;
            }
            if (n == nums.length) {
                return -1; // more columns than any latency line has
            }
            nums[n++] = overflow ? (neg ? Long.MIN_VALUE : PENDING) : (neg ? -v : v);
        }
    }

    // ---------------------------------------------------------------- the frames seen

    private final long[] hDesired = new long[CAPACITY];
    private final long[] hActual = new long[CAPACITY];
    private final long[] hReady = new long[CAPACITY];
    private int count;
    private long firstSeenNs; // present time of the first frame seen since reset (how far back the history goes)
    private long periodNs;
    long gaps; // dumps whose oldest record was newer than every frame seen: frames between two dumps were lost

    // scratch for the statistics
    private final long[] scratch = new long[CAPACITY];
    private final long[] scratch2 = new long[CAPACITY];

    void reset() {
        count = 0;
        firstSeenNs = 0;
        periodNs = 0;
    }

    int size() {
        return count;
    }

    long periodNs() {
        return periodNs;
    }

    /** Merges a dump into the frames seen and forgets frames older than KEEP_NS before nowNs. */
    void add(Dump d, long nowNs) {
        if (d.periodNs > 0) {
            periodNs = d.periodNs;
        }
        if (d.rows > 0 && count > 0 && d.desired[0] > hDesired[count - 1] && d.rows >= 127) {
            gaps++; // a full dump that starts after our newest frame: the dumps came too far apart
        }
        for (int i = 0; i < d.rows; i++) {
            long des = d.desired[i];
            if (count == 0 || des > hDesired[count - 1]) {
                if (count == CAPACITY) {
                    drop(count / 4);
                }
                hDesired[count] = des;
                hActual[count] = d.actual[i];
                hReady[count] = d.ready[i];
                count++;
                if (firstSeenNs == 0) {
                    firstSeenNs = known(d.actual[i]) ? d.actual[i] : des;
                }
            } else {
                int at = Arrays.binarySearch(hDesired, 0, count, des);
                if (at >= 0) {
                    if (!known(hActual[at]) && known(d.actual[i])) {
                        hActual[at] = d.actual[i];
                    }
                    if (!known(hReady[at]) && known(d.ready[i])) {
                        hReady[at] = d.ready[i];
                    }
                }
            }
        }
        int old = 0;
        while (old < count && hDesired[old] < nowNs - KEEP_NS) {
            old++;
        }
        drop(old);
    }

    private void drop(int n) {
        if (n <= 0) {
            return;
        }
        n = Math.min(n, count);
        System.arraycopy(hDesired, n, hDesired, 0, count - n);
        System.arraycopy(hActual, n, hActual, 0, count - n);
        System.arraycopy(hReady, n, hReady, 0, count - n);
        count -= n;
    }

    /** The newest present time seen (desired time when no frame has a present time), 0 when none. */
    long newestNs() {
        boolean present = anyPresent();
        for (int i = count - 1; i >= 0; i--) {
            long t = present ? hActual[i] : hDesired[i];
            if (known(t)) {
                return t;
            }
        }
        return 0;
    }

    private boolean anyPresent() {
        for (int i = count - 1; i >= 0; i--) {
            if (known(hActual[i])) {
                return true;
            }
        }
        return false;
    }

    /**
     * The statistics of the frames presented in the WINDOW_NS before nowNs, into out:
     *  - fps: frames per second shown, (n - 1) over the time from the first to the last of them; when the last one is
     *    older than STALL_NS, over the time from the first to now (so a game that stopped drawing falls to 0 smoothly);
     *  - frame p50 / p95: the gaps between consecutive frames as the game handed them over (desired times), the frame
     *    time a game developer means (the tester's the game: ~20 / 13 ms alternating, p50 16.5, p95 ~20); p50 is
     *    taken over the means of two consecutive gaps (see below);
     *  - jank: share of those gaps longer than 1.5 x p50;
     *  - queue: median of actual - desired (from the game handing a frame over to the screen showing it);
     *  - gpu: median of ready - desired, at least 0; 0 when no frame has a ready time;
     *  - refresh: from the period line.
     * A frame whose present time is not known yet is not counted (it is, after the next dump). Without any present
     * time at all (a compositor without present fences) the desired times stand in and the queue reads 0.
     */
    void compute(long nowNs, Stats out) {
        out.refreshX100 = periodNs > 0 ? (int) Math.min(Integer.MAX_VALUE, Math.round(1e11 / periodNs)) : 0;
        boolean present = anyPresent();
        int n = 0;
        int firstIdx = -1;
        long tFirst = 0;
        long tLast = 0;
        int nQueue = 0;
        int nReady = 0;
        for (int i = 0; i < count; i++) {
            long t = present ? hActual[i] : hDesired[i];
            if (!known(t) || t <= nowNs - WINDOW_NS) {
                continue;
            }
            if (n == 0) {
                tFirst = t;
                firstIdx = i;
            }
            tFirst = Math.min(tFirst, t);
            tLast = Math.max(tLast, t);
            n++;
            if (present) {
                scratch[nQueue++] = Math.max(0, hActual[i] - hDesired[i]);
            }
            if (known(hReady[i])) {
                scratch2[nReady++] = Math.max(0, hReady[i] - hDesired[i]);
            }
        }
        out.frames = n;
        out.queueUs = nQueue > 0 ? (int) (percentile(scratch, nQueue, 0.5) / 1000) : 0;
        out.gpuUs = nReady > 0 ? (int) (percentile(scratch2, nReady, 0.5) / 1000) : 0;
        if (n < 2) {
            out.fpsX100 = 0;
            out.p50Us = 0;
            out.p95Us = 0;
            out.jankX100 = 0;
            return;
        }
        long span = tLast - tFirst;
        if (nowNs - tLast > STALL_NS) {
            span = nowNs - tFirst;
        }
        out.fpsX100 = span > 0 ? (int) Math.min(Integer.MAX_VALUE, Math.round((n - 1) * 1e11 / span)) : 0;
        // gaps between consecutive frames of the window, by desired time
        int g = 0;
        long prev = -1;
        for (int i = firstIdx; i < count; i++) {
            long t = present ? hActual[i] : hDesired[i];
            if (!known(t) || t <= nowNs - WINDOW_NS) {
                continue;
            }
            if (prev >= 0 && hDesired[i] > prev) {
                scratch[g++] = hDesired[i] - prev;
            }
            prev = hDesired[i];
        }
        if (g == 0) {
            out.p50Us = 0;
            out.p95Us = 0;
            out.jankX100 = 0;
            return;
        }
        // p50: the median of the means of two consecutive gaps. The game hands frames over 20 / 13 ms apart in turn;
        // the plain median of such gaps is either 13 or 20 (whichever has one more), which flips the HUD between the
        // two and makes every 20 ms gap "jank" against 1.5 x 13. The pair means are all 16.5 there, and equal the
        // plain median for an even stream. p95 and the jank count use the gaps themselves.
        int pairs = 0;
        for (int i = 0; i + 1 < g; i++) {
            scratch2[pairs++] = (scratch[i] + scratch[i + 1]) / 2;
        }
        long p50 = pairs > 0 ? percentile(scratch2, pairs, 0.5) : scratch[0];
        long p95 = percentile(scratch, g, 0.95); // sorts scratch[0..g)
        int jank = 0;
        for (int i = g - 1; i >= 0 && 2 * scratch[i] > 3 * p50; i--) {
            jank++; // scratch is sorted: the long gaps are at the end
        }
        out.p50Us = (int) Math.min(Integer.MAX_VALUE, p50 / 1000);
        out.p95Us = (int) Math.min(Integer.MAX_VALUE, p95 / 1000);
        out.jankX100 = (int) Math.round(jank * 10000.0 / g);
    }

    /** The p-quantile (0..1) of v[0..n) by nearest rank on (n - 1) * p; sorts v[0..n). */
    static long percentile(long[] v, int n, double p) {
        Arrays.sort(v, 0, n);
        int idx = (int) Math.round(p * (n - 1));
        return v[Math.max(0, Math.min(n - 1, idx))];
    }

    // ---------------------------------------------------------------- which layer is the game

    /** Layer names that are containers or decorations, never the surface a game draws into. */
    private static final String[] NOT_A_SURFACE = {
        "Background for", "ActivityRecord", "Task=", "WindowToken", "Splash Screen", "Snapshot", "Letterbox",
        "Dim Layer", "Bounds for", "Surface(name=", "animation-leash", "Input Consumer", "ActivityRecordInputSink",
    };

    /**
     * The layers of `dumpsys SurfaceFlinger --list` that may hold the frames of the app `pkg`, best first:
     *  1. its SurfaceView buffer layer on Android 12+: "SurfaceView[pkg/Activity](BLAST)#123" (what v24/lab/sflat.py
     *     found for the test game on the tester's phone);
     *  2. a SurfaceView layer up to Android 11: "SurfaceView - pkg/Activity#0" (on 12+ the one without "(BLAST)" is a
     *     container and has no frames: it comes after the BLAST one);
     *  3. its main window: "pkg/Activity#0" (Android 9-11 buffer layer; 12+ draws into the same name), before names
     *     that carry it after a prefix ("a1b2c3 pkg/Activity#12", the window container on 12+);
     *  4. any other layer that names the package.
     * Names are kept exactly as listed (with their "#id"): `--latency` wants the exact name. Empty when pkg is empty.
     */
    static List<String> layerCandidates(String list, String pkg) {
        List<String> out = new ArrayList<String>();
        if (list == null || pkg == null || pkg.isEmpty()) {
            return out;
        }
        String key = pkg + "/";
        List<String> t1 = new ArrayList<String>();
        List<String> t2 = new ArrayList<String>();
        List<String> t3 = new ArrayList<String>();
        List<String> t4 = new ArrayList<String>();
        List<String> t5 = new ArrayList<String>();
        for (String raw : list.split("\n")) {
            String name = raw.trim();
            if (name.isEmpty() || !name.contains(key) || startsWithAny(name)) {
                continue;
            }
            if (name.contains("SurfaceView") && name.contains("BLAST")) {
                t1.add(name);
            } else if (name.startsWith("SurfaceView")) {
                t2.add(name);
            } else if (name.startsWith(key)) {
                t3.add(name);
            } else if (name.indexOf(' ') > 0 && name.substring(name.indexOf(' ') + 1).startsWith(key)) {
                t4.add(name);
            } else {
                t5.add(name);
            }
        }
        out.addAll(t1);
        out.addAll(t2);
        out.addAll(t3);
        out.addAll(t4);
        out.addAll(t5);
        return out;
    }

    private static boolean startsWithAny(String name) {
        for (String s : NOT_A_SURFACE) {
            if (name.startsWith(s) || name.contains(s + " ")) {
                return true;
            }
        }
        return false;
    }

    /** Frames of a dump with a time (desired) after sinceNs: how busy a candidate layer is. */
    static int recentRows(Dump d, long sinceNs) {
        int n = 0;
        for (int i = 0; i < d.rows; i++) {
            if (d.desired[i] > sinceNs) {
                n++;
            }
        }
        return n;
    }
}

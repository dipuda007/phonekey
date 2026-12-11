package com.phonekey.server;

/**
 * "Even turns": every finger is shown to the game a little behind where it really is, as the average of where it
 * was at a few moments one gap apart (taps 2: now and one gap ago).
 *
 * Why (measured 2026-11-10, Redmi Note 12 Pro, the test game, display at 120 Hz, classic timing + flush): the game
 * draws its frames in pairs (a long and a short one, 33 ms per pair). A movement of 16 px that reaches the game in
 * one go turns the camera 7.2 degrees or only 4.9, depending on which frame of the pair it lands in (sd 17% over a
 * 33 ms sweep). 8 px in one go is never cut (sd 1.9%); 32 px is cut the same way (10.0 or 15.5 degrees). Given as
 * two halves 16.5 ms apart, so that each half lands in a different frame, a 16 px step turned 7.1 degrees every time
 * (sd 2.0 to 4.4%); in thirds 16.5 ms apart a 32 px step spread 6.8% instead of 18.5%.
 *
 * A step of the finger therefore reaches the game in taps equal parts, gap apart. A steady movement is only delayed
 * (by (taps - 1) * gap / 2 on average) and keeps its speed. Output = mean over j = 0 .. taps-1 of P(t - j * gap),
 * where P(t) is the finger's real position at time t (the last sample at or before t; before the finger landed,
 * where it landed). The output changes when a new sample comes and when an old sample becomes j gaps old: Injector
 * asks for the next such moment (nextChangeUs) and sends the finger positions again then (TouchPacer wakes for it).
 *
 * Times are TouchPacer's play times (microseconds). No android imports, so the desktop tests can run it. Not
 * thread-safe: Injector calls it under its lock.
 */
final class EvenFilter {
    static final int MAX_POINTERS = 10;
    static final long NONE = Long.MAX_VALUE;
    static final int MAX_TAPS = 4;
    private static final int CAP = 512; // samples kept per finger (more than (taps - 1) * gap of 1000 Hz input)

    private long gapUs;     // 0: off
    private int taps = 2;

    private final long[][] t = new long[MAX_POINTERS][CAP];
    private final float[][] xs = new float[MAX_POINTERS][CAP];
    private final float[][] ys = new float[MAX_POINTERS][CAP];
    private final int[] first = new int[MAX_POINTERS]; // ring buffer: index of the oldest sample
    private final int[] count = new int[MAX_POINTERS]; // 0: the finger is not down
    long dropped;  // samples dropped because a finger's buffer was full (should stay 0)

    /** gapUs 0 turns it off; taps 2..MAX_TAPS (others: 2). Histories are kept (the caller restarts them on a change). */
    void configure(long gapUs, int taps) {
        this.gapUs = Math.max(0, Math.min(100000, gapUs));
        this.taps = taps >= 2 && taps <= MAX_TAPS ? taps : 2;
    }

    boolean on() {
        return gapUs > 0;
    }

    long gapUs() {
        return gapUs;
    }

    int taps() {
        return taps;
    }

    /** How far back the output reaches. */
    long spanUs() {
        return (taps - 1) * gapUs;
    }

    /** A finger lands (or the history restarts) at x, y: its output is x, y from now on until it moves. */
    void reset(int id, long tUs, float x, float y) {
        first[id] = 0;
        count[id] = 1;
        t[id][0] = tUs;
        xs[id][0] = x;
        ys[id][0] = y;
    }

    /** The finger lifted: no history. */
    void clear(int id) {
        count[id] = 0;
    }

    boolean down(int id) {
        return count[id] > 0;
    }

    /** A new real position of a finger that is down. Samples older than the span are forgotten (one is kept). */
    void add(int id, long tUs, float x, float y) {
        if (count[id] == 0) {
            reset(id, tUs, x, y);
            return;
        }
        int n = count[id];
        int lastIdx = (first[id] + n - 1) % CAP;
        if (tUs < t[id][lastIdx]) {
            tUs = t[id][lastIdx]; // play times never go back; be safe
        }
        // forget what is older than the sample in force span ago
        long horizon = tUs - spanUs();
        while (n >= 2 && t[id][(first[id] + 1) % CAP] <= horizon) {
            first[id] = (first[id] + 1) % CAP;
            n--;
        }
        if (n == CAP) {
            first[id] = (first[id] + 1) % CAP;
            n--;
            dropped++;
        }
        int idx = (first[id] + n) % CAP;
        t[id][idx] = tUs;
        xs[id][idx] = x;
        ys[id][idx] = y;
        count[id] = n + 1;
    }

    /** The real position (the newest sample). */
    float lastX(int id) {
        return xs[id][(first[id] + count[id] - 1) % CAP];
    }

    float lastY(int id) {
        return ys[id][(first[id] + count[id] - 1) % CAP];
    }

    /** Index (ring) of the sample in force at time q: the newest with t <= q, else the oldest. */
    private int at(int id, long q) {
        int n = count[id];
        int best = first[id];
        for (int k = 1; k < n; k++) {
            int idx = (first[id] + k) % CAP;
            if (t[id][idx] <= q) {
                best = idx;
            } else {
                break;
            }
        }
        return best;
    }

    /** The output position at time q into out[0], out[1] (the real position when the filter is off). */
    void out(int id, long q, float[] out) {
        if (!on()) {
            out[0] = lastX(id);
            out[1] = lastY(id);
            return;
        }
        double sx = 0;
        double sy = 0;
        for (int j = 0; j < taps; j++) {
            int idx = at(id, q - j * gapUs);
            sx += xs[id][idx];
            sy += ys[id][idx];
        }
        out[0] = (float) (sx / taps);
        out[1] = (float) (sy / taps);
    }

    /** The first moment after q when this finger's output changes without a new sample; NONE: it has settled. */
    long nextChangeUs(int id, long q) {
        if (!on() || count[id] < 2) {
            return NONE;
        }
        long best = NONE;
        int n = count[id];
        for (int k = 1; k < n; k++) { // sample 0 is the base: passing it changes nothing
            long s = t[id][(first[id] + k) % CAP];
            for (int j = 1; j < taps; j++) {
                long c = s + j * gapUs;
                if (c > q && c < best) {
                    best = c;
                }
            }
        }
        return best;
    }
}

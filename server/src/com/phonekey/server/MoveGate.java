package com.phonekey.server;

/**
 * Stamps every injected touch and keeps consecutive MOVEs apart ("frame-aligned touch timing").
 *
 * A game that reads its touches through ViewRootImpl gets them resampled once per frame: the frame
 * takes the samples stamped up to (frame time - 5 ms) and moves the touch to that time, by
 * interpolating or by extrapolating from the last two samples. The move is skipped when those two
 * samples are less than 2 ms apart (extrapolating: or more than 20 ms). Stamping each touch with the
 * millisecond clock at injection puts samples 1, 2 or 3 ms apart, whatever rhythm the PC sent, so the
 * resampling is cancelled at random (uneven camera steps) and its 5 ms delay is always paid.
 *
 * In frame mode:
 * - A touch is stamped with the time TouchPacer scheduled it, in nanoseconds, minus a backdate
 *   (5 ms: the resampling delay). The frame then takes everything injected up to the vsync itself.
 *   A real touchscreen does the same, because its events carry the time the kernel saw them.
 * - A MOVE that would be stamped less than the min gap (2 ms) after the previous event is stamped
 *   previous + gap instead and goes out at once ("stamped ahead"). That is the stamp it would get if it
 *   waited, but the game has the sample sooner (it can already be the resampler's "next" sample). The
 *   stamp may lead (now - backdate) by at most min(gap, backdate), so it is never ahead of the real time.
 * - Input that keeps coming faster than one MOVE per gap uses up that lead (and so does a backdate under
 *   the gap). Such a MOVE is not injected: finger positions are absolute, so it is only remembered
 *   ("held"), and the newest positions go out as soon as the stamp previous + gap is within the lead.
 *   A newer MOVE that can go out at once replaces the held one. No movement is lost: the last position
 *   always goes out within the gap.
 * - A held MOVE goes out before any DOWN or UP, so the order stays. Stamps only ever increase.
 *
 * Smooth mode (frame-aligned timing plus key-press smoothing) treats a DOWN or UP that comes while another finger
 * is down differently, because Android does: such an event cannot join the batch of camera MOVEs that the game's
 * window is collecting for its next frame, so Android hands over everything collected so far at once, raw (no
 * resampling), then the event, and the next frame has only what came after. The camera then shows a position
 * that is not the one the stream predicts: the frame that holds the event often gets no MOVE at all (the first
 * MOVE after it is stamped later than the frame's sample time), or one that is not resampled, and the stamps
 * that were stamped ahead leave a step in the stream (see measurements/20261006-probe-keypress). Smooth mode:
 * - waits (at most the lead, 2 ms) until the last stamp is no longer ahead of (now - backdate): from then on
 *   every sample handed over with the event is old enough for the very next frame to take it (settleNs);
 * - stamps the event with the last stamp itself and gives it the positions last sent, so it adds no newer
 *   point, and does not send a held MOVE early with a squeezed stamp: that MOVE keeps its place behind the event
 *   with the stamp it would have had (otherAtLast);
 * - sends right after it a MOVE that repeats the positions, stamped 1 us after the last stamp (carry): the next
 *   frame always has a sample to resample from, whatever its time. The next real MOVE stays a gap after it.
 *
 * Classic mode is what the server always did: the millisecond clock at injection, no gap, no backdate.
 *
 * Without nanosecond MotionEvents (nanos = false) the stamps are whole milliseconds and the gap is
 * rounded up to whole milliseconds, so the stamps the game sees are still far enough apart.
 *
 * No android imports, so the desktop tests can run it. Not thread-safe: Injector calls it under its lock.
 */
final class MoveGate {
    static final int CLASSIC = 0;
    static final int FRAME = 1;
    /** Frame-aligned like FRAME, and DOWN / UP while another finger is down are smoothed (see above). */
    static final int SMOOTH = 2;

    static final long MS = 1000000L;
    /** "No stamp": the MOVE was held back / no MOVE is held. */
    static final long NONE = Long.MIN_VALUE;
    static final long NO_DEADLINE_US = Long.MAX_VALUE;

    private static final long STEP = 1000; // events are at least 1 us apart, so stamps only increase
    private static final long SETTLE_SLACK = 20000; // a stamp within 20 us of being old enough is old enough (the carry's 1 us, a sleep's overshoot)

    private int mode = CLASSIC;
    private boolean nanos = true;
    private long backdate = 5 * MS;
    private long gap = 2 * MS;
    private long maxAhead = 2 * MS;         // how far a stamp may lead (now - backdate): min(gap, backdate)
    private long last = Long.MIN_VALUE / 2; // stamp of the last event
    private long held = NONE;               // stamp the held MOVE will get; NONE: no MOVE is held

    // statistics (Injector logs them when the client leaves)
    long moves;
    long aheadMoves; // MOVEs injected at once with a stamp later than their time, to keep the gap
    long heldMoves;  // MOVEs that had to wait because that stamp would have been too far ahead

    /** Applies new settings. A held MOVE is dropped, so the caller sends it first (takeHeld). */
    void configure(int mode, boolean nanos, long backdateNs, long minGapNs) {
        this.mode = mode == FRAME || mode == SMOOTH ? mode : CLASSIC;
        this.nanos = nanos;
        this.backdate = Math.max(0, backdateNs);
        this.gap = nanos ? Math.max(STEP, minGapNs) : ceilMs(Math.max(0, minGapNs));
        this.maxAhead = Math.min(gap, backdate);
        held = NONE;
    }

    boolean frame() {
        return mode != CLASSIC;
    }

    boolean smooth() {
        return mode == SMOOTH;
    }

    /**
     * How long (ns) a DOWN / UP has to wait, from nowNs, until the last stamp is no longer ahead of (now - backdate);
     * at most the lead (the most a stamp is ahead). 0: the last stamp is old enough already (or within 20 us of it).
     */
    long settleNs(long nowNs) {
        long w = last + backdate - nowNs;
        return w <= SETTLE_SLACK ? 0 : Math.min(w, maxAhead);
    }

    /**
     * Stamp of a DOWN, POINTER_DOWN, POINTER_UP or UP in smooth mode: the last stamp itself (or its own time when that
     * is later: the camera was still), not 1 us after it. A held MOVE is not sent first.
     */
    long otherAtLast(long playNs, long nowNs) {
        long s = Math.max(candidate(playNs, nowNs), last);
        last = s;
        return s;
    }

    /**
     * Stamp of the MOVE that repeats the positions right after such an event: 1 us after the last stamp. A MOVE that
     * is held stays a gap after it.
     */
    long carry() {
        long s = quantize(last + STEP);
        last = Math.max(last, s);
        if (held != NONE) {
            held = Math.max(held, last + gap);
        }
        return s;
    }

    /** A MOVE to play at playNs, at real time nowNs. Returns its stamp to inject it now, or NONE: it is held. */
    long move(long playNs, long nowNs) {
        moves++;
        if (mode == CLASSIC) {
            return classic(nowNs);
        }
        long c = candidate(playNs, nowNs);
        long s = Math.max(c, last + gap);
        if (s <= quantize(nowNs - backdate + maxAhead)) { // c is always within it
            held = NONE; // this newer MOVE replaces the held one
            last = s;
            if (s > c) {
                aheadMoves++;
            }
            return s;
        }
        held = last + gap;
        heldMoves++;
        return NONE;
    }

    /** A MOVE that is held has to go out before a DOWN or UP: its stamp, or NONE when none is held. */
    long takeHeld(long playNs, long nowNs) {
        if (held == NONE) {
            return NONE;
        }
        held = NONE;
        return next(playNs, nowNs);
    }

    /** Stamp of a DOWN, POINTER_DOWN, POINTER_UP or UP (after takeHeld). */
    long other(long playNs, long nowNs) {
        return mode == CLASSIC ? classic(nowNs) : next(playNs, nowNs);
    }

    /** Real time (microseconds, CLOCK_MONOTONIC) when the held MOVE is due; NO_DEADLINE_US: none is held. */
    long deadlineUs() {
        // From then on its stamp is within the lead of (now - backdate), the same limit move() applies.
        // Rounded up, so it is never early.
        return held == NONE ? NO_DEADLINE_US : Math.floorDiv(held + backdate - maxAhead + 999, 1000);
    }

    /** Stamp of the held MOVE when it is due at nowUs (and forgets it), else NONE. */
    long due(long nowUs) {
        if (held == NONE || nowUs < deadlineUs()) {
            return NONE;
        }
        long s = Math.max(held, quantize(last + STEP));
        held = NONE;
        last = s;
        return s;
    }

    boolean holding() {
        return held != NONE;
    }

    /** Forgets the held MOVE (the finger positions are current, whatever goes out next carries them). */
    void drop() {
        held = NONE;
    }

    private long classic(long nowNs) {
        long s = Math.floorDiv(nowNs, MS) * MS;
        last = Math.max(last, s); // a switch to frame mode continues after it
        return s;
    }

    private long next(long playNs, long nowNs) {
        long s = quantize(Math.max(candidate(playNs, nowNs), last + STEP));
        last = s;
        return s;
    }

    /** When the event is stamped: its play time minus the backdate, never ahead of (now - backdate). */
    private long candidate(long playNs, long nowNs) {
        return quantize(Math.min(playNs, nowNs) - backdate);
    }

    private long quantize(long ns) {
        return nanos ? ns : Math.floorDiv(ns, MS) * MS;
    }

    private static long ceilMs(long ns) {
        return Math.floorDiv(ns + MS - 1, MS) * MS;
    }
}

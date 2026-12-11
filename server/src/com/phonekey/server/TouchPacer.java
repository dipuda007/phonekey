package com.phonekey.server;

import java.util.ArrayDeque;
import java.util.concurrent.locks.LockSupport;

/**
 * Replays touch events at the rhythm the PC produced them, not the rhythm USB delivered them.
 *
 * On a phone busy with a game, adb sometimes stalls and then delivers a clump of events at once.
 * Each event carries the PC time it was made; this class plays it out at
 * (PC time + offset + small delay). A late clump makes the delay grow to keep the movement
 * continuous, but only up to MAX_DELAY_US: anything later is played at once instead, because a
 * big buffer is input lag all the time for a smoothness gain only after rare long stalls. The delay
 * then shrinks back quickly (playback runs up to 8% fast). Event order is always kept.
 *
 * The sink may hold a MOVE back for a moment (frame-aligned timing, see MoveGate). The loop wakes
 * for that, too: it calls flushDue() at the time the sink names, after the events that are due before it.
 */
final class TouchPacer {
    interface Sink {
        /** playUs: the time this event was scheduled for (CLOCK_MONOTONIC, microseconds). */
        void touch(int action, int pointer, float x, float y, long playUs);

        /** When flushDue() must be called, in the same clock as nowUs(); Long.MAX_VALUE: nothing is held. */
        long pendingDeadlineUs();

        /** Sends the held MOVE if it is due at nowUs. */
        void flushDue(long nowUs);
    }

    static final long BASE_DELAY_US = 2000;
    static final long MAX_DELAY_US = 12000;
    private static final double CATCH_UP = 0.08; // shrink the delay by 8% of elapsed time
    /**
     * When the PC's time since the last event and the phone's differ by more than this, the clock sync starts over.
     * The PC stamps are microseconds modulo 2^32 (they wrap every 71.6 minutes), and the signed 32-bit difference reads
     * a pause longer than 35.8 minutes backwards: until v25.5 every touch after such a pause was late for the rest of
     * the session and played the moment it arrived, with no smoothing (the tester's log, 2026-11-19: 47 minutes in
     * WhatsApp, then 100% late touches). The phone's clock also stops while it sleeps. 10 s is far above any adb stall.
     */
    static final long RESYNC_US = 10000000;
    /**
     * v29: a touch counts as late only when it came more than max(delay, LATE_FLOOR_US) after the fastest recent
     * transit. With phone_buffer_ms 0 the delay is ~0, so v28 counted every touch that was not the fastest one as
     * late: 40-83 % "late" in the tester's log at a 1.2 ms median round trip, while the same link showed 2-4 % at
     * 1 ms. Those touches were played the moment they arrived, which is all a 0 ms buffer can do; only lateness
     * beyond one 1 kHz tick says the link really bunched them. At a delay of 1 ms or more the count is exactly v28's.
     * Playback is unchanged: only the statistic.
     */
    static final long LATE_FLOOR_US = 1000;

    /** A queued touch. Reused (SPARE_MAX of them are kept): v24 made a new one for every touch, 500+ a second. */
    private static final class Ev {
        int action;
        int pointer;
        float x;
        float y;
        long playUs;

        Ev set(int action, int pointer, float x, float y, long playUs) {
            this.action = action;
            this.pointer = pointer;
            this.x = x;
            this.y = y;
            this.playUs = playUs;
            return this;
        }
    }

    private static final int SPARE_MAX = 256;

    private final Sink sink;
    private final ArrayDeque<Ev> queue = new ArrayDeque<Ev>();
    private final ArrayDeque<Ev> spare = new ArrayDeque<Ev>(); // played events to reuse (guarded by queue)
    private final Thread thread;
    private volatile boolean running = true;

    private long lastRaw = -1;
    private long client;           // unwrapped PC time of the last event, microseconds
    private long minTransit = Long.MAX_VALUE;
    private long baseDelay = BASE_DELAY_US; // least delay; the PC can change it (MSG_PACER)
    private long delay = BASE_DELAY_US;

    /*
     * v28 auto buffer (TUNE_AUTO_BUFFER, opt-in): the base delay follows the measured USB jitter instead of the fixed
     * C_PACER value. Why this estimator: an event is late exactly when its excess transit e = transit - minTransit
     * (how much slower than the fastest recent path it came) is above the current delay, and the delay is the base
     * except right after a late event (then it is stretched and shrinks back at CATCH_UP). So the base that makes
     * about 1 % of the events late is the 99th percentile of e, and any base above it is input lag for nothing. The
     * percentile comes from a histogram of e (AUTO_BIN_US bins) over the last 5-10 s (two AUTO_EPOCH_US halves),
     * recomputed every second once AUTO_MIN_SAMPLES events are in; it is clamped to [AUTO_MIN_US, bound], the bound
     * being the tester's phone_buffer_ms (at least 2 ms, the PC's rule). The base moves to that target at most
     * CATCH_UP of the elapsed time per event, in both directions: playback runs at most 8 % slow or fast, as for the
     * stretch, never a jump. A clock resync clears the histogram (e is relative to minTransit). The stretch for clumps
     * after a stall still works as before; it is why the measured late share stays at or under the target.
     * Off (bound 0) = the v27 code path exactly: every statement below is behind autoBound > 0.
     */
    static final long AUTO_MIN_US = 300;
    static final long AUTO_BIN_US = 100;
    static final int AUTO_BINS = 128;              // 12.8 ms; the last bin holds everything slower
    static final long AUTO_EPOCH_US = 5000000;
    static final long AUTO_UPDATE_US = 1000000;
    static final int AUTO_MIN_SAMPLES = 200;
    static final double AUTO_QUANTILE = 0.99;
    private long fixedBase = BASE_DELAY_US;        // the C_PACER base, restored when the auto buffer is turned off
    private long autoBound;                        // 0: off
    private long autoTarget;
    private int[] autoCur = new int[AUTO_BINS];
    private int[] autoPrev = new int[AUTO_BINS];
    private int autoCurN;
    private int autoPrevN;
    private long autoEpochStart = Long.MIN_VALUE;
    private long autoLastUpdate = Long.MIN_VALUE;
    long autoUpdates;
    private long lastSubmit;
    private long lastPlay;

    // statistics (read by the server for diagnostics)
    long events;
    long lateEvents;
    long resyncs; // clock syncs started over after a long pause (RESYNC_US)
    long maxDelayUs;
    private long windowMax;
    // Held while an event is taken and injected, so clear() cannot slip in between: after clear()
    // returns, nothing taken before it can still land (a finger lifted by releaseAll stays up).
    private final Object playLock = new Object();

    TouchPacer(Sink sink) {
        this.sink = sink;
        thread = new Thread(new Runnable() {
            @Override
            public void run() {
                loop();
            }
        }, "touch-pacer");
        thread.setDaemon(true);
        thread.start();
    }

    static long nowUs() {
        return System.nanoTime() / 1000;
    }

    /** clientUs32: the PC's monotonic clock in microseconds, modulo 2^32. */
    void submit(int action, int pointer, float x, float y, long clientUs32) {
        submitAt(action, pointer, x, y, clientUs32, nowUs());
    }

    void submitAt(int action, int pointer, float x, float y, long clientUs32, long now) {
        synchronized (queue) {
            if (lastRaw < 0) {
                client = clientUs32;
            } else {
                long pcGap = (int) (clientUs32 - lastRaw); // signed 32-bit difference handles wrap-around
                if (Math.abs(pcGap - (now - lastSubmit)) > RESYNC_US) {
                    // a long pause (or the phone slept): tie the two clocks together again, as on connect
                    client = clientUs32;
                    minTransit = Long.MAX_VALUE;
                    resyncs++;
                    if (autoBound > 0) {
                        autoClear();
                    }
                } else {
                    client += pcGap;
                }
            }
            lastRaw = clientUs32;
            if (lastSubmit != 0) {
                long elapsed = Math.max(0, now - lastSubmit);
                // clocks drift a little: let the fastest-transit estimate rise very slowly
                minTransit = minTransit == Long.MAX_VALUE ? minTransit : minTransit + elapsed / 2000;
                if (autoBound > 0) {
                    long step = (long) (elapsed * CATCH_UP);
                    baseDelay = autoTarget > baseDelay ? Math.min(autoTarget, baseDelay + step)
                            : Math.max(autoTarget, baseDelay - step);
                }
                delay = Math.max(baseDelay, delay - (long) (elapsed * CATCH_UP));
            }
            lastSubmit = now;
            long transit = now - client;
            if (transit < minTransit) {
                minTransit = transit;
            }
            if (autoBound > 0) {
                autoSample(transit - minTransit, now);
            }
            long play = client + minTransit + delay;
            if (play < now) {
                // Arrived late (a stall): stretch the delay so the stream stays continuous,
                // up to the cap; past it, play at once rather than add more lag.
                long needed = delay + (now - play);
                if (needed > Math.max(delay, LATE_FLOOR_US)) {
                    lateEvents++;
                }
                if (needed > MAX_DELAY_US) {
                    delay = MAX_DELAY_US;
                    play = now;
                } else {
                    delay = needed;
                    play = client + minTransit + delay;
                }
            }
            if (play < lastPlay) {
                play = lastPlay; // never reorder
            }
            lastPlay = play;
            events++;
            if (delay > maxDelayUs) {
                maxDelayUs = delay;
            }
            if (delay > windowMax) {
                windowMax = delay;
            }
            Ev e = spare.pollFirst();
            queue.addLast((e != null ? e : new Ev()).set(action, pointer, x, y, play));
        }
        LockSupport.unpark(thread);
    }

    /** Least delay, in microseconds (0 to 10 ms). A lower one is caught up to gradually. */
    void setBaseDelayUs(long us) {
        synchronized (queue) {
            fixedBase = Math.max(0, Math.min(10000, us));
            if (autoBound > 0) {
                return; // the auto buffer owns the base; this one applies again when it is turned off
            }
            baseDelay = fixedBase;
            if (delay < baseDelay) {
                delay = baseDelay;
            }
        }
    }

    /**
     * v28 TUNE_AUTO_BUFFER: boundUs > 0 lets the base delay adapt within [AUTO_MIN_US, boundUs] (see the auto buffer
     * comment above); 0 turns it off and the fixed C_PACER base applies again. Turning it on starts at the bound (few
     * late touches until the jitter is measured) and comes down from there.
     */
    void setAutoBound(long boundUs) {
        synchronized (queue) {
            if (boundUs <= 0) {
                if (autoBound > 0) {
                    autoBound = 0;
                    baseDelay = fixedBase;
                    if (delay < baseDelay) {
                        delay = baseDelay;
                    }
                }
                return;
            }
            long bound = Math.max(AUTO_MIN_US, Math.min(10000, boundUs));
            if (autoBound == 0) {
                autoTarget = bound;
                autoClear();
            } else {
                autoTarget = Math.min(autoTarget, bound);
            }
            autoBound = bound;
        }
    }

    /** The base the auto buffer is heading for (0 when off). For tests and the log. */
    long autoTargetUs() {
        synchronized (queue) {
            return autoBound > 0 ? autoTarget : 0;
        }
    }

    long baseDelayUs() {
        synchronized (queue) {
            return baseDelay;
        }
    }

    /** Counts one event's excess transit; every AUTO_UPDATE_US sets the target from the histogram. Holds queue. */
    private void autoSample(long excessUs, long now) {
        int bin = (int) Math.min(AUTO_BINS - 1, Math.max(0, excessUs) / AUTO_BIN_US);
        if (autoEpochStart == Long.MIN_VALUE) {
            autoEpochStart = now;
            autoLastUpdate = now;
        }
        if (now - autoEpochStart >= AUTO_EPOCH_US) {
            int[] t = autoPrev;
            autoPrev = autoCur;
            autoCur = t;
            java.util.Arrays.fill(autoCur, 0);
            autoPrevN = autoCurN;
            autoCurN = 0;
            autoEpochStart = now;
        }
        autoCur[bin]++;
        autoCurN++;
        int n = autoCurN + autoPrevN;
        if (now - autoLastUpdate >= AUTO_UPDATE_US && n >= AUTO_MIN_SAMPLES) {
            autoLastUpdate = now;
            autoUpdates++;
            long need = (long) Math.ceil(AUTO_QUANTILE * n);
            long cum = 0;
            int b = 0;
            for (; b < AUTO_BINS; b++) {
                cum += autoCur[b] + autoPrev[b];
                if (cum >= need) {
                    break;
                }
            }
            autoTarget = Math.max(AUTO_MIN_US, Math.min(autoBound, (b + 1) * AUTO_BIN_US));
        }
    }

    private void autoClear() {
        java.util.Arrays.fill(autoCur, 0);
        java.util.Arrays.fill(autoPrev, 0);
        autoCurN = 0;
        autoPrevN = 0;
        autoEpochStart = Long.MIN_VALUE;
        autoLastUpdate = Long.MIN_VALUE;
    }

    /** One line for the log when the client leaves; null when the auto buffer was never on. */
    String autoSummary() {
        synchronized (queue) {
            if (autoBound == 0 && autoUpdates == 0) {
                return null;
            }
            return "auto buffer: " + (autoBound > 0 ? "on, bound " + autoBound + " us" : "off") + ", base " + baseDelay
                    + " us, target " + autoTarget + " us, " + autoUpdates + " updates; " + lateEvents + " of " + events
                    + " touches late";
        }
    }

    /** Drop everything not yet played (reset, disconnect). */
    void clear() {
        synchronized (playLock) {
            synchronized (queue) {
                while (!queue.isEmpty()) {
                    recycle(queue.pollFirst());
                }
            }
        }
    }

    /** Keeps a played (or dropped) event for reuse. The caller holds the queue lock. */
    private void recycle(Ev e) {
        if (spare.size() < SPARE_MAX) {
            spare.addLast(e);
        }
    }

    void stop() {
        running = false;
        LockSupport.unpark(thread);
    }

    long currentDelayUs() {
        synchronized (queue) {
            return delay;
        }
    }

    /** {current delay, largest delay since the last call, late events, events}; resets the maximum. */
    long[] takeStats() {
        synchronized (queue) {
            long[] s = {delay, Math.max(delay, windowMax), lateEvents, events};
            windowMax = 0;
            return s;
        }
    }

    private void loop() {
        while (running) {
            long next = Long.MAX_VALUE; // when the loop has to wake up again
            synchronized (playLock) {
                long now = nowUs();
                long flushAt = sink.pendingDeadlineUs();
                Ev ev = null;
                synchronized (queue) {
                    Ev head = queue.peekFirst();
                    if (head != null) {
                        if (head.playUs <= now && head.playUs <= flushAt) {
                            ev = queue.pollFirst(); // what is due before the flush goes first: the flush then carries it
                        } else {
                            next = head.playUs;
                        }
                    }
                }
                if (ev != null) {
                    sink.touch(ev.action, ev.pointer, ev.x, ev.y, ev.playUs);
                    synchronized (queue) {
                        recycle(ev);
                    }
                    continue;
                }
                if (flushAt <= now) {
                    sink.flushDue(now);
                    continue;
                }
                next = Math.min(next, flushAt);
            }
            if (next == Long.MAX_VALUE) {
                LockSupport.park(this);
            } else {
                LockSupport.parkNanos(this, (next - nowUs()) * 1000);
            }
        }
    }
}

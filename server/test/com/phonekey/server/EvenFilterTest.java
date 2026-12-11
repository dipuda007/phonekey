package com.phonekey.server;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.locks.LockSupport;

/**
 * Desktop test of "even turns": EvenFilter on its own, and a model of Injector's use of it (the same calls to the
 * filter, MoveGate and the follow-up deadline, recording instead of injecting) driven by the real TouchPacer.
 * Plain main, no JUnit; exit code 1 when a check fails. From the project root:
 *
 *   javac -d out v24/server/src/com/phonekey/server/EvenFilter.java v24/server/src/com/phonekey/server/MoveGate.java
 *         v24/server/src/com/phonekey/server/TouchPacer.java v24/server/test/com/phonekey/server/EvenFilterTest.java
 *   java -cp out com.phonekey.server.EvenFilterTest
 *
 * (python v24/server/test_jvm.py runs this and TimingTest.)
 */
public final class EvenFilterTest {
    static final long G = 16530; // us
    static int checks;
    static int failures;

    static void check(boolean ok, String what) {
        checks++;
        if (!ok) {
            failures++;
            System.out.println("FAIL: " + what);
        }
    }

    static boolean near(float a, float b) {
        return Math.abs(a - b) < 1e-3;
    }

    public static void main(String[] args) throws Exception {
        testOff();
        testStepTwoTaps();
        testStepThreeTaps();
        testSteadyStreamIsOnlyDelayed();
        testBeforeLanding();
        testPruning();
        testConfigureClamps();
        testModelStep();
        testModelDenseStreamNoExtraEvents();
        testModelUpCatchesUp();
        testModelSecondFinger();
        testModelFrameMode();
        testModelTurnOffMidGesture();
        testPacerDrivesFollowUps();
        System.out.println("even filter test: " + checks + " checks, " + failures + " failed");
        System.exit(failures == 0 ? 0 : 1);
    }

    // ---- the filter on its own -----------------------------------------------------------------

    static void testOff() {
        EvenFilter f = new EvenFilter();
        float[] o = new float[2];
        f.reset(0, 1000, 10, 20);
        f.add(0, 2000, 30, 40);
        f.out(0, 2000, o);
        check(!f.on() && o[0] == 30 && o[1] == 40, "off: the output is the real position");
        check(f.nextChangeUs(0, 2000) == EvenFilter.NONE, "off: no follow-ups");
    }

    static void testStepTwoTaps() {
        EvenFilter f = new EvenFilter();
        f.configure(G, 2);
        float[] o = new float[2];
        f.reset(0, 0, 100, 50);
        f.out(0, 0, o);
        check(o[0] == 100 && o[1] == 50, "landed: output where it landed");
        check(f.nextChangeUs(0, 0) == EvenFilter.NONE, "one sample: settled");
        f.add(0, 200000, 116, 50);
        f.out(0, 200000, o);
        check(near(o[0], 108), "a 16 px step: half of it at once, got " + o[0]);
        check(f.nextChangeUs(0, 200000) == 200000 + G, "the other half one gap later: " + f.nextChangeUs(0, 200000));
        f.out(0, 200000 + G - 1, o);
        check(near(o[0], 108), "still half 1 us before");
        f.out(0, 200000 + G, o);
        check(near(o[0], 116), "all of it after one gap");
        check(f.nextChangeUs(0, 200000 + G) == EvenFilter.NONE, "then settled");
        check(f.lastX(0) == 116 && f.lastY(0) == 50, "the real position");
    }

    static void testStepThreeTaps() {
        EvenFilter f = new EvenFilter();
        f.configure(G, 3);
        float[] o = new float[2];
        f.reset(0, 0, 0, 0);
        f.add(0, 100000, 30, 0);
        f.out(0, 100000, o);
        check(near(o[0], 10), "thirds: a third at once " + o[0]);
        long n1 = f.nextChangeUs(0, 100000);
        check(n1 == 100000 + G, "second third one gap later");
        f.out(0, n1, o);
        check(near(o[0], 20), "two thirds " + o[0]);
        long n2 = f.nextChangeUs(0, n1);
        check(n2 == 100000 + 2 * G, "last third two gaps later");
        f.out(0, n2, o);
        check(near(o[0], 30), "all " + o[0]);
        check(f.nextChangeUs(0, n2) == EvenFilter.NONE, "settled");
    }

    static void testSteadyStreamIsOnlyDelayed() {
        EvenFilter f = new EvenFilter();
        f.configure(G, 2);
        float[] o = new float[2];
        f.reset(0, 0, 0, 0);
        double v = 0.5; // px per us = 500 px/s
        double worst = 0;
        for (long t = 2000; t <= 1000000; t += 2000) {
            f.add(0, t, (float) (t * v / 1000.0), 0);
            f.out(0, t, o);
            if (t > 40000) {
                // P(t - G) is the sample at floor((t - G) / 2000) * 2000: the mean lags by about G / 2 (+ up to 1 ms)
                double want = (t * v / 1000.0 + Math.floor((t - G) / 2000.0) * 2000 * v / 1000.0) / 2;
                worst = Math.max(worst, Math.abs(o[0] - want));
            }
        }
        check(worst < 1e-2, "a steady stream: output is the mean of now and one gap ago, error " + worst);
        // and the speed is kept: output steps are all the same size once the stream is going
        f = new EvenFilter();
        f.configure(G, 2);
        f.reset(0, 0, 0, 0);
        float prev = 0;
        double minStep = 1e9;
        double maxStep = 0;
        for (long t = 2000; t <= 400000; t += 2000) {
            f.add(0, t, t / 1000f, 0);
            f.out(0, t, o);
            if (t > 40000) {
                minStep = Math.min(minStep, o[0] - prev);
                maxStep = Math.max(maxStep, o[0] - prev);
            }
            prev = o[0];
        }
        check(Math.abs(minStep - 2) < 1e-3 && Math.abs(maxStep - 2) < 1e-3, "steady speed is kept: steps " + minStep + ".." + maxStep);
    }

    static void testBeforeLanding() {
        EvenFilter f = new EvenFilter();
        f.configure(G, 2);
        float[] o = new float[2];
        f.reset(3, 1000, 50, 60);
        f.add(3, 3000, 70, 60); // 2 ms after landing: one gap ago is before the landing
        f.out(3, 3000, o);
        check(near(o[0], 60), "before the landing the finger counts as where it landed: " + o[0]);
        check(f.down(3) && !f.down(4), "down state");
        f.clear(3);
        check(!f.down(3), "cleared");
        f.add(3, 5000, 1, 2); // a sample for a finger that is not down starts it
        f.out(3, 6000, o);
        check(f.down(3) && o[0] == 1 && o[1] == 2, "a sample without history starts one");
    }

    static void testPruning() {
        EvenFilter f = new EvenFilter();
        f.configure(G, 4);
        float[] o = new float[2];
        f.reset(0, 0, 0, 0);
        for (long t = 1000; t <= 5000000; t += 1000) { // 1000 Hz for 5 s
            f.add(0, t, t / 1000f, 0);
        }
        f.out(0, 5000000, o);
        float want = (5000 + (5000 - 16.53f) + (5000 - 33.06f) + (5000 - 49.59f)) / 4; // whole-ms samples: floor
        check(Math.abs(o[0] - want) < 1.01, "long stream: output still right " + o[0] + " vs " + want);
        check(f.dropped == 0, "nothing dropped at 1000 Hz with 4 parts 16.5 ms apart: " + f.dropped);
    }

    static void testConfigureClamps() {
        EvenFilter f = new EvenFilter();
        f.configure(16530, 9);
        check(f.taps() == 2 && f.on(), "taps out of range: 2");
        f.configure(-5, 3);
        check(!f.on() && f.taps() == 3, "negative gap: off");
        f.configure(10000000, 0);
        check(f.gapUs() == 100000 && f.taps() == 2, "gap clamped to 100 ms, taps 0 -> 2");
    }

    // ---- Injector's use of it, without MotionEvents ------------------------------------------------

    static final class Rec {
        final String kind;
        final long playUs;  // play time of what produced it (event or follow-up deadline)
        final long stamp;
        final float[] x = new float[10];
        final boolean[] on = new boolean[10];

        Rec(String kind, long playUs, long stamp, boolean[] active, float[] xs) {
            this.kind = kind;
            this.playUs = playUs;
            this.stamp = stamp;
            for (int i = 0; i < 10; i++) {
                on[i] = active[i];
                x[i] = xs[i];
            }
        }

        @Override
        public String toString() {
            return kind + "@" + playUs + " x0=" + x[0] + " x1=" + x[1];
        }
    }

    /** Injector.touch / flushDue / pendingDeadlineUs / tuneEven, the even-turn and gate parts, recording events. */
    static final class Model implements TouchPacer.Sink {
        final MoveGate gate = new MoveGate();
        final EvenFilter even = new EvenFilter();
        final boolean[] active = new boolean[10];
        final float[] x = new float[10];   // as Injector.coords (x only; y the same logic)
        final List<Rec> out = new ArrayList<Rec>();
        long evenDeadlineUs = EvenFilter.NONE;
        long lastMoveUs = Long.MIN_VALUE / 2;
        long followUps;
        long virtualNowUs = -1;
        final float[] tmp = new float[2];

        Model(int mode, long gapUs, int taps) {
            gate.configure(mode, true, 5000000L, 2000000L);
            even.configure(gapUs, taps);
        }

        long nowNs() {
            return (virtualNowUs >= 0 ? virtualNowUs : TouchPacer.nowUs()) * 1000;
        }

        void emit(String kind, long playUs, long stamp) {
            out.add(new Rec(kind, playUs, stamp, active, x));
        }

        void move(long playUs) {
            long s = gate.move(playUs * 1000, gate.frame() ? nowNs() : nowNs() / MoveGate.MS * MoveGate.MS);
            if (s != MoveGate.NONE) {
                emit("MOVE", playUs, s);
            }
        }

        void sendHeld(long playUs) {
            long s = gate.takeHeld(playUs * 1000, nowNs());
            if (s != MoveGate.NONE) {
                emit("MOVE", playUs, s);
            }
        }

        boolean positions(long q) {
            boolean changed = false;
            for (int i = 0; i < 10; i++) {
                if (active[i] && even.down(i)) {
                    even.out(i, q, tmp);
                    if (x[i] != tmp[0]) {
                        x[i] = tmp[0];
                        changed = true;
                    }
                }
            }
            return changed;
        }

        void update(long q, boolean moved) {
            if (moved) {
                lastMoveUs = q;
            }
            if (!even.on()) {
                evenDeadlineUs = EvenFilter.NONE;
                return;
            }
            long next = EvenFilter.NONE;
            for (int i = 0; i < 10; i++) {
                if (active[i] && even.down(i)) {
                    next = Math.min(next, even.nextChangeUs(i, q));
                }
            }
            evenDeadlineUs = next == EvenFilter.NONE ? next : Math.max(next, lastMoveUs + 2000);
        }

        @Override
        public synchronized void touch(int action, int id, float px, float py, long playUs) {
            boolean ev = even.on();
            if (action == 0) {
                if (active[id]) {
                    even.add(id, playUs, px, py);
                    if (ev) {
                        positions(playUs);
                    } else {
                        x[id] = px;
                    }
                    move(playUs);
                    update(playUs, true);
                    return;
                }
                if (ev && positions(playUs)) {
                    move(playUs);
                    update(playUs, true);
                }
                even.reset(id, playUs, px, py);
                sendHeld(playUs);
                x[id] = px;
                active[id] = true;
                emit("DOWN" + id, playUs, gate.other(playUs * 1000, nowNs()));
            } else if (action == 1) {
                if (!active[id]) {
                    return;
                }
                even.add(id, playUs, px, py);
                if (ev) {
                    if (!positions(playUs)) {
                        update(playUs, false);
                        return;
                    }
                } else {
                    x[id] = px;
                }
                move(playUs);
                update(playUs, true);
            } else {
                if (!active[id]) {
                    return;
                }
                if (ev) {
                    boolean changed = positions(playUs);
                    if (x[id] != px) {
                        x[id] = px;
                        changed = true;
                    }
                    if (changed) {
                        move(playUs);
                        sendHeld(playUs);
                    }
                }
                even.clear(id);
                if (ev) {
                    update(playUs, true);
                }
                sendHeld(playUs);
                x[id] = px;
                emit("UP" + id, playUs, gate.other(playUs * 1000, nowNs()));
                active[id] = false;
            }
        }

        @Override
        public synchronized long pendingDeadlineUs() {
            return Math.min(gate.deadlineUs(), evenDeadlineUs);
        }

        @Override
        public synchronized void flushDue(long nowUs) {
            long s = gate.due(nowUs);
            if (s != MoveGate.NONE) {
                emit("MOVE", nowUs, s);
            }
            if (evenDeadlineUs != EvenFilter.NONE && nowUs >= evenDeadlineUs) {
                long q = evenDeadlineUs;
                boolean changed = positions(q);
                if (changed) {
                    followUps++;
                    move(q);
                }
                update(q, changed);
            }
        }

        synchronized void tuneEven(long gapUs, int taps, long q) {
            even.configure(gapUs, taps);
            boolean changed = false;
            for (int i = 0; i < 10; i++) {
                if (active[i] && even.down(i)) {
                    float rx = even.lastX(i);
                    even.reset(i, q, rx, 0);
                    if (x[i] != rx) {
                        x[i] = rx;
                        changed = true;
                    }
                }
            }
            if (changed) {
                move(q);
                lastMoveUs = q;
            }
            evenDeadlineUs = EvenFilter.NONE;
        }
    }

    /** TouchPacer's loop in virtual time (as TimingTest.simulate): events due before the flush go first. */
    static void simulate(Model m, long[][] evs) {
        int i = 0;
        long now = evs[0][0];
        for (int guard = 0; guard < 1000000; guard++) {
            m.virtualNowUs = now;
            while (true) {
                long flushAt = m.pendingDeadlineUs();
                if (i < evs.length && evs[i][0] <= now && evs[i][0] <= flushAt) {
                    m.touch((int) evs[i][1], (int) evs[i][2], evs[i][3], 0, evs[i][0]);
                    i++;
                } else if (flushAt <= now) {
                    m.flushDue(now);
                } else {
                    break;
                }
            }
            long next = Math.min(i < evs.length ? evs[i][0] : Long.MAX_VALUE, m.pendingDeadlineUs());
            if (next == Long.MAX_VALUE) {
                return;
            }
            now = Math.max(now, next);
        }
        throw new IllegalStateException("simulation does not end");
    }

    static List<String> kinds(List<Rec> r) {
        List<String> k = new ArrayList<String>();
        for (Rec x : r) {
            k.add(x.kind);
        }
        return k;
    }

    static void testModelStep() {
        Model m = new Model(MoveGate.CLASSIC, G, 2);
        simulate(m, new long[][] {{0, 0, 9, 100}, {200000, 1, 9, 116}, {500000, 2, 9, 116}});
        List<Rec> r = m.out;
        check(kinds(r).toString().equals("[DOWN9, MOVE, MOVE, UP9]"), "step: DOWN, half, follow-up, UP: " + kinds(r));
        if (r.size() == 4) {
            check(near(r.get(1).x[9], 108) && r.get(1).playUs == 200000, "first half at the step's time " + r.get(1));
            check(near(r.get(2).x[9], 116) && r.get(2).playUs == 200000 + G, "second half exactly one gap later " + r.get(2));
            check(m.followUps == 1, "one follow-up");
        }
        // three parts
        m = new Model(MoveGate.CLASSIC, G, 3);
        simulate(m, new long[][] {{0, 0, 9, 0}, {200000, 1, 9, 30}, {500000, 2, 9, 30}});
        r = m.out;
        check(r.size() == 5 && near(r.get(1).x[9], 10) && near(r.get(2).x[9], 20) && near(r.get(3).x[9], 30)
                && r.get(3).playUs == 200000 + 2 * G, "three parts: " + r);
        // off: what came in goes out
        m = new Model(MoveGate.CLASSIC, 0, 2);
        simulate(m, new long[][] {{0, 0, 9, 0}, {200000, 1, 9, 30}, {500000, 2, 9, 30}});
        check(kinds(m.out).toString().equals("[DOWN9, MOVE, UP9]") && m.out.get(1).x[9] == 30, "off: unchanged " + m.out);
    }

    static void testModelDenseStreamNoExtraEvents() {
        Model m = new Model(MoveGate.CLASSIC, G, 2);
        int n = 500;
        long[][] evs = new long[n + 2][];
        evs[0] = new long[] {0, 0, 9, 0};
        for (int k = 1; k <= n; k++) {
            evs[k] = new long[] {10000 + k * 2000L, 1, 9, k};
        }
        evs[n + 1] = new long[] {10000 + n * 2000L + 100000, 2, 9, n};
        simulate(m, evs);
        int moves = 0;
        float last = -1;
        boolean monotonic = true;
        for (Rec x : m.out) {
            if (x.kind.equals("MOVE")) {
                moves++;
                monotonic &= x.x[9] >= last;
                last = x.x[9];
            }
        }
        // after the stream stops the delayed half catches up the way the finger went: one follow-up per input
        // sample of the last gap (16.5 ms of 2 ms samples: 8 or 9), and none while the stream runs
        check(moves >= n && moves <= n + G / 2000 + 1, "500 Hz: one MOVE out per MOVE in, plus the catching up at the end: " + moves);
        check(m.followUps <= G / 2000 + 1, "follow-ups only after the stream stops: " + m.followUps);
        boolean noneDuring = true;
        for (Rec x : m.out) {
            noneDuring &= !(x.kind.equals("MOVE") && x.playUs < evs[n][0] && (x.playUs - 10000) % 2000 != 0);
        }
        check(noneDuring, "no follow-up while the MOVEs keep coming");
        check(monotonic, "positions only go forward");
        Rec lastMove = m.out.get(m.out.size() - 2);
        check(lastMove.x[9] == n && lastMove.playUs <= evs[n][0] + G + 2000, "the real end position comes within a gap: " + lastMove);
        // 125 Hz input: follow-ups fill in between
        m = new Model(MoveGate.CLASSIC, G, 2);
        n = 100;
        evs = new long[n + 2][];
        evs[0] = new long[] {0, 0, 9, 0};
        for (int k = 1; k <= n; k++) {
            evs[k] = new long[] {10000 + k * 8000L, 1, 9, k};
        }
        evs[n + 1] = new long[] {10000 + n * 8000L + 100000, 2, 9, n};
        simulate(m, evs);
        long minGap = Long.MAX_VALUE;
        long prev = Long.MIN_VALUE / 2;
        for (Rec x : m.out) {
            if (x.kind.equals("MOVE")) {
                minGap = Math.min(minGap, x.playUs - prev);
                prev = x.playUs;
            }
        }
        check(m.followUps > 50 && minGap >= 500, "125 Hz: follow-ups between the MOVEs (" + m.followUps + "), MOVEs never closer than "
                + minGap + " us");
    }

    static void testModelUpCatchesUp() {
        Model m = new Model(MoveGate.CLASSIC, G, 2);
        simulate(m, new long[][] {{0, 0, 9, 100}, {200000, 1, 9, 116}, {205000, 2, 9, 116}});
        List<Rec> r = m.out;
        check(kinds(r).toString().equals("[DOWN9, MOVE, MOVE, UP9]"), "UP 5 ms after a step: the finger reaches its end first: " + kinds(r));
        if (r.size() == 4) {
            check(near(r.get(2).x[9], 116) && r.get(2).playUs == 205000 && r.get(3).x[9] == 116, "at the UP's time, then the UP there");
        }
        check(m.pendingDeadlineUs() == Long.MAX_VALUE, "nothing pending after the UP");
        // lift and land again (the mapper's camera re-home): the new landing starts a fresh history
        m = new Model(MoveGate.CLASSIC, G, 2);
        simulate(m, new long[][] {{0, 0, 9, 100}, {200000, 1, 9, 140}, {201000, 2, 9, 140}, {201000, 0, 9, 100},
                {300000, 1, 9, 110}, {400000, 2, 9, 110}});
        r = m.out;
        check(kinds(r).toString().equals("[DOWN9, MOVE, MOVE, UP9, DOWN9, MOVE, MOVE, UP9]"), "re-land: " + kinds(r));
        if (r.size() == 8) {
            check(r.get(4).x[9] == 100 && near(r.get(5).x[9], 105) && near(r.get(6).x[9], 110), "the new landing is not averaged with the old finger");
        }
    }

    static void testModelSecondFinger() {
        // camera finger 9 steps, the jump finger 1 lands 5 ms later and lifts 60 ms later
        Model m = new Model(MoveGate.CLASSIC, G, 2);
        simulate(m, new long[][] {{0, 0, 9, 100}, {200000, 1, 9, 116}, {205000, 0, 1, 900}, {265000, 2, 1, 900},
                {500000, 2, 9, 116}});
        List<Rec> r = m.out;
        check(kinds(r).toString().equals("[DOWN9, MOVE, DOWN1, MOVE, UP1, UP9]"), "second finger: " + kinds(r));
        if (r.size() == 6) {
            check(near(r.get(2).x[9], 108) && r.get(2).x[1] == 900, "the camera is still half way when the other finger lands");
            check(near(r.get(3).x[9], 116) && r.get(3).playUs == 200000 + G && r.get(3).on[1], "the follow-up carries both fingers");
        }
        // a finger that moves while the camera finger's follow-up is pending: one MOVE carries both
        m = new Model(MoveGate.CLASSIC, G, 2);
        simulate(m, new long[][] {{0, 0, 9, 100}, {1000, 0, 1, 500}, {200000, 1, 9, 116}, {210000, 1, 1, 520},
                {400000, 2, 1, 520}, {400000, 2, 9, 116}});
        r = m.out;
        Rec at210 = null;
        for (Rec x : r) {
            if (x.playUs == 210000) {
                at210 = x;
            }
        }
        check(at210 != null && near(at210.x[9], 108) && near(at210.x[1], 510), "both fingers filtered in one MOVE: " + at210);
    }

    static void testModelFrameMode() {
        // frame-aligned timing: the gate may hold a MOVE; the follow-up still comes and the order is kept
        Model m = new Model(MoveGate.FRAME, G, 2);
        long[][] evs = new long[204][];
        evs[0] = new long[] {0, 0, 9, 0};
        for (int k = 1; k <= 200; k++) {
            evs[k] = new long[] {10000 + k * 1000L, 1, 9, k}; // 1000 Hz: the gate holds some
        }
        evs[201] = new long[] {500000, 1, 9, 300};
        evs[202] = new long[] {700000, 1, 9, 300};
        evs[203] = new long[] {900000, 2, 9, 300};
        simulate(m, evs);
        long prevStamp = Long.MIN_VALUE;
        boolean increasing = true;
        float lastX = -1;
        boolean forward = true;
        Rec halfStep = null;
        for (Rec x : m.out) {
            increasing &= x.stamp > prevStamp;
            prevStamp = x.stamp;
            forward &= x.x[9] >= lastX;
            lastX = x.x[9];
            if (x.playUs == 500000) {
                halfStep = x;
            }
        }
        check(increasing, "frame mode: stamps increase");
        check(forward, "frame mode: positions only go forward");
        check(halfStep != null && near(halfStep.x[9], 250), "frame mode: the 100 px step goes out half at once: " + halfStep);
        Rec beforeUp = m.out.get(m.out.size() - 2);
        check(beforeUp.x[9] == 300, "frame mode: the end position is reached: " + beforeUp);
    }

    static void testModelTurnOffMidGesture() {
        Model m = new Model(MoveGate.CLASSIC, G, 2);
        m.virtualNowUs = 0;
        m.touch(0, 9, 100, 0, 0);
        m.virtualNowUs = 200000;
        m.touch(1, 9, 116, 0, 200000);
        check(near(m.x[9], 108) && m.pendingDeadlineUs() == 200000 + G, "half way, follow-up pending");
        m.tuneEven(0, 2, 201000);
        check(m.x[9] == 116 && m.out.get(m.out.size() - 1).x[9] == 116, "turning it off puts the finger where it is at once");
        check(m.pendingDeadlineUs() == Long.MAX_VALUE, "and nothing is pending");
        m.virtualNowUs = 300000;
        m.touch(1, 9, 120, 0, 300000);
        check(m.x[9] == 120, "off: unfiltered");
        m.tuneEven(G, 2, 301000);
        m.virtualNowUs = 400000;
        m.touch(1, 9, 130, 0, 400000);
        check(near(m.x[9], 125), "on again mid-gesture: the history starts at the real position: " + m.x[9]);
    }

    /** The real TouchPacer thread wakes for the follow-up: the second half comes one gap after the first. */
    static void testPacerDrivesFollowUps() throws Exception {
        Model m = new Model(MoveGate.CLASSIC, G, 2);
        TouchPacer p = new TouchPacer(m);
        p.setBaseDelayUs(2000);
        long t0 = TouchPacer.nowUs();
        long base = 1000000; // PC clock (us, mod 2^32)
        p.submitAt(0, 9, 100, 0, base, t0);
        Thread.sleep(50);
        long t1 = TouchPacer.nowUs();
        p.submitAt(1, 9, 116, 0, base + (t1 - t0), t1);
        Thread.sleep(80);
        p.stop();
        List<Rec> r;
        synchronized (m) {
            r = new ArrayList<Rec>(m.out);
        }
        check(kinds(r).toString().equals("[DOWN9, MOVE, MOVE]"), "pacer: DOWN, half, follow-up: " + kinds(r));
        if (r.size() == 3) {
            long dt = r.get(2).playUs - r.get(1).playUs;
            check(dt == G, "pacer: the follow-up is meant for exactly one gap later: " + dt);
            check(near(r.get(2).x[9], 116), "pacer: and has the whole step");
        }
        LockSupport.parkNanos(1000);
    }
}

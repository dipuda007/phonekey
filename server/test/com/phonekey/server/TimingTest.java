package com.phonekey.server;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Random;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Desktop test of frame-aligned touch timing: MoveGate on its own, and TouchPacer driving a sink that uses
 * the gate the way Injector does (Model below is Injector without the MotionEvents). Plain main, no JUnit;
 * the exit code is 1 when a check fails. tests/test_server_jvm.py runs it; by hand, from the project root:
 *
 *   javac -d out server/src/com/phonekey/server/MoveGate.java server/src/com/phonekey/server/TouchPacer.java
 *         server/test/com/phonekey/server/TimingTest.java
 *   java -cp out com.phonekey.server.TimingTest          (-Dtiming.verbose=true prints what each stream did)
 */
public final class TimingTest {
    static final long MS = MoveGate.MS;
    static final long US = 1000;
    static final int DOWN = 0;
    static final int MOVE = 1;
    static final int UP = 2;
    static final long BACKDATE = 5 * MS;
    static final long GAP = 2 * MS;
    static final boolean VERBOSE = Boolean.getBoolean("timing.verbose");

    static int checks;
    static int failures;

    static void check(boolean ok, String what) {
        checks++;
        if (!ok) {
            failures++;
            System.out.println("FAIL: " + what);
        }
    }

    public static void main(String[] args) throws Exception {
        testGateBasics();
        testGateBackdateUnderGap();
        testGateMillisecondStamps();
        testGateClassic();
        testStreams();
        testOtherEventsGoAfterHeldMove();
        testDeadlineAgainstEvents();
        testReleaseAllDropsHeldMove();
        testClassicModel();
        testModeSwitch();
        testGateSmoothBasics();
        testSmoothKeyDown();
        testSmoothKeyUp();
        testSmoothWithoutWaitOrFinger();
        testSmoothReleaseAll();
        testSmoothStreams();
        testSmoothMillisecondStamps();
        testPacerPassesPlayTime();
        testPacerStream();
        testPacerWakesForHeldMove();
        testPacerEventsBeforeFlush();
        testPacerClearDropsHeldMove();
        testPacerClearWaitsForInFlightTouch();
        testPacerClearStress();
        testPacerSmoothStream();
        testPacerLongPause();
        System.out.println("timing test: " + checks + " checks, " + failures + " failed");
        System.exit(failures == 0 ? 0 : 1);
    }

    // ---- MoveGate on its own ------------------------------------------------------------------
    //
    // backdate 5 ms, gap 2 ms: a MOVE may be stamped up to 2 ms ahead of (now - backdate), so a stamp is
    // never later than (now - 3 ms)

    static void testGateBasics() {
        MoveGate g = new MoveGate();
        g.configure(MoveGate.FRAME, true, BACKDATE, GAP);
        long play = 1000 * MS;
        long s1 = g.move(play, play + 300 * US);
        check(s1 == play - BACKDATE, "a MOVE is stamped play - backdate, got " + (s1 - play));
        check(g.deadlineUs() == MoveGate.NO_DEADLINE_US && g.aheadMoves == 0, "nothing held, nothing ahead after that");

        // 1 ms later: too close for its own stamp. It is stamped last + gap and goes out at once.
        long s2 = g.move(play + MS, play + MS);
        check(s2 == s1 + GAP, "a MOVE 1 ms after the last is stamped last + gap, got " + (s2 - s1));
        check(!g.holding() && g.aheadMoves == 1 && g.heldMoves == 0, "it is not held, it counts as stamped ahead");
        check(s2 <= play + MS - BACKDATE + GAP && s2 <= play + MS, "its stamp is within the lead, and not ahead of real time");

        // 0.5 ms after that the lead would be exceeded (stamp play - 1 ms, limit play - 1.5 ms): the MOVE is held
        check(g.move(play + 1500 * US, play + 1500 * US) == MoveGate.NONE, "a MOVE that would be stamped too far ahead is held");
        check(g.holding() && g.heldMoves == 1, "holding");
        // due as soon as its stamp is within the lead again: real time play + 2 ms
        long deadlineUs = (play + GAP) / US;
        check(g.deadlineUs() == deadlineUs, "deadline " + g.deadlineUs() + " want " + deadlineUs);
        check(g.due(deadlineUs - 1) == MoveGate.NONE, "not due a microsecond early");
        check(g.holding(), "still held");
        long flushed = g.due(deadlineUs);
        check(flushed == s2 + GAP, "the held MOVE gets last + gap, got " + (flushed - s2));
        check(flushed <= deadlineUs * US - BACKDATE + GAP, "and its stamp is within the lead");
        check(!g.holding() && g.deadlineUs() == MoveGate.NO_DEADLINE_US, "nothing held after the flush");
        check(g.due(Long.MAX_VALUE / 2) == MoveGate.NONE, "nothing to flush twice");

        // a newer MOVE that can go out at once replaces the held one: with the stamp the held one would have got
        g = new MoveGate();
        g.configure(MoveGate.FRAME, true, BACKDATE, GAP);
        long a = g.move(play, play);
        long a2 = g.move(play + 500 * US, play + 500 * US);
        check(a2 == a + GAP, "stamped ahead");
        check(g.move(play + MS, play + MS) == MoveGate.NONE, "held");
        long b = g.move(play + 2100 * US, play + 2100 * US);
        check(b == a2 + GAP, "the newer MOVE goes out at once with the stamp the held one would have had: " + (b - a2));
        check(!g.holding(), "and the held one is gone");
        // one that is far enough from the last keeps its own stamp
        long own = g.move(play + 8 * MS, play + 8 * MS);
        check(own == play + 8 * MS - BACKDATE && own - b >= GAP && g.aheadMoves == 2, "a MOVE far enough away keeps its own stamp");

        // a play time in the future is clamped to now: never stamped ahead of now - backdate
        g = new MoveGate();
        g.configure(MoveGate.FRAME, true, BACKDATE, GAP);
        check(g.move(play + 50 * MS, play) == play - BACKDATE, "a stamp never passes now - backdate");

        // now cuts the play time short by a few ns: the stamp is not whole us, and the deadline still never comes early
        g = new MoveGate();
        g.configure(MoveGate.FRAME, true, BACKDATE, GAP);
        long cut = g.move(play + 50 * MS, play + 123);
        check(cut == play + 123 - BACKDATE, "a stamp has nanosecond precision: " + (cut - play));
        long cut2 = g.move(play + 500 * US, play + 500 * US);
        check(cut2 == cut + GAP, "stamped ahead");
        check(g.move(play + MS, play + MS) == MoveGate.NONE, "held");
        long dl2 = g.deadlineUs();
        long st = g.due(dl2);
        check(st == cut2 + GAP && st <= dl2 * US - BACKDATE + GAP, "the flush is never ahead of the lead, even for a stamp that is not whole us");

        // non-MOVE events: strictly increasing, 1 us apart at least
        g = new MoveGate();
        g.configure(MoveGate.FRAME, true, BACKDATE, GAP);
        long d = g.other(play, play);
        long u1 = g.other(play, play);
        long u2 = g.other(play - 10 * MS, play);
        check(d == play - BACKDATE && u1 == d + US && u2 == u1 + US, "DOWN/UP stamps step by 1 us: " + d + " " + u1 + " " + u2);

        // a held MOVE goes before a DOWN/UP: stamp max(candidate, last + 1 us)
        g = new MoveGate();
        g.configure(MoveGate.FRAME, true, BACKDATE, GAP);
        long m1 = g.move(play, play);
        long m2 = g.move(play + 100 * US, play + 100 * US);
        check(m2 == m1 + GAP, "stamped ahead");
        check(g.move(play + 150 * US, play + 150 * US) == MoveGate.NONE, "held");
        long held = g.takeHeld(play + 200 * US, play + 200 * US);
        long up = g.other(play + 200 * US, play + 200 * US);
        check(held == m2 + US && up == held + US, "an UP older than the last stamp: the held MOVE and the UP follow it, 1 us apart");
        check(g.takeHeld(play, play) == MoveGate.NONE, "takeHeld with nothing held");
        g = new MoveGate();
        g.configure(MoveGate.FRAME, true, BACKDATE, GAP);
        g.move(play, play);
        g.move(play + 100 * US, play + 100 * US);
        g.move(play + 150 * US, play + 150 * US);
        held = g.takeHeld(play + 7 * MS, play + 7 * MS);
        up = g.other(play + 7 * MS, play + 7 * MS);
        check(held == play + 2 * MS && up == held + US, "an UP later than the last stamp: stamped like itself");

        // settings are clamped by the caller, but a gap of 0 still keeps stamps increasing
        g = new MoveGate();
        g.configure(MoveGate.FRAME, true, 0, 0);
        long z1 = g.move(play, play);
        check(z1 == play, "backdate 0: the stamp is the play time");
        check(g.move(play, play) == MoveGate.NONE, "gap 0: stamps are still 1 us apart at least");
        check(g.move(play + US, play + US) == play + US, "and 1 us is enough");
    }

    static void testGateBackdateUnderGap() {
        // backdate 1 ms, gap 2 ms: the lead is only 1 ms, so a stamp is never later than now
        MoveGate g = new MoveGate();
        g.configure(MoveGate.FRAME, true, MS, GAP);
        long play = 1000 * MS;
        long s1 = g.move(play, play);
        check(s1 == play - MS, "stamp play - backdate");
        check(g.move(play + 500 * US, play + 500 * US) == MoveGate.NONE, "0.5 ms later the stamp last + gap would be ahead of now: held");
        check(g.deadlineUs() == (play + MS) / US, "due when that stamp is not ahead of now: " + g.deadlineUs());
        long flushed = g.due(g.deadlineUs());
        check(flushed == s1 + GAP && flushed <= play + MS, "the flush is stamped last + gap, not ahead of real time");

        // with some slack the MOVE can be stamped ahead even so
        g = new MoveGate();
        g.configure(MoveGate.FRAME, true, MS, GAP);
        g.move(play, play);
        long s2 = g.move(play + 1200 * US, play + 1200 * US);
        check(s2 == play + MS && s2 <= play + 1200 * US, "1.2 ms later: stamped last + gap = now - 0.2 ms, at once: " + (s2 - play));
    }

    static void testGateMillisecondStamps() {
        MoveGate g = new MoveGate();
        g.configure(MoveGate.FRAME, false, BACKDATE, 1500 * US); // 1.5 ms rounds up to 2 ms
        long play = 1000 * MS + 700 * US;
        long s1 = g.move(play, play);
        check(s1 == 995 * MS, "ms stamp is floor(play - backdate), got " + s1);
        long s2 = g.move(play + 1200 * US, play + 1200 * US);
        check(s2 == 997 * MS, "a 1.5 ms gap is 2 whole ms in ms mode: stamped ahead, at once, got " + (s2 - s1));
        long s3 = g.move(play + 1500 * US, play + 1500 * US);
        check(s3 == 999 * MS, "and again (the lead is floor(now - 3 ms) = 999 ms): " + (s3 - s2));
        check(g.move(play + 1800 * US, play + 1800 * US) == MoveGate.NONE, "the next stamp, 1001 ms, is too far ahead: held");
        long dl = g.deadlineUs();
        check(dl == 1004000, "due at real time 1004 ms: " + dl);
        long flushed = g.due(dl);
        check(flushed == 1001 * MS, "stamped last + 2 whole ms, got " + (flushed - s3));
        check(flushed % MS == 0 && flushed <= dl * US - BACKDATE + 2 * MS, "whole ms, within the lead");
        long o = g.other(play + 100 * US, play + 100 * US);
        check(o % MS == 0 && o >= flushed, "other events: whole ms, never earlier");
    }

    static void testGateClassic() {
        MoveGate g = new MoveGate();
        check(!g.frame(), "the gate starts classic");
        long now = 5000 * MS;
        check(g.move(now - 40 * MS, now) == now && g.move(now, now + 300 * US) == now, "classic: the ms clock, no gap, no hold");
        check(!g.holding() && g.takeHeld(now, now) == MoveGate.NONE && g.deadlineUs() == MoveGate.NO_DEADLINE_US, "classic never holds");
        check(g.aheadMoves == 0 && g.heldMoves == 0, "and never stamps ahead");
        check(g.other(now, now + 999 * US) == now, "classic: DOWN/UP get the ms clock as well");
        check(g.due(Long.MAX_VALUE / 2) == MoveGate.NONE, "classic: nothing due");
    }

    // ---- the Injector's logic without the MotionEvents ---------------------------------------

    static final class Rec {
        final String kind;
        final long stamp;   // ns
        final long real;    // ns, when it was injected
        final int fingers;  // bit mask of the fingers in the event
        final float x;      // finger 0's x
        final long play;    // ns, scheduled time of the newest event it carries

        Rec(String kind, long stamp, long real, int fingers, float x, long play) {
            this.kind = kind;
            this.stamp = stamp;
            this.real = real;
            this.fingers = fingers;
            this.x = x;
            this.play = play;
        }

        @Override
        public String toString() {
            return kind + " stamp=" + stamp / 1000 + "us real=" + real / 1000 + "us fingers=" + fingers + " x=" + x;
        }
    }

    /** Injector.touch / flushDue / releaseAll / setTiming with the gate, recording instead of injecting (smooth mode too). */
    static final class Model implements TouchPacer.Sink {
        /** Test hook: runs inside touch(), before or after the event is handled, to hold up the pacer thread. */
        abstract static class Hook {
            void before(int action, float x) {
            }

            void after(int action, float x) {
            }
        }

        final MoveGate gate = new MoveGate();
        final List<Rec> out = Collections.synchronizedList(new ArrayList<Rec>());
        long virtualNowNs = -1;   // >= 0: a simulated clock (ns), else System.nanoTime()
        volatile Hook inTouch;
        private final boolean[] active = new boolean[10];
        private final float[] x = new float[10];
        private final float[] sentX = new float[10]; // as last sent, like Injector.sentCoords
        private long lastMovePlay;
        long waits;        // smooth mode: pointer events that waited
        long maxWaitNs;

        Model(int mode, boolean nanos, long backdateNs, long gapNs) {
            gate.configure(mode, nanos, backdateNs, gapNs);
        }

        private long realNs() {
            return virtualNowNs >= 0 ? virtualNowNs : System.nanoTime();
        }

        private long clockNs() { // as Injector.clockNs(): classic reads whole ms
            return gate.frame() ? realNs() : Math.floorDiv(realNs(), MS) * MS;
        }

        private int count() {
            int n = 0;
            for (boolean a : active) {
                n += a ? 1 : 0;
            }
            return n;
        }

        private void emit(String kind, long stamp, long play) {
            emit(kind, stamp, play, false, -1);
        }

        /** asSent: the fingers that were down are at the positions last sent, except newId (see Injector.injectMotion). */
        private void emit(String kind, long stamp, long play, boolean asSent, int newId) {
            int mask = 0;
            for (int i = 0; i < active.length; i++) {
                if (active[i]) {
                    mask |= 1 << i;
                }
            }
            out.add(new Rec(kind, stamp, realNs(), mask, asSent && newId != 0 ? sentX[0] : x[0], play));
            for (int i = 0; i < active.length; i++) {
                if (active[i] && (!asSent || i == newId)) {
                    sentX[i] = x[i];
                }
            }
        }

        /** Injector.smoothOther: wait until the last stamp is old enough, the event at the last stamp, the carry MOVE. */
        private void smoothOther(String kind, long playNs, long nowNs, int newId) {
            long w = gate.settleNs(nowNs);
            if (w > 0) {
                waits++;
                maxWaitNs = Math.max(maxWaitNs, w);
                if (virtualNowNs >= 0) {
                    virtualNowNs += w;
                } else {
                    long end = System.nanoTime() + w;
                    for (long left = w; left > 0; left = end - System.nanoTime()) {
                        java.util.concurrent.locks.LockSupport.parkNanos(left);
                    }
                }
                nowNs = clockNs();
            }
            emit(kind, gate.otherAtLast(playNs, nowNs), playNs, true, newId);
            if (newId >= 0) {
                carry();
            }
        }

        private void carry() {
            emit("CARRY", gate.carry(), lastMovePlay, true, -1);
        }

        private void move(long playNs, long nowNs) {
            lastMovePlay = playNs;
            long s = gate.move(playNs, nowNs);
            if (s != MoveGate.NONE) {
                emit("MOVE", s, playNs);
            }
        }

        private void sendHeld(long playNs, long nowNs) {
            long s = gate.takeHeld(playNs, nowNs);
            if (s != MoveGate.NONE) {
                emit("MOVE", s, lastMovePlay);
            }
        }

        private void other(String kind, long playNs, long nowNs) {
            emit(kind, gate.other(playNs, nowNs), playNs);
        }

        @Override
        public synchronized void touch(int action, int id, float px, float py, long playUs) {
            Hook hook = inTouch;
            if (hook != null) {
                hook.before(action, px);
            }
            handle(action, id, px, playUs * 1000, true);
            if (hook != null) {
                hook.after(action, px);
            }
        }

        private void handle(int action, int id, float px, long playNs, boolean smoothing) {
            long now = clockNs();
            switch (action) {
                case DOWN:
                    if (active[id]) {
                        x[id] = px;
                        move(playNs, now);
                        return;
                    }
                    if (smoothing && gate.smooth() && count() >= 1) {
                        x[id] = px;
                        active[id] = true;
                        smoothOther("POINTER_DOWN", playNs, now, id);
                        return;
                    }
                    sendHeld(playNs, now);
                    x[id] = px;
                    active[id] = true;
                    other(count() == 1 ? "DOWN" : "POINTER_DOWN", playNs, now);
                    return;
                case MOVE:
                    if (!active[id]) {
                        return;
                    }
                    x[id] = px;
                    move(playNs, now);
                    return;
                case UP:
                    if (!active[id]) {
                        return;
                    }
                    if (smoothing && gate.smooth() && count() >= 2) {
                        smoothOther("POINTER_UP", playNs, now, -1);
                        active[id] = false;
                        carry();
                        return;
                    }
                    sendHeld(playNs, now);
                    x[id] = px;
                    other(count() == 1 ? "UP" : "POINTER_UP", playNs, now);
                    active[id] = false;
                    return;
                default:
                    return;
            }
        }

        @Override
        public synchronized long pendingDeadlineUs() {
            return gate.deadlineUs();
        }

        @Override
        public synchronized void flushDue(long nowUs) {
            long s = gate.due(nowUs);
            if (s != MoveGate.NONE) {
                emit("MOVE", s, lastMovePlay);
            }
        }

        synchronized void releaseAll() {
            gate.drop();
            for (int i = active.length - 1; i >= 0; i--) {
                if (active[i]) {
                    handle(UP, i, x[i], TouchPacer.nowUs() * 1000, false);
                }
            }
        }

        synchronized void setTiming(int mode, boolean nanos, long backdateNs, long gapNs) {
            if (gate.holding()) {
                long now = clockNs();
                sendHeld(now, now);
            }
            gate.configure(mode, nanos, backdateNs, gapNs);
        }

        synchronized List<Rec> snapshot() {
            return new ArrayList<Rec>(out);
        }
    }

    static final class Ev {
        final long playUs;
        final int action;
        final int pointer;
        final float x;

        Ev(long playUs, int action, int pointer, float x) {
            this.playUs = playUs;
            this.action = action;
            this.pointer = pointer;
            this.x = x;
        }
    }

    static Model frame(boolean nanos) {
        return new Model(MoveGate.FRAME, nanos, BACKDATE, GAP);
    }

    static Model smooth(boolean nanos) {
        return new Model(MoveGate.SMOOTH, nanos, BACKDATE, GAP);
    }

    /** TouchPacer's loop in virtual time: what is due before the flush goes first; the thread wakes lateUs late. */
    static void simulate(Model m, List<Ev> evs, long lateUs) {
        simulate(m, evs, lateUs, Long.MIN_VALUE);
    }

    /** As above, but only wake-ups meant for a time after lateAfterUs are late. */
    static void simulate(Model m, List<Ev> evs, long lateUs, long lateAfterUs) {
        int i = 0;
        long wake = evs.get(0).playUs;
        for (int guard = 0; guard < 10000000; guard++) {
            long now = wake;
            m.virtualNowNs = now * 1000;
            while (true) {
                long flushAt = m.pendingDeadlineUs();
                Ev e = i < evs.size() ? evs.get(i) : null;
                if (e != null && e.playUs <= now && e.playUs <= flushAt) {
                    m.touch(e.action, e.pointer, e.x, 0, e.playUs);
                    now = Math.max(now, (m.virtualNowNs + 999) / 1000); // a pointer event may have waited
                    i++;
                } else if (flushAt <= now) {
                    m.flushDue(now);
                } else {
                    break;
                }
            }
            long next = Math.min(i < evs.size() ? evs.get(i).playUs : Long.MAX_VALUE, m.pendingDeadlineUs());
            if (next == Long.MAX_VALUE) {
                return;
            }
            wake = Math.max(now, next) + (next > lateAfterUs ? lateUs : 0);
        }
        throw new IllegalStateException("simulation does not end");
    }

    /** A DOWN, movesN MOVEs (x = 1, 2, ...) periodUs apart +- jitterUs, and an UP 20 ms after the last. */
    static List<Ev> stream(int movesN, long periodUs, int jitterUs, long seed) {
        Random rnd = new Random(seed);
        List<Ev> evs = new ArrayList<Ev>();
        long start = 1000000;
        evs.add(new Ev(start, DOWN, 0, 0));
        long p = start;
        for (int k = 1; k <= movesN; k++) {
            p = start + 10000 + k * periodUs + (jitterUs == 0 ? 0 : rnd.nextInt(2 * jitterUs + 1) - jitterUs);
            evs.add(new Ev(p, MOVE, 0, k));
        }
        evs.add(new Ev(p + 20000, UP, 0, movesN));
        return evs;
    }

    static long ceilMs(long ns) {
        return Math.floorDiv(ns + MS - 1, MS) * MS;
    }

    /**
     * The promises of the gate, for a stream that starts with a DOWN and ends with an UP after a pause.
     * lateNs: how late the thread that injects may be. minShare: the share of the MOVEs that must come out.
     */
    static void verifyStream(String name, List<Rec> recs, int movesN, boolean nanos, long lateNs, long backdate, long gap,
                             double minShare) {
        long gapEff = nanos ? gap : ceilMs(gap);
        long lead = Math.min(gapEff, backdate); // how far a stamp may lead (now - backdate)
        check(recs.size() >= 3 && recs.get(0).kind.equals("DOWN") && recs.get(recs.size() - 1).kind.equals("UP"),
                name + ": starts with DOWN, ends with UP");
        int moves = 0;
        float lastX = -1;
        long lastStamp = Long.MIN_VALUE;
        for (int i = 0; i < recs.size(); i++) {
            Rec r = recs.get(i);
            boolean ok = nanos ? r.stamp > lastStamp : r.stamp >= lastStamp;
            if (!ok) {
                check(false, name + ": stamps increase at " + i + ": " + recs.get(i - 1) + " then " + r);
            }
            lastStamp = r.stamp;
            if (!nanos && r.stamp % MS != 0) {
                check(false, name + ": stamp is whole ms at " + i + ": " + r);
            }
            if (r.stamp > r.real - backdate + lead) {
                check(false, name + ": stamp past the lead (now - backdate + " + lead / US + " us) at " + i + ": " + r);
            }
            if (r.stamp > r.real) {
                check(false, name + ": stamp ahead of real time at " + i + ": " + r);
            }
            if (r.x < lastX) {
                check(false, name + ": position went back at " + i + ": " + r);
            }
            lastX = r.x;
            if (r.kind.equals("MOVE")) {
                moves++;
                Rec prev = recs.get(i - 1);
                if (r.stamp - prev.stamp < gapEff) {
                    check(false, name + ": MOVE only " + (r.stamp - prev.stamp) + " ns after " + prev + ": " + r);
                }
                // How much later than its own time (the newest event's play time - backdate) it is stamped. Stamped
                // ahead: at most the lead plus the lateness. Held: it goes out at most a gap (plus lateness) after
                // that event, with a stamp up to the lead ahead of (real time - backdate).
                long hold = r.stamp - (r.play - backdate);
                if (hold > gapEff + lead + lateNs || hold < (nanos ? 0 : -MS)) {
                    check(false, name + ": stamped " + hold + " ns off its time at " + i + ": " + r);
                }
            }
        }
        check(moves <= movesN, name + ": no more MOVEs than came in (" + moves + " of " + movesN + ")");
        check(moves >= movesN * minShare, name + ": the movement gets through (" + moves + " of " + movesN + ")");
        Rec lastMove = recs.get(recs.size() - 2);
        check(lastMove.kind.equals("MOVE") && lastMove.x == movesN, name + ": the last position is injected: " + lastMove);
        check(lastMove.real - lastMove.play <= gapEff + lateNs, name + ": and within the gap: " + (lastMove.real - lastMove.play));
    }

    static Model runStream(String name, int movesN, long periodUs, int jitterUs, long lateUs, boolean nanos, long backdate,
                           long gap, double minShare) {
        Model m = new Model(MoveGate.FRAME, nanos, backdate, gap);
        simulate(m, stream(movesN, periodUs, jitterUs, 42), lateUs);
        List<Rec> recs = m.snapshot();
        verifyStream(name, recs, movesN, nanos, lateUs * US, backdate, gap, minShare);
        check(m.gate.aheadMoves + m.gate.heldMoves <= m.gate.moves, name + ": the counters add up");
        if (VERBOSE) {
            System.out.println(name + ": " + movesN + " MOVEs in, " + (recs.size() - 2) + " injected, "
                    + m.gate.aheadMoves + " stamped ahead, " + m.gate.heldMoves + " held back");
        }
        return m;
    }

    static void testStreams() {
        Model m = runStream("500 Hz, +-0.15 ms jitter", 2000, 2000, 150, 0, true, BACKDATE, GAP, 0.95);
        check(m.gate.heldMoves <= 40 && m.gate.aheadMoves > 300,
                "500 Hz: MOVEs closer than the gap are stamped ahead, almost none is held (" + m.gate.aheadMoves + " ahead, "
                        + m.gate.heldMoves + " held)");

        m = runStream("500 Hz, thread 0.3 ms late", 2000, 2000, 150, 300, true, BACKDATE, GAP, 0.95);
        check(m.gate.heldMoves <= 40 && m.gate.aheadMoves > 300, "500 Hz, late thread: the same (" + m.gate.aheadMoves + " ahead, "
                + m.gate.heldMoves + " held)");

        m = runStream("MOVEs that never come closer than the gap", 500, 2300, 150, 0, true, BACKDATE, GAP, 1.0);
        check(m.gate.heldMoves == 0 && m.gate.aheadMoves == 0, "spacing 2.0 to 2.6 ms: no MOVE is stamped ahead or held");

        m = runStream("2.6 ms spacing", 500, 2600, 100, 0, true, BACKDATE, GAP, 1.0);
        check(m.gate.heldMoves == 0 && m.gate.aheadMoves == 0, "2.6 ms spacing: no MOVE is stamped ahead or held");

        // faster than one MOVE per gap for good: the lead is used up, holds take over and the stamps keep to the cap
        m = runStream("600 Hz sustained", 3000, 1667, 0, 0, true, BACKDATE, GAP, 0.75);
        check(m.gate.heldMoves > 100 && m.gate.aheadMoves > 0, "600 Hz: holds kick in once the lead is used (" + m.gate.aheadMoves
                + " ahead, " + m.gate.heldMoves + " held)");

        m = runStream("1.5 ms spacing", 1500, 1500, 0, 0, true, BACKDATE, GAP, 0.5);
        check(m.gate.heldMoves > 0 && m.gate.aheadMoves > 0, "1.5 ms spacing: both paths are used");

        m = runStream("1.0 ms spacing, 0.4 ms jitter", 1500, 1000, 400, 100, true, BACKDATE, GAP, 0.4);
        check(m.gate.heldMoves > 0 && m.gate.aheadMoves > 0, "1.0 ms spacing: both paths are used");

        // backdate 1 ms with gap 2 ms: the lead is 1 ms, the hold path does the work
        m = runStream("backdate 1 ms, gap 2 ms, 1 ms spacing", 1500, 1000, 0, 0, true, MS, GAP, 0.4);
        check(m.gate.heldMoves > 0, "backdate under the gap: MOVEs are held (" + m.gate.aheadMoves + " ahead, " + m.gate.heldMoves + " held)");

        m = runStream("500 Hz in ms stamps", 2000, 2000, 150, 0, false, BACKDATE, GAP, 0.9);
        check(m.gate.aheadMoves > 0, "500 Hz in ms stamps: MOVEs are stamped ahead (" + m.gate.aheadMoves + " ahead, " + m.gate.heldMoves
                + " held)");

        m = runStream("1.5 ms spacing in ms stamps", 1500, 1500, 0, 0, false, BACKDATE, GAP, 0.4);
        check(m.gate.heldMoves > 0, "1.5 ms spacing in ms stamps: MOVEs are held");
    }

    // The events below use the same pattern: DOWN stamp 95000 us; MOVE 1 at 110000 us is far enough and keeps its
    // own stamp 105000; MOVE 2 at 110500 is stamped ahead (107000, the limit is 107500); MOVE 3 at 110900 would be
    // stamped 109000, past the limit 107900: held, due at 112000.

    static void testOtherEventsGoAfterHeldMove() {
        // UP while a MOVE is held: the held MOVE (newest position) goes first, then the UP, 1 us apart
        Model m = frame(true);
        List<Ev> evs = new ArrayList<Ev>();
        evs.add(new Ev(100000, DOWN, 0, 0));
        evs.add(new Ev(110000, MOVE, 0, 1));   // own stamp
        evs.add(new Ev(110500, MOVE, 0, 2));   // stamped ahead
        evs.add(new Ev(110900, MOVE, 0, 3));   // held
        evs.add(new Ev(110950, MOVE, 0, 4));   // held, replaces 3
        evs.add(new Ev(111000, UP, 0, 5));
        simulate(m, evs, 0);
        List<Rec> r = m.snapshot();
        check(r.size() == 5, "UP while held: 5 events, got " + r);
        if (r.size() == 5) {
            check(r.get(0).kind.equals("DOWN") && r.get(1).kind.equals("MOVE") && r.get(2).kind.equals("MOVE")
                    && r.get(3).kind.equals("MOVE") && r.get(4).kind.equals("UP"), "UP while held: order " + r);
            check(r.get(1).x == 1 && r.get(2).x == 2 && r.get(3).x == 4 && r.get(4).x == 5,
                    "UP while held: the held MOVE has the newest position");
            check(r.get(1).stamp == 105000 * US && r.get(2).stamp == 107000 * US, "the first two MOVEs: own stamp, then ahead");
            check(r.get(3).stamp == 107001 * US && r.get(4).stamp == 107002 * US,
                    "UP while held: stamps max(candidate, last + 1 us), the candidate of the UP is older");
        }

        // a finger lands while a MOVE is held: the MOVE goes first and does not include the new finger
        m = frame(true);
        evs = new ArrayList<Ev>();
        evs.add(new Ev(100000, DOWN, 0, 0));
        evs.add(new Ev(110000, MOVE, 0, 1));
        evs.add(new Ev(110500, MOVE, 0, 2));
        evs.add(new Ev(110900, MOVE, 0, 3));   // held
        evs.add(new Ev(111000, DOWN, 1, 50));  // POINTER_DOWN, stamp 107002
        evs.add(new Ev(111500, MOVE, 1, 51));  // would be stamped 109002, past the limit 108500: held again
        simulate(m, evs, 0);
        r = m.snapshot();
        check(r.size() == 6, "POINTER_DOWN while held: 6 events, got " + r);
        if (r.size() == 6) {
            check(r.get(3).kind.equals("MOVE") && r.get(3).fingers == 1 && r.get(3).x == 3,
                    "POINTER_DOWN while held: the MOVE has only finger 0: " + r.get(3));
            check(r.get(4).kind.equals("POINTER_DOWN") && r.get(4).fingers == 3, "POINTER_DOWN: both fingers: " + r.get(4));
            check(r.get(5).kind.equals("MOVE") && r.get(5).fingers == 3 && r.get(5).stamp - r.get(4).stamp >= GAP,
                    "the MOVE after the POINTER_DOWN keeps the gap: " + r.get(5));
        }

        // a finger lifts while a MOVE is held: the MOVE still has both fingers, then POINTER_UP
        m = frame(true);
        evs = new ArrayList<Ev>();
        evs.add(new Ev(100000, DOWN, 0, 0));
        evs.add(new Ev(100100, DOWN, 1, 50));
        evs.add(new Ev(110000, MOVE, 1, 51));
        evs.add(new Ev(110500, MOVE, 0, 7));   // stamped ahead
        evs.add(new Ev(110900, MOVE, 0, 8));   // held
        evs.add(new Ev(111000, UP, 1, 52));
        evs.add(new Ev(130000, UP, 0, 9));
        simulate(m, evs, 0);
        r = m.snapshot();
        List<String> kinds = new ArrayList<String>();
        for (Rec x : r) {
            kinds.add(x.kind + ":" + x.fingers);
        }
        check(kinds.toString().equals("[DOWN:1, POINTER_DOWN:3, MOVE:3, MOVE:3, MOVE:3, POINTER_UP:3, UP:1]"),
                "POINTER_UP while held: " + kinds);
        long prev = Long.MIN_VALUE;
        boolean increasing = true;
        for (Rec x : r) {
            increasing &= x.stamp > prev;
            prev = x.stamp;
        }
        check(increasing, "POINTER_UP while held: stamps increase " + r);

        // DOWN for a finger that is down already is a MOVE: it is stamped ahead like one
        m = frame(true);
        evs = new ArrayList<Ev>();
        evs.add(new Ev(100000, DOWN, 0, 0));
        evs.add(new Ev(100300, DOWN, 0, 9));
        simulate(m, evs, 0);
        r = m.snapshot();
        check(r.size() == 2 && r.get(1).kind.equals("MOVE") && r.get(1).x == 9 && r.get(1).stamp == r.get(0).stamp + GAP,
                "DOWN on a down finger: a MOVE, stamped ahead, got " + r);
    }

    static void testDeadlineAgainstEvents() {
        // an event due at the deadline goes first, and takes the held MOVE's place with the same stamp
        Model m = frame(true);
        List<Ev> evs = new ArrayList<Ev>();
        evs.add(new Ev(100000, DOWN, 0, 0));
        evs.add(new Ev(110000, MOVE, 0, 1));
        evs.add(new Ev(110500, MOVE, 0, 2));
        evs.add(new Ev(110900, MOVE, 0, 3));   // held, due at 112000
        evs.add(new Ev(112000, MOVE, 0, 4));   // due exactly then: injected at once, stamp 109000
        simulate(m, evs, 0);
        List<Rec> r = m.snapshot();
        check(r.size() == 4 && r.get(3).x == 4 && r.get(3).stamp == 109000 * US, "event at the deadline replaces the flush: " + r);

        // an event after the deadline: the flush goes first, with the positions of the events before it
        m = frame(true);
        evs = new ArrayList<Ev>();
        evs.add(new Ev(100000, DOWN, 0, 0));
        evs.add(new Ev(110000, MOVE, 0, 1));
        evs.add(new Ev(110500, MOVE, 0, 2));
        evs.add(new Ev(110900, MOVE, 0, 3));   // held, due at 112000
        evs.add(new Ev(112050, MOVE, 0, 4));   // would be stamped 111000, past the limit 109050: held in its turn
        simulate(m, evs, 0);
        r = m.snapshot();
        check(r.size() == 5 && r.get(3).x == 3 && r.get(3).stamp == 109000 * US && r.get(4).x == 4
                && r.get(4).stamp - r.get(3).stamp >= GAP, "the flush goes before a later event: " + r);

        // the thread is on time when MOVE 3 is held and late afterwards: MOVE 4, scheduled before the deadline,
        // is still played first and takes MOVE 3's place. MOVE 3 is never injected alone.
        m = frame(true);
        evs = new ArrayList<Ev>();
        evs.add(new Ev(100000, DOWN, 0, 0));
        evs.add(new Ev(110000, MOVE, 0, 1));
        evs.add(new Ev(110500, MOVE, 0, 2));
        evs.add(new Ev(110900, MOVE, 0, 3));   // held, due at 112000
        evs.add(new Ev(111500, MOVE, 0, 4));   // the thread wakes at 114500 for it
        evs.add(new Ev(113000, MOVE, 0, 5));
        simulate(m, evs, 3000, 110900);
        r = m.snapshot();
        StringBuilder xs = new StringBuilder();
        for (Rec x : r) {
            xs.append((int) x.x).append(' ');
        }
        check(xs.toString().equals("0 1 2 4 5 ") && r.get(3).stamp == 109000 * US && r.get(4).stamp == 111000 * US,
                "a late thread plays what is due before the deadline first (positions " + xs + ")");
    }

    static void testReleaseAllDropsHeldMove() {
        Model m = frame(true);
        m.virtualNowNs = 110900 * US;
        m.touch(DOWN, 0, 0, 0, 100000);
        m.touch(MOVE, 0, 1, 0, 110000);
        m.touch(MOVE, 0, 2, 0, 110500);
        m.touch(MOVE, 0, 3, 0, 110900);
        check(m.pendingDeadlineUs() != Long.MAX_VALUE, "a MOVE is held");
        m.releaseAll();
        List<Rec> r = m.snapshot();
        check(r.size() == 4 && r.get(3).kind.equals("UP") && r.get(3).x == 3,
                "releaseAll lifts the finger where it is, without the held MOVE: " + r);
        check(m.pendingDeadlineUs() == Long.MAX_VALUE, "releaseAll drops the held MOVE");
        m.virtualNowNs = 500000 * US;
        m.flushDue(500000);
        check(m.snapshot().size() == 4, "nothing is injected after releaseAll");

        // two fingers: lifted last to first, stamps increasing
        m = frame(true);
        m.virtualNowNs = 200000 * US;
        m.touch(DOWN, 0, 0, 0, 200000);
        m.touch(DOWN, 1, 5, 0, 200000);
        m.touch(DOWN, 2, 6, 0, 200000);
        m.releaseAll();
        r = m.snapshot();
        List<String> kinds = new ArrayList<String>();
        for (Rec x : r) {
            kinds.add(x.kind + ":" + x.fingers);
        }
        check(kinds.toString().equals("[DOWN:1, POINTER_DOWN:3, POINTER_DOWN:7, POINTER_UP:7, POINTER_UP:3, UP:1]"), "releaseAll: " + kinds);
        boolean increasing = true;
        for (int i = 1; i < r.size(); i++) {
            increasing &= r.get(i).stamp > r.get(i - 1).stamp;
        }
        check(increasing, "releaseAll: stamps increase");
    }

    static void testClassicModel() {
        Model m = new Model(MoveGate.CLASSIC, true, BACKDATE, GAP);
        List<Ev> evs = stream(300, 1000, 300, 5);
        simulate(m, evs, 0);
        List<Rec> r = m.snapshot();
        check(r.size() == evs.size(), "classic: every event is injected as it comes (" + r.size() + " of " + evs.size() + ")");
        boolean ms = true;
        for (Rec x : r) {
            ms &= x.stamp == Math.floorDiv(x.real, MS) * MS;
        }
        check(ms, "classic: every stamp is the ms clock at injection");
        check(m.gate.heldMoves == 0 && m.gate.aheadMoves == 0 && m.pendingDeadlineUs() == Long.MAX_VALUE,
                "classic: nothing is held or stamped ahead, no deadline");
    }

    static void testModeSwitch() {
        Model m = frame(true);
        m.virtualNowNs = 110900 * US;
        m.touch(DOWN, 0, 0, 0, 100000);
        m.touch(MOVE, 0, 1, 0, 110000);
        m.touch(MOVE, 0, 2, 0, 110500);
        m.touch(MOVE, 0, 3, 0, 110900); // held
        m.setTiming(MoveGate.CLASSIC, true, BACKDATE, GAP);
        List<Rec> r = m.snapshot();
        check(r.size() == 4 && r.get(3).kind.equals("MOVE") && r.get(3).x == 3, "switching to classic sends the held MOVE first: " + r);
        check(m.pendingDeadlineUs() == Long.MAX_VALUE, "nothing held after the switch");
        m.virtualNowNs = 200400 * US;
        m.touch(MOVE, 0, 4, 0, 200400);
        r = m.snapshot();
        check(r.size() == 5 && r.get(4).stamp == 200 * MS, "classic stamp is the ms clock: " + r);
        // and back: stamps continue after the classic one (200 ms): the next, 202 ms, is too far ahead of now - 5 ms
        m.setTiming(MoveGate.FRAME, true, BACKDATE, GAP);
        m.virtualNowNs = 200600 * US;
        m.touch(MOVE, 0, 5, 0, 200600);
        check(m.snapshot().size() == 5 && m.pendingDeadlineUs() == (200 * MS + BACKDATE) / US,
                "back in frame mode the next MOVE waits for the classic stamp + gap: deadline " + m.pendingDeadlineUs());
    }

    // ---- smooth mode (frame-aligned + key-press smoothing) -------------------------------------
    //
    // The pattern of the tests below (backdate 5 ms, gap 2 ms): DOWN of finger 0 at 100000 us, MOVE 1 at 110000 keeps
    // its own stamp (105000), MOVE 2 at 110500 is stamped ahead (107000: the lead is 2 ms), MOVE 3 at 110900 would be
    // stamped 109000, past the limit 107900: held, due at 112000. Then a key lands at 111000.

    static List<String> kinds(List<Rec> r) {
        List<String> k = new ArrayList<String>();
        for (Rec x : r) {
            k.add(x.kind + ":" + x.fingers);
        }
        return k;
    }

    static void testGateSmoothBasics() {
        MoveGate g = new MoveGate();
        g.configure(MoveGate.SMOOTH, true, BACKDATE, GAP);
        check(g.frame() && g.smooth(), "smooth mode is frame-aligned and smooth");
        g.configure(MoveGate.FRAME, true, BACKDATE, GAP);
        check(g.frame() && !g.smooth(), "frame mode is not smooth");
        g.configure(7, true, BACKDATE, GAP);
        check(!g.frame() && !g.smooth(), "an unknown mode is classic");
        g.configure(MoveGate.SMOOTH, true, BACKDATE, GAP);

        long play = 1000 * MS;
        check(g.settleNs(play) == 0, "nothing to wait for before the first stamp");
        long s1 = g.move(play, play);                    // play - 5 ms
        check(g.settleNs(play) == 0, "a stamp 5 ms behind real time is old enough: no wait: " + g.settleNs(play));
        long s2 = g.move(play + 500 * US, play + 500 * US); // stamped ahead: s1 + 2 ms
        check(s2 == s1 + GAP, "stamped ahead");
        long now = play + 500 * US;
        long w = g.settleNs(now);
        check(w == s2 + BACKDATE - now, "settle: until last + backdate: " + w);
        check(w > 0 && w <= GAP, "and at most the lead: " + w);
        check(g.settleNs(now + w) == 0, "no wait left after it");
        check(g.settleNs(now + w - 3 * US) == 0, "within 20 us of it: no wait (not worth a sleep)");
        check(g.settleNs(now + w - 100 * US) == 100 * US, "100 us before it: 100 us");
        // the cap: a stamp that is much further ahead (a gap far above the backdate) waits at most the lead
        MoveGate wide = new MoveGate();
        wide.configure(MoveGate.SMOOTH, true, BACKDATE, 100 * MS); // the lead is min(gap, backdate) = backdate
        wide.move(play, play);
        wide.move(play + MS, play + MS);                  // stamped 100 ms ahead? no: held (limit is 5 ms ahead)
        check(wide.settleNs(play + MS) <= BACKDATE, "never more than the lead (backdate here)");

        // the pointer event: the last stamp itself, not 1 us after
        long e = g.otherAtLast(now + w, now + w);
        check(e == s2, "the pointer event has the last stamp: " + (e - s2));
        long c = g.carry();
        check(c == s2 + US, "the carry is 1 us after it: " + (c - s2));
        // a camera that was still: the event keeps its own time
        MoveGate still = new MoveGate();
        still.configure(MoveGate.SMOOTH, true, BACKDATE, GAP);
        still.move(play, play);
        long later = play + 200 * MS;
        check(still.settleNs(later) == 0, "no wait for an old stamp");
        check(still.otherAtLast(later, later) == later - BACKDATE, "a still camera: the event gets its own stamp (play - backdate)");
        check(still.carry() == later - BACKDATE + US, "and the carry follows it");

        // a held MOVE stays a gap after the carry
        g = new MoveGate();
        g.configure(MoveGate.SMOOTH, true, BACKDATE, GAP);
        long a = g.move(play, play);
        long a2 = g.move(play + 500 * US, play + 500 * US);
        check(g.move(play + 900 * US, play + 900 * US) == MoveGate.NONE && g.holding(), "a MOVE is held");
        long ev = g.otherAtLast(play + 1100 * US, play + 1100 * US);
        long car = g.carry();
        check(ev == a2 && car == a2 + US, "event at the last stamp, carry 1 us after");
        check(g.holding(), "the held MOVE is still held (not sent early)");
        long due = g.due(g.deadlineUs());
        check(due == car + GAP, "and it comes out a gap after the carry: " + (due - car));
        check(g.deadlineUs() == MoveGate.NO_DEADLINE_US && !g.holding(), "nothing held after that");

        // classic and frame modes are not touched: other() still steps by 1 us
        g = new MoveGate();
        g.configure(MoveGate.FRAME, true, BACKDATE, GAP);
        long d = g.other(play, play);
        check(g.other(play, play) == d + US, "frame mode: other() steps 1 us");
    }

    /** DOWN of finger 0, 3 MOVEs as in the pattern above (the last one held), and what a key does at 111000 us. */
    static List<Ev> patternThenKey(int keyAction, long keyUs, int keyPointer, float keyX) {
        List<Ev> evs = new ArrayList<Ev>();
        evs.add(new Ev(100000, DOWN, 0, 0));
        evs.add(new Ev(110000, MOVE, 0, 1));
        evs.add(new Ev(110500, MOVE, 0, 2));
        evs.add(new Ev(110900, MOVE, 0, 3));   // held
        evs.add(new Ev(keyUs, keyAction, keyPointer, keyX));
        return evs;
    }

    static void testSmoothKeyDown() {
        Model m = smooth(true);
        List<Ev> evs = patternThenKey(DOWN, 111000, 1, 50);
        evs.add(new Ev(112500, MOVE, 0, 4));
        evs.add(new Ev(114500, MOVE, 0, 5));
        evs.add(new Ev(130000, UP, 1, 51));
        evs.add(new Ev(131000, UP, 0, 6));
        simulate(m, evs, 0);
        List<Rec> r = m.snapshot();
        String order = kinds(r).toString();
        check(order.startsWith("[DOWN:1, MOVE:1, MOVE:1, POINTER_DOWN:3, CARRY:3, MOVE:3, ") && order.endsWith("POINTER_UP:3, CARRY:1, UP:1]"),
                "key down: DOWN, MOVE, MOVE, POINTER_DOWN, CARRY, then the held MOVE and what follows: " + kinds(r));
        if (r.size() >= 7) {
            Rec m2 = r.get(2), kd = r.get(3), car = r.get(4), held = r.get(5);
            check(m2.x == 2 && kd.x == 2 && car.x == 2, "the key lands with the camera where it was last sent (not at the held MOVE's 3): "
                    + m2.x + " " + kd.x + " " + car.x);
            check(kd.stamp == m2.stamp && car.stamp == m2.stamp + US, "the event has the last stamp, the carry 1 us more: "
                    + (kd.stamp - m2.stamp) + " " + (car.stamp - m2.stamp));
            check(kd.real >= kd.stamp + BACKDATE && kd.real - kd.play <= GAP + 20 * US,
                    "it waited until its stamp was 5 ms old, and at most the lead (2 ms) past its time: " + (kd.real - kd.play) + " ns");
            check(held.x == 3 && held.fingers == 3 && held.stamp == car.stamp + GAP,
                    "the held MOVE (the newest positions, MOVE 3's) goes out a gap after the carry: " + held);
            check(m.waits == 1 && m.maxWaitNs <= GAP, "one wait of at most 2 ms: " + m.waits + " " + m.maxWaitNs);
        }
        verifySmooth("key down", r, GAP + 20 * US);

        // the same with the key finger's DOWN before the held MOVE exists: nothing to hold, the wait is shorter
        m = smooth(true);
        evs = new ArrayList<Ev>();
        evs.add(new Ev(100000, DOWN, 0, 0));
        evs.add(new Ev(110000, MOVE, 0, 1));
        evs.add(new Ev(110500, MOVE, 0, 2));
        evs.add(new Ev(110600, DOWN, 1, 50));
        evs.add(new Ev(130000, UP, 1, 51));
        evs.add(new Ev(131000, UP, 0, 3));
        simulate(m, evs, 0);
        r = m.snapshot();
        check(kinds(r).toString().equals("[DOWN:1, MOVE:1, MOVE:1, POINTER_DOWN:3, CARRY:3, POINTER_UP:3, CARRY:1, UP:1]"),
                "key down, nothing held: " + kinds(r));
        verifySmooth("key down, nothing held", r, GAP + 20 * US);
    }

    static void testSmoothKeyUp() {
        Model m = smooth(true);
        List<Ev> evs = new ArrayList<Ev>();
        evs.add(new Ev(100000, DOWN, 0, 0));
        evs.add(new Ev(100100, DOWN, 1, 50));
        evs.add(new Ev(110000, MOVE, 0, 1));
        evs.add(new Ev(110500, MOVE, 0, 2));
        evs.add(new Ev(110900, MOVE, 0, 3));   // held
        evs.add(new Ev(111000, UP, 1, 52));
        evs.add(new Ev(125000, MOVE, 0, 4));
        evs.add(new Ev(130000, UP, 0, 5));
        simulate(m, evs, 0);
        List<Rec> r = m.snapshot();
        check(kinds(r).toString().equals("[DOWN:1, POINTER_DOWN:3, CARRY:3, MOVE:3, MOVE:3, POINTER_UP:3, CARRY:1, MOVE:1, MOVE:1, UP:1]"),
                "key up: POINTER_UP, then the CARRY of the finger that remains: " + kinds(r));
        if (r.size() == 10) {
            Rec m2 = r.get(4), ku = r.get(5), car = r.get(6), held = r.get(7);
            check(ku.stamp == m2.stamp && car.stamp == m2.stamp + US && car.fingers == 1,
                    "the UP at the last stamp, the carry 1 us after, with the one finger that is left");
            check(car.x == 2 && held.x == 3 && held.stamp == car.stamp + GAP, "the carry is where the last MOVE was, the held MOVE follows a gap later");
            check(ku.x == 2, "the lifted finger's event has the camera as last sent");
        }
        verifySmooth("key up", r, GAP + 20 * US);
    }

    static void testSmoothWithoutWaitOrFinger() {
        // the lead is not in use (a MOVE 20 ms ago): no wait, the key gets its own stamp
        Model m = smooth(true);
        List<Ev> evs = new ArrayList<Ev>();
        evs.add(new Ev(100000, DOWN, 0, 0));
        evs.add(new Ev(110000, MOVE, 0, 1));
        evs.add(new Ev(130000, DOWN, 1, 50));
        simulate(m, evs, 0);
        List<Rec> r = m.snapshot();
        check(kinds(r).toString().equals("[DOWN:1, MOVE:1, POINTER_DOWN:3, CARRY:3]"), "a still camera: " + kinds(r));
        check(m.waits == 0, "no wait");
        check(r.get(2).stamp == 125000 * US && r.get(3).stamp == 125000 * US + US, "own stamp (play - backdate), carry 1 us later: " + r.get(2));
        check(r.get(2).real == 130000 * US, "injected at its time");

        // the first finger is a DOWN, not smoothed: no carry, and a UP of the last finger neither
        m = smooth(true);
        evs = new ArrayList<Ev>();
        evs.add(new Ev(100000, DOWN, 0, 0));
        evs.add(new Ev(100500, MOVE, 0, 1));
        evs.add(new Ev(101000, UP, 0, 2));
        simulate(m, evs, 0);
        r = m.snapshot();
        check(kinds(r).toString().equals("[DOWN:1, MOVE:1, UP:1]"), "one finger: no smoothing: " + kinds(r));
        check(r.get(2).stamp > r.get(1).stamp, "and the UP is stamped 1 us after the held MOVE like in frame mode");
        check(m.waits == 0, "no wait for one finger");

        // a second DOWN right after the first key's wait does not wait again
        m = smooth(true);
        evs = patternThenKey(DOWN, 111000, 1, 50);
        evs.add(new Ev(111100, DOWN, 2, 60));
        simulate(m, evs, 0);
        r = m.snapshot();
        check(m.waits == 1, "two keys at once: only the first waits (" + m.waits + ")");
        check(kinds(r).contains("POINTER_DOWN:7") , "both keys landed: " + kinds(r));
        verifySmooth("two keys", r, 2 * GAP + 40 * US);

        // frame mode is as before: no carry, the held MOVE goes first
        m = frame(true);
        simulate(m, patternThenKey(DOWN, 111000, 1, 50), 0);
        check(kinds(m.snapshot()).toString().equals("[DOWN:1, MOVE:1, MOVE:1, MOVE:1, POINTER_DOWN:3]"), "frame mode unchanged: " + kinds(m.snapshot()));
    }

    static void testSmoothReleaseAll() {
        Model m = smooth(true);
        m.virtualNowNs = 200000 * US;
        m.touch(DOWN, 0, 0, 0, 199000);
        m.touch(MOVE, 0, 1, 0, 199500);
        m.touch(DOWN, 1, 5, 0, 199600);
        m.touch(DOWN, 2, 6, 0, 199700);
        int before = m.snapshot().size();
        long clock = m.virtualNowNs;
        m.releaseAll();
        List<Rec> r = m.snapshot();
        check(m.virtualNowNs == clock, "releaseAll does not wait");
        List<String> k = kinds(r).subList(before, r.size());
        check(k.toString().equals("[POINTER_UP:7, POINTER_UP:3, UP:1]"), "releaseAll lifts last to first, no carries: " + k);
        boolean increasing = true;
        for (int i = 1; i < r.size(); i++) {
            increasing &= r.get(i).stamp >= r.get(i - 1).stamp;
        }
        check(increasing, "releaseAll in smooth mode: stamps do not go back");
    }

    /**
     * What smooth mode promises, for a camera stream (finger 0, x grows) with keys landing and lifting.
     * Stamps never go back; they are not ahead of real time - backdate + lead, a pointer event not even
     * ahead of real time - backdate; every pointer event has the stamp of the event before it (the last MOVE) or its own
     * time, and a landing / lifting is followed by a CARRY 1 us later with the same positions; a MOVE that follows
     * is a gap after the carry; the camera never goes back; a pointer event is injected within `maxLateNs` of its time.
     */
    static void verifySmooth(String name, List<Rec> recs, long maxLateNs) {
        long lastStamp = Long.MIN_VALUE;
        float lastX = -1;
        Rec prev = null;
        for (int i = 0; i < recs.size(); i++) {
            Rec r = recs.get(i);
            if (r.stamp < lastStamp) {
                check(false, name + ": stamp goes back at " + i + ": " + prev + " then " + r);
            }
            boolean pointer = r.kind.startsWith("POINTER") || r.kind.equals("DOWN") || r.kind.equals("UP");
            if (r.stamp > r.real - BACKDATE + (pointer ? 20 * US : GAP)) {
                check(false, name + ": stamp past " + (pointer ? "now - backdate" : "the lead") + " at " + i + ": " + r);
            }
            if (r.stamp > r.real) {
                check(false, name + ": stamp ahead of real time at " + i + ": " + r);
            }
            if (r.x < lastX) {
                check(false, name + ": position went back at " + i + ": " + r);
            }
            lastX = r.x;
            if (prev != null && r.kind.equals("CARRY")) {
                if (r.stamp != prev.stamp + US || r.x != prev.x || !(prev.kind.startsWith("POINTER"))) {
                    check(false, name + ": a carry is 1 us after the pointer event, at its positions: " + prev + " then " + r);
                }
            }
            if (prev != null && r.kind.equals("MOVE") && r.stamp - prev.stamp < GAP && !prev.kind.equals("DOWN")) {
                check(false, name + ": MOVE only " + (r.stamp - prev.stamp) + " ns after " + prev + ": " + r);
            }
            if (prev != null && r.kind.startsWith("POINTER") && r.stamp != prev.stamp && r.stamp != r.play - BACKDATE
                    && r.stamp != Math.min(r.play, r.real) - BACKDATE) {
                // the event has the last stamp (equal to the event before), or its own time
                check(false, name + ": a pointer event has the last stamp or its own: " + prev + " then " + r);
            }
            if (pointer && r.real - r.play > maxLateNs) {
                check(false, name + ": a pointer event " + (r.real - r.play) + " ns late: " + r);
            }
            lastStamp = r.stamp;
            prev = r;
        }
    }

    /** A camera stream (period, jitter) with a key landing and lifting now and then. Key stamps are from the same generator. */
    static List<Ev> cameraWithKeys(int movesN, long periodUs, int jitterUs, long seed) {
        Random rnd = new Random(seed);
        List<Ev> evs = new ArrayList<Ev>();
        long start = 1000000;
        evs.add(new Ev(start, DOWN, 0, 0));
        long p = start;
        long nextKey = start + 20000 + rnd.nextInt(40000);
        long keyUp = -1;
        for (int k = 1; k <= movesN; k++) {
            p = start + 10000 + k * periodUs + (jitterUs == 0 ? 0 : rnd.nextInt(2 * jitterUs + 1) - jitterUs);
            if (keyUp >= 0 && keyUp <= p) {
                evs.add(new Ev(keyUp, UP, 1, 500));
                keyUp = -1;
            }
            if (keyUp < 0 && nextKey <= p) {
                evs.add(new Ev(nextKey, DOWN, 1, 500));
                keyUp = nextKey + 30000 + rnd.nextInt(60000);
                nextKey = keyUp + 20000 + rnd.nextInt(80000);
            }
            evs.add(new Ev(p, MOVE, 0, k));
        }
        if (keyUp >= 0) {
            evs.add(new Ev(Math.max(p + 1000, keyUp), UP, 1, 500));
            p = Math.max(p + 1000, keyUp);
        }
        evs.add(new Ev(p + 20000, UP, 0, movesN));
        return evs;
    }

    static void testSmoothStreams() {
        long[][] cases = {{2000, 150}, {2000, 0}, {2300, 150}, {1667, 0}, {1500, 400}, {1000, 300}, {3000, 800}};
        long lateUs = 0;
        for (long[] c : cases) {
            for (int late = 0; late < 2; late++) {
                Model m = smooth(true);
                List<Ev> evs = cameraWithKeys(1500, c[0], (int) c[1], 7 + c[0]);
                simulate(m, evs, late == 0 ? 0 : 300);
                List<Rec> r = m.snapshot();
                String name = "smooth stream period " + c[0] + " us jitter " + c[1] + (late == 0 ? "" : ", thread 0.3 ms late");
                verifySmooth(name, r, GAP + 20 * US + (late == 0 ? 0 : 2 * GAP + 300 * US));
                int keys = 0;
                int carries = 0;
                for (Rec x : r) {
                    keys += x.kind.startsWith("POINTER") ? 1 : 0;
                    carries += x.kind.equals("CARRY") ? 1 : 0;
                }
                check(keys >= 10, name + ": the stream has key events (" + keys + ")");
                check(carries == keys, name + ": a carry for every pointer event (" + carries + " for " + keys + ")");
                Rec lastMove = null;
                for (Rec x : r) {
                    if (x.kind.equals("MOVE")) {
                        lastMove = x;
                    }
                }
                check(lastMove != null && lastMove.x >= 1450, name + ": the camera positions get through up to the end: " + lastMove);
                check(m.maxWaitNs <= GAP && (c[0] >= 2300 || m.waits >= 1), name + ": waits happen when the lead is in use, and none is longer than the lead ("
                        + m.waits + ", " + m.maxWaitNs + ")");
                if (VERBOSE) {
                    System.out.println(name + ": " + keys + " pointer events, " + m.waits + " waited, longest " + m.maxWaitNs / 1000 + " us, "
                            + m.gate.aheadMoves + " ahead, " + m.gate.heldMoves + " held");
                }
            }
        }
    }

    static void testSmoothMillisecondStamps() {
        Model m = new Model(MoveGate.SMOOTH, false, BACKDATE, GAP);
        simulate(m, cameraWithKeys(800, 2000, 150, 3), 0);
        List<Rec> r = m.snapshot();
        boolean whole = true;
        boolean ordered = true;
        for (int i = 0; i < r.size(); i++) {
            whole &= r.get(i).stamp % MS == 0;
            ordered &= i == 0 || r.get(i).stamp >= r.get(i - 1).stamp;
        }
        check(whole, "ms stamps: whole milliseconds, carry and pointer events included");
        check(ordered, "ms stamps: no stamp goes back");
        int keys = 0;
        for (Rec x : r) {
            keys += x.kind.startsWith("POINTER") ? 1 : 0;
        }
        check(keys >= 6, "ms stamps: key events came through (" + keys + ")");
    }

    // ---- TouchPacer with the real clock and threads ---------------------------------------------
    //
    // The events come with made-up PC timestamps (submitAt), so their play times, and with them every stamp
    // and every decision of the gate, are the same on a busy machine. Only when the pacer thread gets to
    // run depends on the scheduler (a late thread has more room to stamp ahead, so it holds less), and the
    // checks do not depend on that.

    static final long WAIT_MS = 15000;

    interface Cond {
        boolean ok();
    }

    static boolean waitFor(Cond c, long ms) throws InterruptedException {
        long end = System.nanoTime() + ms * MS;
        while (System.nanoTime() < end) {
            if (c.ok()) {
                return true;
            }
            Thread.sleep(1);
        }
        return c.ok();
    }

    /** The PC clock reads 0 leadUs from now; an event made at pcUs arrives at once, and plays 2 ms after that. */
    static long pcOrigin(long leadUs) {
        return TouchPacer.nowUs() + leadUs;
    }

    static void submit(TouchPacer pacer, long origin, int action, int pointer, float x, long pcUs) {
        pacer.submitAt(action, pointer, x, 0, pcUs, origin + pcUs);
    }

    static boolean lastIs(Model m, String kind, float x) {
        List<Rec> r = m.snapshot();
        return !r.isEmpty() && r.get(r.size() - 1).kind.equals(kind) && r.get(r.size() - 1).x == x;
    }

    static void testPacerPassesPlayTime() throws Exception {
        final List<long[]> seen = Collections.synchronizedList(new ArrayList<long[]>());
        TouchPacer pacer = new TouchPacer(new TouchPacer.Sink() {
            public void touch(int action, int pointer, float x, float y, long playUs) {
                seen.add(new long[] {action, pointer, playUs});
            }

            public long pendingDeadlineUs() {
                return Long.MAX_VALUE;
            }

            public void flushDue(long nowUs) {
                seen.add(new long[] {-1, -1, nowUs});
            }
        });
        long now = TouchPacer.nowUs() + 3000;
        pacer.submitAt(DOWN, 4, 0, 0, 1000, now);
        pacer.submitAt(MOVE, 4, 0, 0, 3000, now + 2000); // the PC made it 2 ms later, it arrived 2 ms later
        check(waitFor(new Cond() {
            public boolean ok() {
                return seen.size() >= 2;
            }
        }, WAIT_MS), "pacer plays its events");
        Thread.sleep(20);
        check(seen.size() == 2, "and calls flushDue only when a deadline says so: " + seen.size() + " calls");
        if (seen.size() == 2) {
            long base = TouchPacer.BASE_DELAY_US;
            check(seen.get(0)[0] == DOWN && seen.get(0)[1] == 4 && seen.get(0)[2] == now + base,
                    "play time of the first event: " + seen.get(0)[2] + " want " + (now + base));
            check(seen.get(1)[0] == MOVE && seen.get(1)[2] == seen.get(0)[2] + 2000, "the PC rhythm is kept in the play times");
        }
        pacer.stop();
    }

    static void testPacerLongPause() throws Exception {
        // The PC stamps are microseconds modulo 2^32 (71.6 minutes). Until v25.5 a pause longer than 35.8 minutes was
        // read backwards by the signed 32-bit difference and every later touch was late, played the moment it arrived
        // (the tester's log, 2026-11-19: 47 minutes in WhatsApp, then 100% late touches for the rest of the session).
        TouchPacer pacer = new TouchPacer(new TouchPacer.Sink() {
            public void touch(int action, int pointer, float x, float y, long playUs) {
            }

            public long pendingDeadlineUs() {
                return Long.MAX_VALUE;
            }

            public void flushDue(long nowUs) {
            }
        });
        final long minute = 60000000L;
        long pc = 0xFFFFFFFFL - 5000000L; // 5 s before the PC stamp wraps
        long phone = TouchPacer.nowUs();
        long[][] pauses = { // {PC pause, phone pause}, microseconds
            {10 * minute, 10 * minute},
            {47 * minute, 47 * minute}, // the tester's pause
            {80 * minute, 80 * minute}, // longer than a whole wrap
            {47 * minute, 5 * minute}, // the phone slept through most of it (its clock stops)
            {3000000L, 3000000L},
        };
        for (int round = 0; round <= pauses.length; round++) {
            String name = "start";
            if (round > 0) {
                pc += pauses[round - 1][0];
                phone += pauses[round - 1][1];
                name = "after a pause of " + pauses[round - 1][0] / 1000000 + " s (phone " + pauses[round - 1][1] / 1000000 + " s)";
            }
            for (int k = 0; k < 50; k++) {
                pc += 2000;
                phone += 2000;
                // 1 ms over USB, every tenth touch 2.5 ms (within the 2 ms delay)
                pacer.submitAt(k == 0 ? DOWN : MOVE, 0, k, 0, pc & 0xFFFFFFFFL, phone + (k % 10 == 9 ? 2500 : 1000));
            }
            long[] s = pacer.takeStats();
            check(s[2] == 0, "pacer, " + name + ": no touch is late (" + s[2] + " of " + s[3] + ")");
            check(s[0] == TouchPacer.BASE_DELAY_US, "pacer, " + name + ": the delay stays at its base (" + s[0] + " us)");
            long want = new long[] {0, 0, 1, 2, 3, 3}[round]; // only the pauses the 32-bit difference gets wrong start over
            check(pacer.resyncs == want, "pacer, " + name + ": " + pacer.resyncs + " clock resyncs, want " + want);
        }
        pacer.stop();
    }

    static void testPacerStream() throws Exception {
        // a DOWN, 400 MOVEs at 500 Hz +- 0.15 ms, an UP 20 ms later: MOVEs closer than the gap are stamped ahead
        final Model m = frame(true);
        TouchPacer pacer = new TouchPacer(m);
        int movesN = 400;
        Random rnd = new Random(7);
        long origin = pcOrigin(30000);
        submit(pacer, origin, DOWN, 0, 0, 0);
        long pc = 0;
        for (int k = 1; k <= movesN; k++) {
            pc = 10000 + k * 2000L + rnd.nextInt(301) - 150;
            submit(pacer, origin, MOVE, 0, k, pc);
        }
        submit(pacer, origin, UP, 0, movesN, pc + 20000);
        check(waitFor(new Cond() {
            public boolean ok() {
                return lastIs(m, "UP", 400);
            }
        }, WAIT_MS), "pacer: the stream plays to its UP");
        pacer.stop();
        verifyStream("pacer 500 Hz", m.snapshot(), movesN, true, 1000 * MS, BACKDATE, GAP, 0.9);
        check(m.gate.aheadMoves > 50 && m.gate.heldMoves <= 20, "pacer 500 Hz: MOVEs are stamped ahead, almost none is held ("
                + m.gate.aheadMoves + " ahead, " + m.gate.heldMoves + " held)");
    }

    static void testPacerWakesForHeldMove() throws Exception {
        // gap 150 ms: MOVE 1 is stamped DOWN + 150 ms, 145 ms ahead of what the lead allows, so it is held, and
        // nothing else is sent. If the test thread is so late that the lead allows it after all, try again.
        for (int attempt = 0; attempt < 5; attempt++) {
            final Model m = new Model(MoveGate.FRAME, true, BACKDATE, 150 * MS);
            TouchPacer pacer = new TouchPacer(m);
            long origin = pcOrigin(30000);
            submit(pacer, origin, DOWN, 0, 0, 0);
            submit(pacer, origin, MOVE, 0, 1, 1000);
            submit(pacer, origin, MOVE, 0, 2, 1500);
            check(waitFor(new Cond() {
                public boolean ok() {
                    return m.snapshot().size() >= 2;
                }
            }, WAIT_MS), "pacer wakes by itself for the held MOVE");
            Thread.sleep(50);
            List<Rec> r = m.snapshot();
            boolean held = r.size() == 2 && r.get(1).x == 2;
            if (held) {
                Rec mv = r.get(1);
                check(mv.kind.equals("MOVE"), "the held MOVE: " + mv);
                check(mv.stamp == r.get(0).stamp + 150 * MS, "stamped DOWN + gap");
                check(mv.real >= mv.stamp + BACKDATE - Math.min(150 * MS, BACKDATE), "and not before its stamp is within the lead");
                check(mv.stamp <= mv.real, "and not ahead of real time");
            }
            pacer.stop();
            if (held) {
                return;
            }
        }
        check(false, "the pacer flushes a held MOVE (5 tries): the MOVEs went out at once");
    }

    static void testPacerEventsBeforeFlush() throws Exception {
        // gap 100 ms, backdate 5 ms. MOVE 1 keeps its own stamp, MOVE 2 would be stamped 100 ms later: held, due
        // 95 ms later. The pacer thread then stalls for 120 ms, past the deadline, with MOVE 3 (scheduled before
        // the deadline) and MOVE 4 (after it) waiting. MOVE 3 is played first and takes MOVE 2's place with its
        // stamp; MOVE 4 follows. MOVE 2 itself is never injected alone.
        final Model m = new Model(MoveGate.FRAME, true, BACKDATE, 100 * MS);
        TouchPacer pacer = new TouchPacer(m);
        m.inTouch = new Model.Hook() {
            @Override
            void after(int action, float x) {
                if (x == 2) { // MOVE 2 is held; the thread stays inside the sink
                    try {
                        Thread.sleep(120);
                    } catch (InterruptedException ignored) {
                        // test over
                    }
                }
            }
        };
        long origin = pcOrigin(30000);
        submit(pacer, origin, DOWN, 0, 0, 0);
        submit(pacer, origin, MOVE, 0, 1, 100000);
        submit(pacer, origin, MOVE, 0, 2, 100500);
        submit(pacer, origin, MOVE, 0, 3, 110000);
        submit(pacer, origin, MOVE, 0, 4, 200000);
        check(waitFor(new Cond() {
            public boolean ok() {
                return lastIs(m, "MOVE", 4);
            }
        }, WAIT_MS), "pacer: the last MOVE is injected");
        Thread.sleep(30);
        List<Rec> r = m.snapshot();
        StringBuilder xs = new StringBuilder();
        for (Rec x : r) {
            xs.append((int) x.x).append(' ');
        }
        check(xs.toString().equals("0 1 3 4 "), "pacer: what is due before the flush goes first (positions " + xs + ")");
        if (r.size() == 4) {
            check(r.get(2).stamp == r.get(1).stamp + 100 * MS && r.get(3).stamp == r.get(1).stamp + 200 * MS,
                    "pacer: the stamps are a gap apart: " + r);
        }
        pacer.stop();
    }

    static void testPacerClearDropsHeldMove() throws Exception {
        // clear() + releaseAll(), as the server does them, leave nothing behind: not the queued events, not
        // the held MOVE that would have come due later. The test thread has to be quicker than the events'
        // 200 ms lead and the gate's 400 ms; on a machine so busy that it is not, the trial is done again.
        for (int attempt = 0; attempt < 5; attempt++) {
            final Model m = new Model(MoveGate.FRAME, true, BACKDATE, 400 * MS);
            TouchPacer pacer = new TouchPacer(m);
            long origin = pcOrigin(30000);
            submit(pacer, origin, DOWN, 0, 0, 0);
            submit(pacer, origin, MOVE, 0, 1, 1000);
            check(waitFor(new Cond() {
                public boolean ok() {
                    return m.pendingDeadlineUs() != Long.MAX_VALUE;
                }
            }, WAIT_MS), "pacer: a MOVE 1 ms after the DOWN is held");
            submit(pacer, origin, MOVE, 0, 2, 200000); // still in the pacer's queue when clear() comes
            submit(pacer, origin, MOVE, 0, 3, 201000);
            pacer.clear();
            m.releaseAll();
            List<Rec> r = m.snapshot();
            boolean clean = r.size() == 2 && r.get(1).kind.equals("UP") && r.get(1).x == 1;
            if (clean) {
                check(m.pendingDeadlineUs() == Long.MAX_VALUE, "no deadline left");
                Thread.sleep(500); // past the old deadline, and past the queued events
                check(m.snapshot().size() == 2, "nothing is injected after clear() and releaseAll(): " + m.snapshot());
            }
            pacer.stop();
            if (clean) {
                return;
            }
        }
        check(false, "releaseAll lifts the finger where it was, without the held MOVE (5 tries)");
    }

    static void testPacerClearWaitsForInFlightTouch() throws Exception {
        final Model m = frame(true);
        final TouchPacer pacer = new TouchPacer(m);
        final AtomicBoolean entered = new AtomicBoolean();
        final AtomicBoolean cleared = new AtomicBoolean();
        final CountDownLatch release = new CountDownLatch(1);
        m.inTouch = new Model.Hook() {
            @Override
            void before(int action, float x) {
                entered.set(true);
                try {
                    release.await(WAIT_MS, TimeUnit.MILLISECONDS); // the pacer thread stays inside the sink
                } catch (InterruptedException ignored) {
                    // test over
                }
            }
        };
        long origin = pcOrigin(0);
        submit(pacer, origin, DOWN, 0, 0, 0);
        submit(pacer, origin, MOVE, 0, 1, 500);
        submit(pacer, origin, MOVE, 0, 2, 1000);
        check(waitFor(new Cond() {
            public boolean ok() {
                return entered.get();
            }
        }, WAIT_MS), "the pacer thread enters the sink");
        Thread clearer = new Thread(new Runnable() {
            public void run() {
                pacer.clear();
                cleared.set(true);
            }
        });
        clearer.start();
        Thread.sleep(150);
        check(!cleared.get(), "clear() waits for the touch that is being injected");
        m.inTouch = null;
        release.countDown();
        clearer.join(WAIT_MS);
        check(cleared.get(), "clear() returns once that touch is done");
        check(!m.snapshot().isEmpty() && m.snapshot().get(0).kind.equals("DOWN"), "that touch landed: " + m.snapshot());
        m.releaseAll();
        int n = m.snapshot().size();
        Thread.sleep(100);
        check(m.snapshot().size() == n, "nothing plays after clear() and releaseAll(): " + m.snapshot());
        pacer.stop();
    }

    static void testPacerClearStress() throws Exception {
        Random rnd = new Random(3);
        for (int round = 0; round < 40; round++) {
            Model m = frame(true);
            TouchPacer pacer = new TouchPacer(m);
            long origin = pcOrigin(2000);
            submit(pacer, origin, DOWN, 0, 0, 0);
            int events = 4 + rnd.nextInt(8);
            for (int k = 1; k <= events; k++) {
                submit(pacer, origin, MOVE, 0, k, k * 700L);
            }
            Thread.sleep(rnd.nextInt(10)); // clear() lands anywhere from before the DOWN to after the last MOVE
            pacer.clear();
            m.releaseAll();
            int n = m.snapshot().size();
            Thread.sleep(25);
            check(m.snapshot().size() == n, "round " + round + ": nothing after clear() + releaseAll(): " + m.snapshot());
            check(m.pendingDeadlineUs() == Long.MAX_VALUE, "round " + round + ": no deadline left");
            List<Rec> r = m.snapshot();
            check(r.isEmpty() || r.get(r.size() - 1).kind.equals("UP"), "round " + round + ": the finger is up");
            pacer.stop();
        }
    }

    static void testPacerSmoothStream() throws Exception {
        // the camera stream with keys through the real TouchPacer thread and the real clock: the gate's promises hold,
        // and no key waits longer than the lead (plus what the machine's scheduler adds)
        final Model m = smooth(true);
        TouchPacer pacer = new TouchPacer(m);
        List<Ev> evs = cameraWithKeys(500, 2000, 150, 5);
        long origin = pcOrigin(30000);
        for (Ev e : evs) {
            submit(pacer, origin, e.action, e.pointer, e.x, e.playUs - 1000000);
        }
        final float lastX = 500;
        check(waitFor(new Cond() {
            public boolean ok() {
                return lastIs(m, "UP", lastX);
            }
        }, WAIT_MS), "pacer: the smooth stream plays to its UP");
        pacer.stop();
        List<Rec> r = m.snapshot();
        verifySmooth("pacer smooth stream", r, 1000 * MS);
        int keys = 0;
        for (Rec x : r) {
            keys += x.kind.startsWith("POINTER") ? 1 : 0;
        }
        check(keys >= 6 && m.waits >= 1, "pacer smooth stream: keys came through and some waited (" + keys + ", " + m.waits + ")");
    }
}

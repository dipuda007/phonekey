package com.phonekey.server;

import android.os.IBinder;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.MotionEvent;

import java.io.IOException;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.util.concurrent.locks.LockSupport;

/**
 * Injects multi-touch and key events through the hidden InputManager API.
 *
 * Processes started with `adb shell app_process` run as the shell user, which holds
 * INJECT_EVENTS, so no root is needed. Each pointer slot (0..9) is one virtual finger;
 * every MotionEvent carries all fingers that are currently down, as Android requires.
 *
 * Touch timing is classic until the PC asks otherwise: every event is stamped with the millisecond
 * clock at injection. In frame-aligned mode MoveGate stamps them with their scheduled time minus a
 * backdate, in nanoseconds when this Android allows it (NanoEvents), and may hold a MOVE back for a moment.
 * Smooth mode also smooths the DOWN / UP of a finger while another is down: it waits up to 2 ms, stamps the event
 * like the last MOVE and repeats the positions right after it (MoveGate explains why).
 */
final class Injector {
    static final int MAX_POINTERS = 10;
    static final int ACTION_DOWN = 0;
    static final int ACTION_MOVE = 1;
    static final int ACTION_UP = 2;

    private static final int INJECT_MODE_ASYNC = 0;

    private final Object target;
    private final Method injectMethod;
    /**
     * v28: the arguments of the touch path's injectInputEvent call, reused (callers hold the lock): Method.invoke with
     * varargs made a new Object[2] for every event, ~1000 a second with the flush. Same call, same order.
     */
    private final Object[] injectArgs = {null, INJECT_MODE_ASYNC};
    // v28: what the binder call into system_server costs (touch path), for the log and the research note
    long injectCalls;
    long injectNs;
    long injectMaxNs;
    long injectOver1ms;

    private final boolean[] active = new boolean[MAX_POINTERS];
    private final MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[MAX_POINTERS];
    private final MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[MAX_POINTERS];
    private final MotionEvent.PointerProperties[] outProps = new MotionEvent.PointerProperties[MAX_POINTERS];
    private final MotionEvent.PointerCoords[] outCoords = new MotionEvent.PointerCoords[MAX_POINTERS];
    private final MotionEvent.PointerCoords[] sentCoords = new MotionEvent.PointerCoords[MAX_POINTERS]; // as last sent
    private long downNs; // stamp of the first DOWN of the gesture that is going on

    private final MoveGate gate = new MoveGate();
    private NanoEvents nano;     // null: events can only be stamped in milliseconds
    private String nanoWhy = ""; // why not
    private boolean clockOk = true;
    private String timingLogged;
    private boolean nanoFailureReported;
    private long smoothEvents;      // statistics of smooth mode: DOWN / UP smoothed,
    private long smoothWaits;       //   of them waited,
    private long smoothWaitNs;      //   the time they waited in all,
    private long smoothMaxWaitNs;   //   and the longest wait

    // Delivery options (tune): see the method.
    static final int TUNE_UNBATCH = 1;
    private int unbatch;      // 0 off; else the tool type the MOVEs alternate with (code + 1 offset: 1 = UNKNOWN, 3 = STYLUS)
    private boolean flip;     // the next MOVE carries the alternate tool type
    private final MotionEvent.PointerProperties[] altProps = new MotionEvent.PointerProperties[MAX_POINTERS];

    static final int TUNE_FLUSH = 2;
    private int flushMode;    // 0 off; 1: a zero ACTION_SCROLL after every MOVE hands the MOVE over at once
    private final MotionEvent.PointerProperties[] oneProp = new MotionEvent.PointerProperties[1];
    private final MotionEvent.PointerCoords[] oneCoord = new MotionEvent.PointerCoords[1];
    long flushes;

    // Even turns (EvenFilter): key 4 = microseconds between the parts (0 off), key 5 = number of parts (0: 2).
    static final int TUNE_EVEN = 4;
    static final int TUNE_EVEN_TAPS = 5;
    private static final long EVEN_MIN_STEP_US = 2000; // a follow-up comes at least this long after the last MOVE
    private final EvenFilter even = new EvenFilter();
    private int evenTaps = 2;
    private long evenDeadlineUs = EvenFilter.NONE; // when the filtered positions next change on their own
    private long lastMoveUs = Long.MIN_VALUE / 2;  // play time of the last MOVE sent (input or follow-up)
    private final float[] tmp = new float[2];
    long evenFollowUps;

    private volatile String pendingError;
    private boolean errorReported;

    // v27 touch engine (TUNE_ENGINE): 0 injection (classic), 1 the virtual touchscreen (UhidTouch)
    static final int TUNE_ENGINE = 6;
    private VirtualTouch uhid;         // null: fingers are injected (UinputTouch or UhidTouch otherwise)
    private int uhidDevice = -1;       // Android's input device id of the virtual touchscreen
    private final boolean[] uTip = new boolean[MAX_POINTERS];
    private final int[] uRx = new int[MAX_POINTERS];
    private final int[] uRy = new int[MAX_POINTERS];
    private final int[] uIds = new int[MAX_POINTERS];
    private final int[] uRaw = new int[2];
    private int dispW = 1080;
    private int dispH = 2400;
    private int dispRot;

    /**
     * What the self-check needs from the overlay: a window that takes one touch (CursorOverlay.probe*). await, expect
     * and foreign come from RecheckGate.Probe (the test touch itself, RecheckGate.testTouch).
     */
    interface ProbeHost extends RecheckGate.Probe {
        /** Shows the check window as this window type over the whole screen; true once it is laid out. */
        boolean show(int type, long timeoutMs);

        /** Why the last show() returned false. */
        String error();

        /** Parks the window: off screen, not touchable. */
        void hide();

        /** The window's title, to find it in dumpsys. */
        String title();
    }

    /**
     * Window types for the check window, tried in this order (the one that passed last goes first): TYPE_SCREENSHOT,
     * TYPE_VOLUME_OVERLAY, TYPE_SYSTEM_DIALOG, then TYPE_SYSTEM_ERROR and TYPE_APPLICATION_OVERLAY. The last two are
     * "system alert" types: Android ties them to the SYSTEM_ALERT_WINDOW app-op of the shell and hides them where that
     * op is not allowed (on the tester's HyperOS phone the SYSTEM_ERROR window got no touches at all, while on an
     * Android 9 test device it caught one exactly). The first three are not alert types; the shell may add all five
     * (INTERNAL_SYSTEM_WINDOW). A type only counts once the input dispatcher lists its window as the one a touch at the
     * test point would hit (InputWindows): no test touch is sent before that.
     */
    static final int[] CHECK_TYPES = {2036, 2020, 2008, 2010, 2038};
    /** How long the dispatcher may take to list a new check window as touchable. */
    private static final long PREFLIGHT_MS = 1200;
    /** Remembers the check window type that passed, across server starts (an ordering hint only, always re-checked). */
    private static final String CHECK_TYPE_FILE = "/data/local/tmp/phonekey-check-window";
    private int goodType = -1; // -1: not read yet; 0: none known

    Injector() throws Exception {
        Object t = null;
        Method m = null;
        Throwable last = null;

        // Android 14+ moved the implementation to InputManagerGlobal.
        String[] classes = {"android.hardware.input.InputManagerGlobal", "android.hardware.input.InputManager"};
        for (String name : classes) {
            try {
                Class<?> cls = Class.forName(name);
                Method getInstance = cls.getDeclaredMethod("getInstance");
                getInstance.setAccessible(true);
                Object instance = getInstance.invoke(null);
                Method inject = cls.getMethod("injectInputEvent", InputEvent.class, int.class);
                if (instance != null) {
                    t = instance;
                    m = inject;
                    Ln.i("injecting through " + name);
                    break;
                }
            } catch (Throwable e) {
                last = e;
            }
        }

        if (t == null) {
            // Last resort: call the input service binder directly.
            try {
                Class<?> sm = Class.forName("android.os.ServiceManager");
                IBinder binder = (IBinder) sm.getMethod("getService", String.class).invoke(null, "input");
                Class<?> stub = Class.forName("android.hardware.input.IInputManager$Stub");
                Object service = stub.getMethod("asInterface", IBinder.class).invoke(null, binder);
                t = service;
                m = service.getClass().getMethod("injectInputEvent", InputEvent.class, int.class);
                Ln.i("injecting through IInputManager binder");
            } catch (Throwable e) {
                last = e;
            }
        }

        if (t == null || m == null) {
            throw new Exception("no usable injectInputEvent method: " + last);
        }
        target = t;
        injectMethod = m;

        for (int i = 0; i < MAX_POINTERS; i++) {
            MotionEvent.PointerProperties p = new MotionEvent.PointerProperties();
            p.id = i;
            p.toolType = MotionEvent.TOOL_TYPE_FINGER;
            props[i] = p;

            MotionEvent.PointerProperties ap = new MotionEvent.PointerProperties();
            ap.id = i;
            ap.toolType = MotionEvent.TOOL_TYPE_UNKNOWN;
            altProps[i] = ap;

            MotionEvent.PointerCoords c = new MotionEvent.PointerCoords();
            c.orientation = 0;
            c.pressure = 1f;
            c.size = 0.05f;
            c.touchMajor = 12f;
            c.touchMinor = 12f;
            coords[i] = c;

            MotionEvent.PointerCoords sc = new MotionEvent.PointerCoords();
            sc.orientation = 0;
            sc.pressure = 1f;
            sc.size = 0.05f;
            sc.touchMajor = 12f;
            sc.touchMinor = 12f;
            sentCoords[i] = sc;
        }
        probeTiming();
    }

    /** playUs: when TouchPacer scheduled this event (System.nanoTime() / 1000). */
    synchronized void touch(int action, int id, float x, float y, long playUs) {
        lastTouchUs = playUs;
        if (checking) {
            waitForCheck(); // v29 review: the re-check's window would swallow this touch: it stops first
        }
        touch(action, id, x, y, playUs, true);
    }

    /** v29: play time of the last PhoneKey touch (TouchPacer clock), for the rotation re-check's idle rule. */
    private volatile long lastTouchUs = Long.MIN_VALUE / 2;

    /**
     * v29 review: a rotation re-check runs (recheckRotation) and its window may be up. The check no longer holds this
     * object's lock while the window shows and waits (v29 held it for up to seconds: TouchPacer blocked in touch() and
     * then burst); it takes it only for the test reports and the result. A PhoneKey touch meanwhile sets checkAbort,
     * the check stops at its next step (at most AWAIT_SLICE_MS while it waits for the test touch, one preflight poll
     * while it looks for a window), parks its window, and the touch goes on once the window is gone.
     */
    private volatile boolean checking;
    private volatile boolean checkAbort;
    /** The longest a PhoneKey touch waits for a re-check it stopped (then it goes on regardless). */
    private static final long CHECK_ABORT_WAIT_MS = 1000;
    /** After the check window is parked: the input dispatcher drops it from its list within a frame or two. */
    private static final long HIDE_SETTLE_MS = 50;
    private long checkAborts;
    private long checkAbortWaitNs;

    /** The touch path's side of the handshake (caller holds the lock; wait() lets the check finish). */
    private void waitForCheck() {
        checkAbort = true;
        long t0 = System.nanoTime();
        long end = t0 + CHECK_ABORT_WAIT_MS * 1000000L;
        while (checking) {
            long left = end - System.nanoTime();
            if (left <= 0) {
                Ln.i("touch engine: the re-check did not stop within " + CHECK_ABORT_WAIT_MS + " ms; the touch goes on");
                break;
            }
            try {
                wait(Math.max(1, left / 1000000L));
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                break;
            }
        }
        checkAborts++;
        checkAbortWaitNs += System.nanoTime() - t0;
    }

    long lastTouchUs() {
        return lastTouchUs;
    }

    /** v29: a PhoneKey finger is down (either engine). */
    synchronized boolean fingersDown() {
        return activeCount() > 0;
    }

    /** v29: the virtual touchscreen is on and the current rotation has not been checked with it yet. */
    synchronized boolean needsRecheck() {
        return uhid != null && (checkedRotations & (1 << dispRot)) == 0;
    }

    private void touch(int action, int id, float x, float y, long playUs, boolean smoothing) {
        if (id < 0 || id >= MAX_POINTERS) {
            return;
        }
        // v29 review: the virtual touchscreen only in a rotation it passed its check in; until then (after a rotation,
        // while the re-check waits for a pause) touches are injected, as v28 did before its check
        if (RecheckGate.useVirtual(uhid != null, checkedRotations, dispRot)) {
            uhidTouch(action, id, x, y);
            return;
        }
        long playNs = playUs * 1000;
        long now = clockNs();
        MotionEvent.PointerCoords c = coords[id];
        boolean ev = even.on();
        switch (action) {
            case ACTION_DOWN: {
                if (active[id]) {
                    even.add(id, playUs, x, y);
                    if (ev) {
                        evenPositions(playUs);
                    } else {
                        c.x = x;
                        c.y = y;
                    }
                    move(playNs, now);
                    evenUpdate(playUs, true);
                    return;
                }
                if (ev && evenPositions(playUs)) {
                    // the fingers that are down reach where the filter has them now, before this one lands
                    move(playNs, now);
                    evenUpdate(playUs, true);
                }
                even.reset(id, playUs, x, y);
                if (smoothing && gate.smooth() && activeCount() >= 1) {
                    c.x = x;
                    c.y = y;
                    active[id] = true;
                    smoothOther(MotionEvent.ACTION_POINTER_DOWN | (indexOf(id) << MotionEvent.ACTION_POINTER_INDEX_SHIFT),
                            playNs, now, id);
                    return;
                }
                sendHeldMove(playNs, now); // before this finger counts: the game sees the move first
                c.x = x;
                c.y = y;
                active[id] = true;
                if (activeCount() == 1) {
                    sendOther(MotionEvent.ACTION_DOWN, playNs, now);
                } else {
                    sendOther(MotionEvent.ACTION_POINTER_DOWN | (indexOf(id) << MotionEvent.ACTION_POINTER_INDEX_SHIFT),
                            playNs, now);
                }
                return;
            }
            case ACTION_MOVE:
                if (!active[id]) {
                    return;
                }
                even.add(id, playUs, x, y);
                if (ev) {
                    if (!evenPositions(playUs)) {
                        evenUpdate(playUs, false); // the same position again: nothing to send now
                        return;
                    }
                } else {
                    c.x = x;
                    c.y = y;
                }
                move(playNs, now);
                evenUpdate(playUs, true);
                return;
            case ACTION_UP: {
                if (!active[id]) {
                    return;
                }
                if (ev) {
                    // Before it lifts, the finger reaches its real final position (and the others where the filter has
                    // them): the rest of a step is shown at once rather than lost.
                    boolean changed = evenPositions(playUs);
                    if (c.x != x || c.y != y) {
                        c.x = x;
                        c.y = y;
                        changed = true;
                    }
                    if (changed) {
                        move(playNs, now);
                        sendHeldMove(playNs, now); // frame mode: out before the UP, whatever the mode does with it
                    }
                }
                even.clear(id);
                if (ev) {
                    evenUpdate(playUs, true);
                }
                if (smoothing && gate.smooth() && activeCount() >= 2) {
                    smoothOther(MotionEvent.ACTION_POINTER_UP | (indexOf(id) << MotionEvent.ACTION_POINTER_INDEX_SHIFT),
                            playNs, now, -1);
                    active[id] = false;
                    carryMove(); // after the finger is gone: the fingers that remain
                    return;
                }
                sendHeldMove(playNs, now);
                c.x = x;
                c.y = y;
                if (activeCount() == 1) {
                    sendOther(MotionEvent.ACTION_UP, playNs, now);
                } else {
                    sendOther(MotionEvent.ACTION_POINTER_UP | (indexOf(id) << MotionEvent.ACTION_POINTER_INDEX_SHIFT),
                            playNs, now);
                }
                active[id] = false;
                return;
            }
            default:
                break;
        }
    }

    /**
     * Delivery options.
     *
     * TUNE_UNBATCH: Android collects the MOVEs of a gesture in the game's window and hands them over once per
     * display frame. A game whose own loop is not in step with that (the game: a 30 Hz logic tick) then gets one,
     * two or three frames' worth of movement per tick, at random: the camera turns unevenly. A MOVE whose pointer
     * tool type differs from the one before cannot join that collection, so Android hands over what it has at
     * once. With value > 0 every other MOVE carries tool type (value - 1) instead of FINGER, and the game gets
     * each MOVE as it is injected.
     */
    synchronized void tune(int key, int value) {
        if (key == TUNE_FLUSH) {
            tuneFlush(value);
            return;
        }
        if (key == TUNE_EVEN_TAPS) {
            evenTaps = value;
            if (even.on()) {
                tuneEven((int) even.gapUs());
            }
            return;
        }
        if (key == TUNE_EVEN) {
            tuneEven(value);
            return;
        }
        if (key == TUNE_UNBATCH) {
            unbatch = Math.max(0, Math.min(5, value));
            for (int i = 0; i < MAX_POINTERS; i++) {
                altProps[i].toolType = Math.max(0, unbatch - 1);
            }
            flip = false;
            Ln.i("delivery (tool type): " + (unbatch == 0 ? "per display frame (Android's batches)"
                    : "every MOVE at once (tool type alternates with " + (unbatch - 1) + ")"));
        }
    }

    synchronized void tuneFlush(int value) {
        flushMode = value;
        Ln.i("delivery: " + (flushMode == 0 ? "per display frame (Android's batches)" : "every MOVE at once (flush " + value + ")"));
    }

    /**
     * TUNE_EVEN: every finger movement reaches the game in parts gapUs apart (EvenFilter explains why); 0 turns it
     * off. The number of parts is TUNE_EVEN_TAPS (0: 2). A change starts the fingers' histories again where they
     * really are, and fingers shown behind (it was on) are put there at once.
     */
    private void tuneEven(int gapUs) {
        long q = TouchPacer.nowUs();
        String before = evenLine();
        even.configure(gapUs, evenTaps);
        boolean changed = false;
        for (int i = 0; i < MAX_POINTERS; i++) {
            if (active[i] && even.down(i)) {
                float rx = even.lastX(i);
                float ry = even.lastY(i);
                even.reset(i, q, rx, ry);
                if (coords[i].x != rx || coords[i].y != ry) {
                    coords[i].x = rx;
                    coords[i].y = ry;
                    changed = true;
                }
            }
        }
        if (changed) {
            move(q * 1000, clockNs());
        }
        evenDeadlineUs = EvenFilter.NONE;
        lastMoveUs = changed ? q : lastMoveUs;
        String line = evenLine();
        if (!line.equals(before)) {
            Ln.i(line);
        }
    }

    private String evenLine() {
        return "even turns: " + (even.on() ? even.taps() + " parts " + even.gapUs() + " us apart" : "off");
    }

    /** Puts every finger that is down where the filter shows it at time q. True if any position changed. */
    private boolean evenPositions(long q) {
        boolean changed = false;
        for (int i = 0; i < MAX_POINTERS; i++) {
            if (active[i] && even.down(i)) {
                even.out(i, q, tmp);
                if (coords[i].x != tmp[0] || coords[i].y != tmp[1]) {
                    coords[i].x = tmp[0];
                    coords[i].y = tmp[1];
                    changed = true;
                }
            }
        }
        return changed;
    }

    /** After the fingers were handled at play time q: when the filtered positions next change on their own. */
    private void evenUpdate(long q, boolean moved) {
        if (moved) {
            lastMoveUs = q;
        }
        if (!even.on()) {
            evenDeadlineUs = EvenFilter.NONE;
            return;
        }
        long next = EvenFilter.NONE;
        for (int i = 0; i < MAX_POINTERS; i++) {
            if (active[i] && even.down(i)) {
                next = Math.min(next, even.nextChangeUs(i, q));
            }
        }
        // While MOVEs keep coming they carry the filtered positions; a follow-up is only needed when they pause.
        evenDeadlineUs = next == EvenFilter.NONE ? next : Math.max(next, lastMoveUs + EVEN_MIN_STEP_US);
    }

    /**
     * Makes the game's window hand over the MOVEs it has collected, now: an event of the same device that is not
     * a MOVE cannot join the collection, so Android delivers the collection first. A scroll event with no scroll
     * in it is such an event, and it leaves the touch state alone (the dispatcher keeps no state for scrolls).
     */
    private void flushBatch(long stampNs) {
        int first = -1;
        for (int i = 0; i < MAX_POINTERS; i++) {
            if (active[i]) {
                first = i;
                break;
            }
        }
        if (first < 0) {
            return;
        }
        oneProp[0] = props[first];
        oneCoord[0] = sentCoords[first];
        MotionEvent event = MotionEvent.obtain(downNs / MoveGate.MS, stampNs / MoveGate.MS, MotionEvent.ACTION_SCROLL, 1,
                oneProp, oneCoord, 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        if (event != null) {
            flushes++;
            injectLocked(event);
            event.recycle();
        }
    }

    /**
     * Cancels touches an earlier server left down. A server that dies without its cleanup (the USB cable pulled, adb
     * killed, a crash) leaves its fingers pressed in Android: the game then sees, say, the movement stick held, and the
     * character keeps walking until the screen is touched. A new server knows nothing of those fingers, so it sends one
     * ACTION_CANCEL for every pointer id it uses (same device, source and ids as all our touches): Android ends such a
     * gesture and tells the game, and drops the cancel when nothing is down. Not injected through inject(): a refusal
     * here is no reason to report injection as broken.
     */
    synchronized void cancelStale() {
        long now = SystemClock.uptimeMillis();
        MotionEvent event = MotionEvent.obtain(now, now, MotionEvent.ACTION_CANCEL, MAX_POINTERS, props, sentCoords, 0, 0,
                1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        if (event == null) {
            return;
        }
        try {
            injectMethod.invoke(target, event, INJECT_MODE_ASYNC);
            Ln.i("touches left down by an earlier session (if any) cancelled");
        } catch (Throwable t) {
            Throwable c = t instanceof InvocationTargetException && t.getCause() != null ? t.getCause() : t;
            Ln.i("could not cancel old touches (" + c + ")");
        } finally {
            event.recycle();
        }
    }

    /** Lifts every finger that is still down (client disconnect, rotation change, reset). */
    synchronized void releaseAll() {
        gate.drop(); // a held MOVE is moot: the fingers are lifted where they are now
        for (int i = 0; i < MAX_POINTERS; i++) {
            even.clear(i); // lifted where they are shown, no catching up
        }
        evenDeadlineUs = EvenFilter.NONE;
        for (int i = MAX_POINTERS - 1; i >= 0; i--) {
            if (active[i]) {
                touch(ACTION_UP, i, coords[i].x, coords[i].y, TouchPacer.nowUs(), false);
            }
        }
    }

    /**
     * When TouchPacer must call flushDue() (its clock, microseconds): a held MOVE is due, or the even-turns filter
     * moves a finger on its own. Long.MAX_VALUE: neither.
     */
    synchronized long pendingDeadlineUs() {
        return Math.min(gate.deadlineUs(), evenDeadlineUs);
    }

    /** Sends the held MOVE, with the newest finger positions, if it is due; and the even-turns follow-up. */
    synchronized void flushDue(long nowUs) {
        long stamp = gate.due(nowUs);
        if (stamp != MoveGate.NONE) {
            injectMotion(MotionEvent.ACTION_MOVE, stamp);
        }
        if (evenDeadlineUs != EvenFilter.NONE && nowUs >= evenDeadlineUs) {
            long q = evenDeadlineUs; // the positions as they are meant to be at that moment
            boolean changed = evenPositions(q);
            if (changed) {
                evenFollowUps++;
                move(q * 1000, clockNs());
            }
            evenUpdate(q, changed); // always later than q: the loop moves on
        }
    }

    /**
     * Classic or frame-aligned touch timing, from the next touch on (MoveGate explains it). A held MOVE goes
     * out first, so the change loses no movement. Logs the strategy when it changes.
     */
    synchronized void setTiming(int mode, long backdateUs, long minGapUs) {
        boolean frame = mode == MoveGate.FRAME || mode == MoveGate.SMOOTH;
        if (frame && !clockOk) {
            Ln.i("touch timing: frame-aligned refused, System.nanoTime() and uptimeMillis() disagree; staying classic");
            frame = false;
        }
        if (gate.holding()) {
            long now = clockNs();
            sendHeldMove(now, now);
        }
        gate.configure(frame ? mode : MoveGate.CLASSIC, nano != null, backdateUs * 1000, minGapUs * 1000);
        String line;
        if (!frame) {
            line = "touch timing: classic (uptimeMillis at injection, no backdate, no move gap)";
        } else {
            line = "touch timing: frame-aligned" + (gate.smooth() ? " + key-press smoothing" : "") + ", "
                    + (nano != null ? "ns stamps (" + nano.how + ")" : "ms stamps (ns stamps unavailable: " + nanoWhy + ")")
                    + ", backdate " + ms(backdateUs) + ", min move gap " + ms(minGapUs);
        }
        if (!line.equals(timingLogged)) {
            timingLogged = line;
            Ln.i(line);
        }
    }

    /** What the gate did, for the log when the client leaves (null: no MOVE came). */
    synchronized String timingStats() {
        if (uhid != null) {
            return "touch engine: virtual touchscreen via " + uhid.route() + ", " + uhid.reports() + " reports"
                    + (injectCalls > 0 ? ", " + injectCalls + " events injected (rotations not checked yet)" : "")
                    + (checkAborts > 0 ? "; " + checkAborts + " touch(es) stopped a re-check, waited "
                    + checkAbortWaitNs / 1000 + " us in all" : "");
        }
        if (gate.moves == 0) {
            return null;
        }
        return "touch timing: " + (gate.frame() ? "frame-aligned" : "classic") + ", " + gate.moves + " MOVEs, "
                + gate.aheadMoves + " stamped ahead, " + gate.heldMoves + " held back"
                + "; " + flushes + " flushes; " + evenLine() + ", " + evenFollowUps + " follow-ups"
                + (even.dropped > 0 ? ", " + even.dropped + " samples dropped" : "")
                + (gate.smooth() ? "; key-press smoothing: " + smoothEvents + " DOWN/UP, " + smoothWaits + " waited ("
                + smoothWaitNs / 1000 + " us in all, " + smoothMaxWaitNs / 1000 + " us at most)" : "")
                + (injectCalls > 0 ? "; injectInputEvent: " + injectCalls + " calls, mean " + injectNs / injectCalls / 1000
                + " us, max " + injectMaxNs / 1000 + " us, " + injectOver1ms + " over 1 ms" : "");
    }

    void key(int action, int keycode, int metaState) {
        long now = SystemClock.uptimeMillis();
        int a = action == ACTION_DOWN ? KeyEvent.ACTION_DOWN : KeyEvent.ACTION_UP;
        KeyEvent event = new KeyEvent(now, now, a, keycode, 0, metaState, KeyCharacterMap.VIRTUAL_KEYBOARD, 0, 0,
                InputDevice.SOURCE_KEYBOARD);
        inject(event);
    }

    /** Returns an error message once, if injection failed since the last call. */
    String takeError() {
        String e = pendingError;
        pendingError = null;
        return e;
    }

    private int activeCount() {
        int n = 0;
        for (int i = 0; i < MAX_POINTERS; i++) {
            if (active[i]) {
                n++;
            }
        }
        return n;
    }

    private int indexOf(int id) {
        int index = 0;
        for (int i = 0; i < id; i++) {
            if (active[i]) {
                index++;
            }
        }
        return index;
    }

    /** A MOVE of every finger that is down; the gate may hold it back. */
    private void move(long playNs, long nowNs) {
        long stamp = gate.move(playNs, nowNs);
        if (stamp != MoveGate.NONE) {
            injectMotion(MotionEvent.ACTION_MOVE, stamp);
        }
    }

    /** The held MOVE, if any, goes out before a DOWN or UP. */
    private void sendHeldMove(long playNs, long nowNs) {
        long stamp = gate.takeHeld(playNs, nowNs);
        if (stamp != MoveGate.NONE) {
            injectMotion(MotionEvent.ACTION_MOVE, stamp);
        }
    }

    /** A DOWN, POINTER_DOWN, POINTER_UP or UP. */
    private void sendOther(int action, long playNs, long nowNs) {
        long stamp = gate.other(playNs, nowNs);
        if (action == MotionEvent.ACTION_DOWN) {
            downNs = stamp;
        }
        injectMotion(action, stamp, false, -1);
    }

    /**
     * A POINTER_DOWN or POINTER_UP in smooth mode (the MoveGate comment says why): waits until the last stamp is no
     * longer ahead of real time - backdate, sends the event with that stamp and the positions last sent (the new
     * finger, newId, with its own), and for a POINTER_DOWN the MOVE that repeats the positions after it. A held
     * MOVE is not sent first: it goes out later with its own stamp. For a POINTER_UP the caller sends that MOVE
     * (carryMove) once the finger is gone.
     */
    private void smoothOther(int action, long playNs, long nowNs, int newId) {
        long w = gate.settleNs(nowNs);
        smoothEvents++;
        if (w > 0) {
            long end = System.nanoTime() + w;
            for (long left = w; left > 0; left = end - System.nanoTime()) {
                LockSupport.parkNanos(left);
            }
            smoothWaits++;
            smoothWaitNs += w;
            smoothMaxWaitNs = Math.max(smoothMaxWaitNs, w);
            nowNs = clockNs();
        }
        injectMotion(action, gate.otherAtLast(playNs, nowNs), true, newId);
        if (newId >= 0) {
            carryMove();
        }
    }

    /** The MOVE that repeats the positions last sent, 1 us after the last stamp (MoveGate.carry). */
    private void carryMove() {
        injectMotion(MotionEvent.ACTION_MOVE, gate.carry(), true, -1);
    }

    /** "Now" for the gate: frame-aligned reads the exact time, classic whole milliseconds, as it always did. */
    private long clockNs() {
        return gate.frame() ? System.nanoTime() : SystemClock.uptimeMillis() * MoveGate.MS;
    }

    private void injectMotion(int action, long stampNs) {
        injectMotion(action, stampNs, false, -1);
    }

    /**
     * asSent: the fingers that were down are reported where they were last sent, not where they are now (a MOVE
     * that is held has moved them), except newId, the finger that lands, which is where it lands.
     */
    private void injectMotion(int action, long stampNs, boolean asSent, int newId) {
        int n = 0;
        boolean alt = false;
        if (unbatch != 0 && action == MotionEvent.ACTION_MOVE) {
            alt = flip;
            flip = !flip;
        }
        for (int i = 0; i < MAX_POINTERS; i++) {
            if (active[i]) {
                outProps[n] = alt ? altProps[i] : props[i];
                outCoords[n] = asSent && i != newId ? sentCoords[i] : coords[i];
                n++;
            }
        }
        if (n == 0) {
            return;
        }
        MotionEvent event = MotionEvent.obtain(downNs / MoveGate.MS, stampNs / MoveGate.MS, action, n, outProps,
                outCoords, 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        if (event == null) {
            return;
        }
        if (nano != null && gate.frame() && !nano.stamp(event, action, n, outProps, outCoords, downNs, stampNs)
                && !nanoFailureReported) {
            nanoFailureReported = true;
            Ln.i("touch timing: nativeInitialize failed on a live event, it keeps ms stamps (reported once)");
        }
        for (int i = 0; i < MAX_POINTERS; i++) {
            if (active[i] && (!asSent || i == newId)) {
                sentCoords[i].x = coords[i].x;
                sentCoords[i].y = coords[i].y;
            }
        }
        injectLocked(event);
        event.recycle();
        if (flushMode != 0 && action == MotionEvent.ACTION_MOVE) {
            flushBatch(stampNs);
        }
    }

    /** inject() for callers that hold this object's lock (the touch path): no allocation, and timed. */
    private void injectLocked(InputEvent event) {
        injectArgs[0] = event;
        long t0 = System.nanoTime();
        try {
            injectMethod.invoke(target, injectArgs);
        } catch (InvocationTargetException e) {
            report(e.getCause() != null ? e.getCause() : e);
        } catch (Throwable e) {
            report(e);
        } finally {
            long ns = System.nanoTime() - t0;
            injectArgs[0] = null;
            injectCalls++;
            injectNs += ns;
            if (ns > injectMaxNs) {
                injectMaxNs = ns;
            }
            if (ns > 1000000) {
                injectOver1ms++;
            }
        }
    }

    private void inject(InputEvent event) {
        try {
            injectMethod.invoke(target, event, INJECT_MODE_ASYNC);
        } catch (InvocationTargetException e) {
            report(e.getCause() != null ? e.getCause() : e);
        } catch (Throwable e) {
            report(e);
        }
    }

    // ---------------------------------------------------------------- v27: the virtual touchscreen engine

    /** The display as it is now (pixels, rotation): the virtual panel reports in its natural orientation. */
    synchronized void setDisplay(int w, int h, int rotation) {
        w = Math.max(1, w);
        h = Math.max(1, h);
        rotation &= 3;
        boolean changed = w != dispW || h != dispH || rotation != dispRot;
        if (changed && activeCount() > 0) {
            // v29 review: a finger that came down since the caller's releaseAll lifts on the route and in the
            // orientation it went down in (the route can change with the rotation, see touch())
            releaseAll();
        }
        if (changed && checking) {
            checkAbort = true; // a running re-check is for the old rotation
        }
        boolean wasVirtual = RecheckGate.useVirtual(uhid != null, checkedRotations, dispRot);
        dispW = w;
        dispH = h;
        dispRot = rotation;
        if (wasVirtual && !RecheckGate.useVirtual(uhid != null, checkedRotations, dispRot)) {
            Ln.i("touch engine: rotation " + dispRot + " not checked with the virtual touchscreen yet: touches are "
                    + "injected until the check passes (it runs at the first pause in PhoneKey use)");
        }
    }

    /**
     * Switches the touch engine (0 injection, 1 virtual touchscreen) and returns a status line for the PC, which
     * starts with "touch engine: on" or "touch engine: off". Turning the virtual touchscreen on makes the device, waits
     * for Android to list it as a touchscreen, and checks one touch on PhoneKey's own window (not the game): it must
     * land where it was aimed, from that device. Any failure closes the device and stays with injection.
     */
    synchronized String setEngine(int value, ProbeHost probe) {
        if (checking) {
            waitForCheck(); // v29 review: a rotation re-check has the check window: it stops first
        }
        if (value != 1) {
            if (uhid == null) {
                return "touch engine: off (injection)";
            }
            releaseAll();
            closeUhid();
            Ln.i("touch engine: injection");
            return "touch engine: off (injection, as asked)";
        }
        if (uhid != null) {
            return "touch engine: on (virtual touchscreen, device " + uhidDevice + ", already on)";
        }
        releaseAll(); // injected fingers up first: one engine at a time
        // Two kernel routes: uinput (through Android's uinput command; needs no extra driver) and uhid (needs the
        // hid-multitouch driver). The first that makes a touchscreen Android lists is used.
        StringBuilder tried = new StringBuilder();
        VirtualTouch t = null;
        int dev = -1;
        for (int route = 0; route < 2 && t == null; route++) {
            VirtualTouch c;
            String name = route == 0 ? "uinput" : "uhid";
            try {
                c = route == 0 ? UinputTouch.create() : UhidTouch.create(new UhidTouch.DevUhid());
            } catch (Throwable e) {
                tried.append(tried.length() > 0 ? "; " : "").append(name).append(": ").append(e.getMessage());
                continue;
            }
            int[] found = null;
            long end = System.currentTimeMillis() + 3000;
            while (found == null && System.currentTimeMillis() < end) {
                found = findDevice();
                if (found == null) {
                    sleepMs(20);
                }
            }
            if (found == null) {
                tried.append(tried.length() > 0 ? "; " : "").append(name).append(": Android did not list the device within 3 s (")
                        .append(c.diagnostics()).append(")");
                c.close();
                waitGone(1500);
                continue;
            }
            if ((found[1] & InputDevice.SOURCE_TOUCHSCREEN) != InputDevice.SOURCE_TOUCHSCREEN) {
                tried.append(tried.length() > 0 ? "; " : "").append(name).append(": Android lists it, but not as a touchscreen (sources 0x")
                        .append(Integer.toHexString(found[1])).append(")");
                c.close();
                waitGone(1500);
                continue;
            }
            t = c;
            dev = found[0];
            if (c instanceof UinputTouch) {
                // v29: the command's parse and write threads at the touch threads' priority (UinputTouch.raisePriority)
                int n = ((UinputTouch) c).raisePriority(-8);
                Ln.i("touch engine: uinput command threads " + (n >= 0 ? "raised to -8 (" + n + " threads)" : "not raised (process unknown)"));
            }
        }
        if (t == null) {
            return fail(null, tried.toString());
        }
        String why = selfCheck(t, dev, probe, RecheckGate.NEVER);
        if (why != null) {
            return fail(t, why);
        }
        uhid = t;
        uhidDevice = dev;
        checkedRotations = 1 << dispRot;
        java.util.Arrays.fill(uTip, false);
        RecheckGate.RealScreen.start(UhidTouch.NAME); // v29 review: the re-check holds off while the screen is used by hand
        Ln.i("touch engine: virtual touchscreen on (" + t.route() + ", device " + dev + ", " + lastCheck + ")");
        return "touch engine: on (virtual touchscreen via " + t.route() + ", device " + dev + ", " + lastCheck + ")";
    }

    private int checkedRotations;   // bit r: the self-check passed at rotation r with this device
    private String lastCheck = "";
    private boolean lastCheckForeign; // v29: the last selfCheck caught a touch from another device (inconclusive)
    private boolean lastCheckAborted; // v29 review: the last selfCheck was stopped (a PhoneKey touch came in): no verdict
    /** v29: recheckRotation's answer when the check could not run or proved nothing; the caller tries again later. */
    static final String RECHECK_LATER = "touch engine: check later";
    /** v29: recheckRotation's answer when the check window caught a touch from another device (inconclusive). */
    static final String RECHECK_FOREIGN = "touch engine: check inconclusive";

    /**
     * The first time the display shows a rotation the virtual touchscreen has not been checked in (the game turns the
     * screen to landscape, usually rotation 3): the same check again, before any game touch in that rotation. Returns a
     * status line for the PC when something happened (passed, or failed and back to injection), else null.
     */
    String recheckRotation(ProbeHost probe) {
        // v29 review: not synchronized as a whole: the window shows and waits without the lock (see `checking`)
        final VirtualTouch t;
        final int dev;
        final int rot;
        synchronized (this) {
            if (uhid == null || (checkedRotations & (1 << dispRot)) != 0) {
                return null;
            }
            // v29: the caller waited for an idle screen (RecheckGate); a touch that came in since then wins
            if (checking || activeCount() > 0 || TouchPacer.nowUs() - lastTouchUs < RecheckGate.QUIET_US) {
                return RECHECK_LATER;
            }
            t = uhid;
            dev = uhidDevice;
            rot = dispRot;
            checkAbort = false;
            checking = true;
        }
        try {
            Ln.i("touch engine: checking the virtual touchscreen at rotation " + rot + " (PhoneKey idle; one test touch on"
                    + " PhoneKey's own window, never on the game; a PhoneKey touch meanwhile stops it)");
            String why = selfCheck(t, dev, probe, new RecheckGate.Abort() {
                @Override
                public boolean now() {
                    return checkAbort;
                }
            });
            boolean aborted = lastCheckAborted || (why != null && checkAbort && !lastCheckForeign);
            boolean foreign = lastCheckForeign;
            sleepMs(HIDE_SETTLE_MS); // the window parked: out of the dispatcher's list before touches flow again
            synchronized (this) {
                return recheckDone(t, rot, why, aborted, foreign);
            }
        } finally {
            synchronized (this) {
                checking = false; // after recheckDone, under the lock: a waiting touch sees the new route
                notifyAll();
            }
        }
    }

    /** recheckRotation's verdict (lock held, `checking` still set: no PhoneKey touch went through meanwhile). */
    private String recheckDone(VirtualTouch t, int rot, String why, boolean aborted, boolean foreign) {
        if (uhid != t) {
            return null; // the engine was switched off or remade meanwhile: that already told the PC
        }
        if (dispRot != rot) {
            return RECHECK_LATER; // the screen turned meanwhile: the new rotation's waiter checks it
        }
        if (why == null && activeCount() == 0) {
            checkedRotations |= 1 << rot;
            Ln.i("touch engine: virtual touchscreen checked at rotation " + rot + " (" + lastCheck + "); touches go"
                    + " through it again");
            return "touch engine: on (virtual touchscreen via " + t.route() + ", device " + uhidDevice + ", " + lastCheck + ")";
        }
        if (why == null || aborted) {
            Ln.i("touch engine: check at rotation " + rot + " stopped (" + (why == null ? "a PhoneKey finger is down" : why)
                    + "); touches stay injected, trying again at the next pause");
            return RECHECK_LATER;
        }
        if (foreign) {
            // v29: the window caught someone's finger on the real screen, ours did not show: says nothing about our device
            Ln.i("touch engine: check at rotation " + rot + " inconclusive (" + why
                    + "); the virtual touchscreen stays on, touches stay injected, trying again when the screen is idle");
            return RECHECK_FOREIGN;
        }
        Ln.i("touch engine: virtual touchscreen failed its check at rotation " + rot + ": " + why);
        closeUhid();
        return "touch engine: off (" + why + "; PhoneKey is back to injecting touches)";
    }

    /**
     * One test touch from the virtual touchscreen on PhoneKey's own full-screen window: null when it landed there, from
     * device `dev`, within 6 px of where it was aimed (lastCheck says how close); else why not.
     *
     * No touch is sent until the input dispatcher lists the check window as the topmost window that takes touches at
     * the test point (findCheckWindow): a touch that reached the game could press a button there even when it is
     * cancelled (Unity takes a cancelled touch for a lifted one). If it still misses (the screen changed in between),
     * it is NOT lifted: the caller closes the device, so Android cancels it rather than finishing a tap or long press.
     * Every other way out lifts it while the window is still up (RecheckGate.testTouch; v29 review fix: the
     * inconclusive way out used to leave it down on a device that stays open).
     *
     * setEngine calls this with the lock held throughout (abort NEVER); recheckRotation without it: then only the test
     * reports take the lock, and `abort` (a PhoneKey touch came in) stops the check between steps (lastCheckAborted).
     */
    private String selfCheck(VirtualTouch t, int dev, ProbeHost probe, RecheckGate.Abort abort) {
        lastCheckForeign = false;
        lastCheckAborted = false;
        if (probe == null) {
            return "there is no check window, so the touch position could not be verified";
        }
        final int w;
        final int h;
        final int rot;
        synchronized (this) {
            w = dispW;
            h = dispH;
            rot = dispRot;
        }
        float px = 0.25f * w;
        float py = 0.30f * h;
        StringBuilder tried = new StringBuilder();
        int type = findCheckWindow(probe, px, py, tried, abort);
        if (type < 0) {
            if (abort.now()) {
                lastCheckAborted = true;
                return "stopped before the test touch, a PhoneKey touch came in";
            }
            return "no check window got touches on this phone, so the touch position could not be checked and no test "
                    + "touch was sent (" + tried + ")";
        }
        int[] raw = new int[2];
        UhidTouch.toRaw(px, py, rot, w, h, raw);
        float[] want = new float[2];
        UhidTouch.toScreen(raw[0], raw[1], rot, w, h, want);
        int[] out = new int[3];
        float[] hit;
        try {
            hit = RecheckGate.testTouch(t, probe, this, abort, dev, raw[0], raw[1], 500, out);
        } catch (IOException e) {
            probe.hide();
            return "the kernel refused a report (" + e.getMessage() + ")";
        }
        int foreign = out[RecheckGate.OUT_FOREIGN];
        if (foreign > 0) {
            RecheckGate.RealScreen.touched(TouchPacer.nowUs()); // someone uses the phone by hand: the next try waits
        }
        if (hit == null && out[RecheckGate.OUT_ABORTED] != 0) {
            sleepMs(60); // the lift (if the DOWN went out) reaches the window before it goes
            probe.hide();
            lastCheckAborted = true;
            return "stopped, a PhoneKey touch came in (the test touch was lifted)";
        }
        if (hit == null && foreign > 0) {
            // someone kept touching the real screen and ours did not show up: proves nothing either way (lifted)
            sleepMs(60);
            probe.hide();
            lastCheckForeign = true;
            return "the test touch did not show up while the real screen was touched " + foreign + " time(s)";
        }
        if (hit == null) {
            String where = touchedWindows();
            probe.hide();
            return "the test touch did not reach the check window (type " + type + ", rotation " + rot + "; "
                    + where + ")";
        }
        sleepMs(60); // the lift (testTouch: it is on our window, lifting it is harmless) reaches it before it goes
        probe.hide();
        int from = (int) hit[2];
        double off = Math.hypot(hit[0] - want[0], hit[1] - want[1]);
        int verdict = RecheckGate.verdict(from, dev, off);
        lastCheckForeign = verdict == RecheckGate.FOREIGN;
        if (verdict != RecheckGate.PASS) {
            StringBuilder why = new StringBuilder("the test touch landed at (" + Math.round(hit[0]) + ", " + Math.round(hit[1])
                    + ") from device " + from + ", aimed at (" + Math.round(want[0]) + ", " + Math.round(want[1]) + ") from " + dev);
            float[] alt = new float[2];
            for (int r = 0; r < 4; r++) {
                boolean same = (r & 1) == (rot & 1);
                UhidTouch.toScreen(raw[0], raw[1], r, same ? w : h, same ? h : w, alt);
                if (r != rot && Math.hypot(hit[0] - alt[0], hit[1] - alt[1]) < 6) {
                    why.append("; it matches rotation ").append(r).append(" instead of ").append(rot);
                }
            }
            return why.toString();
        }
        lastCheck = "self-check within " + Math.round(off * 10) / 10.0 + " px at rotation " + rot + ", check window type "
                + type + (foreign > 0 ? ", " + foreign + " touch(es) on the real screen ignored" : "");
        return null;
    }

    /**
     * Shows the check window as each type in turn (checkOrder) until the input dispatcher lists it as the window a
     * touch at (px, py) would land on. Returns that type, with the window still shown; or -1, the window parked, and
     * what each type did in `tried`. Sends no touch.
     */
    private int findCheckWindow(ProbeHost probe, float px, float py, StringBuilder tried) {
        return findCheckWindow(probe, px, py, tried, RecheckGate.NEVER);
    }

    /** v29 review: `abort` stops the search between window types and between the preflight polls. */
    private int findCheckWindow(ProbeHost probe, float px, float py, StringBuilder tried, RecheckGate.Abort abort) {
        for (int type : checkOrder()) {
            if (abort.now()) {
                break;
            }
            String why = tryCheckWindow(probe, type, px, py, abort);
            if (why == null) {
                rememberGoodType(type);
                return type;
            }
            tried.append(tried.length() > 0 ? "; " : "").append("type ").append(type).append(": ").append(why);
        }
        probe.hide();
        return -1;
    }

    /**
     * Shows the check window as `type` and waits up to PREFLIGHT_MS for the input dispatcher to list it as the topmost
     * window taking touches at (px, py): null when it does (the window stays up); else why not, with what WindowManager
     * says of the window, and the window parked. Sends no touch.
     */
    private String tryCheckWindow(ProbeHost probe, int type, float px, float py) {
        return tryCheckWindow(probe, type, px, py, RecheckGate.NEVER);
    }

    private String tryCheckWindow(ProbeHost probe, int type, float px, float py, RecheckGate.Abort abort) {
        if (!probe.show(type, 2000)) {
            String e = probe.error();
            String wm = InputWindows.windowState(dumpsys("window", "windows"), probe.title());
            probe.hide();
            String line = "could not open" + (e == null || e.isEmpty() ? "" : " (" + e + ")") + (wm.isEmpty() ? "" : "; " + wm);
            Ln.i("touch check window: type " + type + " refused: " + line);
            return line;
        }
        int x = Math.round(px);
        int y = Math.round(py);
        int pid = android.os.Process.myPid();
        long end = System.currentTimeMillis() + PREFLIGHT_MS;
        String why;
        while (true) {
            why = InputWindows.whyNotTarget(dumpsys("input"), 0, probe.title(), pid, x, y, dispW, dispH);
            if (why == null) {
                Ln.i("touch check window: type " + type + " takes touches at (" + x + ", " + y + ") as the input dispatcher lists it");
                return null;
            }
            if (System.currentTimeMillis() >= end || abort.now()) {
                break;
            }
            sleepMs(100);
        }
        String wm = InputWindows.windowState(dumpsys("window", "windows"), probe.title());
        probe.hide();
        String line = why + (wm.isEmpty() ? "" : "; " + wm);
        Ln.i("touch check window: type " + type + " refused: " + line);
        return line;
    }

    /** CHECK_TYPES, the type that passed last (this run or an earlier one) first. */
    private int[] checkOrder() {
        if (goodType < 0) {
            goodType = 0;
            try {
                java.io.BufferedReader r = new java.io.BufferedReader(new java.io.FileReader(CHECK_TYPE_FILE));
                try {
                    String s = r.readLine();
                    goodType = s == null ? 0 : Integer.parseInt(s.trim());
                } finally {
                    r.close();
                }
            } catch (Throwable ignored) {
                // none yet
            }
        }
        int[] order = new int[CHECK_TYPES.length];
        int n = 0;
        for (int type : CHECK_TYPES) {
            if (type == goodType) {
                order[n++] = type;
            }
        }
        for (int type : CHECK_TYPES) {
            if (type != goodType) {
                order[n++] = type;
            }
        }
        return order;
    }

    private void rememberGoodType(int type) {
        if (type == goodType) {
            return;
        }
        goodType = type;
        try {
            java.io.FileWriter w = new java.io.FileWriter(CHECK_TYPE_FILE);
            try {
                w.write(type + "\n");
            } finally {
                w.close();
            }
        } catch (Throwable ignored) {
            // an ordering hint only
        }
    }

    /**
     * TUNE key 7 (a diagnostic, nothing in PhoneKey sends it): the self-check's window part, with an INJECTED test touch
     * instead of the virtual touchscreen, on any phone or emulator. value: a window type (> 1) to try only that type,
     * 0 or 1 for the usual list; negative (-type, or -1 for the list): a dry run that shows the window and reports what
     * Android says of it, and sends no touch at all. Even without the dry run, the touch is sent only after the input
     * dispatcher lists the window as the one it would hit. Returns "check window: ..." or "check window (type N): ...".
     */
    static final int TUNE_CHECK_WINDOW = 7;

    synchronized String testCheckWindow(ProbeHost probe, int value) {
        if (uhid != null) {
            return "check window: not while the virtual touchscreen is on";
        }
        if (probe == null) {
            return "check window: there is none";
        }
        releaseAll();
        boolean dry = value < 0;
        int only = Math.abs(value) > 1 ? Math.abs(value) : 0;
        float px = 0.25f * dispW;
        float py = 0.30f * dispH;
        StringBuilder tried = new StringBuilder();
        int type;
        if (only != 0) {
            String why = tryCheckWindow(probe, only, px, py);
            type = why == null ? only : -1;
            if (why != null) {
                tried.append("type ").append(only).append(": ").append(why);
            }
        } else {
            type = findCheckWindow(probe, px, py, tried);
        }
        if (type < 0) {
            probe.hide();
            return "check window: no touch sent, no window type took touches (" + tried + "); " + deviceSummary();
        }
        String head = "check window (type " + type + "): the input dispatcher lists it as the touch target at ("
                + Math.round(px) + ", " + Math.round(py) + ")" + (tried.length() > 0 ? " (before it: " + tried + ")" : "");
        if (dry) {
            String wm = InputWindows.windowState(dumpsys("window", "windows"), probe.title());
            probe.hide();
            return head + "; dry run, no touch sent" + (wm.isEmpty() ? "" : "; " + wm);
        }
        long now = TouchPacer.nowUs();
        touch(ACTION_DOWN, 0, px, py, now, false);
        float[] hit = probe.await(500);
        if (hit == null) {
            String where = touchedWindows();
            cancelStale(); // ends the gesture where it went (the input dispatcher said it would be our window)
            java.util.Arrays.fill(active, false);
            probe.hide();
            return head + ", but the injected test touch did not arrive (" + where + "); " + deviceSummary();
        }
        touch(ACTION_UP, 0, px, py, TouchPacer.nowUs(), false);
        probe.hide();
        return head + "; aimed at (" + Math.round(px) + ", " + Math.round(py) + "), got (" + Math.round(hit[0]) + ", "
                + Math.round(hit[1]) + ") from device " + (int) hit[2] + "; " + deviceSummary();
    }

    /**
     * The output of `dumpsys ARGS` ("" when it cannot run), read for at most 4 s: the service's dump must not hang the
     * check. The shell holds DUMP.
     */
    static String dumpsys(String... args) {
        String[] cmd = new String[args.length + 1];
        cmd[0] = "dumpsys";
        System.arraycopy(args, 0, cmd, 1, args.length);
        final Process p;
        try {
            p = new ProcessBuilder(cmd).redirectErrorStream(true).start();
        } catch (Throwable e) {
            return "";
        }
        final StringBuilder b = new StringBuilder(1 << 16);
        Thread r = new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    java.io.Reader in = new java.io.InputStreamReader(p.getInputStream(), "UTF-8");
                    char[] buf = new char[8192];
                    for (int n; (n = in.read(buf)) > 0; ) {
                        synchronized (b) {
                            b.append(buf, 0, n);
                        }
                    }
                    in.close();
                } catch (IOException ignored) {
                    // ended or destroyed
                }
            }
        }, "dumpsys");
        r.setDaemon(true);
        r.start();
        try {
            r.join(4000);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
        p.destroy();
        synchronized (b) {
            return b.toString();
        }
    }

    /** Waits until Android no longer lists a closed virtual touchscreen (so the next route's device is not mistaken). */
    private void waitGone(long ms) {
        long end = System.currentTimeMillis() + ms;
        while (findDevice() != null && System.currentTimeMillis() < end) {
            sleepMs(20);
        }
    }

    private String fail(VirtualTouch t, String why) {
        if (t != null) {
            t.close();
        }
        Ln.i("touch engine: virtual touchscreen refused: " + why + "; injection stays on");
        return "touch engine: off (" + why + "; PhoneKey keeps injecting touches)";
    }

    private boolean listFailureLogged;

    /** {device id, sources} of the virtual touchscreen in Android's device list, or null. */
    private int[] findDevice() {
        try {
            int[] ids = InputDevice.getDeviceIds();
            for (int id : ids) {
                InputDevice d = InputDevice.getDevice(id);
                if (d != null && UhidTouch.NAME.equals(d.getName())) {
                    return new int[] {id, d.getSources()};
                }
            }
        } catch (Throwable e) {
            if (!listFailureLogged) {
                listFailureLogged = true;
                Ln.i("touch engine: cannot list input devices (" + e + ")");
            }
        }
        return null;
    }

    /**
     * Where Android's input dispatcher has touches going right now (the "TouchStatesByDisplay" part of dumpsys input):
     * which device is down on which window (InputWindows.touchState). For a test touch that went astray.
     */
    private static String touchedWindows() {
        String dump = dumpsys("input");
        if (dump.isEmpty()) {
            return "dumpsys input unreadable";
        }
        String s = InputWindows.touchState(dump);
        Ln.i("touch engine: dispatcher touch state: " + s);
        return s.isEmpty() ? "no touch state in dumpsys input" : "dispatcher: " + s;
    }

    /** For the diagnostic: how many input devices Android lists, and the touchscreens among them. */
    private String deviceSummary() {
        try {
            int[] ids = InputDevice.getDeviceIds();
            StringBuilder b = new StringBuilder(ids.length + " input devices listed; touchscreens:");
            for (int id : ids) {
                InputDevice d = InputDevice.getDevice(id);
                if (d != null && (d.getSources() & InputDevice.SOURCE_TOUCHSCREEN) == InputDevice.SOURCE_TOUCHSCREEN) {
                    b.append(" '").append(d.getName()).append("' (").append(id).append(")");
                }
            }
            return b.toString();
        } catch (Throwable e) {
            return "cannot list input devices (" + e + ")";
        }
    }

    /** Closes the virtual touchscreen (on disconnect too): Android cancels whatever it had down. */
    synchronized void closeEngine() {
        if (uhid != null) {
            closeUhid();
        }
    }

    private void closeUhid() {
        VirtualTouch t = uhid;
        uhid = null;
        if (checking) {
            checkAbort = true; // a running re-check is for this device
        }
        checkedRotations = 0;
        uhidDevice = -1;
        java.util.Arrays.fill(active, false);
        java.util.Arrays.fill(uTip, false);
        if (t != null) {
            Ln.i("touch engine: virtual touchscreen closed after " + t.reports() + " reports");
            t.close();
        }
    }

    /**
     * The virtual touchscreen's version of touch(): the finger's state and position change, and one report with every
     * finger that is down (a lifting finger once more, tip off) goes to the kernel at once. No MoveGate, nanosecond
     * stamps, flush or even turns here: the kernel stamps the report, and Android's InputReader does the rest.
     */
    private void uhidTouch(int action, int id, float x, float y) {
        MotionEvent.PointerCoords c = coords[id];
        int lifting = -1;
        switch (action) {
            case ACTION_DOWN:
                active[id] = true;
                uTip[id] = true;
                break;
            case ACTION_MOVE:
                if (!active[id]) {
                    return;
                }
                break;
            case ACTION_UP:
                if (!active[id]) {
                    return;
                }
                uTip[id] = false;
                lifting = id;
                break;
            default:
                return;
        }
        c.x = x;
        c.y = y;
        UhidTouch.toRaw(x, y, dispRot, dispW, dispH, uRaw);
        uRx[id] = uRaw[0];
        uRy[id] = uRaw[1];
        int n = 0;
        for (int i = 0; i < MAX_POINTERS; i++) {
            if ((active[i] && uTip[i]) || i == lifting) {
                uIds[n++] = i;
            }
        }
        if (lifting >= 0) {
            active[lifting] = false;
        }
        try {
            uhid.send(uIds, n, uTip, uRx, uRy);
        } catch (IOException e) {
            String msg = "touch engine: off (the virtual touchscreen stopped: " + e.getMessage()
                    + "; PhoneKey is back to injecting touches)";
            Ln.i(msg);
            closeUhid();
            pendingError = msg;
        }
    }

    private static void sleepMs(long ms) {
        try {
            Thread.sleep(ms);
        } catch (InterruptedException ignored) {
            Thread.currentThread().interrupt();
        }
    }

    /** Once, at start: how precisely events can be stamped, whether the clocks agree, and the resampling switch. */
    private void probeTiming() {
        try {
            nano = NanoEvents.probe();
            Ln.i("touch timing: ns stamps work (" + nano.how + ")");
        } catch (Throwable t) {
            nano = null;
            nanoWhy = t.getMessage() != null ? t.getMessage() : t.toString();
            Ln.i("touch timing: ns stamps unavailable (" + nanoWhy + "), ms stamps only");
        }
        // Stamps come from System.nanoTime(); the input system compares event times with uptimeMillis().
        long up = SystemClock.uptimeMillis();
        long nanoMs = System.nanoTime() / MoveGate.MS;
        if (Math.abs(nanoMs - up) > 250) {
            clockOk = false;
            Ln.e("System.nanoTime() is " + (nanoMs - up) + " ms off uptimeMillis()", null);
        }
        Ln.i("input resampling: ro.input.resampling='" + property("ro.input.resampling")
                + "' (empty: default, on), ro.input.noresample='" + property("ro.input.noresample") + "'");
    }

    private static String property(String key) {
        try {
            Class<?> cls = Class.forName("android.os.SystemProperties");
            return (String) cls.getMethod("get", String.class, String.class).invoke(null, key, "");
        } catch (Throwable t) {
            return "unreadable: " + t.getClass().getSimpleName();
        }
    }

    private static String ms(long us) {
        return (us / 1000.0) + " ms";
    }

    private void report(Throwable t) {
        if (errorReported) {
            return;
        }
        errorReported = true;
        String msg;
        if (t instanceof SecurityException) {
            msg = "Android refused input injection (INJECT_EVENTS). On Xiaomi/Redmi/POCO enable "
                    + "'USB debugging (Security settings)' in Developer options; on OPPO/Realme/OnePlus enable "
                    + "'Disable permission monitoring'. Then unplug and reconnect.";
        } else {
            msg = "Input injection failed: " + t;
        }
        Ln.e(msg, t);
        pendingError = msg;
    }
}

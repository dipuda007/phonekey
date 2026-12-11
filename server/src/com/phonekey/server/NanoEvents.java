package com.phonekey.server;

import android.view.InputDevice;
import android.view.MotionEvent;

import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;

/**
 * MotionEvents with nanosecond times. MotionEvent.obtain() takes milliseconds only, so the event is made
 * that way first and then set up again, with the same values but nanosecond times, through the private
 * native MotionEvent.nativeInitialize (reflection). Android 10 added the display id and the
 * classification to its parameters, so it is found by its parameter types and probe() checks the result.
 */
final class NanoEvents {
    private static final long PROBE_DOWN_NS = 123456789123L;
    private static final long PROBE_EVENT_NS = 123459135801L;

    /** How it works, for the log: "nativeInitialize, 9 ints". */
    final String how;

    private final Method init;
    private final Field nativePtr;
    private final int ints;
    private final Object[] args;

    private NanoEvents(Method init, Field nativePtr, int ints) {
        this.init = init;
        this.nativePtr = nativePtr;
        this.ints = ints;
        this.args = new Object[10 + ints];
        this.how = "nativeInitialize, " + ints + " ints";
    }

    /** Finds nativeInitialize and checks that it really stores nanoseconds; the message says why not. */
    static NanoEvents probe() throws Exception {
        Method init = null;
        StringBuilder seen = new StringBuilder();
        for (Method m : MotionEvent.class.getDeclaredMethods()) {
            if (!m.getName().equals("nativeInitialize")) {
                continue;
            }
            if (Modifier.isStatic(m.getModifiers()) && matches(m)) {
                init = m;
                break;
            }
            seen.append(seen.length() == 0 ? " (found " : ", ").append(describe(m));
        }
        if (init == null) {
            throw new Exception("MotionEvent.nativeInitialize not found" + (seen.length() == 0 ? "" : seen + ")"));
        }
        int ints = init.getParameterTypes().length - 10;
        if (ints != 7 && ints != 9) {
            throw new Exception("MotionEvent.nativeInitialize takes " + ints + " ints, expected 7 or 9");
        }
        init.setAccessible(true);
        Field ptr;
        try {
            ptr = MotionEvent.class.getDeclaredField("mNativePtr");
        } catch (NoSuchFieldException e) {
            throw new Exception("MotionEvent.mNativePtr not found");
        }
        if (ptr.getType() != long.class) {
            throw new Exception("MotionEvent.mNativePtr is a " + ptr.getType());
        }
        ptr.setAccessible(true);
        NanoEvents nano = new NanoEvents(init, ptr, ints);

        // One finger down, with times that only survive whole if the nanoseconds are stored.
        MotionEvent.PointerProperties[] props = {new MotionEvent.PointerProperties()};
        MotionEvent.PointerCoords[] coords = {new MotionEvent.PointerCoords()};
        MotionEvent event = MotionEvent.obtain(1, 2, MotionEvent.ACTION_DOWN, 1, props, coords, 0, 0, 1f, 1f, 0, 0,
                InputDevice.SOURCE_TOUCHSCREEN, 0);
        if (event == null) {
            throw new Exception("MotionEvent.obtain failed");
        }
        try {
            if (!nano.stamp(event, MotionEvent.ACTION_DOWN, 1, props, coords, PROBE_DOWN_NS, PROBE_EVENT_NS)) {
                throw new Exception("MotionEvent.nativeInitialize failed on the test event");
            }
            long eventNs = eventTimeNs(event);
            if (eventNs != PROBE_EVENT_NS) {
                throw new Exception("the event time reads back as " + eventNs + " ns, not " + PROBE_EVENT_NS);
            }
            if (event.getDownTime() != PROBE_DOWN_NS / MoveGate.MS) {
                throw new Exception("the down time reads back as " + event.getDownTime() + " ms, not "
                        + PROBE_DOWN_NS / MoveGate.MS);
            }
            // the other fields must have landed where they belong as well
            if (event.getAction() != MotionEvent.ACTION_DOWN || event.getSource() != InputDevice.SOURCE_TOUCHSCREEN
                    || event.getDeviceId() != 0 || event.getPointerCount() != 1
                    || event.getXPrecision() != 1f || event.getYPrecision() != 1f) {
                throw new Exception("the test event reads back wrong: action " + event.getAction() + ", source "
                        + event.getSource() + ", device " + event.getDeviceId() + ", pointers "
                        + event.getPointerCount() + ", precision " + event.getXPrecision() + "/" + event.getYPrecision());
            }
        } finally {
            event.recycle();
        }
        return nano;
    }

    /** long, int x K, float x 4, long, long, int, PointerProperties[], PointerCoords[] -> long */
    private static boolean matches(Method m) {
        Class<?>[] t = m.getParameterTypes();
        int k = t.length - 10;
        if (k < 1 || m.getReturnType() != long.class || t[0] != long.class) {
            return false;
        }
        for (int i = 1; i <= k; i++) {
            if (t[i] != int.class) {
                return false;
            }
        }
        for (int i = k + 1; i <= k + 4; i++) {
            if (t[i] != float.class) {
                return false;
            }
        }
        return t[k + 5] == long.class && t[k + 6] == long.class && t[k + 7] == int.class
                && t[k + 8] == MotionEvent.PointerProperties[].class && t[k + 9] == MotionEvent.PointerCoords[].class;
    }

    /** "(long, int x9, float x4, ...)": what a signature is made of, for a log line. */
    private static String describe(Method m) {
        StringBuilder sb = new StringBuilder("(");
        Class<?>[] t = m.getParameterTypes();
        for (int i = 0; i < t.length; ) {
            int run = 1;
            while (i + run < t.length && t[i + run] == t[i]) {
                run++;
            }
            sb.append(i == 0 ? "" : ", ").append(t[i].getSimpleName()).append(run > 1 ? " x" + run : "");
            i += run;
        }
        return sb.append(") -> ").append(m.getReturnType().getSimpleName()).toString();
    }

    private static long eventTimeNs(MotionEvent event) throws Exception {
        Method m;
        try {
            m = MotionEvent.class.getMethod("getEventTimeNano"); // hidden, Android 4.1 to 14
        } catch (NoSuchMethodException e) {
            m = MotionEvent.class.getMethod("getEventTimeNanos"); // public since Android 14
        }
        return (Long) m.invoke(event);
    }

    /**
     * Sets the event up again with the given nanosecond times. The other fields are what Injector gives
     * MotionEvent.obtain(). False: Android refused, and the event keeps its millisecond times.
     */
    boolean stamp(MotionEvent event, int action, int n, MotionEvent.PointerProperties[] props,
                  MotionEvent.PointerCoords[] coords, long downNs, long eventNs) {
        try {
            long ptr = nativePtr.getLong(event);
            if (ptr == 0) {
                return false;
            }
            Object[] a = args;
            int i = 0;
            a[i++] = ptr;
            a[i++] = 0;                                  // device id
            a[i++] = InputDevice.SOURCE_TOUCHSCREEN;
            if (ints == 9) {
                a[i++] = 0;                              // display id
            }
            a[i++] = action;
            a[i++] = 0;                                  // flags
            a[i++] = 0;                                  // edge flags
            a[i++] = 0;                                  // meta state
            a[i++] = 0;                                  // button state
            if (ints == 9) {
                a[i++] = 0;                              // classification
            }
            a[i++] = 0f;                                 // x offset
            a[i++] = 0f;                                 // y offset
            a[i++] = 1f;                                 // x precision
            a[i++] = 1f;                                 // y precision
            a[i++] = downNs;
            a[i++] = eventNs;
            a[i++] = n;
            a[i++] = props;
            a[i] = coords;
            Object result = init.invoke(null, a);        // the event's own pointer; 0: it failed
            return result instanceof Long && (Long) result == ptr;
        } catch (Throwable t) {
            return false;
        }
    }
}

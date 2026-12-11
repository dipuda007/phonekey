package android.view;

import java.util.HashMap;
import java.util.Map;

/**
 * Desktop test stand-in (never part of the server jar): the part of MotionEvent that NanoEvents uses, with
 * the private nativeInitialize of Android 10 to 16 (display id and classification: 9 ints) as plain Java.
 */
public final class MotionEvent {
    public static final int ACTION_DOWN = 0;
    public static final int ACTION_POINTER_DOWN = 5;

    public static final class PointerProperties {
        public int id;

        public PointerProperties() {
        }
    }

    public static final class PointerCoords {
        public float x;

        public PointerCoords() {
        }
    }

    /** What the native MotionEvent holds. */
    private static final class Fields {
        int deviceId;
        int source;
        int action;
        int pointerCount;
        float xPrecision;
        float yPrecision;
        long downNs;
        long eventNs;
    }

    private static final Map<Long, Fields> NATIVE = new HashMap<Long, Fields>();
    private static long nextPtr = 4096;

    /** While set, nativeInitialize fails the way the real one does: it returns 0. */
    public static boolean refuse;

    private long mNativePtr;

    public static MotionEvent obtain(long downTime, long eventTime, int action, int pointerCount,
                                     PointerProperties[] pointerProperties, PointerCoords[] pointerCoords,
                                     int metaState, int buttonState, float xPrecision, float yPrecision,
                                     int deviceId, int edgeFlags, int source, int flags) {
        MotionEvent ev = new MotionEvent();
        ev.mNativePtr = nativeInitialize(ev.mNativePtr, deviceId, source, 0, action, flags, edgeFlags, metaState,
                buttonState, 0, 0, 0, xPrecision, yPrecision, downTime * 1000000L, eventTime * 1000000L,
                pointerCount, pointerProperties, pointerCoords);
        return ev;
    }

    public void recycle() {
    }

    public long getDownTime() {
        return NATIVE.get(mNativePtr).downNs / 1000000L;
    }

    public long getEventTimeNano() {
        return NATIVE.get(mNativePtr).eventNs;
    }

    public int getAction() {
        return NATIVE.get(mNativePtr).action;
    }

    public int getSource() {
        return NATIVE.get(mNativePtr).source;
    }

    public int getDeviceId() {
        return NATIVE.get(mNativePtr).deviceId;
    }

    public int getPointerCount() {
        return NATIVE.get(mNativePtr).pointerCount;
    }

    public float getXPrecision() {
        return NATIVE.get(mNativePtr).xPrecision;
    }

    public float getYPrecision() {
        return NATIVE.get(mNativePtr).yPrecision;
    }

    private static long nativeInitialize(long nativePtr,
            int deviceId, int source, int displayId, int action, int flags, int edgeFlags,
            int metaState, int buttonState, int classification,
            float xOffset, float yOffset, float xPrecision, float yPrecision,
            long downTimeNanos, long eventTimeNanos,
            int pointerCount, PointerProperties[] pointerIds, PointerCoords[] pointerCoords) {
        if (refuse) {
            return 0;
        }
        long ptr = nativePtr != 0 ? nativePtr : nextPtr++;
        Fields f = new Fields();
        f.deviceId = deviceId;
        f.source = source;
        f.action = action;
        f.pointerCount = pointerCount;
        f.xPrecision = xPrecision;
        f.yPrecision = yPrecision;
        f.downNs = downTimeNanos;
        f.eventNs = eventTimeNanos;
        NATIVE.put(ptr, f);
        return ptr;
    }
}

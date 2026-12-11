package android.view;

/**
 * Desktop test stand-in (never part of the server jar): a MotionEvent whose nativeInitialize has 7 ints, like
 * Android 9's, but a different meaning (a display id in place of the button state), as a modified Android
 * might have. The count looks right, so only reading the test event back can show it is wrong: NanoEvents must
 * refuse it and say why, so the server falls back to millisecond stamps.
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
        public PointerCoords() {
        }
    }

    public static boolean refuse; // only here so that NanoEventsTest compiles against this stand-in too

    private long mNativePtr;

    public static MotionEvent obtain(long downTime, long eventTime, int action, int pointerCount,
                                     PointerProperties[] pointerProperties, PointerCoords[] pointerCoords,
                                     int metaState, int buttonState, float xPrecision, float yPrecision,
                                     int deviceId, int edgeFlags, int source, int flags) {
        MotionEvent ev = new MotionEvent();
        ev.mNativePtr = nativeInitialize(ev.mNativePtr, deviceId, source, 0, action, flags, edgeFlags, metaState,
                0, 0, xPrecision, yPrecision, downTime * 1000000L, eventTime * 1000000L, pointerCount,
                pointerProperties, pointerCoords);
        return ev;
    }

    public void recycle() {
    }

    // never reached: NanoEvents refuses this layout before it reads anything back
    public long getDownTime() {
        return 0;
    }

    public long getEventTimeNano() {
        return 0;
    }

    public int getAction() {
        return 0;
    }

    public int getSource() {
        return 0;
    }

    public int getDeviceId() {
        return 0;
    }

    public int getPointerCount() {
        return 0;
    }

    public float getXPrecision() {
        return 0;
    }

    public float getYPrecision() {
        return 0;
    }

    private static long nativeInitialize(long nativePtr,
            int deviceId, int source, int displayId, int action, int flags, int edgeFlags, int metaState,
            float xOffset, float yOffset, float xPrecision, float yPrecision,
            long downTimeNanos, long eventTimeNanos,
            int pointerCount, PointerProperties[] pointerIds, PointerCoords[] pointerCoords) {
        return 1;
    }
}

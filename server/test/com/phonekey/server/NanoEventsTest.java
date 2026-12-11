package com.phonekey.server;

import android.view.InputDevice;
import android.view.MotionEvent;

/**
 * Desktop test of NanoEvents against stand-ins for android.view.MotionEvent (server/test/fake7, fake9, fake8,
 * fakeshift) that have the private nativeInitialize of Android 9, Android 10 to 16, a count of ints no Android
 * has, and Android 9's count with another meaning. tests/test_server_jvm.py compiles it once per stand-in and
 * runs it with "7", "9", "unknown" or "shifted". The real Android 9 runtime (7 ints) is checked by running
 * the server on an Android 9 test device.
 */
public final class NanoEventsTest {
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
        String layout = args[0];
        if (layout.equals("unknown") || layout.equals("shifted")) {
            try {
                NanoEvents.probe();
                check(false, "a nativeInitialize that is not understood must be refused");
            } catch (Exception e) {
                // "unknown": the count of ints is named; "shifted": the count is right, the read-back is not
                String want = layout.equals("unknown") ? "takes 8 ints" : "reads back";
                check(String.valueOf(e.getMessage()).contains(want), "the reason says why (" + want + "): " + e.getMessage());
            }
        } else {
            known(layout);
        }
        System.out.println("nano events test (" + layout + "): " + checks + " checks, " + failures + " failed");
        System.exit(failures == 0 ? 0 : 1);
    }

    static void known(String ints) throws Exception {
        NanoEvents nano = NanoEvents.probe();
        check(nano.how.equals("nativeInitialize, " + ints + " ints"), "how: " + nano.how);

        // a live-looking event: two fingers, the second one landing
        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[10];
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[10];
        for (int i = 0; i < 2; i++) {
            props[i] = new MotionEvent.PointerProperties();
            props[i].id = i;
            coords[i] = new MotionEvent.PointerCoords();
        }
        int action = MotionEvent.ACTION_POINTER_DOWN | (1 << 8);
        long downNs = 5000123456L;
        long eventNs = 7250000789L;
        MotionEvent ev = MotionEvent.obtain(downNs / 1000000, eventNs / 1000000, action, 2, props, coords, 0, 0, 1f, 1f,
                0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        check(ev.getEventTimeNano() == 7250000000L, "made the normal way, the event time is whole ms");

        check(nano.stamp(ev, action, 2, props, coords, downNs, eventNs), "stamp works");
        check(ev.getEventTimeNano() == eventNs, "event time in ns: " + ev.getEventTimeNano());
        check(ev.getDownTime() == downNs / 1000000, "down time: " + ev.getDownTime());
        check(ev.getAction() == action, "action: " + ev.getAction());
        check(ev.getSource() == InputDevice.SOURCE_TOUCHSCREEN && ev.getDeviceId() == 0, "source and device");
        check(ev.getPointerCount() == 2, "pointers: " + ev.getPointerCount());
        check(ev.getXPrecision() == 1f && ev.getYPrecision() == 1f, "precision");

        // Android refusing (nativeInitialize returns 0) is reported, and the event keeps what it had
        long before = ev.getEventTimeNano();
        MotionEvent.refuse = true;
        check(!nano.stamp(ev, action, 2, props, coords, downNs, eventNs + 1000), "a refusal is reported");
        MotionEvent.refuse = false;
        check(ev.getEventTimeNano() == before, "and the event is left alone");
        ev.recycle();
    }
}

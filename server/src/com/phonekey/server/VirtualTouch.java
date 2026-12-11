package com.phonekey.server;

import java.io.IOException;

/**
 * A virtual touchscreen in the phone's kernel (PhoneKey v27): UinputTouch (/dev/uinput through Android's uinput
 * command; the tester's Redmi) or UhidTouch (/dev/uhid with the hid-multitouch driver). Fingers are pointer ids 0..9;
 * positions are raw panel units in the panel's natural orientation (UhidTouch.toRaw).
 */
interface VirtualTouch {
    /** One frame: fingers ids[0..n), each down (tip) or lifting once, at rx/ry (indexed by id). */
    void send(int[] ids, int n, boolean[] tip, int[] rx, int[] ry) throws IOException;

    /** Removes the device: Android cancels whatever it had down. */
    void close();

    long reports();

    /** "uinput" or "uhid". */
    String route();

    /** For a failure message: what the route knows about its state. */
    String diagnostics();
}

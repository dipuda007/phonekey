package com.phonekey.server;

import java.io.IOException;
import java.io.RandomAccessFile;

/**
 * PhoneKey v27's "virtual touchscreen" touch engine: a HID multi-touch digitizer made through /dev/uhid.
 *
 * The classic engine injects finger MotionEvents through InputManager.injectInputEvent: they enter Android's input
 * dispatcher directly, marked as injected, from no real device. This engine instead makes the Linux kernel itself see
 * a touchscreen (the hid-multitouch driver binds to the report descriptor below) and writes HID reports to it. The
 * touches then travel the same road as a physical finger: evdev, Android's InputReader (which turns raw panel
 * coordinates into screen coordinates for the current rotation, assigns pointer ids and stamps kernel times),
 * the dispatcher and the game, from a device with its own id and the TOUCHSCREEN source.
 *
 * The device is named as PhoneKey's (it is not made to look like the phone's own panel). It goes away when this
 * process ends: the kernel destroys a uhid device when its file is closed, and Android cancels its touches.
 *
 * What it cannot do, unlike injection: positions past the screen edge (a panel has none: they are clamped), choosing
 * pointer ids (Android gives the lowest free id), event time stamps (the kernel stamps them when written).
 *
 * This file has no Android imports, so the report bytes and the rotation maths are tested on the desktop JVM
 * (UhidTouchTest).
 */
final class UhidTouch implements VirtualTouch {
    static final String NAME = "PhoneKey virtual touchscreen";
    static final int MAX_CONTACTS = 10;
    static final int LOGICAL_MAX = 32767;
    static final int RAW_SPAN = LOGICAL_MAX + 1;
    static final int REPORT_ID = 1;
    static final int CONTACT_BYTES = 6;                              // tip byte, contact id, x (u16), y (u16)
    static final int REPORT_SIZE = 1 + MAX_CONTACTS * CONTACT_BYTES + 1; // report id, contacts, contact count

    static final int BUS_VIRTUAL = 0x06;  // linux/input.h: not USB or Bluetooth, so Android counts it as internal
    static final int VENDOR = 0x1209;     // pid.codes (open source vendor id)
    static final int PRODUCT = 0x504B;    // "PK"

    // linux/uhid.h event types
    static final int UHID_DESTROY = 1;
    static final int UHID_START = 2;
    static final int UHID_STOP = 3;
    static final int UHID_OPEN = 4;
    static final int UHID_CLOSE = 5;
    static final int UHID_OUTPUT = 6;
    static final int UHID_GET_REPORT = 9;
    static final int UHID_GET_REPORT_REPLY = 10;
    static final int UHID_CREATE2 = 11;
    static final int UHID_INPUT2 = 12;
    static final int UHID_SET_REPORT = 13;
    static final int UHID_SET_REPORT_REPLY = 14;
    /** sizeof(struct uhid_event): u32 type + the largest member, uhid_create2_req (packed). */
    static final int EVENT_SIZE = 4 + 128 + 64 + 64 + 2 + 2 + 4 * 4 + 4096;
    private static final int EIO = 5;

    /** The file the device lives in (the real one is /dev/uhid). */
    interface Io {
        void write(byte[] b, int len) throws IOException;

        /** Blocks until the kernel has an event; returns its length, or -1 when the file is closed. */
        int read(byte[] b) throws IOException;

        void close();
    }

    static final class DevUhid implements Io {
        private final RandomAccessFile f;

        DevUhid() throws IOException {
            f = new RandomAccessFile("/dev/uhid", "rw");
        }

        @Override
        public void write(byte[] b, int len) throws IOException {
            f.write(b, 0, len);
        }

        @Override
        public int read(byte[] b) throws IOException {
            return f.read(b, 0, b.length);
        }

        @Override
        public void close() {
            try {
                f.close();
            } catch (IOException ignored) {
                // gone anyway
            }
        }
    }

    // ---------------------------------------------------------------- the report descriptor

    /**
     * A touch screen (Digitizer page, usage Touch Screen, so the kernel marks it INPUT_PROP_DIRECT and Android treats it
     * as a touchscreen) with MAX_CONTACTS finger collections: tip switch, contact identifier, X, Y (0..32767 across the
     * panel in its natural orientation), and a contact count. The Contact Identifier usage makes the HID core put it in
     * the multitouch group, so hid-multitouch drives it. No feature reports: the driver then asks nothing back.
     */
    static byte[] reportDescriptor() {
        Bytes d = new Bytes();
        d.add(0x05, 0x0D);             // Usage Page (Digitizer)
        d.add(0x09, 0x04);             // Usage (Touch Screen)
        d.add(0xA1, 0x01);             // Collection (Application)
        d.add(0x85, REPORT_ID);        //   Report ID
        for (int i = 0; i < MAX_CONTACTS; i++) {
            d.add(0x09, 0x22);         //   Usage (Finger)
            d.add(0xA1, 0x02);         //   Collection (Logical)
            d.add(0x09, 0x42);         //     Usage (Tip Switch)
            d.add(0x15, 0x00);         //     Logical Minimum (0)
            d.add(0x25, 0x01);         //     Logical Maximum (1)
            d.add(0x75, 0x01);         //     Report Size (1)
            d.add(0x95, 0x01);         //     Report Count (1)
            d.add(0x81, 0x02);         //     Input (Data, Var, Abs)
            d.add(0x75, 0x07);         //     Report Size (7)
            d.add(0x81, 0x03);         //     Input (Const): padding
            d.add(0x09, 0x51);         //     Usage (Contact Identifier)
            d.add(0x25, 0x7F);         //     Logical Maximum (127)
            d.add(0x75, 0x08);         //     Report Size (8)
            d.add(0x81, 0x02);         //     Input (Data, Var, Abs)
            d.add(0x05, 0x01);         //     Usage Page (Generic Desktop)
            d.add(0x26, LOGICAL_MAX & 0xFF, LOGICAL_MAX >> 8); // Logical Maximum (32767)
            d.add(0x75, 0x10);         //     Report Size (16)
            d.add(0x09, 0x30);         //     Usage (X)
            d.add(0x81, 0x02);         //     Input (Data, Var, Abs)
            d.add(0x09, 0x31);         //     Usage (Y)
            d.add(0x81, 0x02);         //     Input (Data, Var, Abs)
            d.add(0x05, 0x0D);         //     Usage Page (Digitizer)
            d.add(0xC0);               //   End Collection
        }
        d.add(0x09, 0x54);             //   Usage (Contact Count)
        d.add(0x25, 0x7F);             //   Logical Maximum (127)
        d.add(0x75, 0x08);             //   Report Size (8)
        d.add(0x95, 0x01);             //   Report Count (1)
        d.add(0x81, 0x02);             //   Input (Data, Var, Abs)
        d.add(0xC0);                   // End Collection
        return d.toArray();
    }

    // ---------------------------------------------------------------- coordinates

    /**
     * Screen pixels of the display as it is now (w x h, rotation 0..3) to raw panel units in the panel's natural
     * orientation, the inverse of what Android's InputReader does for an internal, orientation-aware touchscreen
     * (TouchInputMapper: 90: x = rawY, y = W - rawX; 180: both flipped; 270: x = H - rawY, y = rawX). Positions past
     * the edge are clamped: a panel has nothing there. out[0] = raw x, out[1] = raw y.
     */
    static void toRaw(float x, float y, int rotation, int w, int h, int[] out) {
        double fx = x / (double) w; // across the screen as it is shown
        double fy = y / (double) h;
        double rx;
        double ry;
        switch (rotation & 3) {
            case 1:
                rx = 1 - fy;
                ry = fx;
                break;
            case 2:
                rx = 1 - fx;
                ry = 1 - fy;
                break;
            case 3:
                rx = fy;
                ry = 1 - fx;
                break;
            default:
                rx = fx;
                ry = fy;
                break;
        }
        out[0] = clampRaw(rx);
        out[1] = clampRaw(ry);
    }

    /** The other way round (the self-check's expected screen position): raw panel units to screen pixels. */
    static void toScreen(int rawX, int rawY, int rotation, int w, int h, float[] out) {
        double rx = rawX / (double) RAW_SPAN;
        double ry = rawY / (double) RAW_SPAN;
        double fx;
        double fy;
        switch (rotation & 3) {
            case 1:
                fx = ry;
                fy = 1 - rx;
                break;
            case 2:
                fx = 1 - rx;
                fy = 1 - ry;
                break;
            case 3:
                fx = 1 - ry;
                fy = rx;
                break;
            default:
                fx = rx;
                fy = ry;
                break;
        }
        out[0] = (float) (fx * w);
        out[1] = (float) (fy * h);
    }

    private static int clampRaw(double f) {
        long v = Math.round(f * RAW_SPAN);
        return (int) Math.max(0, Math.min(LOGICAL_MAX, v));
    }

    // ---------------------------------------------------------------- reports and uhid events

    /**
     * One input report: the contacts in `ids` (pointer ids, at most MAX_CONTACTS), each down (tip) or lifting, at raw
     * positions rx/ry indexed by pointer id. The contact count says how many entries are valid (the driver ignores
     * the rest), so a finger missing from the list would stay down: lifting ones are sent with the tip off once.
     */
    static int report(byte[] out, int[] ids, int n, boolean[] tip, int[] rx, int[] ry) {
        java.util.Arrays.fill(out, 0, REPORT_SIZE, (byte) 0);
        out[0] = (byte) REPORT_ID;
        int count = Math.min(n, MAX_CONTACTS);
        for (int k = 0; k < count; k++) {
            int id = ids[k];
            int o = 1 + k * CONTACT_BYTES;
            out[o] = (byte) (tip[id] ? 1 : 0);
            out[o + 1] = (byte) id;
            out[o + 2] = (byte) rx[id];
            out[o + 3] = (byte) (rx[id] >> 8);
            out[o + 4] = (byte) ry[id];
            out[o + 5] = (byte) (ry[id] >> 8);
        }
        out[REPORT_SIZE - 1] = (byte) count;
        return REPORT_SIZE;
    }

    /** UHID_CREATE2: name, phys, uniq, rd_size, bus, vendor, product, version, country, rd_data. */
    static byte[] create2(String name, byte[] descriptor) {
        Bytes e = new Bytes();
        e.u32(UHID_CREATE2);
        e.text(name, 128);
        e.text("phonekey/uhid0", 64);
        e.text("", 64);
        e.u16(descriptor.length);
        e.u16(BUS_VIRTUAL);
        e.u32(VENDOR);
        e.u32(PRODUCT);
        e.u32(1);
        e.u32(0);
        e.raw(descriptor);
        return e.toArray();
    }

    /** UHID_INPUT2 with `len` bytes of `data`, written into `out`; returns the event length. */
    static int input2(byte[] out, byte[] data, int len) {
        put32(out, 0, UHID_INPUT2);
        out[4] = (byte) len;
        out[5] = (byte) (len >> 8);
        System.arraycopy(data, 0, out, 6, len);
        return 6 + len;
    }

    static byte[] destroy() {
        byte[] b = new byte[4];
        put32(b, 0, UHID_DESTROY);
        return b;
    }

    /**
     * The reply to an event the kernel sent (a GET_REPORT or SET_REPORT: the driver asking for a feature report),
     * or null when none is needed. This device has no feature reports: the answer is an I/O error, at once, so the
     * driver does not wait for its timeout.
     */
    static byte[] replyTo(byte[] ev, int len) {
        if (len < 8) {
            return null;
        }
        int type = get32(ev, 0);
        int id = get32(ev, 4);
        if (type == UHID_GET_REPORT) {
            byte[] r = new byte[4 + 4 + 2 + 2];
            put32(r, 0, UHID_GET_REPORT_REPLY);
            put32(r, 4, id);
            r[8] = (byte) EIO;
            return r;
        }
        if (type == UHID_SET_REPORT) {
            byte[] r = new byte[4 + 4 + 2];
            put32(r, 0, UHID_SET_REPORT_REPLY);
            put32(r, 4, id);
            r[8] = (byte) EIO;
            return r;
        }
        return null;
    }

    static void put32(byte[] b, int o, int v) {
        b[o] = (byte) v;
        b[o + 1] = (byte) (v >> 8);
        b[o + 2] = (byte) (v >> 16);
        b[o + 3] = (byte) (v >> 24);
    }

    static int get32(byte[] b, int o) {
        return (b[o] & 0xFF) | (b[o + 1] & 0xFF) << 8 | (b[o + 2] & 0xFF) << 16 | (b[o + 3] & 0xFF) << 24;
    }

    // ---------------------------------------------------------------- the device

    private final Io io;
    private final Object writeLock = new Object();
    private final byte[] reportBuf = new byte[REPORT_SIZE];
    private final byte[] eventBuf = new byte[6 + REPORT_SIZE];
    private volatile boolean closed;
    volatile boolean started;   // UHID_START: the kernel driver bound
    volatile boolean opened;    // UHID_OPEN: someone (Android's EventHub) opened the input device
    volatile long reports;

    private UhidTouch(Io io) {
        this.io = io;
    }

    /** Opens /dev/uhid (or `io`) and creates the device. Throws when the file cannot be opened or written. */
    static UhidTouch create(Io io) throws IOException {
        UhidTouch t = new UhidTouch(io);
        byte[] c = create2(NAME, reportDescriptor());
        io.write(c, c.length);
        t.startReader();
        return t;
    }

    private void startReader() {
        Thread r = new Thread(new Runnable() {
            @Override
            public void run() {
                byte[] ev = new byte[EVENT_SIZE];
                while (!closed) {
                    int n;
                    try {
                        n = io.read(ev);
                    } catch (IOException e) {
                        if (!closed) {
                            Ln.i("touch engine: uhid read ended (" + e.getMessage() + ")");
                        }
                        return;
                    }
                    if (n < 0) {
                        return;
                    }
                    if (n < 4) {
                        continue;
                    }
                    int type = get32(ev, 0);
                    if (type == UHID_START) {
                        started = true;
                    } else if (type == UHID_STOP) {
                        started = false;
                    } else if (type == UHID_OPEN) {
                        opened = true;
                    } else if (type == UHID_CLOSE) {
                        opened = false;
                    }
                    byte[] reply = replyTo(ev, n);
                    if (reply != null) {
                        try {
                            synchronized (writeLock) {
                                io.write(reply, reply.length);
                            }
                        } catch (IOException e) {
                            return;
                        }
                    }
                }
            }
        }, "uhid-reader");
        r.setDaemon(true);
        r.start();
    }

    /** Writes one report (see report()). Throws when the kernel refuses it. */
    @Override
    public void send(int[] ids, int n, boolean[] tip, int[] rx, int[] ry) throws IOException {
        synchronized (writeLock) {
            if (closed) {
                throw new IOException("closed");
            }
            int len = report(reportBuf, ids, n, tip, rx, ry);
            int evLen = input2(eventBuf, reportBuf, len);
            io.write(eventBuf, evLen);
            reports++;
        }
    }

    /** Destroys the device: Android cancels whatever touches it had down. */
    @Override
    public void close() {
        synchronized (writeLock) {
            if (closed) {
                return;
            }
            closed = true;
            try {
                byte[] d = destroy();
                io.write(d, d.length);
            } catch (IOException ignored) {
                // closing the file destroys it too
            }
            io.close();
        }
    }

    boolean isClosed() {
        return closed;
    }

    @Override
    public long reports() {
        return reports;
    }

    @Override
    public String route() {
        return "uhid";
    }

    @Override
    public String diagnostics() {
        return "kernel driver bound: " + started + ", opened by Android: " + opened
                + " (no hid-multitouch driver in the kernel would explain both false)";
    }

    /** A growing little-endian byte buffer. */
    static final class Bytes {
        private byte[] b = new byte[512];
        private int n;

        void add(int... v) {
            for (int x : v) {
                put((byte) x);
            }
        }

        void u16(int v) {
            put((byte) v);
            put((byte) (v >> 8));
        }

        void u32(int v) {
            u16(v & 0xFFFF);
            u16(v >>> 16);
        }

        void text(String s, int size) {
            byte[] t;
            try {
                t = s.getBytes("UTF-8");
            } catch (java.io.UnsupportedEncodingException e) {
                t = new byte[0];
            }
            for (int i = 0; i < size; i++) {
                put(i < t.length && i < size - 1 ? t[i] : 0);
            }
        }

        void raw(byte[] r) {
            for (byte x : r) {
                put(x);
            }
        }

        private void put(byte x) {
            if (n == b.length) {
                b = java.util.Arrays.copyOf(b, n * 2);
            }
            b[n++] = x;
        }

        byte[] toArray() {
            return java.util.Arrays.copyOf(b, n);
        }
    }
}

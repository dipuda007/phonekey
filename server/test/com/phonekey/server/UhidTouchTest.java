package com.phonekey.server;

import java.io.IOException;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;

/**
 * Desktop checks of the v27 virtual touchscreen (UhidTouch): the report descriptor read the way the kernel's HID parser
 * reads it, the report bytes, the rotation maths in all four rotations, the uhid event layouts and the conversation with
 * a fake /dev/uhid. No kernel has seen this descriptor yet (none here has uhid); the phone's self-check does that.
 */
public final class UhidTouchTest {
    private static int checks;
    private static int failures;

    private static void check(boolean ok, String what) {
        checks++;
        if (!ok) {
            failures++;
            System.out.println("FAIL: " + what);
        }
    }

    /** One Input field as the HID parser lays it out: bit offset, size, usage (page << 16 | id), constant. */
    static final class Field {
        final int bit;
        final int size;
        final int usage;
        final boolean constant;
        final int logMax;

        Field(int bit, int size, int usage, boolean constant, int logMax) {
            this.bit = bit;
            this.size = size;
            this.usage = usage;
            this.constant = constant;
            this.logMax = logMax;
        }
    }

    /** A small HID report descriptor parser (short items only), enough for this descriptor. */
    static List<Field> parse(byte[] d, int[] reportIdOut, int[] collectionsOut) {
        List<Field> fields = new ArrayList<>();
        int page = 0;
        int size = 0;
        int count = 0;
        int logMax = 0;
        List<Integer> usages = new ArrayList<>();
        int bit = 0;
        int depth = 0;
        int logical = 0;
        int i = 0;
        while (i < d.length) {
            int p = d[i] & 0xFF;
            int n = p & 3;
            if (n == 3) {
                n = 4;
            }
            int type = (p >> 2) & 3;
            int tag = p >> 4;
            int v = 0;
            for (int k = 0; k < n; k++) {
                v |= (d[i + 1 + k] & 0xFF) << (8 * k);
            }
            i += 1 + n;
            if (type == 1) { // global
                if (tag == 0) {
                    page = v;
                } else if (tag == 2) {
                    logMax = v;
                } else if (tag == 7) {
                    size = v;
                } else if (tag == 8) {
                    reportIdOut[0] = v;
                } else if (tag == 9) {
                    count = v;
                }
            } else if (type == 2) { // local
                if (tag == 0) {
                    usages.add(n == 4 ? v : (page << 16) | v);
                }
            } else if (type == 0) { // main
                if (tag == 8) { // Input
                    boolean constant = (v & 1) != 0;
                    for (int k = 0; k < count; k++) {
                        int u = constant || usages.isEmpty() ? 0 : usages.get(Math.min(k, usages.size() - 1));
                        fields.add(new Field(bit, size, u, constant, logMax));
                        bit += size;
                    }
                    usages.clear();
                } else if (tag == 10) { // Collection
                    depth++;
                    if (v == 2) {
                        logical++;
                    }
                    usages.clear();
                } else if (tag == 12) { // End Collection
                    depth--;
                }
            }
        }
        check(depth == 0, "collections are closed");
        collectionsOut[0] = logical;
        return fields;
    }

    static final int TIP = 0x0D0042;
    static final int CONTACT_ID = 0x0D0051;
    static final int X = 0x010030;
    static final int Y = 0x010031;
    static final int CONTACT_COUNT = 0x0D0054;

    private static void testDescriptor() {
        byte[] d = UhidTouch.reportDescriptor();
        check((d[0] & 0xFF) == 0x05 && d[1] == 0x0D && (d[2] & 0xFF) == 0x09 && d[3] == 0x04, "starts with Digitizer / Touch Screen");
        int[] rid = {0};
        int[] logical = {0};
        List<Field> f = parse(d, rid, logical);
        check(rid[0] == UhidTouch.REPORT_ID, "report id " + rid[0]);
        check(logical[0] == UhidTouch.MAX_CONTACTS, "one logical collection per finger: " + logical[0]);
        int bits = 0;
        for (Field x : f) {
            bits += x.size;
        }
        check(bits == (UhidTouch.REPORT_SIZE - 1) * 8, "report bits " + bits + " = report size without the id");
        // per finger: tip(1) pad(7) id(8) x(16) y(16), byte aligned, at 6 bytes each
        for (int k = 0; k < UhidTouch.MAX_CONTACTS; k++) {
            int base = k * 5;
            int byteAt = k * UhidTouch.CONTACT_BYTES * 8;
            check(f.get(base).usage == TIP && f.get(base).size == 1 && f.get(base).bit == byteAt, "finger " + k + " tip");
            check(f.get(base + 1).constant && f.get(base + 1).size == 7, "finger " + k + " padding");
            check(f.get(base + 2).usage == CONTACT_ID && f.get(base + 2).size == 8 && f.get(base + 2).bit == byteAt + 8, "finger " + k + " contact id");
            check(f.get(base + 3).usage == X && f.get(base + 3).size == 16 && f.get(base + 3).bit == byteAt + 16
                    && f.get(base + 3).logMax == UhidTouch.LOGICAL_MAX, "finger " + k + " x");
            check(f.get(base + 4).usage == Y && f.get(base + 4).size == 16 && f.get(base + 4).bit == byteAt + 32
                    && f.get(base + 4).logMax == UhidTouch.LOGICAL_MAX, "finger " + k + " y");
        }
        Field cc = f.get(f.size() - 1);
        check(cc.usage == CONTACT_COUNT && cc.size == 8 && cc.bit == UhidTouch.MAX_CONTACTS * UhidTouch.CONTACT_BYTES * 8, "contact count last");
        check(d.length < 4096, "descriptor fits uhid (" + d.length + " bytes)");
    }

    private static void testReport() {
        byte[] out = new byte[UhidTouch.REPORT_SIZE];
        int[] ids = {3, 7};
        boolean[] tip = new boolean[10];
        int[] rx = new int[10];
        int[] ry = new int[10];
        tip[3] = true;
        rx[3] = 0x1234;
        ry[3] = 0x7FFF;
        tip[7] = false; // lifting
        rx[7] = 5;
        ry[7] = 6;
        int len = UhidTouch.report(out, ids, 2, tip, rx, ry);
        check(len == 62 && out[0] == 1, "report length and id");
        check(out[1] == 1 && out[2] == 3 && (out[3] & 0xFF) == 0x34 && out[4] == 0x12 && (out[5] & 0xFF) == 0xFF && out[6] == 0x7F, "contact 1 bytes");
        check(out[7] == 0 && out[8] == 7 && out[9] == 5 && out[11] == 6, "contact 2 lifting, tip off");
        check(out[61] == 2, "contact count 2");
        for (int i = 13; i < 61; i++) {
            check(out[i] == 0, "unused contact bytes are zero (" + i + ")");
        }
    }

    private static void testRotation() {
        int[] raw = new int[2];
        float[] back = new float[2];
        // natural portrait 1080 x 2400
        int[][] sizes = {{1080, 2400}, {2400, 1080}, {1080, 2400}, {2400, 1080}};
        float[][] points = {{0, 0}, {100, 200}, {539.5f, 1199.5f}, {1000, 50}, {2000, 900}};
        for (int r = 0; r < 4; r++) {
            int w = sizes[r][0];
            int h = sizes[r][1];
            for (float[] p : points) {
                if (p[0] >= w || p[1] >= h) {
                    continue;
                }
                UhidTouch.toRaw(p[0], p[1], r, w, h, raw);
                UhidTouch.toScreen(raw[0], raw[1], r, w, h, back);
                check(Math.abs(back[0] - p[0]) < 0.2 && Math.abs(back[1] - p[1]) < 0.2,
                        "rotation " + r + " round trip " + p[0] + "," + p[1] + " -> " + back[0] + "," + back[1]);
            }
        }
        // The game runs at rotation 3 (2400 x 1080): the screen's top-left is the panel's natural (0, max)
        UhidTouch.toRaw(0, 0, 3, 2400, 1080, raw);
        check(raw[0] == 0 && raw[1] == UhidTouch.LOGICAL_MAX, "rotation 3 top-left -> raw (0, max): " + raw[0] + "," + raw[1]);
        // the joystick area (left, low on the landscape screen) is near the panel's natural top-right... at rotation 3:
        UhidTouch.toRaw(0.17f * 2400, 0.79f * 1080, 3, 2400, 1080, raw);
        check(Math.abs(raw[0] / 32768.0 - 0.79) < 0.001 && Math.abs(raw[1] / 32768.0 - 0.83) < 0.001, "rotation 3 stick point");
        // rotation 1 is the mirror case
        UhidTouch.toRaw(0, 0, 1, 2400, 1080, raw);
        check(raw[0] == UhidTouch.LOGICAL_MAX && raw[1] == 0, "rotation 1 top-left -> raw (max, 0)");
        // past the edge: clamped (a panel has no off-screen)
        UhidTouch.toRaw(-500, 5000, 0, 1080, 2400, raw);
        check(raw[0] == 0 && raw[1] == UhidTouch.LOGICAL_MAX, "clamped at the panel edges");
        // every rotation gives a different raw point for an asymmetric screen point (the self-check relies on it)
        java.util.Set<String> seen = new java.util.HashSet<>();
        for (int r = 0; r < 4; r++) {
            int w = sizes[r][0];
            int h = sizes[r][1];
            UhidTouch.toRaw(0.25f * w, 0.30f * h, r, w, h, raw);
            seen.add(raw[0] + "," + raw[1]);
        }
        check(seen.size() == 4, "the probe point tells all four rotations apart");
    }

    private static void testEvents() {
        byte[] desc = UhidTouch.reportDescriptor();
        byte[] c = UhidTouch.create2("PhoneKey virtual touchscreen", desc);
        check(c.length == 4 + 128 + 64 + 64 + 2 + 2 + 16 + desc.length, "create2 length");
        check(UhidTouch.get32(c, 0) == UhidTouch.UHID_CREATE2, "create2 type");
        check(c[4] == 'P' && c[4 + 127] == 0, "name, NUL-terminated");
        int o = 4 + 128 + 64 + 64;
        check(((c[o] & 0xFF) | (c[o + 1] & 0xFF) << 8) == desc.length, "rd_size");
        check(c[o + 2] == UhidTouch.BUS_VIRTUAL && c[o + 3] == 0, "bus virtual");
        check(UhidTouch.get32(c, o + 4) == UhidTouch.VENDOR && UhidTouch.get32(c, o + 8) == UhidTouch.PRODUCT, "vendor, product");
        check(c[o + 20] == desc[0] && c[c.length - 1] == desc[desc.length - 1], "descriptor at the end");
        check(UhidTouch.EVENT_SIZE == 4376, "sizeof(struct uhid_event)");

        byte[] rep = new byte[UhidTouch.REPORT_SIZE];
        rep[0] = 1;
        rep[61] = 9;
        byte[] ev = new byte[6 + UhidTouch.REPORT_SIZE];
        int n = UhidTouch.input2(ev, rep, rep.length);
        check(n == 68 && UhidTouch.get32(ev, 0) == UhidTouch.UHID_INPUT2 && ev[4] == 62 && ev[5] == 0 && ev[6] == 1 && ev[67] == 9, "input2 layout");

        byte[] get = new byte[UhidTouch.EVENT_SIZE];
        UhidTouch.put32(get, 0, UhidTouch.UHID_GET_REPORT);
        UhidTouch.put32(get, 4, 0x01020304);
        byte[] reply = UhidTouch.replyTo(get, get.length);
        check(reply != null && UhidTouch.get32(reply, 0) == UhidTouch.UHID_GET_REPORT_REPLY && UhidTouch.get32(reply, 4) == 0x01020304
                && reply[8] == 5, "GET_REPORT answered with EIO at once");
        UhidTouch.put32(get, 0, UhidTouch.UHID_SET_REPORT);
        reply = UhidTouch.replyTo(get, get.length);
        check(reply != null && UhidTouch.get32(reply, 0) == UhidTouch.UHID_SET_REPORT_REPLY && reply.length == 10, "SET_REPORT answered");
        UhidTouch.put32(get, 0, UhidTouch.UHID_START);
        check(UhidTouch.replyTo(get, get.length) == null, "START needs no answer");
    }

    /** A fake /dev/uhid: records writes, hands out queued kernel events. */
    static final class FakeIo implements UhidTouch.Io {
        final List<byte[]> writes = new ArrayList<>();
        final LinkedBlockingQueue<byte[]> kernel = new LinkedBlockingQueue<>();
        volatile boolean closed;

        @Override
        public synchronized void write(byte[] b, int len) {
            writes.add(java.util.Arrays.copyOf(b, len));
        }

        @Override
        public int read(byte[] b) throws IOException {
            try {
                byte[] e = null;
                while (e == null) {
                    if (closed) {
                        return -1;
                    }
                    e = kernel.poll(20, TimeUnit.MILLISECONDS);
                }
                System.arraycopy(e, 0, b, 0, e.length);
                return e.length;
            } catch (InterruptedException ex) {
                return -1;
            }
        }

        @Override
        public void close() {
            closed = true;
        }

        synchronized int type(int i) {
            return UhidTouch.get32(writes.get(i), 0);
        }

        synchronized int count() {
            return writes.size();
        }
    }

    private static void testDevice() throws Exception {
        FakeIo io = new FakeIo();
        UhidTouch t = UhidTouch.create(io);
        check(io.count() == 1 && io.type(0) == UhidTouch.UHID_CREATE2, "create writes CREATE2");
        byte[] start = new byte[UhidTouch.EVENT_SIZE];
        UhidTouch.put32(start, 0, UhidTouch.UHID_START);
        io.kernel.add(start);
        byte[] open = new byte[UhidTouch.EVENT_SIZE];
        UhidTouch.put32(open, 0, UhidTouch.UHID_OPEN);
        io.kernel.add(open);
        byte[] get = new byte[UhidTouch.EVENT_SIZE];
        UhidTouch.put32(get, 0, UhidTouch.UHID_GET_REPORT);
        UhidTouch.put32(get, 4, 77);
        io.kernel.add(get);
        long end = System.currentTimeMillis() + 2000;
        while ((!t.opened || io.count() < 2) && System.currentTimeMillis() < end) {
            Thread.sleep(5);
        }
        check(t.started && t.opened, "START and OPEN seen");
        check(io.count() == 2 && io.type(1) == UhidTouch.UHID_GET_REPORT_REPLY, "the reader answered GET_REPORT");
        int[] ids = {0};
        boolean[] tip = new boolean[10];
        tip[0] = true;
        int[] rx = new int[10];
        int[] ry = new int[10];
        t.send(ids, 1, tip, rx, ry);
        check(io.count() == 3 && io.type(2) == UhidTouch.UHID_INPUT2 && t.reports == 1, "send writes INPUT2");
        t.close();
        check(io.type(io.count() - 1) == UhidTouch.UHID_DESTROY && io.closed, "close writes DESTROY and closes the file");
        boolean threw = false;
        try {
            t.send(ids, 1, tip, rx, ry);
        } catch (IOException e) {
            threw = true;
        }
        check(threw, "a closed device refuses reports");
        t.close(); // twice is fine
    }

    public static void main(String[] args) throws Exception {
        testDescriptor();
        testReport();
        testRotation();
        testEvents();
        testDevice();
        System.out.println("UhidTouchTest: " + checks + " checks, " + failures + " failed");
        System.exit(failures == 0 ? 0 : 1);
    }
}

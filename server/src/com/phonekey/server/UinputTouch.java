package com.phonekey.server;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.OutputStream;

/**
 * The virtual touchscreen through /dev/uinput (PhoneKey v27.1), the route that works on the tester's Redmi: its kernel
 * (4.19) has uinput but no hid-multitouch, so the HID route (UhidTouch) cannot make a multi-finger screen there.
 *
 * uinput needs ioctl() calls, which Java cannot make. Android ships a command that makes them, `/system/bin/uinput`
 * (frameworks/base/cmds/uinput, used by Android's own input tests): it reads JSON commands on stdin, "register" a device
 * once, then "inject" lists of raw evdev events. This class runs it as a child process (the shell user may open
 * /dev/uinput: group net_bt_admin) and speaks the Linux multi-touch protocol B to it: per finger a slot, a tracking id
 * while down (-1 lifts it), X and Y in the panel's natural orientation (0..32767, the same maths as UhidTouch), BTN_TOUCH
 * while any finger is down, and a SYN_REPORT closing each frame. The kernel stamps the events; Android's InputReader
 * turns them into touches like the phone's own panel.
 *
 * When this process ends the child's stdin closes, the command exits and the kernel removes the device: Android cancels
 * its touches. The JSON is built here without a JSON library (tested on the desktop JVM: UinputTouchTest).
 */
final class UinputTouch implements VirtualTouch {
    static final String COMMAND = "/system/bin/uinput";

    static final int EV_SYN = 0;
    static final int EV_KEY = 1;
    static final int EV_ABS = 3;
    static final int SYN_REPORT = 0;
    static final int BTN_TOUCH = 0x14A;
    static final int ABS_MT_SLOT = 0x2F;
    static final int ABS_MT_POSITION_X = 0x35;
    static final int ABS_MT_POSITION_Y = 0x36;
    static final int ABS_MT_TRACKING_ID = 0x39;
    static final int INPUT_PROP_DIRECT = 1;
    // the ioctl numbers the command's "configuration" uses (its own codes: UI_SET_EVBIT 100 ...)
    static final int UI_SET_EVBIT = 100;
    static final int UI_SET_KEYBIT = 101;
    static final int UI_SET_ABSBIT = 103;
    static final int UI_SET_PROPBIT = 110;

    /** The "register" command: one line of JSON. bus is "usb" (the command knows only usb and bluetooth). */
    static String registerJson() {
        return "{\"id\":1,\"command\":\"register\",\"name\":\"" + UhidTouch.NAME + "\",\"vid\":" + UhidTouch.VENDOR
                + ",\"pid\":" + UhidTouch.PRODUCT + ",\"bus\":\"usb\",\"configuration\":["
                + "{\"type\":" + UI_SET_EVBIT + ",\"data\":[" + EV_KEY + "," + EV_ABS + "]},"
                + "{\"type\":" + UI_SET_KEYBIT + ",\"data\":[" + BTN_TOUCH + "]},"
                + "{\"type\":" + UI_SET_ABSBIT + ",\"data\":[" + ABS_MT_SLOT + "," + ABS_MT_POSITION_X + ","
                + ABS_MT_POSITION_Y + "," + ABS_MT_TRACKING_ID + "]},"
                + "{\"type\":" + UI_SET_PROPBIT + ",\"data\":[" + INPUT_PROP_DIRECT + "]}],"
                + "\"abs_info\":["
                + abs(ABS_MT_SLOT, UhidTouch.MAX_CONTACTS - 1) + ","
                + abs(ABS_MT_POSITION_X, UhidTouch.LOGICAL_MAX) + ","
                + abs(ABS_MT_POSITION_Y, UhidTouch.LOGICAL_MAX) + ","
                + abs(ABS_MT_TRACKING_ID, 65535) + "]}";
    }

    private static String abs(int code, int max) {
        return "{\"code\":" + code + ",\"info\":{\"value\":0,\"minimum\":0,\"maximum\":" + max
                + ",\"fuzz\":0,\"flat\":0,\"resolution\":0}}";
    }

    // ---------------------------------------------------------------- the frame encoder (multi-touch protocol B)

    /** What the kernel was last told, per slot. */
    static final class State {
        final boolean[] down = new boolean[UhidTouch.MAX_CONTACTS];
        final int[] x = new int[UhidTouch.MAX_CONTACTS];
        final int[] y = new int[UhidTouch.MAX_CONTACTS];
        int slot = -1;        // the slot last selected (-1: unknown, select before writing)
        int nextTracking = 1;
        boolean anyDown;
    }

    /**
     * The "inject" command for one frame: fingers `ids[0..n)` (pointer id = slot), each down (tip) or lifting, at raw
     * positions rx/ry. Only what changed is written; null when nothing did. (Tests; send() uses frameLine.)
     */
    static String frameJson(State st, int[] ids, int n, boolean[] tip, int[] rx, int[] ry) {
        Line l = new Line();
        if (!frameLine(st, ids, n, tip, rx, ry, l)) {
            return null;
        }
        try {
            return new String(l.b, 0, l.len - 1, "US-ASCII"); // without the newline
        } catch (java.io.UnsupportedEncodingException e) {
            throw new IllegalStateException(e);
        }
    }

    /**
     * v29: one frame's JSON line as ASCII bytes in a reused buffer (no String, StringBuilder or byte[] per report: v28
     * made ~5 objects per report, 500+ reports a second on the touch thread). Same text as v28's frameJson, plus the
     * newline.
     */
    static final class Line {
        final byte[] b = new byte[2048]; // a full frame (10 fingers landing) is under 700 bytes
        int len;
        int events;

        void put(String s) {
            for (int i = 0; i < s.length(); i++) {
                b[len++] = (byte) s.charAt(i);
            }
        }

        void put(int v) {
            if (v < 0) {
                b[len++] = '-';
                v = -v; // values here are > Integer.MIN_VALUE
            }
            int start = len;
            do {
                b[len++] = (byte) ('0' + v % 10);
                v /= 10;
            } while (v > 0);
            for (int i = start, j = len - 1; i < j; i++, j--) {
                byte t = b[i];
                b[i] = b[j];
                b[j] = t;
            }
        }

        void ev(int type, int code, int value) {
            if (events++ > 0) {
                b[len++] = ',';
            }
            put(type);
            b[len++] = ',';
            put(code);
            b[len++] = ',';
            put(value);
        }
    }

    private static final String PREFIX = "{\"id\":1,\"command\":\"inject\",\"events\":[";

    /** frameJson's text plus a newline into `e`; false (content undefined) when nothing changed. */
    static boolean frameLine(State st, int[] ids, int n, boolean[] tip, int[] rx, int[] ry, Line e) {
        e.len = 0;
        e.events = 0;
        e.put(PREFIX);
        for (int k = 0; k < n; k++) {
            int id = ids[k];
            if (id < 0 || id >= UhidTouch.MAX_CONTACTS) {
                continue;
            }
            boolean was = st.down[id];
            if (tip[id]) {
                boolean moveX = !was || st.x[id] != rx[id];
                boolean moveY = !was || st.y[id] != ry[id];
                if (!was || moveX || moveY) {
                    slot(e, st, id);
                }
                if (!was) {
                    e.ev(EV_ABS, ABS_MT_TRACKING_ID, st.nextTracking);
                    st.nextTracking = st.nextTracking % 65535 + 1;
                }
                if (moveX) {
                    e.ev(EV_ABS, ABS_MT_POSITION_X, rx[id]);
                }
                if (moveY) {
                    e.ev(EV_ABS, ABS_MT_POSITION_Y, ry[id]);
                }
                st.down[id] = true;
                st.x[id] = rx[id];
                st.y[id] = ry[id];
            } else if (was) {
                slot(e, st, id);
                e.ev(EV_ABS, ABS_MT_TRACKING_ID, -1);
                st.down[id] = false;
            }
        }
        boolean any = false;
        for (boolean d : st.down) {
            any |= d;
        }
        if (any != st.anyDown) {
            e.ev(EV_KEY, BTN_TOUCH, any ? 1 : 0);
            st.anyDown = any;
        }
        if (e.events == 0) {
            return false;
        }
        e.ev(EV_SYN, SYN_REPORT, 0);
        e.put("]}\n");
        return true;
    }

    private static void slot(Line e, State st, int id) {
        if (st.slot != id) {
            e.ev(EV_ABS, ABS_MT_SLOT, id);
            st.slot = id;
        }
    }

    // ---------------------------------------------------------------- the device

    private final Process process;
    private final OutputStream in;
    private final State state = new State();
    private final Line line = new Line(); // guarded by lock
    private final Object lock = new Object();
    private volatile boolean closed;
    private volatile String lastOutput = "";
    private long reports;

    private UinputTouch(Process p) {
        process = p;
        in = p.getOutputStream();
    }

    /** Starts the command and registers the device (Android lists it a moment later). */
    static UinputTouch create() throws IOException {
        if (!new java.io.File(COMMAND).canExecute()) {
            throw new IOException(COMMAND + " is not on this phone (Android 11 or newer has it)");
        }
        Process p = new ProcessBuilder(COMMAND, "-").redirectErrorStream(true).start();
        final UinputTouch t = new UinputTouch(p);
        Thread r = new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    BufferedReader b = new BufferedReader(new InputStreamReader(t.process.getInputStream(), "UTF-8"));
                    for (String line; (line = b.readLine()) != null; ) {
                        if (!line.trim().isEmpty()) {
                            t.lastOutput = line.trim();
                            Ln.i("touch engine: uinput says: " + line.trim());
                        }
                    }
                } catch (IOException ignored) {
                    // ended
                }
            }
        }, "uinput-output");
        r.setDaemon(true);
        r.start();
        t.write(registerJson());
        return t;
    }

    private void write(String json) throws IOException {
        byte[] b = (json + "\n").getBytes("UTF-8");
        in.write(b);
        in.flush();
    }

    @Override
    public void send(int[] ids, int n, boolean[] tip, int[] rx, int[] ry) throws IOException {
        synchronized (lock) {
            if (closed) {
                throw new IOException("closed");
            }
            if (frameLine(state, ids, n, tip, rx, ry, line)) {
                in.write(line.b, 0, line.len);
                in.flush();
                reports++;
            }
        }
    }

    /**
     * v29: the uinput command is a separate app_process: its main thread parses our JSON and its "UinputDeviceHandler"
     * thread writes the events to the kernel (and so stamps them: evdev takes the time at each SYN_REPORT). Both ran at
     * the default priority (nice 0; a HandlerThread resets itself to it), below a busy game's threads, while every
     * report waits for them: a report held back there reaches InputReader late and with a late kernel stamp, and a
     * few of them bunch up. This raises every thread of the command to `prio` (the shell may: Android lets every
     * process lower nice to -20, RLIMIT_NICE 40), the priority PhoneKey's own touch threads ask for. Call it once the
     * device is listed (the handler thread exists then). Returns the threads raised, -1 when the process is unknown.
     */
    int raisePriority(int prio) {
        int pid = pidOf(process);
        if (pid <= 0) {
            return -1;
        }
        java.io.File[] tasks = new java.io.File("/proc/" + pid + "/task").listFiles();
        if (tasks == null) {
            return -1;
        }
        java.lang.reflect.Method set;
        try {
            set = Class.forName("android.os.Process").getMethod("setThreadPriority", int.class, int.class);
        } catch (Throwable e) {
            return -1;
        }
        int raised = 0;
        for (java.io.File f : tasks) {
            try {
                set.invoke(null, Integer.parseInt(f.getName()), prio);
                raised++;
            } catch (Throwable ignored) {
                // that thread ended, or the system refused: the others still count
            }
        }
        return raised;
    }

    /** The child's pid: java.lang.UNIXProcess (Android 7+, and the desktop JDK's ProcessImpl) keeps it in "pid". */
    static int pidOf(Process p) {
        for (Class<?> c = p.getClass(); c != null; c = c.getSuperclass()) {
            try {
                java.lang.reflect.Field f = c.getDeclaredField("pid");
                f.setAccessible(true);
                return f.getInt(p);
            } catch (Throwable ignored) {
                // not here
            }
        }
        return -1;
    }

    @Override
    public void close() {
        synchronized (lock) {
            if (closed) {
                return;
            }
            closed = true;
            try {
                in.close(); // the command ends on end of input, and the kernel removes the device
            } catch (IOException ignored) {
                // gone anyway
            }
        }
        final Process p = process;
        Thread k = new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    Thread.sleep(1500);
                } catch (InterruptedException ignored) {
                    // kill now
                }
                p.destroy();
            }
        }, "uinput-stop");
        k.setDaemon(true);
        k.start();
    }

    @Override
    public long reports() {
        return reports;
    }

    @Override
    public String route() {
        return "uinput";
    }

    @Override
    public String diagnostics() {
        boolean alive;
        try {
            process.exitValue();
            alive = false;
        } catch (IllegalThreadStateException e) {
            alive = true;
        }
        return "uinput command " + (alive ? "running" : "ended") + (lastOutput.isEmpty() ? "" : ", said: " + lastOutput);
    }
}

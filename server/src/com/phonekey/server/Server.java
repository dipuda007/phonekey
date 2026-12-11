package com.phonekey.server;

import android.net.LocalServerSocket;
import android.net.LocalSocket;
import android.os.Build;

import java.io.BufferedInputStream;
import java.io.BufferedOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.EOFException;
import java.io.IOException;

/**
 * PhoneKey on-device server.
 *
 * Started by the PC client with:
 *   adb shell CLASSPATH=/data/local/tmp/phonekey-server.jar app_process / com.phonekey.server.Server NAME
 *
 * Listens on the abstract unix socket NAME (the client reaches it through `adb forward`),
 * accepts exactly one client, injects the touches it receives and exits when it disconnects.
 *
 * Protocol (big-endian). Client to server:
 *   0x01 TOUCH  u8 action(0 down,1 move,2 up)  u8 pointer(0..9)  i32 x  i32 y  u32 pc_time_us
 *                (x, y: screen fractions in 16.16 fixed point, 65536 = full width/height; may be
 *                 negative or past 65536, so a dragged finger can keep going beyond the screen edge.
 *                 pc_time_us: when the PC made the event; touches are replayed at that rhythm)
 *   0x02 KEY    u8 action(0 down,2 up)  i32 android keycode  i32 meta state
 *   0x03 RESET  (lift all fingers)
 *   0x04 PING   i64 payload (echoed back as PONG)
 *   0x05 BYE
 *   0x08 CURSOR  u8 visible  u16 x  u16 y   (PhoneKey's own cursor drawn on the phone)
 *   0x09 CROSSHAIR u8 visible  u8 diameter_px  i32 argb   (a dot in the middle of the screen)
 *   0x0A PACER   i32 base_us   (least time touches are held to smooth USB jitter, 0..10000)
 *   0x0B TIMING  u8 mode(0 classic,1 frame-aligned,2 frame-aligned + key-press smoothing)  i32 backdate_us(0..20000)
 *                i32 min_gap_us(0..10000)
 *                (how injected touches are stamped, any time; classic until the first one arrives.
 *                 Classic: the ms clock at injection. Frame-aligned: each touch is stamped with its
 *                 scheduled time minus backdate_us, in nanoseconds where Android allows, and a MOVE
 *                 is stamped at least min_gap_us after the previous event, see MoveGate. Key-press
 *                 smoothing (mode 2, added to version 7; an older server takes it as classic): a finger
 *                 that lands or lifts while another is down is handled so the game's next frame still
 *                 gets a resampled camera position, at most 2 ms later, see MoveGate)
 *   0x0C TUNE    u8 key  i32 value   (server v8, PhoneKey v24; unknown keys are ignored; v27: key 6 = touch engine,
 *                0 injection / 1 virtual touchscreen, answered with a "touch engine: ..." text; key 7 = diagnostic of
 *                the engine's check window, value a window type or 0 for the usual list, negative for a dry run that
 *                sends no touch, answered with a "check window..." text; nothing in PhoneKey sends key 7)
 *                key 1: tool-type unbatching (experiments only), key 2: flush (1: an empty scroll event after
 *                every MOVE, so Android hands MOVEs over at once), key 3: display refresh rate to keep (1: the
 *                tester's own fast rate, 0: stop and restore), key 4: even turns (microseconds between the parts a
 *                finger movement is cut into, 0: off; EvenFilter), key 5: number of those parts (2..4, 0: 2; takes
 *                effect with the next key 4, or at once when even turns are on)
 *                v28: key 8 = ms between S_FRAMES (0 off), key 9 = auto buffer: upper bound of the adaptive base delay
 *                in us (0 off: the C_PACER base again; TouchPacer), key 10 = ms between S_PHONE (0 off)
 *   0x0D HUD     u8 visible  u8 corner(0 top-left,1 top-right,2 bottom-left,3 bottom-right,4 top-center)
 *                u8 scale percent(50..200)  u16 length  utf-8 text (<= 240 bytes: the HUD's line 2)   (v28; the
 *                phone's performance HUD; line 1 is measured here, see FrameSampler / HudModel)
 *   0x0E KEYMAP  u8 visible  u8 opacity percent  u8 scale percent(50..250)  u16 count, then count items of
 *                u8 kind(0 key, 1 d-pad)  u16 x  u16 y  u16 radius (0..65535 = 0..1 of the screen; radius of the
 *                width)  u8 label count  labels: u8 length + utf-8   (v30; the key hints: each key's name on its
 *                button, see KeymapModel. An older server ends the session on it, so the PC sends it only to a
 *                server of this build or newer)
 *   0x0F STYLE   u8 crosshair_shape(0 dot,1 cross,2 cross+dot,3 circle,4 circle+dot,5 T,6 X,7 chevron,8 cross+circle)
 *                u8 thickness_px  u8 gap_px  u8 outline(0/1)  u8 cursor_shape(0 arrow,1 dot,2 ring)
 *                u8 cursor_scale_pct(50..250)  i32 cursor_argb   (v32; how the crosshair and the cursor look. The
 *                crosshair's size, colour and opacity still come with 0x09. Sent with every connect)
 * Server to client:
 *   0x81 HELLO   "PKEY" u8 version  i32 width  i32 height  u8 rotation
 *   0x82 DISPLAY i32 width  i32 height  u8 rotation
 *   0x83 PONG    i64 payload
 *   0x84 ERROR   u16 length  utf-8 text
 *   0x85 INFO    u16 length  utf-8 text
 *   0x87 CURSOR  u8 state (1 shown, 2 failed)
 *   0x88 STATS   i32 buffer_us  i32 max_buffer_us  i32 late_events  i32 events   (after each PONG)
 *   0x89 FOREGROUND u16 length  utf-8 package name
 *                (the app in front on the phone, e.g. com.example.shooter, so the PC can open that game's
 *                 profile: sent once after the client connects and again whenever it changes, empty when it
 *                 cannot be told. Polled about once a second, see ForegroundApp. Added to version 7: a client
 *                 of this version has to decode it)
 *   0x8A FRAMES  i32 fps_x100  i32 frame_p50_us  i32 frame_p95_us  i32 jank_x100  i32 queue_us  i32 gpu_us
 *                i32 refresh_x100  i32 frames  u16 length  utf-8 layer name   (v28, every TUNE key 8 ms; FrameStats)
 *   0x8B PHONE   i32 thermal_status(-1)  i32 battery_temp_dC(-1000)  i32 battery_pct(-1)  i32 cpu_temp_dC(-1000)
 *                (v28, every TUNE key 10 ms; PhoneHealth)
 * v28 messages go only to a client that asked for them (TUNE 8 / 10), so older PCs never see them.
 */
public final class Server {
    static final int PROTOCOL_VERSION = 7;

    private static final int MSG_TOUCH = 0x01;
    private static final int MSG_KEY = 0x02;
    private static final int MSG_RESET = 0x03;
    private static final int MSG_PING = 0x04;
    private static final int MSG_BYE = 0x05;
    private static final int MSG_CURSOR = 0x08;
    private static final int MSG_CROSSHAIR = 0x09;
    private static final int MSG_PACER = 0x0A;
    private static final int MSG_TIMING = 0x0B;
    private static final int MSG_TUNE = 0x0C; // u8 key, i32 value: delivery options (Injector.tune), display boost
    private static final int TUNE_DISPLAY = 3; // value: refresh rate to keep the display at (0: stop)
    private static final int MSG_HUD = 0x0D;
    private static final int MSG_KEYMAP = 0x0E; // v30: the game controls overlay (KeymapModel)
    private static final int MSG_STYLE = 0x0F; // v32: crosshair shape, cursor look
    static final int TUNE_FRAMES = 8;
    static final int TUNE_AUTO_BUFFER = 9;
    static final int TUNE_PHONE_STATS = 10;
    private final DisplayBoost display = new DisplayBoost();

    private static final int MSG_HELLO = 0x81;
    private static final int MSG_DISPLAY = 0x82;
    private static final int MSG_PONG = 0x83;
    private static final int MSG_ERROR = 0x84;
    private static final int MSG_INFO = 0x85;
    private static final int MSG_CURSOR_STATE = 0x87;
    private static final int MSG_STATS = 0x88;
    private static final int MSG_FOREGROUND = 0x89;
    private static final int MSG_FRAMES = 0x8A;
    private static final int MSG_PHONE = 0x8B;

    private static final long ACCEPT_TIMEOUT_MS = 20000;
    private static final long DISPLAY_POLL_MS = 500;
    private static final int FOREGROUND_EVERY_WAKES = 2; // every second wake of the display watcher: about once a second

    private final Object writeLock = new Object();
    private DataOutputStream out;
    private volatile boolean accepted;
    private volatile boolean running = true;

    private volatile int width = 1080;
    private volatile int height = 2400;
    private Injector injector;
    private TouchPacer pacer;
    private CursorOverlay cursor;
    private volatile boolean crosshairOn;
    private volatile int crosshairSize = 8;
    private volatile int crosshairColor = 0xFF07FF18;
    // v32 (MSG_STYLE)
    private volatile int crosshairShape = CursorOverlay.SHAPE_DOT;
    private volatile int crosshairThickness = 2;
    private volatile int crosshairGap = 3;
    private volatile boolean crosshairOutline = true;
    private volatile int cursorShape = CursorOverlay.CURSOR_ARROW;
    private volatile int cursorScalePct = 100;
    private volatile int cursorColor = 0xFFFFD21F;
    private ForegroundApp foregroundApp;
    private volatile String lastForeground; // what the PC was last told is in front; null: nothing sent yet

    // v28: frame statistics, phone health, HUD
    private DisplayInfoReader displayReader;
    private volatile int rotation;
    private volatile FrameSampler frameSampler;  // created on the first TUNE 8 or a shown HUD
    private volatile HudModel.Command hudCmd;    // the PC's last C_HUD; null: none
    private volatile KeymapModel.Command keymapCmd; // v30: the PC's last C_KEYMAP; null: none
    private final Object keymapLock = new Object();
    private volatile java.util.List<HudModel.Run> hudLine1 = HudModel.line1(new FrameStats.Stats(), false);
    private volatile int[] hudInsets;            // cutout safe insets in this rotation
    private final Object healthLock = new Object();
    private int phoneMs;                         // TUNE 10 (guarded by healthLock)
    private Thread healthThread;

    private Server() {
    }

    public static void main(String[] args) {
        String name = args.length > 0 ? args[0] : "phonekey";
        int code = 0;
        try {
            new Server().run(name);
        } catch (Throwable t) {
            Ln.e("fatal", t);
            code = 1;
        }
        // Background threads must not keep the process alive.
        System.exit(code);
    }

    private void run(String name) throws IOException {
        Ln.i("server v" + PROTOCOL_VERSION + " (PhoneKey 31 build) starting on @" + name + " (" + Build.MANUFACTURER + " " + Build.MODEL
                + ", SDK " + Build.VERSION.SDK_INT + ")");

        String injectorError = null;
        try {
            injector = new Injector();
        } catch (Throwable t) {
            Ln.e("cannot create injector", t);
            injectorError = "Cannot access Android input injection: " + t;
        }

        displayReader = new DisplayInfoReader();
        DisplayInfoReader.Info info = displayReader.read();
        if (info != null) {
            width = info.width;
            height = info.height;
            rotation = info.rotation;
            Ln.i("display " + info);
            if (injector != null) {
                injector.setDisplay(info.width, info.height, info.rotation);
            }
        } else {
            Ln.e("could not read display size, assuming " + width + "x" + height, null);
        }

        startAcceptWatchdog();
        LocalServerSocket serverSocket = new LocalServerSocket(name);
        LocalSocket socket;
        try {
            socket = serverSocket.accept();
            accepted = true;
        } finally {
            serverSocket.close();
        }
        Ln.i("client connected");

        DataInputStream in = new DataInputStream(new BufferedInputStream(socket.getInputStream()));
        out = new DataOutputStream(new BufferedOutputStream(socket.getOutputStream()));

        sendHello(info);
        sendText(MSG_INFO, Build.MANUFACTURER + " " + Build.MODEL + " · Android " + Build.VERSION.RELEASE
                + " (SDK " + Build.VERSION.SDK_INT + ")");
        if (injectorError != null) {
            sendText(MSG_ERROR, injectorError);
        }
        if (info == null) {
            sendText(MSG_ERROR, "Could not read the phone's screen size; touches may land in the wrong place.");
        }
        foregroundApp = new ForegroundApp(Build.VERSION.SDK_INT);
        pollForeground(); // the app in front now, so the PC can open that game's profile at once

        if (injector != null) {
            injector.cancelStale(); // fingers an earlier server left pressed (cable pulled mid-game)
        }

        if (injector != null) {
            final Injector inj = injector;
            pacer = new TouchPacer(new TouchPacer.Sink() {
                private boolean raised;

                @Override
                public void touch(int action, int pointer, float x, float y, long playUs) {
                    if (!raised) {
                        raised = true;
                        raisePriority(); // this is the pacer thread: it injects every touch
                    }
                    inj.touch(action, pointer, x, y, playUs);
                }

                @Override
                public long pendingDeadlineUs() {
                    return inj.pendingDeadlineUs();
                }

                @Override
                public void flushDue(long nowUs) {
                    inj.flushDue(nowUs);
                }
            });
        }
        startDisplayWatcher(displayReader, info);
        raisePriority();

        try {
            loop(in);
        } catch (EOFException e) {
            Ln.i("client disconnected");
        } catch (IOException e) {
            Ln.i("connection closed: " + e.getMessage());
        } finally {
            running = false;
            display.stop();
            if (cursor != null) {
                cursor.hide(); // and the HUD
            }
            if (frameSampler != null) {
                frameSampler.stop();
                logIf(frameSampler.summary());
            }
            synchronized (healthLock) {
                phoneMs = 0;
                healthLock.notifyAll();
            }
            logIf(BinderDump.stats());
            logIf(SettingsShell.stats());
            if (pacer != null) {
                pacer.stop();
                pacer.clear();
                logIf(pacer.autoSummary());
            }
            if (injector != null) {
                injector.releaseAll();
                String stats = injector.timingStats();
                injector.closeEngine();
                if (stats != null) {
                    Ln.i(stats);
                }
            }
            try {
                socket.close();
            } catch (IOException ignored) {
                // closing anyway
            }
        }
    }

    private void loop(DataInputStream in) throws IOException {
        while (true) {
            int type = in.read();
            if (type < 0) {
                throw new EOFException();
            }
            switch (type) {
                case MSG_TOUCH: {
                    int action = in.readUnsignedByte();
                    int pointer = in.readUnsignedByte();
                    int nx = in.readInt();
                    int ny = in.readInt();
                    long pcTimeUs = in.readInt() & 0xFFFFFFFFL;
                    if (pacer != null) {
                        float x = nx / 65536f * (width - 1);
                        float y = ny / 65536f * (height - 1);
                        pacer.submit(action, pointer, x, y, pcTimeUs);
                    }
                    break;
                }
                case MSG_KEY: {
                    int action = in.readUnsignedByte();
                    int keycode = in.readInt();
                    int meta = in.readInt();
                    if (injector != null) {
                        injector.key(action, keycode, meta);
                    }
                    break;
                }
                case MSG_RESET:
                    if (pacer != null) {
                        pacer.clear();
                    }
                    if (injector != null) {
                        injector.releaseAll();
                    }
                    break;
                case MSG_PING: {
                    long payload = in.readLong();
                    long[] stats = pacer != null ? pacer.takeStats() : new long[4];
                    synchronized (writeLock) {
                        out.writeByte(MSG_PONG);
                        out.writeLong(payload);
                        out.writeByte(MSG_STATS);
                        for (long v : stats) {
                            out.writeInt((int) Math.min(Integer.MAX_VALUE, v));
                        }
                        out.flush();
                    }
                    break;
                }
                case MSG_CURSOR: {
                    boolean visible = in.readUnsignedByte() != 0;
                    int nx = in.readUnsignedShort();
                    int ny = in.readUnsignedShort();
                    if (cursor == null && !visible) {
                        break;
                    }
                    overlay().update(visible, Math.round(nx / 65535f * (width - 1)), Math.round(ny / 65535f * (height - 1)));
                    break;
                }
                case MSG_CROSSHAIR: {
                    crosshairOn = in.readUnsignedByte() != 0;
                    crosshairSize = in.readUnsignedByte();
                    crosshairColor = in.readInt();
                    if (cursor != null || crosshairOn) {
                        placeCrosshair();
                    }
                    break;
                }
                case MSG_STYLE: {
                    crosshairShape = in.readUnsignedByte();
                    crosshairThickness = in.readUnsignedByte();
                    crosshairGap = in.readUnsignedByte();
                    crosshairOutline = in.readUnsignedByte() != 0;
                    cursorShape = in.readUnsignedByte();
                    cursorScalePct = in.readUnsignedByte();
                    cursorColor = in.readInt();
                    if (cursor != null) {
                        cursor.setCursorLook(cursorShape, cursorScalePct, cursorColor);
                    }
                    if (cursor != null || crosshairOn) {
                        placeCrosshair();
                    }
                    break;
                }
                case MSG_PACER: {
                    int baseUs = in.readInt();
                    if (pacer != null) {
                        pacer.setBaseDelayUs(baseUs);
                    }
                    break;
                }
                case MSG_TIMING: {
                    int mode = in.readUnsignedByte();
                    int backdateUs = Math.max(0, Math.min(20000, in.readInt()));
                    int minGapUs = Math.max(0, Math.min(10000, in.readInt()));
                    if (injector != null) {
                        injector.setTiming(mode == 2 ? MoveGate.SMOOTH : mode == 1 ? MoveGate.FRAME : MoveGate.CLASSIC, backdateUs, minGapUs);
                    }
                    break;
                }
                case MSG_TUNE: {
                    int key = in.readUnsignedByte();
                    int value = in.readInt();
                    if (key == TUNE_FRAMES) {
                        sampler().setSendMs(value);
                    } else if (key == TUNE_AUTO_BUFFER) {
                        if (pacer != null) {
                            pacer.setAutoBound(value);
                            Ln.i("auto buffer: " + (value > 0 ? "on, at most " + value + " us" : "off"));
                        }
                    } else if (key == TUNE_PHONE_STATS) {
                        setPhoneStats(value);
                    } else if (key == TUNE_DISPLAY) {
                        display.set(value);
                    } else if ((key == Injector.TUNE_ENGINE || key == Injector.TUNE_CHECK_WINDOW) && injector != null) {
                        switchEngine(key, value);
                    } else if (injector != null) {
                        injector.tune(key, value);
                    }
                    break;
                }
                case MSG_HUD: {
                    HudModel.Command c = HudModel.readCommand(in);
                    HudModel.Command old = hudCmd;
                    hudCmd = c;
                    if (old == null || old.visible != c.visible) {
                        Ln.i("hud: " + (c.visible ? "shown" : "hidden"));
                    }
                    if (c.visible || cursor != null) {
                        pushHud(); // first: makes the overlay on this thread before the sampler thread uses it
                    }
                    if (c.visible || frameSampler != null) {
                        sampler().setHud(c.visible);
                    }
                    break;
                }
                case MSG_KEYMAP: {
                    KeymapModel.Command c = KeymapModel.readCommand(in);
                    KeymapModel.Command old;
                    synchronized (keymapLock) {
                        old = keymapCmd;
                        keymapCmd = c;
                    }
                    if (old == null || old.visible != c.visible) {
                        Ln.i("keymap overlay: " + (c.visible ? "shown, " + c.items.size() + " controls, opacity "
                                + c.opacityPct + " %" : "hidden"));
                    }
                    if (c.visible || cursor != null) {
                        pushKeymap();
                    }
                    break;
                }
                case MSG_BYE:
                    Ln.i("client said bye");
                    return;
                default:
                    sendText(MSG_ERROR, "Protocol error: unknown message 0x" + Integer.toHexString(type));
                    return;
            }
            if (injector != null) {
                String error = injector.takeError();
                if (error != null) {
                    sendText(MSG_ERROR, error);
                }
            }
        }
    }

    private synchronized CursorOverlay overlay() {
        if (cursor == null) {
            cursor = new CursorOverlay(new CursorOverlay.Listener() {
                @Override
                public void onCursorState(boolean ok, String error) {
                    if (!ok) {
                        sendText(MSG_ERROR, "Cannot draw on the phone screen: " + error);
                    }
                    sendByteMessage(MSG_CURSOR_STATE, ok ? 1 : 2);
                }
            });
            cursor.setCursorLook(cursorShape, cursorScalePct, cursorColor);
        }
        return cursor;
    }

    // ---------------------------------------------------------------- v28: frames, phone health, HUD

    private static void logIf(String line) {
        if (line != null) {
            Ln.i(line);
        }
    }

    /** The frame sampler, made on first use (TUNE 8 or a shown HUD). Reader thread. */
    private FrameSampler sampler() {
        if (frameSampler == null) {
            frameSampler = new FrameSampler(new FrameSampler.Listener() {
                @Override
                public void onFrames(FrameStats.Stats stats, String layer, boolean sendDue) {
                    if (sendDue) {
                        try {
                            synchronized (writeLock) {
                                stats.write(out, MSG_FRAMES, layer);
                                out.flush();
                            }
                        } catch (IOException e) {
                            Ln.e("send failed", e);
                        }
                    }
                    // v29: SurfaceFlinger runs the display slower than the rate kept (HyperOS dropped it to 60 Hz):
                    // check the setting now instead of at the next regular check
                    if (display.slowSeen(stats.refreshHz(), System.currentTimeMillis()) && slowNudges++ < 5) {
                        Ln.i("display: SurfaceFlinger reports " + Math.round(stats.refreshHz()) + " Hz: checking the refresh rate setting now");
                    }
                    HudModel.Command c = hudCmd;
                    if (c != null && c.visible) {
                        hudLine1 = HudModel.line1(stats, !layer.isEmpty());
                        pushHud();
                    }
                }
            });
            String fg = lastForeground;
            frameSampler.setForeground(fg);
        }
        return frameSampler;
    }

    /** Hands the HUD's newest state to the overlay (which limits the redraws to two a second). Any thread. */
    private void pushHud() {
        HudModel.Command c = hudCmd;
        if (c == null) {
            return;
        }
        int[] insets = hudInsets;
        if (insets == null) {
            int[] fromAndroid = displayReader != null ? displayReader.safeInsets() : null;
            insets = fromAndroid != null ? fromAndroid : HudModel.defaultInsets(rotation);
            hudInsets = insets;
        }
        overlay().setHud(new CursorOverlay.HudState(c.visible, c.corner, c.scalePct, hudLine1, c.text, width, height,
                insets));
    }

    /** TUNE 10: S_PHONE every ms milliseconds (0: off), from a thread of its own (a battery dump takes a moment). */
    private void setPhoneStats(int ms) {
        synchronized (healthLock) {
            phoneMs = Math.max(0, ms);
            if (phoneMs > 0 && healthThread == null) {
                healthThread = new Thread(new Runnable() {
                    @Override
                    public void run() {
                        healthLoop();
                    }
                }, "phone-health");
                healthThread.setDaemon(true);
                healthThread.start();
            }
            healthLock.notifyAll();
        }
    }

    private void healthLoop() {
        try {
            android.os.Process.setThreadPriority(android.os.Process.THREAD_PRIORITY_BACKGROUND);
        } catch (Throwable ignored) {
            // default priority
        }
        PhoneHealth health = new PhoneHealth();
        while (running) {
            int ms;
            synchronized (healthLock) {
                while (running && phoneMs <= 0) {
                    try {
                        healthLock.wait();
                    } catch (InterruptedException e) {
                        return;
                    }
                }
                ms = phoneMs;
            }
            if (!running) {
                return;
            }
            int[] v = health.read();
            try {
                synchronized (writeLock) {
                    PhoneHealth.write(out, MSG_PHONE, v);
                    out.flush();
                }
            } catch (IOException e) {
                return;
            }
            synchronized (healthLock) {
                try {
                    healthLock.wait(Math.max(1000, ms)); // a new TUNE 10 wakes it (and sends at once)
                } catch (InterruptedException e) {
                    return;
                }
            }
        }
    }

    /** v30: hands the keymap overlay to the overlay thread for this screen size. Any thread. */
    private void pushKeymap() {
        synchronized (keymapLock) { // the reader thread (C_KEYMAP) and the display watcher (rotation) both push
            KeymapModel.Command c = keymapCmd;
            if (c == null) {
                return;
            }
            overlay().setKeymap(new CursorOverlay.KeymapState(c, width, height));
        }
    }

    private void placeCrosshair() {
        overlay().setCrosshair(crosshairOn, width / 2, height / 2, crosshairSize, crosshairColor, crosshairShape,
                crosshairThickness, crosshairGap, crosshairOutline);
    }

    private static void raisePriority() {
        try {
            android.os.Process.setThreadPriority(android.os.Process.THREAD_PRIORITY_URGENT_DISPLAY);
            Ln.i("input thread priority raised");
        } catch (Throwable t) {
            Ln.i("input thread priority unchanged (" + t.getClass().getSimpleName() + ")");
        }
    }

    private void sendHello(DisplayInfoReader.Info info) throws IOException {
        synchronized (writeLock) {
            out.writeByte(MSG_HELLO);
            out.write(new byte[] {'P', 'K', 'E', 'Y'});
            out.writeByte(PROTOCOL_VERSION);
            out.writeInt(width);
            out.writeInt(height);
            out.writeByte(info != null ? info.rotation : 0);
            out.flush();
        }
    }

    private void sendByteMessage(int type, int value) {
        try {
            synchronized (writeLock) {
                out.writeByte(type);
                out.writeByte(value);
                out.flush();
            }
        } catch (IOException e) {
            Ln.e("send failed", e);
        }
    }

    private void sendText(int type, String text) {
        try {
            byte[] bytes = text.getBytes("UTF-8");
            int len = Math.min(bytes.length, 65535);
            synchronized (writeLock) {
                out.writeByte(type);
                out.writeShort(len);
                out.write(bytes, 0, len);
                out.flush();
            }
        } catch (IOException e) {
            Ln.e("send failed", e);
        }
    }

    /**
     * Tells the PC which app is in front when that is not what it was last told ("" when it cannot be told).
     * The first call always tells it. One thread at a time: the main thread before the display watcher
     * starts, then the display watcher.
     */
    private void pollForeground() {
        String pkg = foregroundApp.current();
        if (pkg == null) {
            pkg = "";
        }
        if (pkg.equals(lastForeground)) {
            return;
        }
        lastForeground = pkg;
        FrameSampler fs = frameSampler;
        if (fs != null) {
            fs.setForeground(pkg);
        }
        Ln.i("foreground app: " + (pkg.isEmpty() ? "unknown" : pkg));
        sendText(MSG_FOREGROUND, pkg);
        display.nudge(); // the system rewrites its refresh rate when the app in front changes: put ours back soon
    }

    /**
     * v27: TUNE key 6 switches the touch engine (0 injection, 1 the virtual touchscreen: UinputTouch, else UhidTouch);
     * key 7 runs the check window diagnostic. Done on its own thread: turning it on runs a self-check of up to a few
     * seconds (more the first time on a phone, when it looks for a window type that takes touches), and the reader must
     * keep reading meanwhile. The result goes to the PC as a text that starts with "touch engine:" (sent as MSG_ERROR,
     * which every PhoneKey shows or logs; v27 reads it as the engine's state).
     */
    private void switchEngine(final int key, final int value) {
        final Injector inj = injector;
        Thread t = new Thread(new Runnable() {
            @Override
            public void run() {
                if (pacer != null) {
                    pacer.clear(); // touches queued for the old engine are moot
                }
                Injector.ProbeHost host = probeHost();
                String status = key == Injector.TUNE_CHECK_WINDOW ? inj.testCheckWindow(host, value) : inj.setEngine(value, host);
                Ln.i(status);
                sendText(MSG_ERROR, status);
            }
        }, "touch-engine");
        t.setDaemon(true);
        t.start();
    }

    /** The touch engine's check window, on PhoneKey's overlay thread. */
    private Injector.ProbeHost probeHost() {
        return new Injector.ProbeHost() {
            @Override
            public boolean show(int type, long timeoutMs) {
                return overlay().probeShow(type, timeoutMs);
            }

            @Override
            public String error() {
                return overlay().probeError();
            }

            @Override
            public float[] await(long timeoutMs) {
                return overlay().probeAwait(timeoutMs);
            }

            @Override
            public void hide() {
                overlay().probeHide();
            }

            @Override
            public String title() {
                return CursorOverlay.PROBE_TITLE;
            }

            @Override
            public void expect(int deviceId) {
                overlay().probeExpect(deviceId);
            }

            @Override
            public int foreign() {
                return overlay().probeForeign();
            }
        };
    }

    /**
     * After a rotation: the virtual touchscreen checks itself in a rotation it has not been checked in (if on).
     * v29 (RecheckGate): only once the rotation has held for a moment, PhoneKey was used in it and then paused (no
     * finger down, no touch for a while), and nobody touched the phone's own screen for a while; a newer rotation
     * replaces the waiting check; a test touch caught from another device (the tester's finger on the real screen) keeps
     * the engine on and is tried again later; until the rotation passes, touches are injected. v28 ran it at once, mid-use.
     */
    private int slowNudges; // v29: slow-display nudges logged (frame sampler thread)
    private volatile long rotatedAtUs;
    private volatile int rotationGen;

    private void recheckEngine() {
        final Injector inj = injector;
        rotatedAtUs = TouchPacer.nowUs();
        final int gen = ++rotationGen; // display watcher thread only
        Thread t = new Thread(new Runnable() {
            @Override
            public void run() {
                int inconclusive = 0;
                while (running && gen == rotationGen && inj.needsRecheck()) {
                    try {
                        Thread.sleep(RecheckGate.POLL_MS);
                    } catch (InterruptedException e) {
                        return;
                    }
                    if (gen != rotationGen || !inj.needsRecheck()) {
                        return; // a newer rotation has its own waiter, or nothing to check any more
                    }
                    if (!RecheckGate.mayRun(TouchPacer.nowUs(), rotatedAtUs, inj.lastTouchUs(), inj.fingersDown(),
                            RecheckGate.RealScreen.lastUs())) {
                        continue;
                    }
                    String status = inj.recheckRotation(probeHost());
                    if (status == Injector.RECHECK_LATER) {
                        continue; // a touch came in just now: wait for idle again
                    }
                    if (status == Injector.RECHECK_FOREIGN) {
                        if (++inconclusive >= RecheckGate.MAX_FOREIGN) {
                            Ln.i("touch engine: rotation left unchecked after " + inconclusive + " inconclusive checks"
                                    + " (the real screen was touched each time); the virtual touchscreen stays on,"
                                    + " touches stay injected in this rotation");
                            return;
                        }
                        rotatedAtUs = TouchPacer.nowUs(); // settle again, and wait for PhoneKey to be used again
                        continue;
                    }
                    if (status != null) {
                        Ln.i(status);
                        sendText(MSG_ERROR, status);
                    }
                    return;
                }
            }
        }, "touch-engine-check");
        t.setDaemon(true);
        t.start();
    }

    /** Watches the display (size, rotation) and, every second wake, the app in front. */
    private void startDisplayWatcher(final DisplayInfoReader reader, final DisplayInfoReader.Info initial) {
        Thread t = new Thread(new Runnable() {
            @Override
            public void run() {
                DisplayInfoReader.Info last = initial;
                int wakes = 0;
                while (running) {
                    try {
                        Thread.sleep(DISPLAY_POLL_MS);
                    } catch (InterruptedException e) {
                        return;
                    }
                    if (++wakes % FOREGROUND_EVERY_WAKES == 0) {
                        pollForeground();
                    }
                    DisplayInfoReader.Info info = reader.read();
                    if (info == null || info.sameAs(last)) {
                        continue;
                    }
                    Ln.i("display changed: " + info);
                    last = info;
                    // Finger positions are meaningless after a rotation: lift them first.
                    if (pacer != null) {
                        pacer.clear();
                    }
                    if (injector != null) {
                        injector.releaseAll();
                    }
                    width = info.width;
                    height = info.height;
                    rotation = info.rotation;
                    if (injector != null) {
                        injector.setDisplay(info.width, info.height, info.rotation);
                        recheckEngine();
                    }
                    display.nudge(); // v29: HyperOS may rewrite the refresh rate on a rotation too: check it now
                    if (cursor != null) {
                        placeCrosshair(); // keep the dot in the middle after a rotation
                        hudInsets = null; // the cutout is on another edge now
                        pushHud();
                        pushKeymap(); // v30: the controls sit at other pixels in the new rotation
                    }
                    try {
                        synchronized (writeLock) {
                            out.writeByte(MSG_DISPLAY);
                            out.writeInt(info.width);
                            out.writeInt(info.height);
                            out.writeByte(info.rotation);
                            out.flush();
                        }
                    } catch (IOException e) {
                        return;
                    }
                }
            }
        }, "display-watcher");
        t.setDaemon(true);
        t.start();
    }

    private void startAcceptWatchdog() {
        Thread t = new Thread(new Runnable() {
            @Override
            public void run() {
                try {
                    Thread.sleep(ACCEPT_TIMEOUT_MS);
                } catch (InterruptedException e) {
                    return;
                }
                if (!accepted) {
                    Ln.i("no client connected within " + ACCEPT_TIMEOUT_MS + " ms, exiting");
                    System.exit(2);
                }
            }
        }, "accept-watchdog");
        t.setDaemon(true);
        t.start();
    }
}

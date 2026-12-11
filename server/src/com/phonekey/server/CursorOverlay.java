package com.phonekey.server;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.PixelFormat;
import android.graphics.PorterDuff;
import android.os.Handler;
import android.os.Looper;
import android.view.Gravity;
import android.view.InputQueue;
import android.view.MotionEvent;
import android.view.SurfaceHolder;
import android.view.View;
import android.view.WindowManager;

import com.android.internal.view.RootViewSurfaceTaker;

import java.lang.reflect.Method;

/**
 * PhoneKey's own drawings on the phone screen, each in a small window above every app:
 *   - the mouse cursor (cursor mode), whose tip sits where a click will touch (v32: arrow, dot or ring, any colour
 *     and size);
 *   - a crosshair in the middle of the screen (v32: nine shapes, thickness, gap, outline; see Crosshair).
 *
 * The shell user holds INTERNAL_SYSTEM_WINDOW, so it may add TYPE_SECURE_SYSTEM_OVERLAY windows.
 * That window type is a trusted overlay: it never blocks touches to the game underneath.
 *
 * Each window draws its own surface (SurfaceTakerView). That skips ViewRootImpl's hardware
 * acceleration setup, which vendor hooks (HyperOS force dark) break outside a real app. A plain
 * view is the fallback. Windows are added once; hiding one parks it far off screen, because
 * re-adding windows is what trips those hooks.
 */
final class CursorOverlay {
    private static final int TYPE_SECURE_SYSTEM_OVERLAY = 2015;
    private static final int LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS = 3;
    private static final int OFF_SCREEN = -20000;
    /** The touch check window's title: how the self-check finds it in dumpsys (InputWindows). */
    static final String PROBE_TITLE = "PhoneKeyTouchCheck";

    // v32: crosshair shapes (MSG_STYLE byte 1) and cursor shapes (byte 5)
    static final int SHAPE_DOT = 0;
    static final int SHAPE_CROSS = 1;
    static final int SHAPE_CROSS_DOT = 2;
    static final int SHAPE_CIRCLE = 3;
    static final int SHAPE_CIRCLE_DOT = 4;
    static final int SHAPE_T = 5;
    static final int SHAPE_X = 6;
    static final int SHAPE_CHEVRON = 7;
    static final int SHAPE_CROSS_CIRCLE = 8;
    static final int CURSOR_ARROW = 0;
    static final int CURSOR_DOT = 1;
    static final int CURSOR_RING = 2;

    interface Listener {
        void onCursorState(boolean ok, String error);
    }

    interface Painter {
        void paint(Canvas canvas);
    }

    private final Listener listener;
    private volatile Handler handler;
    private Object activityThread; // keep the framework objects alive
    private Context context;
    private WindowManager wm;
    private boolean unavailable;
    private boolean reportedOk;
    private boolean reportedError;
    private boolean useSurfaceTaker = true;
    private float density = 2f;

    private final Win cursor = new Win("PhoneKeyCursor", new Painter() {
        @Override
        public void paint(Canvas canvas) {
            Arrow.draw(canvas);
        }
    });
    private final Crosshair dot = new Crosshair();
    private final Win crosshair = new Win("PhoneKeyCrosshair", dot);
    // v32: the cursor's tip (display px; the window is placed on the overlay thread, where the hotspot is known) and
    // the look asked for (applied on the overlay thread: Arrow is only touched there)
    private volatile int tipX;
    private volatile int tipY;
    private volatile int lookShape = CURSOR_ARROW;
    private volatile int lookScalePct = 100;
    private volatile int lookColor = 0xFFFFD21F;
    private volatile boolean lookDirty = true;
    private final HudPainter hudPainter = new HudPainter();
    private final Win hud = new Win("PhoneKeyHud", hudPainter);
    /** The HUD's newest state (any thread writes, the overlay thread applies). */
    private volatile HudState hudState;
    private HudState hudShown;      // what was last applied (overlay thread)
    private long hudPaintedAt;      // uptimeMillis of the last HUD paint (overlay thread)
    private boolean hudPosted;      // a HUD apply is pending (guarded by postLock)
    private boolean hudBroken;      // the HUD threw once: it stays hidden this session (overlay thread)
    /** The HUD redraws at most twice a second: it sits over the game. */
    static final long HUD_MIN_MS = 500;

    // the key hints, one window over the whole screen
    private final KeymapPainter keymapPainter = new KeymapPainter();
    private final Win keymap = new Win("PhoneKeyKeymap", keymapPainter);
    private volatile KeymapState keymapState;
    private KeymapState keymapShown;
    private boolean keymapBroken;

    private boolean applyPosted;
    private final Object postLock = new Object();

    /** One overlay window. Targets are written by any thread and applied on the overlay thread. */
    private final class Win {
        final String title;
        final Painter painter;
        View view;
        WindowManager.LayoutParams params;
        boolean added;
        volatile boolean visible;
        volatile int x;     // window top-left, display pixels
        volatile int y;
        volatile int size;  // width = height, display pixels (0 = default)
        volatile int tall;  // v28: height when it differs from the width (0: square, the cursor and crosshair)
        volatile boolean dirty; // v28: repaint even if the size stays (the HUD's text changed)

        Win(String title, Painter painter) {
            this.title = title;
            this.painter = painter;
        }

        void apply() {
            if (params == null) {
                int flags = WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                        | WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE
                        | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                        | WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS;
                params = new WindowManager.LayoutParams(1, 1, TYPE_SECURE_SYSTEM_OVERLAY, flags,
                        PixelFormat.TRANSLUCENT);
                params.gravity = Gravity.TOP | Gravity.LEFT;
                params.setTitle(title);
                try {
                    WindowManager.LayoutParams.class.getField("layoutInDisplayCutoutMode")
                            .setInt(params, LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS);
                } catch (Throwable ignored) {
                    // Android < 9: no cutouts
                }
            }
            int s = size > 0 ? size : Arrow.size;
            int h = tall > 0 ? tall : s;
            boolean resized = params.width != s || params.height != h;
            boolean repaint = dirty;
            dirty = false;
            params.width = s;
            params.height = h;
            params.x = visible ? x : OFF_SCREEN;
            params.y = visible ? y : OFF_SCREEN;
            if (added) {
                try {
                    wm.updateViewLayout(view, params);
                    if (resized || repaint || !(view instanceof SurfaceTakerView)) {
                        view.invalidate();
                    }
                } catch (Throwable t) {
                    Ln.e(title + " update failed", t);
                    added = false;
                }
            } else if (visible) {
                add();
            }
        }

        private void add() {
            Throwable last = null;
            for (int attempt = 0; attempt < 2 && !added; attempt++) {
                view = useSurfaceTaker ? new SurfaceTakerView(context, painter) : new PainterView(context, painter);
                try {
                    wm.addView(view, params);
                    added = true;
                } catch (Throwable t) {
                    last = t;
                    Ln.e(title + " window failed (" + (useSurfaceTaker ? "own surface" : "plain view") + ")", t);
                    if (useSurfaceTaker) {
                        useSurfaceTaker = false;
                    } else {
                        break;
                    }
                }
            }
            if (added) {
                if (!reportedOk && this == cursor) {
                    reportedOk = true;
                    listener.onCursorState(true, null);
                }
                Ln.i(title + " shown (" + (useSurfaceTaker ? "own surface" : "plain view") + ")");
            } else if (!reportedError) {
                reportedError = true;
                useSurfaceTaker = true; // retry both ways next time
                listener.onCursorState(false, String.valueOf(last));
            }
        }
    }

    CursorOverlay(Listener listener) {
        this.listener = listener;
        Thread t = new Thread(new Runnable() {
            @Override
            public void run() {
                loop();
            }
        }, "overlay");
        t.setDaemon(true);
        t.start();
    }

    /** Show or hide the cursor with its tip at (x, y) in display pixels. Any thread. */
    void update(boolean visible, int x, int y) {
        cursor.visible = visible;
        tipX = x;
        tipY = y;
        post();
    }

    /** v32: the cursor's shape (CURSOR_*), size in percent (50..250) and ARGB colour. Any thread. */
    void setCursorLook(int shape, int scalePct, int color) {
        int s = Math.max(50, Math.min(250, scalePct));
        if (shape == lookShape && s == lookScalePct && color == lookColor) {
            return;
        }
        lookShape = shape;
        lookScalePct = s;
        lookColor = color;
        lookDirty = true;
        post();
    }

    void hide() {
        cursor.visible = false;
        crosshair.visible = false;
        HudState h = hudState;
        if (h != null && h.visible) {
            setHud(new HudState(false, h.corner, h.scalePct, h.line1, h.line2, h.screenW, h.screenH, h.insets));
        }
        KeymapState k = keymapState;
        if (k != null && k.cmd.visible) {
            setKeymap(new KeymapState(new KeymapModel.Command(false, k.cmd.opacityPct, k.cmd.scalePct, k.cmd.items),
                    k.screenW, k.screenH));
        }
        post();
    }

    // ---------------------------------------------------------------- v28: the phone HUD

    /** Everything the HUD shows and where; immutable. */
    static final class HudState {
        final boolean visible;
        final int corner;
        final int scalePct;
        final java.util.List<HudModel.Run> line1;
        final String line2;
        final int screenW;
        final int screenH;
        final int[] insets; // safe insets {l, t, r, b} in this rotation

        HudState(boolean visible, int corner, int scalePct, java.util.List<HudModel.Run> line1, String line2,
                int screenW, int screenH, int[] insets) {
            this.visible = visible;
            this.corner = corner;
            this.scalePct = scalePct;
            this.line1 = line1;
            this.line2 = line2 == null ? "" : line2;
            this.screenW = screenW;
            this.screenH = screenH;
            this.insets = insets;
        }

        /** Same place and look (only the text may differ): such a change waits for the redraw limit. */
        boolean samePlace(HudState o) {
            return o != null && o.visible == visible && o.corner == corner && o.scalePct == scalePct
                    && o.screenW == screenW && o.screenH == screenH && java.util.Arrays.equals(o.insets, insets);
        }
    }

    /**
     * Shows, updates or hides the HUD. Any thread. Showing, hiding, a new corner or scale and a rotation apply at once;
     * a text change is drawn at most every HUD_MIN_MS (the newest state wins). Never touchable: the window has the
     * crosshair's type (TYPE_SECURE_SYSTEM_OVERLAY, which Android never lets take touches) and FLAG_NOT_TOUCHABLE.
     */
    void setHud(HudState state) {
        hudState = state;
        Handler h = handler;
        if (h == null) {
            return; // applied once the overlay thread is ready (loop -> post -> apply)
        }
        synchronized (postLock) {
            if (hudPosted) {
                return; // the pending apply reads the newest state
            }
            hudPosted = true;
        }
        h.post(hudApply);
    }

    private final Runnable hudApply = new Runnable() {
        @Override
        public void run() {
            synchronized (postLock) {
                hudPosted = false;
            }
            if (unavailable || wm == null) {
                return;
            }
            HudState s = hudState;
            if (s == null || s == hudShown) {
                return;
            }
            long now = android.os.SystemClock.uptimeMillis();
            if (s.samePlace(hudShown) && now - hudPaintedAt < HUD_MIN_MS) {
                synchronized (postLock) {
                    if (!hudPosted) {
                        hudPosted = true;
                        handler.postDelayed(this, HUD_MIN_MS - (now - hudPaintedAt));
                    }
                }
                return;
            }
            hudShown = s;
            if (!s.visible) {
                hud.visible = false;
                if (hud.added) {
                    hud.apply(); // parked off screen, not removed (re-adding windows trips the vendor hooks)
                }
                return;
            }
            int[] box;
            try {
                box = hudPainter.set(s, density);
            } catch (Throwable t) {
                // the HUD is an extra: it must never take the touches down with it
                Ln.i("HUD failed, it stays hidden: " + t);
                hudBroken = true;
                return;
            }
            if (hudBroken || box[0] <= 1) {
                return;
            }
            int margin = Math.round(6 * density);
            int[] xy = HudModel.place(s.screenW, s.screenH, s.insets, s.corner, box[0], box[1], margin);
            hud.size = box[0];
            hud.tall = box[1];
            hud.x = xy[0];
            hud.y = xy[1];
            hud.visible = true;
            hud.dirty = true;
            hud.apply();
            hudPaintedAt = now;
        }
    };

    /**
     * Draws the HUD: one or two lines of small bold text on a translucent dark pill (line 2 only when the PC sent
     * text). Measured and drawn on the overlay thread only. The width grows at once but shrinks only when the text got
     * clearly shorter, so changing digits do not resize (relayout) the window twice a second.
     */
    static final class HudPainter implements Painter {
        private final Paint text = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint bg = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final android.graphics.RectF rect = new android.graphics.RectF();
        private volatile HudState state;
        private float pad;
        private float lineH;
        private int w;
        private int h;

        /** null: not tried yet; TRUE: text can be drawn; FALSE: no font, the HUD draws no text (never crashes). */
        private Boolean fontOk;

        HudPainter() {
            // No font work here: this object is made with the overlay (the crosshair), whether or not the HUD is ever
            // shown. v28.0 called Typeface.create(Typeface.SANS_SERIF, BOLD) here: on the tester's Android 14 phone
            // SANS_SERIF is null inside app_process (only the zygote preloads the system fonts), the NPE killed the
            // server at every connect and PhoneKey connected and disconnected in a loop (2026-11-28 16:03).
            bg.setColor(HudModel.BACKGROUND);
            bg.setStyle(Paint.Style.FILL);
            text.setFakeBoldText(true);
        }

        /** Finds a font once (overlay thread). Without one, drawing text could crash in native code, so none is drawn. */
        private boolean font() {
            if (fontOk == null) {
                android.graphics.Typeface tf = HudFont.load();
                if (tf != null) {
                    text.setTypeface(tf);
                }
                fontOk = tf != null;
                Ln.i(tf != null ? "HUD: font ready (" + HudFont.source + ")" : "HUD: no font found, the HUD stays hidden");
            }
            return fontOk;
        }

        /** Takes a new state; returns the window size {w, h} ({1, 1} when there is no font). */
        int[] set(HudState s, float density) {
            if (!font()) {
                state = null;
                return new int[] {1, 1};
            }
            float scale = s.scalePct / 100f;
            pad = 5f * density * scale;
            text.setTextSize(11f * density * scale);
            Paint.FontMetrics fm = text.getFontMetrics();
            lineH = fm.descent - fm.ascent;
            float w1 = 0;
            for (HudModel.Run r : s.line1) {
                w1 += text.measureText(r.text);
            }
            float w2 = s.line2.isEmpty() ? 0 : text.measureText(s.line2);
            int lines = s.line2.isEmpty() ? 1 : 2;
            int step = Math.max(1, Math.round(8 * density));
            int needW = (int) Math.ceil(Math.max(w1, w2) + 2 * pad + lineH * 0.6f);
            needW = (needW + step - 1) / step * step;
            boolean sameScale = state != null && state.scalePct == s.scalePct;
            if (!sameScale || needW > w || needW < w - 3 * step) {
                w = needW;
            }
            h = (int) Math.ceil(lines * lineH + 2 * pad);
            state = s;
            return new int[] {w, h};
        }

        @Override
        public void paint(Canvas canvas) {
            canvas.drawColor(0, PorterDuff.Mode.CLEAR);
            HudState s = state;
            if (s == null || fontOk != Boolean.TRUE) {
                return;
            }
            float r = Math.min(h / 2f, lineH * 0.9f);
            rect.set(0, 0, w, h);
            canvas.drawRoundRect(rect, r, r, bg);
            Paint.FontMetrics fm = text.getFontMetrics();
            float x0 = pad + lineH * 0.3f;
            float x = x0;
            float y = pad - fm.ascent;
            for (HudModel.Run run : s.line1) {
                text.setColor(run.color);
                canvas.drawText(run.text, x, y, text);
                x += text.measureText(run.text);
            }
            if (!s.line2.isEmpty()) {
                text.setColor(HudModel.TEXT);
                canvas.drawText(s.line2, x0, y + lineH, text);
            }
        }
    }

    // ---------------------------------------------------------------- v30: the game controls overlay

    /** What the keymap overlay shows on which screen; immutable. */
    static final class KeymapState {
        final KeymapModel.Command cmd;
        final int screenW;
        final int screenH;

        KeymapState(KeymapModel.Command cmd, int screenW, int screenH) {
            this.cmd = cmd;
            this.screenW = screenW;
            this.screenH = screenH;
        }
    }

    /** Shows, redraws or hides the game controls overlay. Any thread; applied on the overlay thread. */
    void setKeymap(KeymapState state) {
        keymapState = state;
        post();
    }

    /** Overlay thread. */
    private void keymapApply() {
        KeymapState s = keymapState;
        if (s == null || s == keymapShown) {
            return;
        }
        keymapShown = s;
        boolean show = s.cmd.visible && s.cmd.opacityPct > 0 && !s.cmd.items.isEmpty() && !keymapBroken;
        if (!show) {
            keymap.visible = false;
            if (keymap.added) {
                keymap.apply();
            }
            return;
        }
        try {
            if (!keymapPainter.set(s)) {
                return; // no font: nothing is drawn (never a crash in native text code)
            }
        } catch (Throwable t) {
            Ln.i("keymap overlay failed, it stays hidden: " + t);
            keymapBroken = true;
            return;
        }
        keymap.size = Math.max(2, s.screenW);
        keymap.tall = Math.max(2, s.screenH);
        keymap.x = 0;
        keymap.y = 0;
        keymap.visible = true;
        keymap.dirty = true;
        keymap.apply();
    }

    /**
     * Draws the key hints (see KeymapModel): slate keycaps with a light rim, a cyan base line and white text, a faint
     * ring under each joystick's keys, everything at the slider's opacity. Drawn only when the hints change (it is a
     * still picture over the game).
     */
    static final class KeymapPainter implements Painter {
        private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint rim = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint base = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint ring = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint text = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final android.graphics.RectF rect = new android.graphics.RectF();
        private volatile java.util.List<KeymapModel.Pill> pills = java.util.Collections.emptyList();
        private volatile java.util.List<KeymapModel.Ring> rings = java.util.Collections.emptyList();
        private volatile float unit = 20;
        private volatile int alpha = 255;
        private Boolean fontOk;

        KeymapPainter() {
            fill.setStyle(Paint.Style.FILL);
            rim.setStyle(Paint.Style.STROKE);
            base.setStyle(Paint.Style.FILL);
            ring.setStyle(Paint.Style.STROKE);
            text.setTextAlign(Paint.Align.CENTER);
            text.setFakeBoldText(true);
        }

        private boolean font() {
            if (fontOk == null) {
                android.graphics.Typeface tf = HudFont.load();
                if (tf != null) {
                    text.setTypeface(tf);
                }
                fontOk = tf != null;
                Ln.i(tf != null ? "key hints: font ready" : "key hints: no font, they stay hidden");
            }
            return fontOk;
        }

        /** Takes a new state (overlay thread); false when no font could be found. */
        boolean set(KeymapState s) {
            if (!font()) {
                return false;
            }
            float u = KeymapModel.unit(s.screenW, s.screenH, s.cmd.scalePct);
            text.setTextSize(u * KeymapModel.TEXT_OF_UNIT);
            rim.setStrokeWidth(Math.max(1f, u * KeymapModel.RIM_OF_UNIT));
            ring.setStrokeWidth(Math.max(1.5f, u * 0.06f));
            unit = u;
            alpha = Math.round(255 * s.cmd.opacityPct / 100f);
            pills = KeymapModel.layout(s.cmd, s.screenW, s.screenH, new KeymapModel.Measure() {
                @Override
                public float width(String t) {
                    return text.measureText(t);
                }
            });
            rings = KeymapModel.rings(s.cmd, s.screenW, s.screenH);
            return true;
        }

        private static int withAlpha(int argb, int a) {
            return (argb & 0x00FFFFFF) | (((argb >>> 24) * a / 255) << 24);
        }

        @Override
        public void paint(Canvas canvas) {
            canvas.drawColor(0, PorterDuff.Mode.CLEAR);
            if (fontOk != Boolean.TRUE) {
                return;
            }
            int a = alpha;
            fill.setColor(withAlpha(KeymapModel.FILL, a));
            rim.setColor(withAlpha(KeymapModel.RIM, a));
            base.setColor(withAlpha(KeymapModel.ACCENT, a));
            ring.setColor(withAlpha(0x5522D3EE, a));
            text.setColor(withAlpha(KeymapModel.INK, a));
            float u = unit;
            for (KeymapModel.Ring r : rings) {
                canvas.drawCircle(r.cx, r.cy, r.r, ring);
            }
            Paint.FontMetrics fm = text.getFontMetrics();
            float baseline = -(fm.ascent + fm.descent) / 2f;
            float corner = u * KeymapModel.KEYCAP_RADIUS;
            float baseH = Math.max(1.5f, u * KeymapModel.BASE_OF_UNIT);
            for (KeymapModel.Pill p : pills) {
                rect.set(p.cx - p.w / 2f, p.cy - p.h / 2f, p.cx + p.w / 2f, p.cy + p.h / 2f);
                canvas.drawRoundRect(rect, corner, corner, fill);
                canvas.drawRoundRect(rect, corner, corner, rim);
                // the base line: a strip along the bottom, inside the rounded corners
                rect.set(p.cx - p.w / 2f + corner * 0.6f, p.cy + p.h / 2f - baseH * 1.6f,
                        p.cx + p.w / 2f - corner * 0.6f, p.cy + p.h / 2f - baseH * 0.6f);
                canvas.drawRoundRect(rect, baseH / 2f, baseH / 2f, base);
                canvas.drawText(p.label, p.cx, p.cy + baseline - baseH * 0.4f, text);
            }
        }
    }

    /**
     * The crosshair, `diameter` pixels across, centred on (cx, cy). color is ARGB (its alpha is the opacity). v32:
     * shape (SHAPE_*), line thickness and centre gap in pixels, a dark outline. Any thread.
     */
    void setCrosshair(boolean visible, int cx, int cy, int diameter, int color, int shape, int thickness, int gap,
            boolean outline) {
        int d = Math.max(2, diameter);
        int t = Math.max(1, Math.min(32, thickness));
        int o = outline ? Math.max(1, Math.round(density * 0.8f)) : 0;
        int pad = Math.max(2, Math.round(density)) + t + o; // room for line ends, the ring's stroke and the outline
        int size = d + 2 * pad;
        size += size & 1; // even, so the centre sits on a pixel boundary of the screen centre
        dot.set(shape, d, t, Math.max(0, gap), o, color, size);
        crosshair.size = size;
        crosshair.x = cx - size / 2;
        crosshair.y = cy - size / 2;
        crosshair.dirty = true;
        crosshair.visible = visible;
        post();
    }

    private void post() {
        Handler h = handler;
        if (h == null) {
            return; // applied once the overlay thread is ready
        }
        synchronized (postLock) {
            if (applyPosted) {
                return; // the pending apply reads the newest targets
            }
            applyPosted = true;
        }
        h.post(apply);
    }

    private final Runnable apply = new Runnable() {
        @Override
        public void run() {
            synchronized (postLock) {
                applyPosted = false;
            }
            if (unavailable || wm == null) {
                return;
            }
            if (lookDirty) {
                lookDirty = false;
                Arrow.configure(density, lookShape, lookScalePct, lookColor);
                cursor.dirty = true;
            }
            if (cursor.visible || cursor.added) {
                cursor.x = tipX - Arrow.hotspot;
                cursor.y = tipY - Arrow.hotspot;
                cursor.apply();
            }
            if (crosshair.visible || crosshair.added) {
                crosshair.apply();
            }
            if (hudState != null && hudState != hudShown) {
                hudApply.run(); // a HUD state set before the overlay thread was ready
            }
            if (keymapState != null && keymapState != keymapShown) {
                keymapApply();
            }
        }
    };

    // ---------------------------------------------------------------- v27: the touch engine's self-check window

    /**
     * A transparent window over the whole screen that takes touches, shown only while the virtual touchscreen checks
     * itself: its one test touch lands here, not in the game. Its window type is the caller's (Injector.CHECK_TYPES:
     * which types Android lets the shell show AND hand touches to differs between phones). Unlike the cursor windows it
     * is added for each check and removed after it: a parked window that was shown again did not always get laid out
     * again (an Android 9 test device, type 2036), and a hidden window should not linger. Re-adding is safe for this view: what trips
     * the vendor hooks is hardware-accelerated drawing, which SurfaceTakerView skips.
     */
    private View probeView;
    private volatile boolean probeLaidOut;
    private volatile boolean probeFailed;  // the asked window could not be added
    private volatile String probeError = "";
    private volatile java.util.concurrent.CountDownLatch probeLatch;
    private volatile float[] probeHit;
    /** v29: the device whose DOWN counts (ANY_DEVICE: the first DOWN from anything, as before). */
    static final int ANY_DEVICE = Integer.MIN_VALUE;
    private volatile int probeWant = ANY_DEVICE;
    private volatile int probeForeign;     // DOWNs from other devices the window swallowed meanwhile
    private static final Painter CLEAR = new Painter() {
        @Override
        public void paint(Canvas canvas) {
            canvas.drawColor(0, PorterDuff.Mode.CLEAR);
        }
    };

    /** The probe view: records the first DOWN it gets (screen position and device id). */
    private final class ProbeView extends SurfaceTakerView {
        ProbeView(Context c) {
            super(c, CLEAR);
        }

        @Override
        protected void onSizeChanged(int w, int h, int ow, int oh) {
            super.onSizeChanged(w, h, ow, oh);
            if (this == probeView) {
                probeLaidOut = w > 100 && h > 100;
                Ln.i("touch check window: laid out " + w + " x " + h);
            }
        }

        @Override
        public boolean onTouchEvent(MotionEvent e) {
            java.util.concurrent.CountDownLatch l = probeLatch;
            if (e.getActionMasked() == MotionEvent.ACTION_DOWN && l != null && probeHit == null) {
                int want = probeWant;
                if (want != ANY_DEVICE && e.getDeviceId() != want) {
                    // v29: someone's finger on the real screen (tester's log 2026-11-28 23:36:52: device 3), not the
                    // test touch; v28 took it for the test touch and turned the virtual touchscreen off
                    probeForeign++;
                    return true;
                }
                probeHit = new float[] {e.getRawX(), e.getRawY(), e.getDeviceId()};
                l.countDown();
            }
            return true;
        }
    }

    /**
     * Shows the probe window over the whole screen as window `type` (a window of another type is removed first); true
     * once it is laid out (waits at most timeoutMs). False at once when Android refuses that type (probeError says
     * why). Laid out is not the same as shown: Android may still hide the window (an app-op) or leave it out of input;
     * the caller asks the input dispatcher (InputWindows) before it sends any touch. Any thread.
     */
    boolean probeShow(final int type, long timeoutMs) {
        long end = System.currentTimeMillis() + timeoutMs;
        while (handler == null && !unavailable && System.currentTimeMillis() < end) {
            sleep(10);
        }
        Handler h = handler;
        if (h == null) {
            probeError = unavailable ? "PhoneKey cannot draw on this phone" : "the overlay did not start";
            return false;
        }
        probeHit = null;
        probeWant = ANY_DEVICE;
        probeForeign = 0;
        probeLatch = new java.util.concurrent.CountDownLatch(1);
        probeLaidOut = false;
        probeFailed = false;
        probeError = "";
        h.post(new Runnable() {
            @Override
            public void run() {
                try {
                    removeProbe(); // a window left from an earlier check (normally none)
                    // TYPE_SECURE_SYSTEM_OVERLAY (the cursor's type) can never take touches: Android makes it not
                    // touchable. Other system types can (INTERNAL_SYSTEM_WINDOW, held by the shell).
                    int flags = WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                            | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                            | WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS;
                    WindowManager.LayoutParams lp = new WindowManager.LayoutParams(-1, -1, type, flags,
                            PixelFormat.TRANSLUCENT);
                    lp.gravity = Gravity.TOP | Gravity.LEFT;
                    lp.setTitle(PROBE_TITLE);
                    try {
                        WindowManager.LayoutParams.class.getField("layoutInDisplayCutoutMode")
                                .setInt(lp, LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS);
                    } catch (Throwable ignored) {
                        // Android < 9
                    }
                    View v = new ProbeView(context);
                    probeView = v; // before addView: the first layout can come during it
                    try {
                        wm.addView(v, lp); // throws when Android refuses the type
                    } catch (Throwable t) {
                        probeView = null;
                        throw t;
                    }
                    Ln.i("touch check window: type " + type + " added");
                } catch (Throwable t) {
                    String s = String.valueOf(t);
                    probeError = s.length() > 160 ? s.substring(0, 160) : s;
                    probeFailed = true;
                    Ln.e("touch check window (type " + type + ") failed", t);
                }
            }
        });
        while (!probeLaidOut && !probeFailed && System.currentTimeMillis() < end) {
            sleep(10);
        }
        if (probeLaidOut) {
            sleep(120); // input learns of the window a moment after it is laid out
        } else if (!probeFailed) {
            probeError = "not laid out within " + timeoutMs + " ms";
        }
        return probeLaidOut;
    }

    /** Why the last probeShow returned false ("" when it did not). */
    String probeError() {
        return probeError;
    }

    /** The first DOWN the probe window got: {rawX, rawY, deviceId}, or null after timeoutMs. */
    float[] probeAwait(long timeoutMs) {
        java.util.concurrent.CountDownLatch l = probeLatch;
        if (l == null) {
            return null;
        }
        try {
            l.await(timeoutMs, java.util.concurrent.TimeUnit.MILLISECONDS);
        } catch (InterruptedException e) {
            return null;
        }
        return probeHit;
    }

    /** v29: only a DOWN from this input device counts as the hit (until the next probeShow). Any thread. */
    void probeExpect(int deviceId) {
        probeWant = deviceId;
    }

    /** v29: DOWNs from other devices the window swallowed since probeShow. */
    int probeForeign() {
        return probeForeign;
    }

    /** Removes the probe window (it takes no touches from then on). Any thread. */
    void probeHide() {
        probeLatch = null;
        Handler h = handler;
        if (h == null) {
            return;
        }
        h.post(new Runnable() {
            @Override
            public void run() {
                removeProbe();
            }
        });
    }

    /** Overlay thread. */
    private void removeProbe() {
        View v = probeView;
        probeView = null;
        probeLaidOut = false;
        if (v == null) {
            return;
        }
        try {
            wm.removeViewImmediate(v); // gone before the next window is added, so input never sees two
        } catch (Throwable t) {
            Ln.e("touch check window remove failed", t);
        }
    }

    private static void sleep(long ms) {
        try {
            Thread.sleep(ms);
        } catch (InterruptedException ignored) {
            Thread.currentThread().interrupt();
        }
    }

    private void loop() {
        try {
            // Framework code (InputMethodManager, Choreographer) expects a main looper.
            Looper.prepareMainLooper();
            Class<?> at = Class.forName("android.app.ActivityThread");
            Method systemMain = at.getDeclaredMethod("systemMain");
            activityThread = systemMain.invoke(null);
            context = (Context) at.getDeclaredMethod("getSystemContext").invoke(activityThread);
            wm = (WindowManager) context.getSystemService(Context.WINDOW_SERVICE);
            density = context.getResources().getDisplayMetrics().density;
            Arrow.configure(density, lookShape, lookScalePct, lookColor);
            lookDirty = false;
            handler = new Handler();
            Ln.i("overlay ready");
            post();
            Looper.loop();
        } catch (Throwable t) {
            unavailable = true;
            Ln.e("overlay unavailable", t);
            listener.onCursorState(false, String.valueOf(t));
        }
    }

    /**
     * The cursor, built from vector points (no image files). v32: an arrow (PhoneKey yellow by default), a dot
     * or a ring with a centre dot; any colour; 50..250 % size. Only the overlay thread touches it.
     */
    static final class Arrow {
        private static final float[] POINTS = {0, 0, 0, 17, 4, 13.5f, 7, 20, 9.8f, 18.8f, 7, 12.4f, 12.2f, 12.4f};
        static int size = 64;
        static int hotspot;
        static int shape = CURSOR_ARROW;
        static float radius;
        static final Path PATH = new Path();
        static final Paint FILL = new Paint(Paint.ANTI_ALIAS_FLAG);
        static final Paint STROKE = new Paint(Paint.ANTI_ALIAS_FLAG);

        static void init(float density) {
            configure(density, CURSOR_ARROW, 100, 0xFFFFD21F);
        }

        static void configure(float density, int cursorShape, int scalePct, int color) {
            float k = Math.max(0.5f, Math.min(2.5f, scalePct / 100f));
            shape = cursorShape == CURSOR_DOT || cursorShape == CURSOR_RING ? cursorShape : CURSOR_ARROW;
            FILL.setColor(color);
            FILL.setStyle(Paint.Style.FILL);
            STROKE.setColor(0xFF1A1A1A);
            STROKE.setStyle(Paint.Style.STROKE);
            STROKE.setStrokeWidth(1.1f * density * Math.max(0.8f, k));
            STROKE.setStrokeJoin(Paint.Join.ROUND);
            PATH.reset();
            if (shape == CURSOR_ARROW) {
                float s = 0.85f * density * k;
                float pad = 2 * density * Math.max(1f, k);
                hotspot = Math.round(pad);
                size = Math.round(21 * s + 2 * pad);
                for (int i = 0; i < POINTS.length; i += 2) {
                    float x = pad + POINTS[i] * s;
                    float y = pad + POINTS[i + 1] * s;
                    if (i == 0) {
                        PATH.moveTo(x, y);
                    } else {
                        PATH.lineTo(x, y);
                    }
                }
                PATH.close();
            } else {
                radius = (shape == CURSOR_DOT ? 4.5f : 7f) * density * k;
                float pad = 2.5f * density * Math.max(1f, k);
                size = Math.round(2 * (radius + pad));
                size += size & 1;
                hotspot = size / 2;
            }
        }

        static void draw(Canvas canvas) {
            canvas.drawColor(0, PorterDuff.Mode.CLEAR);
            if (shape == CURSOR_ARROW) {
                canvas.drawPath(PATH, FILL);
                canvas.drawPath(PATH, STROKE);
                return;
            }
            float c = size / 2f;
            if (shape == CURSOR_DOT) {
                canvas.drawCircle(c, c, radius, FILL);
                canvas.drawCircle(c, c, radius, STROKE);
                return;
            }
            // ring: a coloured ring with dark edges and a small centre dot where the click lands
            float w = Math.max(2f, radius * 0.32f);
            Paint ring = new Paint(Paint.ANTI_ALIAS_FLAG);
            ring.setStyle(Paint.Style.STROKE);
            ring.setColor(STROKE.getColor());
            ring.setStrokeWidth(w + 2 * STROKE.getStrokeWidth());
            canvas.drawCircle(c, c, radius - w / 2, ring);
            ring.setColor(FILL.getColor());
            ring.setStrokeWidth(w);
            canvas.drawCircle(c, c, radius - w / 2, ring);
            float dr = Math.max(1.5f, radius * 0.18f);
            canvas.drawCircle(c, c, dr + STROKE.getStrokeWidth() * 0.6f, darkFill());
            canvas.drawCircle(c, c, dr, FILL);
        }

        private static Paint darkFill() {
            Paint p = new Paint(Paint.ANTI_ALIAS_FLAG);
            p.setStyle(Paint.Style.FILL);
            p.setColor(STROKE.getColor());
            return p;
        }
    }

    /**
     * The crosshair (v32): one of nine shapes in the asked colour (its alpha is the opacity), drawn twice when it has an
     * outline: first a dark copy `outline` pixels wider all round, then the colour, so it shows on bright and dark
     * scenes alike. Lines are `thickness` pixels wide and start `gap` pixels from the centre.
     */
    static final class Crosshair implements Painter {
        private final Paint line = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
        private volatile int shape = SHAPE_DOT;
        private volatile float radius = 4;
        private volatile float thick = 2;
        private volatile float gap = 3;
        private volatile float outline = 2;
        private volatile int color = 0xFF07FF18;
        private volatile int win = 16;

        Crosshair() {
            line.setStyle(Paint.Style.STROKE);
            line.setStrokeCap(Paint.Cap.BUTT);
            fill.setStyle(Paint.Style.FILL);
        }

        void set(int shape, int diameter, int thickness, int gap, int outline, int color, int windowSize) {
            this.shape = shape;
            this.radius = diameter / 2f;
            this.thick = thickness;
            this.gap = gap;
            this.outline = outline;
            this.color = color;
            this.win = windowSize;
        }

        /** The dark outline's colour: black at 69 % of the crosshair's own opacity. */
        static int outlineColor(int argb) {
            int a = (argb >>> 24) & 0xFF;
            return ((0xB0 * a / 255) << 24);
        }

        @Override
        public void paint(Canvas canvas) {
            canvas.drawColor(0, PorterDuff.Mode.CLEAR);
            float c = win / 2f;
            if (outline > 0) {
                draw(canvas, c, outlineColor(color), outline);
            }
            draw(canvas, c, color, 0);
        }

        /** The shape around (c, c) in `argb`; `grow` pixels wider all round (the outline pass). */
        private void draw(Canvas canvas, float c, int argb, float grow) {
            line.setColor(argb);
            fill.setColor(argb);
            line.setStrokeWidth(thick + 2 * grow);
            float r = radius;
            float g = Math.min(gap, r * 0.8f);
            float dot = Math.max(1f, thick * 0.9f);
            switch (shape) {
                case SHAPE_DOT:
                    canvas.drawCircle(c, c, r + grow, fill);
                    break;
                case SHAPE_CROSS:
                    arms(canvas, c, g, r, grow, true);
                    break;
                case SHAPE_CROSS_DOT:
                    arms(canvas, c, g, r, grow, true);
                    canvas.drawCircle(c, c, dot + grow, fill);
                    break;
                case SHAPE_CIRCLE:
                    canvas.drawCircle(c, c, Math.max(1f, r - thick / 2f), line);
                    break;
                case SHAPE_CIRCLE_DOT:
                    canvas.drawCircle(c, c, Math.max(1f, r - thick / 2f), line);
                    canvas.drawCircle(c, c, dot + grow, fill);
                    break;
                case SHAPE_T:
                    arms(canvas, c, g, r, grow, false);
                    break;
                case SHAPE_X: {
                    float k = 0.7071f;
                    seg(canvas, c + g * k, c + g * k, c + r * k, c + r * k, grow);
                    seg(canvas, c - g * k, c + g * k, c - r * k, c + r * k, grow);
                    seg(canvas, c + g * k, c - g * k, c + r * k, c - r * k, grow);
                    seg(canvas, c - g * k, c - g * k, c - r * k, c - r * k, grow);
                    break;
                }
                case SHAPE_CHEVRON: {
                    // a "^" with its tip on the centre
                    float k = 0.7071f;
                    line.setStrokeCap(Paint.Cap.ROUND);
                    canvas.drawLine(c, c, c - r * k, c + r * k, line);
                    canvas.drawLine(c, c, c + r * k, c + r * k, line);
                    line.setStrokeCap(Paint.Cap.BUTT);
                    break;
                }
                case SHAPE_CROSS_CIRCLE:
                    canvas.drawCircle(c, c, Math.max(1f, r - thick / 2f), line);
                    arms(canvas, c, g, r * 0.62f, grow, true);
                    break;
                default:
                    canvas.drawCircle(c, c, r + grow, fill);
                    break;
            }
        }

        /** Right, left, bottom and (with `top`) top arms from `from` to `to` pixels out. */
        private void arms(Canvas canvas, float c, float from, float to, float grow, boolean top) {
            if (to <= from) {
                to = from + 1;
            }
            seg(canvas, c + from, c, c + to, c, grow);
            seg(canvas, c - from, c, c - to, c, grow);
            seg(canvas, c, c + from, c, c + to, grow);
            if (top) {
                seg(canvas, c, c - from, c, c - to, grow);
            }
        }

        /** A line from (x0, y0) to (x1, y1), made `grow` pixels longer at both ends. */
        private void seg(Canvas canvas, float x0, float y0, float x1, float y1, float grow) {
            float dx = x1 - x0;
            float dy = y1 - y0;
            float len = (float) Math.sqrt(dx * dx + dy * dy);
            if (len <= 0f) {
                return;
            }
            float ux = dx / len * grow;
            float uy = dy / len * grow;
            canvas.drawLine(x0 - ux, y0 - uy, x1 + ux, y1 + uy, line);
        }
    }

    /** Fallback: a normal view drawn by ViewRootImpl. */
    static class PainterView extends View {
        final Painter painter;

        PainterView(Context context, Painter painter) {
            super(context);
            this.painter = painter;
        }

        @Override
        protected void onDraw(Canvas canvas) {
            painter.paint(canvas);
        }
    }

    /** Preferred: the root view takes the window surface and paints it itself. */
    static class SurfaceTakerView extends PainterView implements RootViewSurfaceTaker, SurfaceHolder.Callback2 {
        private SurfaceHolder holder;

        SurfaceTakerView(Context context, Painter painter) {
            super(context, painter);
        }

        private void paintNow() {
            SurfaceHolder h = holder;
            if (h == null) {
                return;
            }
            Canvas c = null;
            try {
                c = h.lockCanvas();
                if (c != null) {
                    painter.paint(c);
                }
            } catch (Throwable t) {
                Ln.e("overlay paint failed", t);
            } finally {
                if (c != null) {
                    h.unlockCanvasAndPost(c);
                }
            }
        }

        @Override
        public void invalidate() {
            super.invalidate();
            paintNow();
        }

        // RootViewSurfaceTaker
        @Override
        public SurfaceHolder.Callback2 willYouTakeTheSurface() {
            return this;
        }

        @Override
        public void setSurfaceType(int type) {
        }

        @Override
        public void setSurfaceFormat(int format) {
        }

        @Override
        public void setSurfaceKeepScreenOn(boolean keepOn) {
        }

        @Override
        public InputQueue.Callback willYouTakeTheInputQueue() {
            return null;
        }

        @Override
        public void onRootViewScrollYChanged(int scrollY) {
        }

        @Override
        public android.view.PendingInsetsController providePendingInsetsController() {
            return null;
        }

        // SurfaceHolder.Callback2
        @Override
        public void surfaceCreated(SurfaceHolder h) {
            holder = h;
            paintNow();
        }

        @Override
        public void surfaceChanged(SurfaceHolder h, int format, int width, int height) {
            holder = h;
            paintNow();
        }

        @Override
        public void surfaceDestroyed(SurfaceHolder h) {
            holder = null;
        }

        @Override
        public void surfaceRedrawNeeded(SurfaceHolder h) {
            holder = h;
            paintNow();
        }
    }
}

package com.phonekey.server;

import java.io.DataInputStream;
import java.io.IOException;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

/**
 * What the phone HUD shows and where (v28, F1), without Android types so the desktop tests can check it. CursorOverlay
 * draws it (HudPainter) in its own window over the game.
 *
 * Line 1 is measured here on the phone: "60 fps · 16.6 ms · 120 Hz · queue 19 ms" (frame rate, median frame time,
 * display refresh, compositor queue), each value coloured good / warn / bad. Line 2 is the PC's text (C_HUD).
 *
 * The thresholds are the tester's phone's facts: the test game draws ~60 fps (frames ~16.5 ms, p95 ~20); with the
 * display at 120 Hz a frame waits ~19 ms from the game to the screen, at the 60 Hz HyperOS forces for games 48 ms
 * (2026-11-10, dumpsys SurfaceFlinger --latency). So 60 Hz and a queue over 35 ms are "bad": they are what the fast
 * display setting exists to fix.
 */
final class HudModel {
    static final int GOOD = 0xFF4ADE80;
    static final int WARN = 0xFFFBBF24;
    static final int BAD = 0xFFF87171;
    static final int DIM = 0xFF9CA3AF;   // units, separators, "no game"
    static final int TEXT = 0xFFE5E7EB;  // line 2
    static final int BACKGROUND = 0xB4101418;

    static final int TOP_LEFT = 0;
    static final int TOP_RIGHT = 1;
    static final int BOTTOM_LEFT = 2;
    static final int BOTTOM_RIGHT = 3;
    static final int TOP_CENTER = 4;

    static final int MAX_TEXT = 240;
    /** The tester's phone: the camera cutout's safe inset (2400x1080, 94 px), used when Android does not tell one. */
    static final int DEFAULT_CUTOUT_PX = 94;
    static final String SEP = " · ";

    /** One coloured piece of a line. */
    static final class Run {
        final String text;
        final int color;

        Run(String text, int color) {
            this.text = text;
            this.color = color;
        }

        @Override
        public String toString() {
            return text;
        }
    }

    static int fpsColor(double fps) {
        return fps >= 55 ? GOOD : fps >= 40 ? WARN : BAD;
    }

    static int frameColor(double ms) {
        return ms <= 18.5 ? GOOD : ms <= 25 ? WARN : BAD;
    }

    static int refreshColor(double hz) {
        return hz >= 89 ? GOOD : hz >= 70 ? WARN : BAD;
    }

    static int queueColor(double ms) {
        return ms <= 25 ? GOOD : ms <= 35 ? WARN : BAD;
    }

    /**
     * Line 1 from a frame sample. Without a game surface (or no frames in the window): "no game frames · 120 Hz".
     * refresh 0 (unknown) leaves the Hz out; queue 0 (unknown) leaves the queue out.
     */
    static List<Run> line1(FrameStats.Stats s, boolean haveLayer) {
        List<Run> runs = new ArrayList<Run>();
        double hz = s.refreshHz();
        if (!haveLayer || s.frames < 2) {
            runs.add(new Run("no game frames", DIM));
        } else {
            double fps = s.fps();
            double ms = s.p50Us / 1000.0;
            runs.add(new Run(String.format(Locale.ROOT, "%.0f", fps), fpsColor(fps)));
            runs.add(new Run(" fps", DIM));
            runs.add(new Run(SEP, DIM));
            runs.add(new Run(String.format(Locale.ROOT, "%.1f", ms), frameColor(ms)));
            runs.add(new Run(" ms", DIM));
        }
        if (hz > 0) {
            runs.add(new Run(SEP, DIM));
            runs.add(new Run(String.format(Locale.ROOT, "%.0f", hz), refreshColor(hz)));
            runs.add(new Run(" Hz", DIM));
        }
        if (haveLayer && s.frames >= 2 && s.queueUs > 0) {
            double q = s.queueUs / 1000.0;
            runs.add(new Run(SEP, DIM));
            runs.add(new Run("queue ", DIM));
            runs.add(new Run(String.format(Locale.ROOT, "%.0f", q), queueColor(q)));
            runs.add(new Run(" ms", DIM));
        }
        return runs;
    }

    static String text(List<Run> runs) {
        StringBuilder b = new StringBuilder();
        for (Run r : runs) {
            b.append(r.text);
        }
        return b.toString();
    }

    /**
     * Safe insets {left, top, right, bottom} when Android does not tell the cutout: the tester's phone's 94 px on the
     * edge where the top of the phone is in this rotation (0: top, 1: left, 2: bottom, 3: right; a punch-hole camera
     * sits at the top in portrait).
     */
    static int[] defaultInsets(int rotation) {
        int[] in = new int[4];
        switch (rotation & 3) {
            case 1:
                in[0] = DEFAULT_CUTOUT_PX;
                break;
            case 2:
                in[3] = DEFAULT_CUTOUT_PX;
                break;
            case 3:
                in[2] = DEFAULT_CUTOUT_PX;
                break;
            default:
                in[1] = DEFAULT_CUTOUT_PX;
                break;
        }
        return in;
    }

    /**
     * Top-left corner of the HUD box (boxW x boxH) on a screen of screenW x screenH (current rotation) in a corner,
     * margin px from the edges and clear of the cutout insets {left, top, right, bottom}. Top-center sits in the middle
     * of the room between the side insets. A box bigger than the room is clamped to the screen's top-left.
     */
    static int[] place(int screenW, int screenH, int[] insets, int corner, int boxW, int boxH, int margin) {
        int left = insets[0] + margin;
        int top = insets[1] + margin;
        int right = screenW - insets[2] - margin;
        int bottom = screenH - insets[3] - margin;
        int x;
        int y;
        switch (corner) {
            case TOP_LEFT:
                x = left;
                y = top;
                break;
            case TOP_RIGHT:
                x = right - boxW;
                y = top;
                break;
            case BOTTOM_LEFT:
                x = left;
                y = bottom - boxH;
                break;
            case BOTTOM_RIGHT:
                x = right - boxW;
                y = bottom - boxH;
                break;
            default: // TOP_CENTER
                x = left + (right - left - boxW) / 2;
                y = top;
                break;
        }
        x = Math.max(0, Math.min(x, screenW - boxW));
        y = Math.max(0, Math.min(y, screenH - boxH));
        return new int[] {x, y};
    }

    /** A C_HUD message (after its type byte). */
    static final class Command {
        final boolean visible;
        final int corner;   // 0..4 (anything else: top-center)
        final int scalePct; // 50..200
        final String text;

        Command(boolean visible, int corner, int scalePct, String text) {
            this.visible = visible;
            this.corner = corner >= 0 && corner <= 4 ? corner : TOP_CENTER;
            this.scalePct = Math.max(50, Math.min(200, scalePct));
            this.text = text;
        }

        boolean sameLook(Command o) {
            return o != null && o.visible == visible && o.corner == corner && o.scalePct == scalePct;
        }
    }

    /**
     * C_HUD 0x0D: u8 visible, u8 corner, u8 scale percent, u16 length, then that many bytes of UTF-8. All of the
     * length is read (the stream stays in step) but at most MAX_TEXT bytes are kept, cut back to a whole character.
     */
    static Command readCommand(DataInputStream in) throws IOException {
        boolean visible = in.readUnsignedByte() != 0;
        int corner = in.readUnsignedByte();
        int scale = in.readUnsignedByte();
        int len = in.readUnsignedShort();
        byte[] b = new byte[len];
        in.readFully(b);
        int keep = Math.min(len, MAX_TEXT);
        while (keep > 0 && keep < len && (b[keep] & 0xC0) == 0x80) {
            keep--; // b[keep] continues a character: cut before that character starts
        }
        return new Command(visible, corner, scale, new String(b, 0, keep, "UTF-8"));
    }
}

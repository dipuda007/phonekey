package com.phonekey.server;

import java.io.DataInputStream;
import java.io.IOException;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/**
 * Key hints: small keycaps on the phone that show which PC key presses each on-screen button.
 *
 * PhoneKey's own look:
 *   - every key is a keycap: a rounded square (corner radius KEYCAP_RADIUS of its height) in a dark slate with a
 *     thin light rim and a coloured base line, like a key seen from the front; the label is white in the system font.
 *     A one or two character label sits in a square cap; longer labels widen the cap to the text plus padding.
 *   - a joystick's four keys sit on a circle around the stick (radius = the stick's radius), joined by a faint ring,
 *     so the eye reads them as one control.
 *   - the whole layer has one opacity (0..100) and one size (50..250 %).
 *
 * Positions are fractions of the screen in the current rotation, like PhoneKey's touches. No Android types here, so the
 * desktop tests can check the parsing and the layout.
 */
final class KeymapModel {
    private KeymapModel() {
    }

    /** Keycap colours: slate body, light rim and text, PhoneKey's cyan base line. */
    static final int FILL = 0xE00F172A;
    static final int RIM = 0x66E2E8F0;
    static final int INK = 0xFFF8FAFC;
    static final int ACCENT = 0xFF22D3EE;

    /** A key: one keycap with a label. */
    static final int KIND_KEY = 0;
    /** A joystick: labels up, left, right, down around the centre; r = radius as a fraction of the screen width. */
    static final int KIND_DPAD = 1;

    static final int MAX_ITEMS = 96;
    static final int MAX_LABELS = 4;
    static final int MAX_LABEL_BYTES = 40;

    /** Keycap height as a fraction of the screen's long side at 100 % (2400 px: 43 px). */
    static final float UNIT_OF_LONG_SIDE = 0.018f;
    /** Text size / keycap height. */
    static final float TEXT_OF_UNIT = 0.42f;
    /** Extra width of a wide keycap (text width + this much of the height). */
    static final float PAD_OF_UNIT = 0.6f;
    /** Rim width / keycap height. */
    static final float RIM_OF_UNIT = 0.04f;
    /** Base line height / keycap height. */
    static final float BASE_OF_UNIT = 0.09f;
    /** Corner radius / keycap height. */
    static final float KEYCAP_RADIUS = 0.28f;

    /** One control on the overlay. */
    static final class Item {
        final int kind;
        final float x;     // centre, fraction of the screen width
        final float y;     // centre, fraction of the screen height
        final float r;     // joystick radius, fraction of the screen width
        final String[] labels;

        Item(int kind, float x, float y, float r, String[] labels) {
            this.kind = kind;
            this.x = x;
            this.y = y;
            this.r = r;
            this.labels = labels;
        }
    }

    /** A C_KEYMAP message. */
    static final class Command {
        final boolean visible;
        final int opacityPct; // 0..100
        final int scalePct;   // 50..250
        final List<Item> items;

        Command(boolean visible, int opacityPct, int scalePct, List<Item> items) {
            this.visible = visible;
            this.opacityPct = Math.max(0, Math.min(100, opacityPct));
            this.scalePct = Math.max(50, Math.min(250, scalePct));
            this.items = Collections.unmodifiableList(items);
        }
    }

    /**
     * C_KEYMAP 0x0E: u8 visible, u8 opacity percent, u8 scale percent, u16 count, then count items of
     * u8 kind, u16 x, u16 y, u16 r (each 0..65535 = 0..1), u8 label count, labels as u8 length + UTF-8.
     * Everything sent is read (the stream stays in step); items past MAX_ITEMS, labels past MAX_LABELS and unknown
     * kinds are dropped.
     */
    static Command readCommand(DataInputStream in) throws IOException {
        boolean visible = in.readUnsignedByte() != 0;
        int opacity = in.readUnsignedByte();
        int scale = in.readUnsignedByte();
        int count = in.readUnsignedShort();
        List<Item> items = new ArrayList<>();
        for (int i = 0; i < count; i++) {
            int kind = in.readUnsignedByte();
            float x = in.readUnsignedShort() / 65535f;
            float y = in.readUnsignedShort() / 65535f;
            float r = in.readUnsignedShort() / 65535f;
            int n = in.readUnsignedByte();
            List<String> labels = new ArrayList<>();
            for (int k = 0; k < n; k++) {
                int len = in.readUnsignedByte();
                byte[] b = new byte[len];
                in.readFully(b);
                if (k < MAX_LABELS && len <= MAX_LABEL_BYTES) {
                    labels.add(new String(b, "UTF-8"));
                }
            }
            if (i < MAX_ITEMS && (kind == KIND_KEY || kind == KIND_DPAD)) {
                items.add(new Item(kind, x, y, r, labels.toArray(new String[0])));
            }
        }
        return new Command(visible, opacity, scale, items);
    }

    /** Measures text in pixels at the current text size (the painter's Paint; a fake in the tests). */
    interface Measure {
        float width(String text);
    }

    /** One keycap to draw, in screen pixels. */
    static final class Pill {
        final float cx;
        final float cy;
        final float w;
        final float h;
        final String label;

        Pill(float cx, float cy, float w, float h, String label) {
            this.cx = cx;
            this.cy = cy;
            this.w = w;
            this.h = h;
            this.label = label;
        }
    }

    /** A joystick's ring (centre and radius in pixels), drawn under its keycaps. */
    static final class Ring {
        final float cx;
        final float cy;
        final float r;

        Ring(float cx, float cy, float r) {
            this.cx = cx;
            this.cy = cy;
            this.r = r;
        }
    }

    /** Keycap height in pixels for this screen. */
    static float unit(int screenW, int screenH, int scalePct) {
        float longSide = Math.max(screenW, screenH);
        return Math.max(10f, longSide * UNIT_OF_LONG_SIDE * scalePct / 100f);
    }

    /** A keycap is square for up to two characters, else as wide as its text plus padding. */
    static float capWidth(String label, float unit, Measure m) {
        if (label.codePointCount(0, label.length()) <= 2) {
            return Math.max(unit, m.width(label) + unit * 0.35f);
        }
        return Math.max(unit, m.width(label) + unit * PAD_OF_UNIT);
    }

    /** Every keycap of the overlay, in drawing order. */
    static List<Pill> layout(Command c, int screenW, int screenH, Measure m) {
        List<Pill> out = new ArrayList<>();
        float u = unit(screenW, screenH, c.scalePct);
        for (Item it : c.items) {
            float cx = it.x * screenW;
            float cy = it.y * screenH;
            if (it.kind == KIND_KEY) {
                if (it.labels.length == 0 || it.labels[0].isEmpty()) {
                    continue;
                }
                String l = it.labels[0];
                out.add(new Pill(cx, cy, capWidth(l, u, m), u, l));
            } else if (it.kind == KIND_DPAD) {
                float r = ringRadius(it, screenW, u);
                // up, left, right, down on the ring
                float[][] at = {{cx, cy - r}, {cx - r, cy}, {cx + r, cy}, {cx, cy + r}};
                for (int k = 0; k < 4 && k < it.labels.length; k++) {
                    String l = it.labels[k];
                    if (l == null || l.isEmpty()) {
                        continue;
                    }
                    out.add(new Pill(at[k][0], at[k][1], capWidth(l, u, m), u, l));
                }
            }
        }
        return out;
    }

    /** The rings under the joysticks. */
    static List<Ring> rings(Command c, int screenW, int screenH) {
        List<Ring> out = new ArrayList<>();
        float u = unit(screenW, screenH, c.scalePct);
        for (Item it : c.items) {
            if (it.kind == KIND_DPAD) {
                out.add(new Ring(it.x * screenW, it.y * screenH, ringRadius(it, screenW, u)));
            }
        }
        return out;
    }

    /** The joystick's radius, but never so small that the keycaps overlap. */
    static float ringRadius(Item it, int screenW, float unit) {
        return Math.max(it.r * screenW, unit * 1.1f);
    }
}

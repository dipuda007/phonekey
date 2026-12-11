package com.phonekey.server;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.util.List;

/** Desktop checks of the key hints: C_KEYMAP parsing and the keycap layout (KeymapModel). */
public final class V30Test {
    private static int failed;

    static boolean near(double a, double b) {
        return Math.abs(a - b) < 0.01 * Math.max(1, Math.abs(b));
    }

    static void check(boolean ok, String what) {
        if (ok) {
            System.out.println("ok   " + what);
        } else {
            System.out.println("FAIL " + what);
            failed++;
        }
    }

    public static void main(String[] args) throws Exception {
        parsing();
        layout();
        System.out.println(failed == 0 ? "V30Test: all passed" : "V30Test: " + failed + " failed");
        System.exit(failed == 0 ? 0 : 1);
    }

    static void item(DataOutputStream o, int kind, double x, double y, double r, String... labels) throws Exception {
        o.writeByte(kind);
        o.writeShort((int) Math.round(x * 65535));
        o.writeShort((int) Math.round(y * 65535));
        o.writeShort((int) Math.round(r * 65535));
        o.writeByte(labels.length);
        for (String l : labels) {
            byte[] b = l.getBytes("UTF-8");
            o.writeByte(b.length);
            o.write(b);
        }
    }

    static void parsing() throws Exception {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        DataOutputStream o = new DataOutputStream(bytes);
        o.writeByte(1);
        o.writeByte(140); // clamped to 100
        o.writeByte(20);  // clamped to 50
        o.writeShort(4);
        item(o, 0, 0.8256, 0.721, 0, "F");
        item(o, 1, 0.2, 0.7, 0.091, "W", "A", "D", "S");
        item(o, 7, 0.5, 0.5, 0, "?"); // unknown kind: read, dropped
        item(o, 0, 0.5, 0.5, 0, "1", "2", "3", "4", "5");
        o.writeByte(0x55);
        DataInputStream in = new DataInputStream(new ByteArrayInputStream(bytes.toByteArray()));
        KeymapModel.Command c = KeymapModel.readCommand(in);
        check(c.visible, "visible");
        check(c.opacityPct == 100, "opacity clamped to 100");
        check(c.scalePct == 50, "scale clamped to 50");
        check(c.items.size() == 3, "unknown kind dropped (3 items)");
        check(near(c.items.get(0).x, 0.8256) && near(c.items.get(0).y, 0.721), "position");
        check(c.items.get(1).kind == KeymapModel.KIND_DPAD && near(c.items.get(1).r, 0.091), "joystick radius");
        check(c.items.get(2).labels.length == 4, "at most 4 labels kept");
        check(in.readUnsignedByte() == 0x55, "stream stays in step");
    }

    static void layout() throws Exception {
        KeymapModel.Measure m = new KeymapModel.Measure() { // a fake font: every character 10 px wide
            @Override
            public float width(String text) {
                return 10f * text.length();
            }
        };
        int w = 2400;
        int h = 1080;
        float u = KeymapModel.unit(w, h, 100);
        check(near(u, 2400 * KeymapModel.UNIT_OF_LONG_SIDE), "keycap height = 1.8 % of the long side (" + u + " px)");
        check(near(KeymapModel.unit(h, w, 100), u), "keycap size independent of rotation");
        check(near(KeymapModel.unit(w, h, 200), 2 * u), "size follows the scale");
        List<KeymapModel.Item> items = new java.util.ArrayList<>();
        items.add(new KeymapModel.Item(0, 0.5f, 0.5f, 0, new String[] {"F"}));
        items.add(new KeymapModel.Item(0, 0.6f, 0.5f, 0, new String[] {"Space"}));
        items.add(new KeymapModel.Item(1, 0.2f, 0.8f, 0.08f, new String[] {"W", "A", "D", "S"}));
        KeymapModel.Command c = new KeymapModel.Command(true, 60, 100, items);
        List<KeymapModel.Pill> p = KeymapModel.layout(c, w, h, m);
        check(p.size() == 6, "6 keycaps (2 keys + 4 joystick keys)");
        check(near(p.get(0).w, u) && near(p.get(0).h, u) && near(p.get(0).cx, 1200) && near(p.get(0).cy, 540),
                "one letter: a square keycap at the control");
        check(near(p.get(1).w, 50 + u * KeymapModel.PAD_OF_UNIT), "a word: text + padding");
        float r = 0.08f * w;
        KeymapModel.Pill up = p.get(2);
        KeymapModel.Pill left = p.get(3);
        KeymapModel.Pill right = p.get(4);
        KeymapModel.Pill down = p.get(5);
        check(near(up.cx, 480) && near(up.cy, 864 - r), "joystick up on the ring");
        check(near(left.cx, 480 - r) && near(left.cy, 864), "joystick left on the ring");
        check(near(right.cx, 480 + r), "joystick right on the ring");
        check(near(down.cy, 864 + r), "joystick down on the ring");
        check("W".equals(up.label) && "S".equals(down.label), "joystick labels in up, left, right, down order");
        List<KeymapModel.Ring> rings = KeymapModel.rings(c, w, h);
        check(rings.size() == 1 && near(rings.get(0).r, r), "one ring under the joystick");
        KeymapModel.Item tiny = new KeymapModel.Item(1, 0.2f, 0.8f, 0.001f, new String[] {"W"});
        check(KeymapModel.ringRadius(tiny, w, u) >= u, "a tiny joystick still keeps its keycaps apart");
    }
}

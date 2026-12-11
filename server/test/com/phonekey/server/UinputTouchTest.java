package com.phonekey.server;

/** Desktop checks of UinputTouch's JSON: the register command and the multi-touch protocol B frames. */
public final class UinputTouchTest {
    private static int checks;
    private static int failures;

    private static void check(boolean ok, String what) {
        checks++;
        if (!ok) {
            failures++;
            System.out.println("FAIL: " + what);
        }
    }

    private static String events(String frame) {
        if (frame == null) {
            return null;
        }
        int a = frame.indexOf("\"events\":[") + 10;
        return frame.substring(a, frame.lastIndexOf(']'));
    }

    public static void main(String[] args) {
        String reg = UinputTouch.registerJson();
        check(reg.startsWith("{\"id\":1,\"command\":\"register\",\"name\":\"PhoneKey virtual touchscreen\""), "register header");
        check(reg.contains("\"bus\":\"usb\""), "bus usb");
        check(reg.contains("{\"type\":100,\"data\":[1,3]}"), "EV_KEY, EV_ABS");
        check(reg.contains("{\"type\":101,\"data\":[330]}"), "BTN_TOUCH");
        check(reg.contains("{\"type\":103,\"data\":[47,53,54,57]}"), "MT slot, x, y, tracking id");
        check(reg.contains("{\"type\":110,\"data\":[1]}"), "INPUT_PROP_DIRECT");
        check(reg.contains("{\"code\":53,\"info\":{\"value\":0,\"minimum\":0,\"maximum\":32767"), "x range");
        check(reg.contains("{\"code\":47,\"info\":{\"value\":0,\"minimum\":0,\"maximum\":9"), "10 slots");
        int depth = 0;
        for (char c : reg.toCharArray()) {
            depth += c == '{' || c == '[' ? 1 : c == '}' || c == ']' ? -1 : 0;
            check(depth >= 0, "brackets never close too early");
        }
        check(depth == 0, "balanced JSON");

        UinputTouch.State st = new UinputTouch.State();
        boolean[] tip = new boolean[10];
        int[] rx = new int[10];
        int[] ry = new int[10];
        // finger 0 lands
        tip[0] = true;
        rx[0] = 100;
        ry[0] = 200;
        String f = UinputTouch.frameJson(st, new int[] {0}, 1, tip, rx, ry);
        check("3,47,0,3,57,1,3,53,100,3,54,200,1,330,1,0,0,0".equals(events(f)), "first finger down: " + events(f));
        // same position: nothing to send
        check(UinputTouch.frameJson(st, new int[] {0}, 1, tip, rx, ry) == null, "no change, no frame");
        // finger 0 moves in x only; finger 3 lands
        rx[0] = 110;
        tip[3] = true;
        rx[3] = 5000;
        ry[3] = 6000;
        f = UinputTouch.frameJson(st, new int[] {0, 3}, 2, tip, rx, ry);
        check("3,53,110,3,47,3,3,57,2,3,53,5000,3,54,6000,0,0,0".equals(events(f)), "move + second finger: " + events(f));
        // finger 0 lifts (sent once with tip off), finger 3 stays
        tip[0] = false;
        f = UinputTouch.frameJson(st, new int[] {0, 3}, 2, tip, rx, ry);
        check("3,47,0,3,57,-1,0,0,0".equals(events(f)), "lift: " + events(f));
        // last finger lifts: BTN_TOUCH 0
        tip[3] = false;
        f = UinputTouch.frameJson(st, new int[] {3}, 1, tip, rx, ry);
        check("3,47,3,3,57,-1,1,330,0,0,0,0".equals(events(f)), "last lift: " + events(f));
        // a new landing gets a new tracking id
        tip[0] = true;
        f = UinputTouch.frameJson(st, new int[] {0}, 1, tip, rx, ry);
        check(events(f).startsWith("3,47,0,3,57,3,"), "new tracking id: " + events(f));
        check(f.startsWith("{\"id\":1,\"command\":\"inject\",\"events\":["), "inject header");

        System.out.println("UinputTouchTest: " + checks + " checks, " + failures + " failed");
        System.exit(failures == 0 ? 0 : 1);
    }
}

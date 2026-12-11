package com.phonekey.server;

import java.util.ArrayList;
import java.util.List;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Android's own view of its windows, read from dumpsys text (PhoneKey v27.1). The touch engine's self-check uses it to
 * tell, BEFORE it sends a test touch, whether that touch would land on PhoneKey's check window.
 *
 * Why before: a test touch that reaches the game instead can press a button there even though PhoneKey cancels it.
 * Unity reports Android's ACTION_CANCEL as TouchPhase.Canceled, and its UI modules (UGUI's StandaloneInputModule,
 * NGUI's UICamera) handle Canceled like Ended: a click on whatever is under the finger. So the check sends no touch
 * unless the input dispatcher lists the check window as the topmost window that takes touches at the test point.
 *
 * Three readers:
 *   - whyNotTarget: the dispatcher's window list ("dumpsys input", topmost first): would a touch at a point land on
 *     the window with this title? Reads the formats of Android 9 to 14: visible=false or flags=0x... (FLAG_NOT_TOUCHABLE
 *     0x10) up to Android 11, named flags in 12, inputConfig=NOT_VISIBLE | NOT_TOUCHABLE | SPY from 13 on;
 *   - windowState: WindowManager's state of that window ("dumpsys window windows": appop, mAppOpVisibility,
 *     isVisible...), to say why a window is not there;
 *   - touchState: which device is down on which windows ("TouchStatesByDisplay"), for a test touch that went astray.
 *
 * Pure Java (no Android classes): tested on the desktop JVM (InputWindowsTest).
 */
final class InputWindows {
    private InputWindows() {
    }

    /** One window of the input dispatcher's list. */
    static final class Win {
        final int index;     // position in the whole list (topmost first)
        final String name;
        final int display;
        final int ownerPid;  // -1: not shown
        final boolean visible;
        final boolean touchable;
        final boolean spy;   // gets touches without taking them from the windows below
        final int[][] region; // touchable region: rectangles {left, top, right, bottom}

        Win(int index, String name, int display, int ownerPid, boolean visible, boolean touchable, boolean spy, int[][] region) {
            this.index = index;
            this.name = name;
            this.display = display;
            this.ownerPid = ownerPid;
            this.visible = visible;
            this.touchable = touchable;
            this.spy = spy;
            this.region = region;
        }

        boolean holds(int x, int y) {
            for (int[] r : region) {
                if (x >= r[0] && x < r[2] && y >= r[1] && y < r[3]) {
                    return true;
                }
            }
            return false;
        }

        boolean holdsAll(int[][] points) {
            for (int[] p : points) {
                if (!holds(p[0], p[1])) {
                    return false;
                }
            }
            return true;
        }

        boolean holdsAny(int[][] points) {
            for (int[] p : points) {
                if (holds(p[0], p[1])) {
                    return true;
                }
            }
            return false;
        }

        String regionText() {
            if (region.length == 0) {
                return "<empty>";
            }
            StringBuilder b = new StringBuilder();
            for (int[] r : region) {
                b.append(b.length() > 0 ? "|" : "").append('[').append(r[0]).append(',').append(r[1]).append("][")
                        .append(r[2]).append(',').append(r[3]).append(']');
            }
            return b.toString();
        }
    }

    private static final Pattern NAME = Pattern.compile("^(\\d+): name='(.*?)', ");
    private static final Pattern DISPLAY = Pattern.compile("[ ,]displayId=(-?\\d+)");
    private static final Pattern OWNER_PID = Pattern.compile("[ ,]ownerPid=(-?\\d+)");
    private static final Pattern VISIBLE = Pattern.compile("[ ,]visible=(true|false)");
    private static final Pattern FLAGS_HEX = Pattern.compile("[ ,]flags=0x([0-9a-fA-F]+)");
    private static final Pattern RECT = Pattern.compile("\\[(-?\\d+),(-?\\d+)\\]\\[(-?\\d+),(-?\\d+)\\]");
    static final int FLAG_NOT_TOUCHABLE = 0x10;

    /**
     * The input dispatcher's windows, in its order (topmost first; displays one after the other). A window line is
     * "N: name='...', ..." with a touchable region; the touched windows of "TouchStatesByDisplay" ("N : name=" from
     * Android 13, "N: name=" before) have no touchable region, so they are not taken for it.
     */
    static List<Win> parse(String dump) {
        List<Win> out = new ArrayList<Win>();
        if (dump == null) {
            return out;
        }
        for (String raw : dump.split("\n")) {
            String t = raw.trim();
            if (!t.contains("touchableRegion=")) {
                continue;
            }
            Matcher m = NAME.matcher(t);
            if (!m.find()) {
                continue;
            }
            String name = m.group(2);
            String f = t.substring(m.end() - 2); // the fields, from ", " on: the name stays out of the search
            int display = intOf(DISPLAY, f, 0);
            int pid = intOf(OWNER_PID, f, -1);
            Matcher v = VISIBLE.matcher(f);
            boolean visible = !(v.find() && v.group(1).equals("false")) && !hasName(f, "inputConfig", "NOT_VISIBLE");
            boolean touchable = !hasName(f, "inputConfig", "NOT_TOUCHABLE") && !hasName(f, "flags", "NOT_TOUCHABLE");
            Matcher h = FLAGS_HEX.matcher(f);
            if (h.find()) {
                try {
                    touchable &= (Long.parseLong(h.group(1), 16) & FLAG_NOT_TOUCHABLE) == 0;
                } catch (NumberFormatException ignored) {
                    // not hex after all
                }
            }
            boolean spy = hasName(f, "inputConfig", "SPY") || hasName(f, "inputFeatures", "SPY");
            out.add(new Win(out.size(), name, display, pid, visible, touchable, spy, region(f)));
        }
        return out;
    }

    private static int intOf(Pattern p, String s, int fallback) {
        Matcher m = p.matcher(s);
        if (m.find()) {
            try {
                return Integer.parseInt(m.group(1));
            } catch (NumberFormatException ignored) {
                // too long
            }
        }
        return fallback;
    }

    /** Whether the value of "key=" (up to the next comma) has `word` among its names ("A | B | C"). */
    static boolean hasName(String fields, String key, String word) {
        int i = fields.indexOf(" " + key + "=");
        if (i < 0) {
            i = fields.indexOf("," + key + "=");
        }
        if (i < 0) {
            return false;
        }
        int s = i + key.length() + 2;
        int e = fields.indexOf(',', s);
        String value = e < 0 ? fields.substring(s) : fields.substring(s, e);
        for (String part : value.split("[|\\s]+")) {
            if (part.equals(word)) {
                return true;
            }
        }
        return false;
    }

    private static int[][] region(String fields) {
        int i = fields.indexOf("touchableRegion=");
        if (i < 0) {
            return new int[0][];
        }
        String s = fields.substring(i + "touchableRegion=".length());
        int e = s.indexOf(", "); // rectangles are "[l,t][r,b]" joined by "|": no ", " inside
        if (e >= 0) {
            s = s.substring(0, e);
        }
        List<int[]> rects = new ArrayList<int[]>();
        Matcher m = RECT.matcher(s);
        while (m.find()) {
            rects.add(new int[] {Integer.parseInt(m.group(1)), Integer.parseInt(m.group(2)), Integer.parseInt(m.group(3)),
                    Integer.parseInt(m.group(4))});
        }
        return rects.toArray(new int[0][]);
    }

    /**
     * The test point (x, y) of a display that the app sees as w x h (rotated), as the dump may give it: in the same
     * coordinates (Android up to 12) or in the panel's natural ones (newer Androids keep input in the panel's
     * orientation), i.e. turned by 90 degrees. Each set holds the point and its mirror images, so it holds the point
     * whatever the rotation; the extra mirror images only make the "something is above it" test more careful.
     */
    static int[][] samePoints(int x, int y, int w, int h) {
        return new int[][] {{x, y}, {w - 1 - x, y}, {x, h - 1 - y}, {w - 1 - x, h - 1 - y}};
    }

    static int[][] turnedPoints(int x, int y, int w, int h) {
        return new int[][] {{y, x}, {h - 1 - y, x}, {y, w - 1 - x}, {h - 1 - y, w - 1 - x}};
    }

    /**
     * Null when a touch at (x, y) on `display` would land on the window whose name contains `title` (that of process
     * `pid` when the dump shows it and pid >= 0); else why not. w x h: the display as the app sees it now. Which
     * coordinates the dump uses is told by the check window itself (full screen): it must hold the point (and its
     * mirror images) in at least one way; every visible window above it that takes touches and is not a spy must hold
     * the point in none of the ways it holds.
     */
    static String whyNotTarget(String dump, int display, String title, int pid, int x, int y, int w, int h) {
        List<Win> wins = parse(dump);
        if (wins.isEmpty()) {
            return "the input dispatcher's window list could not be read";
        }
        Win ours = null;
        for (Win v : wins) {
            if (v.display == display && v.name.contains(title) && (pid < 0 || v.ownerPid < 0 || v.ownerPid == pid)) {
                ours = v;
                break;
            }
        }
        if (ours == null) {
            return "the input dispatcher does not list the check window";
        }
        if (!ours.visible) {
            return "the input dispatcher lists the check window as not visible";
        }
        if (!ours.touchable) {
            return "the input dispatcher lists the check window as not touchable";
        }
        if (ours.spy) {
            return "the input dispatcher lists the check window as a spy window";
        }
        int[][] same = samePoints(x, y, w, h);
        int[][] turned = turnedPoints(x, y, w, h);
        boolean inSame = ours.holdsAll(same);
        boolean inTurned = ours.holdsAll(turned);
        if (!inSame && !inTurned) {
            return "the check window's touchable region " + ours.regionText() + " does not cover the test point ("
                    + x + ", " + y + ") of " + w + " x " + h;
        }
        for (Win v : wins) {
            if (v == ours) {
                break;
            }
            if (v.display != display || !v.visible || !v.touchable || v.spy) {
                continue;
            }
            if ((inSame && v.holdsAny(same)) || (inTurned && v.holdsAny(turned))) {
                return "'" + v.name + "' is above the check window there and takes touches";
            }
        }
        return null;
    }

    // ---------------------------------------------------------------- WindowManager's side ("dumpsys window windows")

    private static final String[] WM_KEYS = {"ty", "appop", "mHasSurface", "mDrawState", "shown", "isOnScreen",
        "isVisible", "mViewVisibility", "mPolicyVisibility", "mAppOpVisibility", "mPermanentlyHidden",
        "mForceHideNonSystemOverlayWindow", "mHiddenWhileSuspended"};

    /**
     * What WindowManager says of the windows whose title contains `title` (at most two), one line: e.g.
     * "ty=SYSTEM_ERROR appop=SYSTEM_ALERT_WINDOW mHasSurface=true isVisible=false mAppOpVisibility=false
     * frame=[0,0][2400,1080]". Empty when none is listed.
     */
    static String windowState(String dump, String title) {
        if (dump == null) {
            return "";
        }
        String[] lines = dump.split("\n");
        StringBuilder all = new StringBuilder();
        int found = 0;
        for (int i = 0; i < lines.length && found < 2; i++) {
            String t = lines[i].trim();
            if (!t.startsWith("Window #") || !t.contains(title + "}")) {
                continue;
            }
            found++;
            int indent = indent(lines[i]);
            StringBuilder block = new StringBuilder();
            for (int j = i + 1; j < lines.length; j++) {
                String u = lines[j].trim();
                if (u.isEmpty()) {
                    continue;
                }
                if (indent(lines[j]) <= indent) {
                    break; // the next window, or the end of the list
                }
                block.append(' ').append(u);
            }
            String b = block.toString();
            StringBuilder s = new StringBuilder();
            for (String key : WM_KEYS) {
                Matcher m = Pattern.compile("(?:^|[\\s{,(])" + key + "=([^\\s,}]+)").matcher(b);
                if (m.find()) {
                    s.append(s.length() > 0 ? " " : "").append(key).append('=').append(m.group(1));
                }
            }
            Matcher fr = Pattern.compile("[\\s]frame=(\\[[-0-9,]+\\]\\[[-0-9,]+\\])").matcher(b);
            if (fr.find()) {
                s.append(s.length() > 0 ? " " : "").append("frame=").append(fr.group(1));
            }
            all.append(all.length() > 0 ? " / " : "").append(s);
        }
        return all.length() == 0 ? "" : "WindowManager: " + all;
    }

    // ---------------------------------------------------------------- touches that are down ("TouchStatesByDisplay")

    /**
     * The "TouchStatesByDisplay" part of dumpsys input in one line: which device is down, on which windows (names
     * too, unlike v27.0, whose reader stopped at the "Windows:" line inside it). Empty when there is none.
     */
    static String touchState(String dump) {
        if (dump == null) {
            return "";
        }
        String[] lines = dump.split("\n");
        StringBuilder b = new StringBuilder();
        for (int i = 0; i < lines.length; i++) {
            if (!lines[i].trim().startsWith("TouchStatesByDisplay")) {
                continue;
            }
            int indent = indent(lines[i]);
            int kept = 0;
            for (int j = i + 1; j < lines.length && kept < 12; j++) {
                String u = lines[j].trim();
                if (u.isEmpty()) {
                    continue;
                }
                if (indent(lines[j]) <= indent) {
                    break;
                }
                if (u.contains("deviceId") || u.contains("name=")) {
                    b.append(b.length() > 0 ? " | " : "").append(u.length() > 160 ? u.substring(0, 160) : u);
                    kept++;
                }
            }
            break;
        }
        return b.toString();
    }

    private static int indent(String line) {
        int n = 0;
        while (n < line.length() && (line.charAt(n) == ' ' || line.charAt(n) == '\t')) {
            n++;
        }
        return n;
    }
}

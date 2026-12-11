package com.phonekey.server;

import java.util.List;

/**
 * Desktop checks of InputWindows: the touch engine's preflight (would a touch at the test point land on PhoneKey's
 * check window?) on dumps written in the formats of Android 9, 12 and 14, WindowManager's state of a window, and the
 * touch state. The samples follow InputDispatcher::dumpDispatchStateLocked and WindowState.dump of those versions.
 */
public final class InputWindowsTest {
    private static int checks;
    private static int failures;

    private static void check(boolean ok, String what) {
        checks++;
        if (!ok) {
            failures++;
            System.out.println("FAIL: " + what);
        }
    }

    private static void target(String dump, int pid, int x, int y, int w, int h, String what) {
        String why = InputWindows.whyNotTarget(dump, 0, "PhoneKeyTouchCheck", pid, x, y, w, h);
        check(why == null, what + ": expected the check window, got: " + why);
    }

    private static void notTarget(String dump, int pid, int x, int y, int w, int h, String expect, String what) {
        String why = InputWindows.whyNotTarget(dump, 0, "PhoneKeyTouchCheck", pid, x, y, w, h);
        check(why != null && why.contains(expect), what + ": expected '" + expect + "', got: " + why);
    }

    // ---- Android 14 (inputConfig flags; regions in the panel's natural orientation: 1080 x 2400 while the app sees
    // 2400 x 1080 at rotation 3)
    static final String A14_HEAD = "INPUT MANAGER (dumpsys input)\n\nInput Dispatcher State:\n"
            + "  DispatchEnabled: true\n  DispatchFrozen: false\n  InputFilterEnabled: false\n  FocusedDisplayId: 0\n"
            + "  TouchStatesByDisplay:\n"
            + "    0 : TouchState: down=true, split=true, deviceId=10, source=TOUCHSCREEN\n"
            + "      Windows:\n"
            + "        0 : name='5e6f com.example.shooter/com.example.shooter.game.GameActivity', targetFlags=FOREGROUND | SPLIT, "
            + "firstDownTimeInTarget=5000, touchedPointerIds=0x1\n"
            + "  Display: 0\n"
            + "    logicalSize=1080x2400\n"
            + "        transform (ROT_270) (ROT_270)\n"
            + "    Windows:\n";

    static String a14Win(int i, String name, String config, String region, int pid) {
        return "      " + i + ": name='" + name + "', id=" + (100 + i) + ", displayId=0, inputConfig=" + config
                + ", alpha=1.00, frame=" + region + ", globalScale=1.000000, applicationInfo.name=, "
                + "applicationInfo.token=<null>, touchableRegion=" + region + ", ownerPid=" + pid + ", ownerUid=2000, "
                + "dispatchingTimeout=5000ms, hasToken=true, touchOcclusionMode=BLOCK_UNTRUSTED\n"
                + "        transform (ROT_0) (IDENTITY)\n";
    }

    static final String CURSOR14 = a14Win(0, "PhoneKeyCursor", "NOT_FOCUSABLE | NOT_TOUCHABLE | TRUSTED_OVERLAY",
            "[-20000,-20000][-19950,-19950]", 4321);
    static final String STATUS14 = "      2: name='StatusBar', id=40, displayId=0, inputConfig=NOT_FOCUSABLE | TRUSTED_OVERLAY, "
            + "alpha=1.00, frame=[0,0][1080,94], globalScale=1.000000, applicationInfo.name=, applicationInfo.token=<null>, "
            + "touchableRegion=[0,0][1080,94], ownerPid=2100, ownerUid=10120, dispatchingTimeout=5000ms, hasToken=true, "
            + "touchOcclusionMode=BLOCK_UNTRUSTED\n";
    static final String GAME14 = "      4: name='5e6f com.example.shooter/com.example.shooter.game.GameActivity', id=90, displayId=0, "
            + "inputConfig=DUPLICATE_TOUCH_TO_WALLPAPER, alpha=1.00, frame=[0,0][1080,2400], globalScale=1.000000, "
            + "applicationInfo.name=ActivityRecord{77 u0 com.example.shooter/com.example.shooter.game.GameActivity t12}, "
            + "applicationInfo.token=0xb4, touchableRegion=[0,0][1080,2400], ownerPid=7777, ownerUid=10234, "
            + "dispatchingTimeout=5000ms, hasToken=true, touchOcclusionMode=BLOCK_UNTRUSTED\n";
    static final String TAIL = "  Global monitors on display 0:\n    0: 'PointerEventDispatcher0 (server)', \n";

    static String a14(String checkConfig, String checkRegion) {
        return A14_HEAD + CURSOR14 + a14Win(1, "9f2e PhoneKeyTouchCheck", checkConfig, checkRegion, 4321) + STATUS14
                + "      3: name='GestureStub', id=41, displayId=0, inputConfig=NOT_FOCUSABLE | SPY | TRUSTED_OVERLAY, "
                + "alpha=1.00, frame=[0,0][1080,2400], globalScale=1.000000, applicationInfo.name=, "
                + "applicationInfo.token=<null>, touchableRegion=[0,0][1080,2400], ownerPid=2100, ownerUid=1000, "
                + "dispatchingTimeout=5000ms, hasToken=true, touchOcclusionMode=BLOCK_UNTRUSTED\n"
                + GAME14 + TAIL;
    }

    // ---- Android 12 (visible=..., named flags; regions as the app sees them)
    static String a12Win(int i, String name, boolean visible, String flags, String type, String region, int pid) {
        return "    " + i + ": name='Window{" + Integer.toHexString(0xa0 + i) + " u0 " + name + "}', displayId=0, "
                + "portalToDisplayId=-1, paused=false, focusable=false, hasWallpaper=false, visible=" + visible
                + ", alpha=1.00, flags=" + flags + ", type=" + type + ", frame=" + region + ", globalScale=1.000000, "
                + "applicationInfo.name=, applicationInfo.token=<null>, touchableRegion=" + region
                + ", inputFeatures=0x0, ownerPid=" + pid + ", ownerUid=2000, dispatchingTimeout=5000ms, hasToken=true, "
                + "touchOcclusionMode=BLOCK_UNTRUSTED\n";
    }

    static String a12(boolean visible, String flags) {
        return "Input Dispatcher State:\n  TouchStatesByDisplay:\n    <no displays touched>\n  Windows:\n"
                + a12Win(0, "PhoneKeyCursor", true, "NOT_FOCUSABLE | NOT_TOUCHABLE | LAYOUT_IN_SCREEN | LAYOUT_NO_LIMITS",
                        "SECURE_SYSTEM_OVERLAY", "[-20000,-20000][-19950,-19950]", 4321)
                + a12Win(1, "PhoneKeyTouchCheck", visible, flags, "SCREENSHOT", "[0,0][2400,1080]", 4321)
                + a12Win(2, "com.example.shooter/com.example.shooter.game.GameActivity", true, "FULLSCREEN | LAYOUT_IN_SCREEN",
                        "BASE_APPLICATION", "[0,0][2400,1080]", 7777);
    }

    // ---- Android 9 (hex flags: FLAG_NOT_TOUCHABLE = 0x10; a 1280 x 720 test device)
    static String a9Win(int i, String name, boolean visible, int flags, int type, String region, int pid) {
        return "    " + i + ": name='Window{" + Integer.toHexString(0xb0 + i) + " u0 " + name + "}', displayId=0, "
                + "paused=false, hasFocus=false, hasWallpaper=false, visible=" + visible + ", canReceiveKeys=false, "
                + "flags=0x" + String.format("%08x", flags) + ", type=0x" + String.format("%08x", type) + ", layer=0, frame="
                + region + ", scale=1.000000, touchableRegion=" + region + ", inputFeatures=0x00000000, ownerPid=" + pid
                + ", ownerUid=2000, dispatchingTimeout=5000.000ms\n";
    }

    static String a9(int checkFlags) {
        return "Input Dispatcher State:\n  TouchStatesByDisplay:\n    0: down=true, split=true, deviceId=3, source=0x00001002\n"
                + "      Windows:\n        0: name='Window{c1 u0 com.android.launcher3/.Main}', pointerIds=0x1, targetFlags=0x105\n"
                + "  Display: 0\n  Windows:\n"
                + a9Win(0, "PhoneKeyCursor", true, 0x01000318, 2015, "[-20000,-20000][-19950,-19950]", 4321)
                + a9Win(1, "PhoneKeyTouchCheck", true, checkFlags, 2036, "[0,0][1280,720]", 4321)
                + a9Win(2, "com.android.launcher3/.Main", true, 0x81810120, 1, "[0,0][1280,720]", 900);
    }

    public static void main(String[] args) {
        // ---------------------------------------------------------------- Android 14
        String ok14 = a14("NOT_FOCUSABLE", "[0,0][1080,2400]");
        List<InputWindows.Win> wins = InputWindows.parse(ok14);
        check(wins.size() == 5, "Android 14: 5 dispatcher windows (the touched window of TouchStatesByDisplay is not one): " + wins.size());
        check(wins.get(0).name.equals("PhoneKeyCursor") && !wins.get(0).touchable && wins.get(0).visible, "cursor: visible, not touchable");
        check(wins.get(1).name.endsWith("PhoneKeyTouchCheck") && wins.get(1).touchable && wins.get(1).visible
                && wins.get(1).ownerPid == 4321, "check window parsed");
        check(wins.get(3).spy, "SPY parsed");
        check(wins.get(4).name.contains("com.example.shooter") && wins.get(4).touchable, "game window parsed (name with a slash, "
                + "application name with spaces)");
        check(wins.get(4).region.length == 1 && wins.get(4).region[0][2] == 1080 && wins.get(4).region[0][3] == 2400, "region");
        target(ok14, 4321, 600, 324, 2400, 1080, "Android 14, rotation 3, panel coordinates");
        target(ok14, -1, 600, 324, 2400, 1080, "pid not known");
        target(ok14, 4321, 270, 720, 1080, 2400, "Android 14, rotation 0");
        notTarget(a14("NOT_VISIBLE | NOT_FOCUSABLE", "[0,0][1080,2400]"), 4321, 600, 324, 2400, 1080, "not visible",
                "hidden check window (the app-op case)");
        notTarget(a14("NOT_FOCUSABLE | NOT_TOUCHABLE", "[0,0][1080,2400]"), 4321, 600, 324, 2400, 1080, "not touchable",
                "untouchable check window");
        notTarget(a14("NOT_FOCUSABLE | SPY", "[0,0][1080,2400]"), 4321, 600, 324, 2400, 1080, "spy", "spy check window");
        notTarget(a14("NOT_FOCUSABLE", "<empty>"), 4321, 600, 324, 2400, 1080, "does not cover", "empty region");
        notTarget(a14("NOT_FOCUSABLE", "[0,0][100,100]"), 4321, 600, 324, 2400, 1080, "does not cover", "small region");
        notTarget(A14_HEAD + CURSOR14 + STATUS14 + GAME14, 4321, 600, 324, 2400, 1080, "does not list", "no check window");
        notTarget("", 4321, 600, 324, 2400, 1080, "could not be read", "empty dump");
        notTarget("Can't find service: input\n", 4321, 600, 324, 2400, 1080, "could not be read", "no service");

        // a window above the check window that takes touches where the test point is: no touch
        String floating = "      0: name='MiuiFloatingBall', id=60, displayId=0, inputConfig=NOT_FOCUSABLE, alpha=1.00, "
                + "frame=[200,500][900,2000], globalScale=1.000000, applicationInfo.name=, applicationInfo.token=<null>, "
                + "touchableRegion=[200,500][900,2000], ownerPid=3000, ownerUid=1000, dispatchingTimeout=5000ms, "
                + "hasToken=true, touchOcclusionMode=BLOCK_UNTRUSTED\n";
        String covered = A14_HEAD + floating + a14Win(1, "9f2e PhoneKeyTouchCheck", "NOT_FOCUSABLE", "[0,0][1080,2400]", 4321) + GAME14;
        notTarget(covered, 4321, 600, 324, 2400, 1080, "MiuiFloatingBall", "covered by a touchable window above");
        // ... but not by a spy, an invisible or an untouchable window above, or one elsewhere on the screen
        target(covered.replace("inputConfig=NOT_FOCUSABLE, alpha=1.00, frame=[200,500]", "inputConfig=NOT_FOCUSABLE | SPY, alpha=1.00, frame=[200,500]"),
                4321, 600, 324, 2400, 1080, "spy above");
        target(covered.replace("inputConfig=NOT_FOCUSABLE, alpha=1.00, frame=[200,500]", "inputConfig=NOT_VISIBLE | NOT_FOCUSABLE, alpha=1.00, frame=[200,500]"),
                4321, 600, 324, 2400, 1080, "invisible window above");
        target(covered.replace("inputConfig=NOT_FOCUSABLE, alpha=1.00, frame=[200,500]", "inputConfig=NOT_FOCUSABLE | NOT_TOUCHABLE, alpha=1.00, frame=[200,500]"),
                4321, 600, 324, 2400, 1080, "untouchable window above");
        target(covered.replace("touchableRegion=[200,500][900,2000]", "touchableRegion=[0,2300][1080,2400]"), 4321, 600, 324,
                2400, 1080, "window above elsewhere (a bar at the panel's bottom)");
        target(covered.replace("displayId=0, inputConfig=NOT_FOCUSABLE, alpha=1.00, frame=[200,500]", "displayId=2, inputConfig=NOT_FOCUSABLE, alpha=1.00, frame=[200,500]"),
                4321, 600, 324, 2400, 1080, "window above on another display");
        // a window BELOW the check window is never in the way
        target(A14_HEAD + a14Win(0, "9f2e PhoneKeyTouchCheck", "NOT_FOCUSABLE", "[0,0][1080,2400]", 4321)
                + floating.replace("      0: ", "      1: ") + GAME14, 4321, 600, 324, 2400, 1080, "window below");
        // multi-rectangle region: holds only where a rectangle is
        String multi = covered.replace("touchableRegion=[200,500][900,2000]", "touchableRegion=[0,0][100,100]|[300,500][400,700]");
        InputWindows.Win fb = InputWindows.parse(multi).get(0);
        check(fb.region.length == 2 && fb.holds(350, 600) && !fb.holds(200, 600) && fb.holds(50, 50), "two rectangles");
        // turned point (324, 600) is in [300,500][400,700]: covered
        notTarget(multi, 4321, 600, 324, 2400, 1080, "MiuiFloatingBall", "covered through the second rectangle");

        // stale check window of another server process (other pid) above ours
        String staleParked = A14_HEAD + a14Win(0, "1111 PhoneKeyTouchCheck", "NOT_FOCUSABLE | NOT_TOUCHABLE",
                "[-20000,-20000][-19999,-19999]", 1111) + a14Win(1, "9f2e PhoneKeyTouchCheck", "NOT_FOCUSABLE",
                "[0,0][1080,2400]", 4321) + GAME14;
        target(staleParked, 4321, 600, 324, 2400, 1080, "a parked stale check window of another process is skipped");
        notTarget(staleParked, -1, 600, 324, 2400, 1080, "not touchable", "without the pid the first one counts");
        String staleUp = A14_HEAD + a14Win(0, "1111 PhoneKeyTouchCheck", "NOT_FOCUSABLE", "[0,0][1080,2400]", 1111)
                + a14Win(1, "9f2e PhoneKeyTouchCheck", "NOT_FOCUSABLE", "[0,0][1080,2400]", 4321) + GAME14;
        notTarget(staleUp, 4321, 600, 324, 2400, 1080, "1111 PhoneKeyTouchCheck", "a stale check window above takes the touch");

        // ---------------------------------------------------------------- Android 12 (regions as the app sees them)
        target(a12(true, "NOT_FOCUSABLE | LAYOUT_IN_SCREEN | LAYOUT_NO_LIMITS"), 4321, 600, 324, 2400, 1080, "Android 12");
        notTarget(a12(false, "NOT_FOCUSABLE | LAYOUT_IN_SCREEN | LAYOUT_NO_LIMITS"), 4321, 600, 324, 2400, 1080,
                "not visible", "Android 12 visible=false");
        notTarget(a12(true, "NOT_FOCUSABLE | NOT_TOUCHABLE | LAYOUT_IN_SCREEN"), 4321, 600, 324, 2400, 1080,
                "not touchable", "Android 12 named NOT_TOUCHABLE");
        target(a12(true, "NOT_FOCUSABLE | NOT_TOUCH_MODAL | LAYOUT_IN_SCREEN"), 4321, 600, 324, 2400, 1080,
                "NOT_TOUCH_MODAL is not NOT_TOUCHABLE");
        // in app coordinates, a window above that would hold only the TURNED point is not in the way
        String a12panel = "Input Dispatcher State:\n  Windows:\n"
                + a12Win(0, "Panel", true, "NOT_FOCUSABLE", "SYSTEM_DIALOG", "[300,1700][800,1900]", 3000)
                + a12Win(1, "PhoneKeyTouchCheck", true, "NOT_FOCUSABLE", "SCREENSHOT", "[0,0][2400,1080]", 4321);
        target(a12panel, 4321, 600, 324, 2400, 1080, "a region off the app's screen does not count in app coordinates");
        // ... but one that holds the point itself is
        notTarget(a12panel.replace("[300,1700][800,1900]", "[500,200][800,400]"), 4321, 600, 324, 2400, 1080, "Panel",
                "a window above holding the point in app coordinates");

        // ---------------------------------------------------------------- Android 9 (hex flags)
        String ok9 = a9(0x01000308); // NOT_FOCUSABLE | LAYOUT_IN_SCREEN | LAYOUT_NO_LIMITS
        List<InputWindows.Win> w9 = InputWindows.parse(ok9);
        check(w9.size() == 3, "Android 9: 3 windows, the touch state's window line is not one: " + w9.size());
        check(!w9.get(0).touchable, "Android 9 cursor 0x01000318 has FLAG_NOT_TOUCHABLE");
        target(ok9, 4321, 320, 216, 1280, 720, "Android 9 test device");
        notTarget(a9(0x01000318), 4321, 320, 216, 1280, 720, "not touchable", "Android 9 hex FLAG_NOT_TOUCHABLE");
        notTarget(ok9.replace("u0 PhoneKeyTouchCheck}', displayId=0, paused=false, hasFocus=false, hasWallpaper=false, visible=true",
                "u0 PhoneKeyTouchCheck}', displayId=0, paused=false, hasFocus=false, hasWallpaper=false, visible=false"),
                4321, 320, 216, 1280, 720, "not visible", "Android 9 visible=false");

        // ---------------------------------------------------------------- hasName
        check(InputWindows.hasName(", inputConfig=NOT_FOCUSABLE | NOT_TOUCHABLE, alpha=1.00", "inputConfig", "NOT_TOUCHABLE"), "hasName");
        check(!InputWindows.hasName(", inputConfig=NOT_FOCUSABLE | NOT_TOUCH_MODAL, alpha=1.00", "inputConfig", "NOT_TOUCHABLE"), "hasName exact");
        check(!InputWindows.hasName(", flags=NOT_TOUCHABLE, inputConfig=NOT_FOCUSABLE", "inputConfig", "NOT_TOUCHABLE"), "hasName per key");
        check(InputWindows.hasName(", flags=NOT_TOUCHABLE", "flags", "NOT_TOUCHABLE"), "hasName at the end");

        // ---------------------------------------------------------------- WindowManager's state of the window
        String wmDump = "WINDOW MANAGER WINDOWS (dumpsys window windows)\n"
                + "  Window #0 Window{1a2b u0 PhoneKeyCursor}:\n"
                + "    mDisplayId=0 rootTaskId=1 mSession=Session{5c6d 4321:2000} mClient=android.os.BinderProxy@7e8f\n"
                + "    mOwnerUid=2000 showForAllUsers=true package=android appop=NONE\n"
                + "    mAttrs={(-20000,-20000)(50x50) sim={adjust=pan} layoutInDisplayCutoutMode=always ty=SECURE_SYSTEM_OVERLAY fmt=TRANSLUCENT\n"
                + "      fl=NOT_FOCUSABLE NOT_TOUCHABLE LAYOUT_IN_SCREEN LAYOUT_NO_LIMITS}\n"
                + "    isOnScreen=true\n    isVisible=true\n"
                + "  Window #1 Window{3c4d u0 PhoneKeyTouchCheck}:\n"
                + "    mDisplayId=0 rootTaskId=1 mSession=Session{5c6d 4321:2000} mClient=android.os.BinderProxy@9a0b\n"
                + "    mOwnerUid=2000 showForAllUsers=true package=android appop=SYSTEM_ALERT_WINDOW\n"
                + "    mAttrs={(0,0)(fillxfill) sim={adjust=pan} layoutInDisplayCutoutMode=always ty=SYSTEM_ERROR fmt=TRANSLUCENT\n"
                + "      fl=NOT_FOCUSABLE LAYOUT_IN_SCREEN LAYOUT_NO_LIMITS}\n"
                + "    Requested w=2400 h=1080 mLayoutSeq=1234\n"
                + "    mViewVisibility=0x0 mHaveFrame=true mObscured=false\n"
                + "    mHasSurface=true isReadyForDisplay()=false mWindowRemovalAllowed=false\n"
                + "    Frames: parent=[0,0][2400,1080] display=[0,0][2400,1080] frame=[0,0][2400,1080] last=[0,0][2400,1080] insetsChanged=false\n"
                + "     surface=[0,0][0,0]\n"
                + "    WindowStateAnimator{4e5f PhoneKeyTouchCheck}:\n"
                + "      mSurface=Surface(name=PhoneKeyTouchCheck)/@0x1234\n"
                + "      Surface: shown=false layer=0 alpha=1.0 rect=(0.0,0.0)  transform=(1.0, 0.0, 0.0, 1.0)\n"
                + "      mDrawState=HAS_DRAWN       mLastHidden=true\n"
                + "    isOnScreen=false\n    isVisible=false\n"
                + "    mPolicyVisibility=true mLegacyPolicyVisibilityAfterAnim=true mAppOpVisibility=false parentHidden=false "
                + "mPermanentlyHidden=false mHiddenWhileSuspended=false mForceHideNonSystemOverlayWindow=false\n"
                + "  Window #2 Window{5e6f u0 com.example.shooter/com.example.shooter.game.GameActivity}:\n"
                + "    mDisplayId=0 rootTaskId=12\n    mHasSurface=true\n    isOnScreen=true\n    isVisible=true\n";
        String st = InputWindows.windowState(wmDump, "PhoneKeyTouchCheck");
        check(st.startsWith("WindowManager: ty=SYSTEM_ERROR appop=SYSTEM_ALERT_WINDOW mHasSurface=true mDrawState=HAS_DRAWN shown=false "
                + "isOnScreen=false isVisible=false"), "WindowManager state: " + st);
        check(st.contains("mAppOpVisibility=false") && st.contains("frame=[0,0][2400,1080]") && st.contains("mViewVisibility=0x0"),
                "app-op visibility and frame: " + st);
        check(!st.contains("/"), "one window only (the cursor and the game are not it): " + st);
        check(InputWindows.windowState(wmDump, "NoSuchWindow").isEmpty(), "no window: empty");
        check(InputWindows.windowState(null, "PhoneKeyTouchCheck").isEmpty(), "null dump: empty");

        // ---------------------------------------------------------------- touch state (names included now)
        String ts = InputWindows.touchState(ok14);
        check(ts.contains("deviceId=10") && ts.contains("com.example.shooter"), "touch state with the window name: " + ts);
        check(!ts.contains("logicalSize") && !ts.contains("PhoneKeyCursor"), "touch state stops at its section: " + ts);
        String ts9 = InputWindows.touchState(ok9);
        check(ts9.contains("deviceId=3") && ts9.contains("com.android.launcher3"), "Android 9 touch state: " + ts9);
        check(InputWindows.touchState("nothing here").isEmpty(), "no touch state: empty");

        System.out.println("InputWindowsTest: " + checks + " checks, " + failures + " failed");
        System.exit(failures == 0 ? 0 : 1);
    }
}

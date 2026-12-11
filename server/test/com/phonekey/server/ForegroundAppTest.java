package com.phonekey.server;

import android.app.ActivityManager;
import android.app.ActivityManagerNative;
import android.app.ActivityTaskManager;
import android.content.ComponentName;

import java.io.ByteArrayOutputStream;
import java.io.PrintStream;

/**
 * Desktop test of ForegroundApp against stand-ins for the activity manager classes (server/test/fakefg): which
 * call is used on which Android version, what is made of the answers, and when asking is given up. The real calls
 * are checked by running the server on an Android 9 test device.
 */
public final class ForegroundAppTest {
    static int checks;
    static int failures;

    static void check(boolean ok, String what) {
        checks++;
        if (!ok) {
            failures++;
            System.out.println("FAIL: " + what);
        }
    }

    /** What a package of "no task" or "no activity" stands for in a service's answer. */
    static final String NO_TASK = new String("<no task>");
    static final String NO_ACTIVITY = new String("<no activity>");

    /** The shape of what the focused task call returns: a public topActivity field (TaskInfo, StackInfo). */
    public static final class Info {
        public final ComponentName topActivity;

        Info(String pkg) {
            topActivity = pkg == null ? null : new ComponentName(pkg, pkg + ".MainActivity");
        }
    }

    /** A pretend activity manager: its public methods are the calls this Android has. */
    public static class Service {
        public RuntimeException fail; // thrown instead of answering
        public int calls;             // answers asked for

        Object reply(String pkg) {
            calls++;
            if (fail != null) {
                throw fail;
            }
            return pkg == NO_TASK ? null : new Info(pkg == NO_ACTIVITY ? null : pkg);
        }
    }

    /** Android 10 and later: ActivityTaskManager's service. */
    public static final class AtmService extends Service {
        public String root = "atm.root";
        public String stack = "atm.stack";

        public Object getFocusedRootTaskInfo() {
            return reply(root);
        }

        public Object getFocusedStackInfo() {
            return reply(stack);
        }
    }

    /** An activity manager that only has getFocusedStackInfo (Android 9 to 11). */
    public static final class StackService extends Service {
        public String pkg = "stack.only";

        public Object getFocusedStackInfo() {
            return reply(pkg);
        }
    }

    /** Android 9's ActivityManager: both ways; the stack is only known by its number as well. */
    public static final class AmService extends Service {
        public String stack = "am.stack";
        public String byId = "am.byid";
        public int focusedId = 7;

        public Object getFocusedStackInfo() {
            return reply(stack);
        }

        public int getFocusedStackId() {
            return focusedId;
        }

        public Object getStackInfo(int id) {
            return id == focusedId ? reply(byId) : null;
        }
    }

    /** Android 7 and 8: no getFocusedStackInfo, the stack's number first. */
    public static final class OldService extends Service {
        public String byId = "old.byid";
        public int focusedId = 4;

        public int getFocusedStackId() {
            return focusedId;
        }

        public Object getStackInfo(int id) {
            return id == focusedId ? reply(byId) : null;
        }
    }

    static AtmService atm;
    static AmService am;
    static OldService amn;

    static void reset() {
        atm = new AtmService();
        am = new AmService();
        amn = new OldService();
        amn.byId = "amn.byid";
        ActivityTaskManager.service = atm;
        ActivityManager.service = am;
        ActivityManagerNative.service = amn;
        ActivityTaskManager.lookups = 0;
        ActivityManager.lookups = 0;
        ActivityManagerNative.lookups = 0;
    }

    static boolean is(String want, String got) {
        return want == null ? got == null : want.equals(got);
    }

    public static void main(String[] args) {
        byVersion();
        fallsBack();
        noAnswerIsNoFailure();
        failuresAndGivingUp();
        System.out.println("foreground app test: " + checks + " checks, " + failures + " failed");
        System.exit(failures == 0 ? 0 : 1);
    }

    /** Each Android version asks the call that exists there, and the manager is looked up once. */
    static void byVersion() {
        int[] sdks = {36, 33, 31, 30, 29, 28, 27, 26, 25, 24};
        String[] want = {"atm.root", "atm.root", "atm.root", "atm.stack", "atm.stack", "am.stack", "am.byid",
                "am.byid", "amn.byid", "amn.byid"};
        for (int i = 0; i < sdks.length; i++) {
            reset();
            ForegroundApp app = new ForegroundApp(sdks[i]);
            String got = app.current();
            check(is(want[i], got), "Android SDK " + sdks[i] + " asks for " + want[i] + ", got " + got);
            check(is(want[i], app.current()) && is(want[i], app.current()), "SDK " + sdks[i] + ": the same answer again");
            int lookups = ActivityTaskManager.lookups + ActivityManager.lookups + ActivityManagerNative.lookups;
            check(lookups == 1, "SDK " + sdks[i] + ": the manager is looked up once, not " + lookups + " times");
        }
        reset();
        am.focusedId = 11;
        am.byId = "am.other";
        check(is("am.other", new ForegroundApp(27).current()), "the stack's own number goes to getStackInfo");
        reset();
        ForegroundApp app = new ForegroundApp(33);
        atm.root = "game.one";
        check(is("game.one", app.current()), "the first game");
        atm.root = "game.two";
        check(is("game.two", app.current()), "the answer follows the app in front");
    }

    /** A call this phone does not have, or no manager: the next way is tried, also the ones before the first. */
    static void fallsBack() {
        reset();
        ActivityTaskManager.service = new StackService();
        check(is("stack.only", new ForegroundApp(33).current()), "no root task call: getFocusedStackInfo");

        reset();
        ActivityTaskManager.service = null;
        check(is("am.stack", new ForegroundApp(33).current()), "no ActivityTaskManager: the ActivityManager");

        reset();
        ActivityTaskManager.service = null;
        ActivityManager.service = amn;
        check(is("amn.byid", new ForegroundApp(33).current()), "no getFocusedStackInfo anywhere: the stack's number");

        reset();
        ActivityManagerNative.service = null;
        check(is("atm.root", new ForegroundApp(25).current()), "after the last way comes the first");

        reset();
        ActivityTaskManager.service = null;
        ActivityManager.service = null;
        ActivityManagerNative.service = null;
        ByteArrayOutputStream log = new ByteArrayOutputStream();
        PrintStream real = System.out;
        System.setOut(new PrintStream(log));
        ForegroundApp none = new ForegroundApp(33);
        String got = "";
        try {
            for (int i = 0; i < ForegroundApp.FAILURES_BEFORE_GIVING_UP; i++) {
                got = none.current();
            }
        } finally {
            System.setOut(real);
        }
        String text = log.toString();
        check(got == null && none.gaveUp(), "nothing to ask: unknown, and given up");
        check(text.contains("no way to ask found") && text.contains("ActivityTaskManager.getService()")
                && text.contains("ActivityManagerNative.getDefault()"), "the log says what was tried: " + text);
    }

    /** No focused task, or one without a top activity, is an answer ("unknown"), not a failure. */
    static void noAnswerIsNoFailure() {
        reset();
        ForegroundApp app = new ForegroundApp(33);
        atm.root = "game";
        check(is("game", app.current()), "a game");
        atm.root = NO_TASK;
        check(app.current() == null, "no focused task: null, not the game from before");
        for (int i = 0; i < 3 * ForegroundApp.FAILURES_BEFORE_GIVING_UP; i++) {
            atm.root = i % 2 == 0 ? NO_TASK : NO_ACTIVITY;
            check(app.current() == null && !app.gaveUp(), "no answer " + i + " is no failure");
        }
        atm.root = "back";
        check(is("back", app.current()), "and an answer after them is used");
    }

    static void failuresAndGivingUp() {
        reset();
        ForegroundApp app = new ForegroundApp(33);
        atm.root = "game";
        check(is("game", app.current()), "a game");
        int lookups = ActivityTaskManager.lookups;

        ByteArrayOutputStream log = new ByteArrayOutputStream();
        PrintStream real = System.out;
        System.setOut(new PrintStream(log));
        try {
            atm.fail = new SecurityException("Permission Denial: getFocusedRootTaskInfo() requires MANAGE_ACTIVITY_TASKS");
            for (int i = 1; i < ForegroundApp.FAILURES_BEFORE_GIVING_UP; i++) {
                check(is("game", app.current()) && !app.gaveUp(), "failure " + i + ": the game from before stands");
            }
            // the first failure used the call found before; each of the next ones began by finding it again
            check(ActivityTaskManager.lookups == lookups + ForegroundApp.FAILURES_BEFORE_GIVING_UP - 2,
                    "after a failure the manager is looked up again: " + ActivityTaskManager.lookups);
            check(app.current() == null && app.gaveUp(), "the last failure: unknown, given up");
            int asked = atm.calls;
            lookups = ActivityTaskManager.lookups;
            for (int i = 0; i < 5; i++) {
                check(app.current() == null, "given up: still unknown");
            }
            check(atm.calls == asked && ActivityTaskManager.lookups == lookups, "given up: nothing is asked any more");
        } finally {
            System.setOut(real);
        }
        String text = log.toString();
        check(count(text, "not asking again") == 1, "one line in the log about giving up: " + text);
        check(text.contains("SecurityException") && text.contains("Permission Denial"),
                "and it says why (the cause, not the reflection wrapper): " + text);
        check(!text.contains("InvocationTargetException"), "the cause is not the InvocationTargetException: " + text);

        // failures that are not in a row do not add up
        reset();
        app = new ForegroundApp(33);
        atm.root = "game2";
        real = System.out;
        System.setOut(new PrintStream(new ByteArrayOutputStream()));
        try {
            for (int round = 0; round < 3; round++) {
                atm.fail = new IllegalStateException("busy");
                for (int i = 1; i < ForegroundApp.FAILURES_BEFORE_GIVING_UP; i++) {
                    app.current();
                }
                atm.fail = null;
                check(is("game2", app.current()) && !app.gaveUp(), "round " + round + ": an answer between failures resets the count");
            }
        } finally {
            System.setOut(real);
        }
    }

    static int count(String text, String what) {
        int n = 0;
        for (int at = text.indexOf(what); at >= 0; at = text.indexOf(what, at + 1)) {
            n++;
        }
        return n;
    }
}

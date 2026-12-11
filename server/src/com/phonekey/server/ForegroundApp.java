package com.phonekey.server;

import android.content.ComponentName;

import java.lang.reflect.Field;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;

/**
 * The package of the app that is in front on the phone, so the PC can open that game's profile.
 *
 * It asks the activity manager for its focused task and reads the public field topActivity (a ComponentName) of the
 * answer. Which call does that depends on the Android version, see WAYS. The shell user, which this server runs
 * as, holds MANAGE_ACTIVITY_TASKS (MANAGE_ACTIVITY_STACKS before Android 10), so no root is needed. Only
 * reflection, because the server compiles against the API 16 stubs, and never `dumpsys`: it holds the activity
 * manager far too long to run once a second while a game is running.
 *
 * The call is looked up once and kept; after a failure it is looked up again. FAILURES_BEFORE_GIVING_UP failures in a
 * row end the asking for the session, with one line in the log that says why. Call it from one thread at a time.
 */
final class ForegroundApp {
    static final int FAILURES_BEFORE_GIVING_UP = 5;

    /** One way to ask: where the manager comes from and which of its calls gives the focused task. */
    private static final class Way {
        final String manager;  // the class with the static getter of the manager (a binder proxy)
        final String getter;
        final String call;     // the call that returns the focused task or stack; null: ask for its number first
        final String how;      // for the log

        Way(String manager, String getter, String call) {
            this.manager = manager;
            this.getter = getter;
            this.call = call;
            this.how = manager.substring(manager.lastIndexOf('.') + 1) + "." + getter + "()."
                    + (call != null ? call + "()" : "getStackInfo(getFocusedStackId())");
        }
    }

    // getFocusedStackInfo() only exists since Android 9; Android 7 and 8 have the stack's number and its info
    // apart (StackInfo.topActivity is there since Android 7). Android 12 renamed stacks to root tasks.
    private static final Way[] WAYS = {
        new Way("android.app.ActivityTaskManager", "getService", "getFocusedRootTaskInfo"), // Android 12+
        new Way("android.app.ActivityTaskManager", "getService", "getFocusedStackInfo"),    // Android 10, 11
        new Way("android.app.ActivityManager", "getService", "getFocusedStackInfo"),        // Android 9
        new Way("android.app.ActivityManager", "getService", null),                         // Android 8
        new Way("android.app.ActivityManagerNative", "getDefault", null),                   // Android 7
    };

    private final int firstWay; // the way that fits this Android version; the others are tried after it
    private Way way;            // the way in use; null until the first call and after a failure
    private Way logged;
    private Object manager;
    private Method focused;
    private Method focusedStackId;
    private Method stackInfo;
    private Class<?> infoClass;
    private Field topActivity;
    private int failures;
    private String lastPackage;

    ForegroundApp(int sdk) {
        firstWay = sdk >= 31 ? 0 : sdk >= 29 ? 1 : sdk == 28 ? 2 : sdk >= 26 ? 3 : 4;
    }

    /**
     * The package in front, or null when it cannot be told: no task is focused, or asking has failed too often. One
     * failed call is no answer: the last package stands until the asking is given up.
     */
    synchronized String current() {
        if (failures >= FAILURES_BEFORE_GIVING_UP) {
            return null;
        }
        try {
            if (way == null) {
                find();
            }
            Object info = focused != null ? focused.invoke(manager)
                    : stackInfo.invoke(manager, focusedStackId.invoke(manager));
            lastPackage = packageOf(info);
            failures = 0;
        } catch (Throwable t) {
            way = null; // look it all up again next time: the manager may have been replaced
            if (++failures >= FAILURES_BEFORE_GIVING_UP) {
                lastPackage = null;
                Ln.e("foreground app: " + failures + " failures in a row, not asking again", cause(t));
            }
        }
        return lastPackage;
    }

    boolean gaveUp() {
        return failures >= FAILURES_BEFORE_GIVING_UP;
    }

    /** Finds the first way that works on this phone. */
    private void find() throws Exception {
        StringBuilder why = new StringBuilder();
        for (int i = 0; i < WAYS.length; i++) {
            Way w = WAYS[(firstWay + i) % WAYS.length];
            try {
                Object m = Class.forName(w.manager).getMethod(w.getter).invoke(null);
                if (m == null) {
                    throw new Exception("no manager");
                }
                Method call = null;
                Method id = null;
                Method info = null;
                if (w.call != null) {
                    call = m.getClass().getMethod(w.call);
                } else {
                    id = m.getClass().getMethod("getFocusedStackId");
                    info = m.getClass().getMethod("getStackInfo", int.class);
                }
                manager = m;
                focused = call;
                focusedStackId = id;
                stackInfo = info;
                way = w;
                if (logged != w) {
                    logged = w;
                    Ln.i("foreground app: asking through " + w.how);
                }
                return;
            } catch (Throwable t) {
                Throwable c = cause(t);
                why.append(why.length() == 0 ? "" : "; ").append(w.how).append(": ").append(c.getClass().getSimpleName());
                if (c.getMessage() != null) {
                    why.append(" ").append(c.getMessage());
                }
            }
        }
        throw new Exception("no way to ask found (" + why + ")");
    }

    private String packageOf(Object info) throws Exception {
        if (info == null) {
            return null;
        }
        if (topActivity == null || infoClass != info.getClass()) {
            topActivity = info.getClass().getField("topActivity");
            infoClass = info.getClass();
        }
        ComponentName top = (ComponentName) topActivity.get(info);
        return top != null ? top.getPackageName() : null;
    }

    private static Throwable cause(Throwable t) {
        return t instanceof InvocationTargetException && t.getCause() != null ? t.getCause() : t;
    }
}

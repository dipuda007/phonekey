package com.phonekey.server;

/** Logging to stdout; the PC client reads it through the `adb shell` pipe. */
final class Ln {
    private Ln() {
    }

    static void i(String msg) {
        System.out.println("[phonekey] " + msg);
        System.out.flush();
    }

    static void e(String msg, Throwable t) {
        System.out.println("[phonekey] ERROR " + msg + (t != null ? " (" + t + ")" : ""));
        if (t != null) {
            t.printStackTrace(System.out);
        }
        System.out.flush();
    }
}

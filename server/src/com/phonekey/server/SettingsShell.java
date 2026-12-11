package com.phonekey.server;

import android.net.Uri;
import android.os.Binder;
import android.os.IBinder;
import android.os.Parcel;
import android.os.ParcelFileDescriptor;
import android.os.ResultReceiver;

import java.io.File;
import java.io.FileDescriptor;
import java.io.InputStream;
import java.lang.reflect.Method;

/**
 * `cmd settings <args>` without forking (v29): `cmd` itself only looks up the "settings" service and sends it a
 * SHELL_COMMAND transaction with its stdin/stdout/stderr; this class makes the same call from this process
 * (IBinder.shellCommand, hidden, Android 8+) with a pipe as stdout. The caller is the shell user either way, so the
 * service allows exactly what `adb shell settings ...` allows. The transaction is synchronous: when it returns the
 * command has run and closed its copy of the pipe, so the read below ends.
 *
 * Why: DisplayBoost checks the refresh rate setting regularly from the process that injects the touches; v28 forked
 * `sh -c cmd settings get ...` for that (two process starts, ~25 ms each on an emulator, more CPU on a phone's little
 * cores, page tables of this process copied each time). A binder call is a fraction of a millisecond.
 *
 * Returns null when this route fails (the caller then runs `cmd`); after FAILS_BEFORE_GIVING_UP failures in a row it
 * is not tried again this session.
 *
 * v29 review: /dev/null is opened before the pipe (when opening it threw, the pipe's write end stayed open), and one
 * ResultReceiver serves every call (a new one per call meant a new binder object per call). An interrupt (DisplayBoost
 * stopping) is not counted as a failure. {@link Watch}: a settings observer, also without a fork or an app context.
 */
final class SettingsShell {
    static final int FAILS_BEFORE_GIVING_UP = 3;
    static final long READ_MS = 100;

    private static IBinder service;
    private static Method shellCommand;
    private static ResultReceiver receiver; // v29: one for every call (the result itself is not needed)
    private static int fails;
    private static boolean loggedOk;
    static long calls;
    static long totalNs;
    static long maxNs;

    private SettingsShell() {
    }

    /** First line of the command's output (trimmed; "" when it printed nothing), or null when the call failed. */
    static synchronized String run(String[] args) {
        if (fails >= FAILS_BEFORE_GIVING_UP) {
            return null;
        }
        long t0 = System.nanoTime();
        try {
            String out = call(args);
            if (out.isEmpty() && args.length > 0 && "get".equals(args[0])) {
                throw new Exception("empty output"); // `settings get` always prints (at least "null"): output went astray
            }
            long ns = System.nanoTime() - t0;
            calls++;
            totalNs += ns;
            maxNs = Math.max(maxNs, ns);
            fails = 0;
            if (!loggedOk) {
                loggedOk = true;
                Ln.i("display: settings read through the settings binder (no fork), " + ns / 1000 + " us");
            }
            return out;
        } catch (Throwable t) {
            if (t instanceof InterruptedException) {
                Thread.currentThread().interrupt(); // stopping, not a broken route: the caller sees the flag
                return null;
            }
            service = null;
            if (++fails == FAILS_BEFORE_GIVING_UP) {
                Ln.i("display: settings binder route failed " + fails + " times (" + t + "): running cmd instead");
            }
            return null;
        }
    }

    private static String call(String[] args) throws Exception {
        if (service == null || !service.isBinderAlive()) {
            service = (IBinder) Class.forName("android.os.ServiceManager").getMethod("getService", String.class)
                    .invoke(null, "settings");
            if (service == null) {
                throw new Exception("no settings service");
            }
        }
        if (shellCommand == null) {
            Class<?> callback = Class.forName("android.os.ShellCallback");
            shellCommand = IBinder.class.getMethod("shellCommand", FileDescriptor.class, FileDescriptor.class,
                    FileDescriptor.class, String[].class, callback, ResultReceiver.class);
        }
        if (receiver == null) {
            receiver = new ResultReceiver(null);
        }
        // /dev/null first: when it cannot be opened, no pipe end is open yet (v29 review: pipe[1] leaked)
        ParcelFileDescriptor nul = ParcelFileDescriptor.open(new File("/dev/null"), ParcelFileDescriptor.MODE_READ_ONLY);
        ParcelFileDescriptor[] pipe;
        try {
            pipe = ParcelFileDescriptor.createPipe();
        } catch (Exception e) {
            close(nul);
            throw e;
        }
        InputStream in = new ParcelFileDescriptor.AutoCloseInputStream(pipe[0]);
        try {
            try {
                shellCommand.invoke(service, nul.getFileDescriptor(), pipe[1].getFileDescriptor(),
                        pipe[1].getFileDescriptor(), args, null, receiver);
            } finally {
                close(pipe[1]); // ours; the service closed its copy when the command ended
                close(nul);
            }
            byte[] b = new byte[256];
            int len = 0;
            // The command has ended (synchronous transaction): its output is in the pipe. Read only what is there
            // (never a blocking read), until a full line came or READ_MS passed: nothing here can hang the caller.
            long end = System.currentTimeMillis() + READ_MS;
            while (len < b.length) {
                int avail = in.available();
                if (avail > 0) {
                    int n = in.read(b, len, Math.min(avail, b.length - len));
                    if (n < 0) {
                        break;
                    }
                    len += n;
                    continue;
                }
                if (hasLine(b, len) || System.currentTimeMillis() >= end) {
                    break;
                }
                Thread.sleep(2);
            }
            String s = new String(b, 0, len, "UTF-8");
            int nl = s.indexOf('\n');
            return (nl >= 0 ? s.substring(0, nl) : s).trim();
        } finally {
            in.close();
        }
    }

    private static void close(ParcelFileDescriptor fd) {
        try {
            fd.close();
        } catch (Throwable ignored) {
            // nothing more to do
        }
    }

    private static boolean hasLine(byte[] b, int len) {
        for (int i = 0; i < len; i++) {
            if (b[i] == 10) { // '\n'
                return true;
            }
        }
        return false;
    }

    /** One line for the log, null when never used. */
    static synchronized String stats() {
        if (calls == 0) {
            return null;
        }
        return "settings binder calls: " + calls + " (mean " + totalNs / calls / 1000 + " us, max " + maxNs / 1000 + " us)";
    }

    /**
     * v29: an observer of one setting (content://settings/table/name) through the "content" service, so HyperOS's
     * rewrite of miui_refresh_rate can be answered at once instead of at the next check. app_process has no app context
     * (no ContentResolver; v28.0 died on a null framework object on Android 14), so this is a plain Binder that answers
     * IContentObserver's calls (onChange, onChangeEtc: both oneway) by running onChange on the binder thread; the
     * hidden types (ServiceManager, IContentService, IContentObserver) are reached by reflection, and registration
     * matches registerContentObserver(Uri, boolean, IContentObserver, int user[, int targetSdk (Android 8+)]). Any
     * difference on a phone makes start() throw: the caller keeps its regular check. Nothing thrown on the binder
     * thread leaves onTransact (a java.lang.Error escaping a binder call aborts the process).
     *
     * Caveat (AOSP 11+ ContentService): calls to an observer whose uid is not in the foreground are posted 10 s late
     * unless the writer asked for no delay; the shell uid has no tracked process. DisplayBoost logs how late the first
     * call came, so the phone log says whether this helps.
     */
    static final class Watch extends Binder {
        private static final String OBSERVER = "android.database.IContentObserver";
        private static final int USER_CURRENT = -2; // the user `cmd settings` reads and writes
        private final Object lock = new Object();
        private volatile Runnable onChange;
        private Object contentService;   // IContentService (null once closed)
        private Object observer;         // this binder as an IContentObserver (what unregister takes)
        private Method unregister;

        private Watch(Runnable onChange) {
            this.onChange = onChange;
            attachInterface(null, OBSERVER);
        }

        /** Registers; throws when this phone cannot (no observer is left registered then). */
        static Watch start(String table, String name, Runnable onChange) throws Exception {
            IBinder content = (IBinder) Class.forName("android.os.ServiceManager").getMethod("getService", String.class)
                    .invoke(null, "content");
            if (content == null) {
                throw new Exception("no content service");
            }
            Class<?> serviceType = Class.forName("android.content.IContentService");
            Class<?> observerType = Class.forName(OBSERVER);
            Method register = null;
            for (Method m : serviceType.getMethods()) {
                Class<?>[] p = m.getParameterTypes();
                if ("registerContentObserver".equals(m.getName()) && (p.length == 4 || p.length == 5)
                        && p[0] == Uri.class && p[1] == boolean.class && p[2] == observerType && p[3] == int.class
                        && (p.length == 4 || p[4] == int.class)) {
                    register = m;
                }
            }
            if (register == null) {
                throw new Exception("no registerContentObserver(Uri, boolean, IContentObserver, int[, int])");
            }
            Method unregister = serviceType.getMethod("unregisterContentObserver", observerType);
            Object service = Class.forName("android.content.IContentService$Stub").getMethod("asInterface", IBinder.class)
                    .invoke(null, content);
            Watch w = new Watch(onChange);
            Object observer = Class.forName(OBSERVER + "$Stub").getMethod("asInterface", IBinder.class).invoke(null, w);
            Uri uri = Uri.parse("content://settings/" + table + "/" + name);
            Object[] args = register.getParameterTypes().length == 5
                    ? new Object[] {uri, Boolean.FALSE, observer, USER_CURRENT, android.os.Build.VERSION.SDK_INT}
                    : new Object[] {uri, Boolean.FALSE, observer, USER_CURRENT};
            try {
                register.invoke(service, args);
            } catch (java.lang.reflect.InvocationTargetException e) {
                Throwable c = e.getCause();
                throw c instanceof Exception ? (Exception) c : e;
            }
            w.contentService = service;
            w.observer = observer;
            w.unregister = unregister;
            return w;
        }

        @Override
        protected boolean onTransact(int code, Parcel data, Parcel reply, int flags) {
            try {
                if (code >= FIRST_CALL_TRANSACTION && code <= LAST_CALL_TRANSACTION) {
                    // onChange / onChangeEtc: which one and for which uri does not matter, the caller reads the setting
                    Runnable r = onChange;
                    if (r != null) {
                        r.run();
                    }
                    return true;
                }
                return super.onTransact(code, data, reply, flags);
            } catch (Throwable t) {
                return false;
            }
        }

        /** Unregisters (once; never throws). Calls that still arrive do nothing. */
        void close() {
            onChange = null;
            Object s;
            synchronized (lock) {
                s = contentService;
                contentService = null;
            }
            if (s != null) {
                try {
                    unregister.invoke(s, observer);
                } catch (Throwable ignored) {
                    // the content service drops it when this process ends
                }
            }
        }
    }
}

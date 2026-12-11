package com.phonekey.server;

import android.os.IBinder;
import android.os.ParcelFileDescriptor;

import java.io.IOException;
import java.io.InputStream;
import java.lang.reflect.Method;
import java.util.Arrays;
import java.util.HashMap;
import java.util.Map;

/**
 * `dumpsys <service> <args...>` without forking a process (v28): the service's binder writes its dump into a pipe of
 * this process, which is what dumpsys itself does (ServiceManager.getService, then IBinder.dump on a pipe). The shell
 * user may dump SurfaceFlinger and the battery service (DUMP permission; SurfaceFlinger exempts uid shell outright),
 * and the services may write to a pipe of a shell process, or dumpsys could not work.
 *
 * The call is IBinder.dumpAsync (a one-way transaction): it returns at once, the service writes while this thread
 * reads, so a dump bigger than the pipe buffer cannot block the service, and no second thread is needed. EOF comes
 * when the service is done and closes its copy of the pipe. A fork of `dumpsys` from this process is the fallback,
 * used only when the binder dump fails (FAILS_BEFORE_EXEC times in a row for a service).
 *
 * Why not just exec dumpsys: the server process injects the touches, and every fork copies its page tables and runs
 * a new process (dumpsys) on the phone while the game runs; the in-process dump is a single binder call. The research
 * note (v28/research/server.md) has the measured costs of both.
 *
 * One thread per Buf; the static parts are thread-safe.
 */
final class BinderDump {
    static final int FAILS_BEFORE_EXEC = 3;

    /** A growing byte buffer a dump is read into; reused by its owner (one thread). */
    static final class Buf {
        byte[] b = new byte[16384];
        int len;

        String text() {
            try {
                return new String(b, 0, len, "UTF-8");
            } catch (java.io.UnsupportedEncodingException e) {
                throw new IllegalStateException(e);
            }
        }
    }

    private static final Map<String, IBinder> BINDERS = new HashMap<String, IBinder>();
    private static final Map<String, Integer> FAILS = new HashMap<String, Integer>();
    private static Method getService;

    // statistics for the log and the research (guarded by the class)
    static long binderDumps;
    static long binderNs;
    static long binderMaxNs;
    static long execDumps;
    static long execNs;
    static long execMaxNs;

    private BinderDump() {
    }

    /** The dump of `service` with `args` into buf: through the binder, else (it failed) by running dumpsys. */
    static boolean dump(String service, String[] args, Buf buf) {
        if (failures(service) < FAILS_BEFORE_EXEC) {
            long t0 = System.nanoTime();
            try {
                binder(service, args, buf);
                if (buf.len > 0) {
                    long ns = System.nanoTime() - t0;
                    synchronized (BinderDump.class) {
                        binderDumps++;
                        binderNs += ns;
                        binderMaxNs = Math.max(binderMaxNs, ns);
                        FAILS.put(service, 0);
                    }
                    return true;
                }
                fail(service, "empty dump");
            } catch (Throwable t) {
                fail(service, String.valueOf(t));
            }
        }
        long t0 = System.nanoTime();
        boolean ok = exec(service, args, buf);
        long ns = System.nanoTime() - t0;
        synchronized (BinderDump.class) {
            execDumps++;
            execNs += ns;
            execMaxNs = Math.max(execMaxNs, ns);
        }
        return ok;
    }

    /** The dump as text, null when it failed. */
    static String text(String service, String... args) {
        Buf buf = new Buf();
        return dump(service, args, buf) ? buf.text() : null;
    }

    private static synchronized int failures(String service) {
        Integer n = FAILS.get(service);
        return n == null ? 0 : n;
    }

    private static synchronized void fail(String service, String why) {
        int n = failures(service) + 1;
        FAILS.put(service, n);
        BINDERS.remove(service); // look the service up again: it may have restarted
        if (n == FAILS_BEFORE_EXEC) {
            Ln.i("binder dump of " + service + " failed " + n + " times (" + why + "): running dumpsys instead");
        }
    }

    private static IBinder service(String name) throws Exception {
        synchronized (BinderDump.class) {
            IBinder b = BINDERS.get(name);
            if (b != null && b.isBinderAlive()) {
                return b;
            }
            if (getService == null) {
                getService = Class.forName("android.os.ServiceManager").getMethod("getService", String.class);
            }
            b = (IBinder) getService.invoke(null, name);
            if (b == null) {
                throw new Exception("no service " + name);
            }
            BINDERS.put(name, b);
            return b;
        }
    }

    private static void binder(String service, String[] args, Buf buf) throws Exception {
        IBinder b = service(service);
        ParcelFileDescriptor[] pipe = ParcelFileDescriptor.createPipe();
        InputStream in = new ParcelFileDescriptor.AutoCloseInputStream(pipe[0]);
        try {
            try {
                b.dumpAsync(pipe[1].getFileDescriptor(), args);
            } finally {
                pipe[1].close(); // ours; the service holds its own copy until it is done
            }
            readAll(in, buf);
        } finally {
            in.close();
        }
    }

    private static boolean exec(String service, String[] args, Buf buf) {
        String[] cmd = new String[args.length + 2];
        cmd[0] = "dumpsys";
        cmd[1] = service;
        System.arraycopy(args, 0, cmd, 2, args.length);
        Process p = null;
        try {
            p = Runtime.getRuntime().exec(cmd);
            InputStream in = p.getInputStream();
            try {
                readAll(in, buf);
            } finally {
                in.close();
            }
            p.waitFor();
            return buf.len > 0;
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return false;
        } catch (Throwable t) {
            return false;
        } finally {
            if (p != null) {
                p.destroy();
            }
        }
    }

    private static void readAll(InputStream in, Buf buf) throws IOException {
        buf.len = 0;
        while (true) {
            if (buf.len == buf.b.length) {
                if (buf.b.length >= (4 << 20)) {
                    return; // 4 MB: no dump we ask for is that big; keep what came
                }
                buf.b = Arrays.copyOf(buf.b, buf.b.length * 2);
            }
            int n = in.read(buf.b, buf.len, buf.b.length - buf.len);
            if (n < 0) {
                return;
            }
            buf.len += n;
        }
    }

    /** One line for the log: how many dumps each way and what they cost. */
    static synchronized String stats() {
        if (binderDumps == 0 && execDumps == 0) {
            return null;
        }
        StringBuilder s = new StringBuilder("service dumps: ");
        s.append(binderDumps).append(" by binder");
        if (binderDumps > 0) {
            s.append(" (mean ").append(binderNs / binderDumps / 1000).append(" us, max ").append(binderMaxNs / 1000)
                    .append(" us)");
        }
        s.append(", ").append(execDumps).append(" by dumpsys");
        if (execDumps > 0) {
            s.append(" (mean ").append(execNs / execDumps / 1000).append(" us, max ").append(execMaxNs / 1000).append(" us)");
        }
        return s.toString();
    }
}

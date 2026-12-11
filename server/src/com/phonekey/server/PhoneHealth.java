package com.phonekey.server;

import java.io.DataOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

/**
 * The phone's health for S_PHONE (v28), read inside this process so the PC no longer runs `adb shell dumpsys
 * thermalservice` and `dumpsys battery` (two forks on the phone and two adb streams on the touch link every 20 s).
 *
 *  - thermal status: IThermalService.getCurrentThermalStatus() (PowerManager's THERMAL_STATUS 0..6, Android 10+);
 *    -1 before Android 10 or when it fails;
 *  - battery temperature (tenths of a degree C) and level (%): the battery service's dump through its binder
 *    (BinderDump, no fork; the same text `dumpsys battery` prints), else /sys/class/power_supply/battery;
 *  - CPU temperature: the hottest /sys/class/thermal zone whose type names a CPU, where readable (-1000 when not).
 *
 * Unknown values are -1 (thermal, battery level) and -1000 (temperatures), as the protocol says.
 */
final class PhoneHealth {
    static final int UNKNOWN = -1;
    static final int UNKNOWN_TEMP = -1000;

    private Object thermal;           // IThermalService proxy
    private Method thermalStatus;
    private boolean thermalTried;
    private List<File> cpuZones;      // temp files of the CPU zones; null until looked for
    private final BinderDump.Buf buf = new BinderDump.Buf();
    private boolean batteryBinder = true;

    /** {thermal_status, battery_temp_dC, battery_pct, cpu_temp_dC}. */
    int[] read() {
        int[] battery = battery();
        return new int[] {thermalStatus(), battery[0], battery[1], cpuTemp()};
    }

    /** S_PHONE 0x8B: >iiii. */
    static void write(DataOutputStream out, int type, int[] v) throws IOException {
        out.writeByte(type);
        for (int i = 0; i < 4; i++) {
            out.writeInt(v[i]);
        }
    }

    int thermalStatus() {
        if (!thermalTried) {
            thermalTried = true;
            try {
                Object binder = Class.forName("android.os.ServiceManager").getMethod("getService", String.class)
                        .invoke(null, "thermalservice");
                Class<?> stub = Class.forName("android.os.IThermalService$Stub");
                thermal = stub.getMethod("asInterface", Class.forName("android.os.IBinder")).invoke(null, binder);
                thermalStatus = thermal.getClass().getMethod("getCurrentThermalStatus"); // Android 10+
            } catch (Throwable t) {
                thermal = null;
                Ln.i("phone health: no thermal status on this Android (" + t.getClass().getSimpleName() + ")");
            }
        }
        if (thermal == null) {
            return UNKNOWN;
        }
        try {
            int s = ((Number) thermalStatus.invoke(thermal)).intValue();
            return s >= 0 && s <= 6 ? s : UNKNOWN;
        } catch (Throwable t) {
            return UNKNOWN;
        }
    }

    /** {temperature dC, level %}. */
    int[] battery() {
        if (batteryBinder) {
            if (BinderDump.dump("battery", new String[0], buf)) {
                int[] v = parseBattery(buf.text());
                if (v[0] != UNKNOWN_TEMP || v[1] != UNKNOWN) {
                    return v;
                }
            }
            batteryBinder = false;
            Ln.i("phone health: no battery dump, reading /sys/class/power_supply/battery");
        }
        long temp = readLong(new File("/sys/class/power_supply/battery/temp"));
        long level = readLong(new File("/sys/class/power_supply/battery/capacity"));
        return new int[] {
            temp > -500 && temp < 1500 && temp != Long.MIN_VALUE ? (int) temp : UNKNOWN_TEMP,
            level >= 0 && level <= 100 ? (int) level : UNKNOWN,
        };
    }

    /**
     * `dumpsys battery` text -> {temperature dC, level %}; the lines are "  level: 80" and "  temperature: 370"
     * (tenths of a degree) on every Android since 5. The first of each counts: Android 14 adds a block of the same
     * names for a second battery on a few phones, after the main one.
     */
    static int[] parseBattery(String text) {
        int temp = UNKNOWN_TEMP;
        int level = UNKNOWN;
        if (text != null) {
            for (String raw : text.split("\n")) {
                String line = raw.trim();
                if (level == UNKNOWN && line.startsWith("level:")) {
                    long v = parseLong(line.substring(6).trim());
                    if (v >= 0 && v <= 100) {
                        level = (int) v;
                    }
                } else if (temp == UNKNOWN_TEMP && line.startsWith("temperature:")) {
                    long v = parseLong(line.substring(12).trim());
                    if (v > -500 && v < 1500 && v != Long.MIN_VALUE) {
                        temp = (int) v;
                    }
                }
            }
        }
        return new int[] {temp, level};
    }

    int cpuTemp() {
        if (cpuZones == null) {
            cpuZones = new ArrayList<File>();
            File[] zones = new File("/sys/class/thermal").listFiles();
            List<String> types = new ArrayList<String>();
            if (zones != null) {
                for (File z : zones) {
                    if (!z.getName().startsWith("thermal_zone")) {
                        continue;
                    }
                    String type = readText(new File(z, "type"));
                    if (type != null && isCpuZone(type) && readLong(new File(z, "temp")) != Long.MIN_VALUE) {
                        cpuZones.add(new File(z, "temp"));
                        types.add(type.trim());
                    }
                }
            }
            Ln.i("phone health: CPU temperature from " + (cpuZones.isEmpty() ? "nowhere (no readable CPU thermal zone)"
                    : types.toString()));
        }
        int best = UNKNOWN_TEMP;
        for (File f : cpuZones) {
            int dc = toDeciCelsius(readLong(f));
            if (dc != UNKNOWN_TEMP && dc > best) {
                best = dc;
            }
        }
        return best;
    }

    /** A thermal zone type that measures a CPU: "cpu-0-0-usr", "mtktscpu", "cpu_big0", "cpuss-0" (not "gpu", "battery"). */
    static boolean isCpuZone(String type) {
        String t = type.trim().toLowerCase(Locale.ROOT);
        return t.contains("cpu") && !t.contains("gpu");
    }

    /**
     * A thermal zone reading in tenths of a degree C: millidegrees (45000, the kernel's unit) on nearly every phone;
     * a few drivers give degrees (45) or tenths (450). Outside 0..150 C: unknown.
     */
    static int toDeciCelsius(long v) {
        if (v == Long.MIN_VALUE || v <= 0) {
            return UNKNOWN_TEMP;
        }
        long dc;
        if (v >= 1000) {
            dc = Math.round(v / 100.0);
        } else if (v >= 150) {
            dc = v;
        } else {
            dc = v * 10;
        }
        return dc > 0 && dc <= 1500 ? (int) dc : UNKNOWN_TEMP;
    }

    private static long parseLong(String s) {
        try {
            int end = 0;
            while (end < s.length() && (Character.isDigit(s.charAt(end)) || (end == 0 && s.charAt(0) == '-'))) {
                end++;
            }
            return Long.parseLong(s.substring(0, end));
        } catch (RuntimeException e) {
            return Long.MIN_VALUE;
        }
    }

    private static String readText(File f) {
        FileInputStream in = null;
        try {
            in = new FileInputStream(f);
            byte[] b = new byte[128];
            int n = in.read(b);
            return n > 0 ? new String(b, 0, n, "UTF-8") : null;
        } catch (Throwable t) {
            return null;
        } finally {
            if (in != null) {
                try {
                    in.close();
                } catch (IOException ignored) {
                    // read-only
                }
            }
        }
    }

    private static long readLong(File f) {
        String s = readText(f);
        return s == null ? Long.MIN_VALUE : parseLong(s.trim());
    }
}

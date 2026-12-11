package com.phonekey.server;

import android.os.IBinder;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.lang.reflect.Method;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Reads the logical size and rotation of display 0.
 *
 * Primary path: the hidden IDisplayManager binder (same approach as scrcpy).
 * Fallback: parse `dumpsys display`.
 */
final class DisplayInfoReader {

    static final class Info {
        final int width;
        final int height;
        final int rotation;

        Info(int width, int height, int rotation) {
            this.width = width;
            this.height = height;
            this.rotation = rotation;
        }

        boolean sameAs(Info o) {
            return o != null && o.width == width && o.height == height && o.rotation == rotation;
        }

        @Override
        public String toString() {
            return width + "x" + height + " rotation=" + rotation;
        }
    }

    private static final Pattern REAL_SIZE = Pattern.compile("real (\\d+) x (\\d+)");
    private static final Pattern ROTATION = Pattern.compile("rotation (\\d+)");

    private Object displayManager;
    private Method getDisplayInfo;
    private boolean useDumpsys;

    DisplayInfoReader() {
        try {
            Class<?> sm = Class.forName("android.os.ServiceManager");
            IBinder binder = (IBinder) sm.getMethod("getService", String.class).invoke(null, "display");
            Class<?> stub = Class.forName("android.hardware.display.IDisplayManager$Stub");
            displayManager = stub.getMethod("asInterface", IBinder.class).invoke(null, binder);
            getDisplayInfo = displayManager.getClass().getMethod("getDisplayInfo", int.class);
        } catch (Throwable t) {
            Ln.e("IDisplayManager unavailable, using dumpsys fallback", t);
            useDumpsys = true;
        }
    }

    /**
     * v28: the display cutout's safe insets {left, top, right, bottom} in the current rotation (DisplayInfo.displayCutout,
     * Android 9+), for the HUD; null when Android does not tell (the caller assumes the tester's phone's 94 px).
     */
    int[] safeInsets() {
        if (useDumpsys) {
            return null;
        }
        try {
            Object info = getDisplayInfo.invoke(displayManager, 0);
            Object cutout = info.getClass().getField("displayCutout").get(info);
            if (cutout == null) {
                return new int[4]; // no cutout
            }
            Class<?> c = cutout.getClass();
            return new int[] {
                (Integer) c.getMethod("getSafeInsetLeft").invoke(cutout),
                (Integer) c.getMethod("getSafeInsetTop").invoke(cutout),
                (Integer) c.getMethod("getSafeInsetRight").invoke(cutout),
                (Integer) c.getMethod("getSafeInsetBottom").invoke(cutout),
            };
        } catch (Throwable t) {
            return null;
        }
    }

    Info read() {
        if (!useDumpsys) {
            try {
                Object info = getDisplayInfo.invoke(displayManager, 0);
                if (info != null) {
                    Class<?> c = info.getClass();
                    int w = c.getField("logicalWidth").getInt(info);
                    int h = c.getField("logicalHeight").getInt(info);
                    int r = c.getField("rotation").getInt(info);
                    if (w > 0 && h > 0) {
                        return new Info(w, h, r);
                    }
                }
            } catch (Throwable t) {
                Ln.e("getDisplayInfo failed, using dumpsys fallback", t);
                useDumpsys = true;
            }
        }
        return readDumpsys();
    }

    private static Info readDumpsys() {
        Process p = null;
        try {
            p = Runtime.getRuntime().exec(new String[] {"dumpsys", "display"});
            BufferedReader in = new BufferedReader(new InputStreamReader(p.getInputStream(), "UTF-8"));
            String line;
            Info found = null;
            while ((line = in.readLine()) != null) {
                if (found == null && line.contains("mOverrideDisplayInfo=DisplayInfo{") && line.contains("displayId 0,")) {
                    Matcher size = REAL_SIZE.matcher(line);
                    Matcher rot = ROTATION.matcher(line);
                    if (size.find()) {
                        int r = rot.find() ? Integer.parseInt(rot.group(1)) : 0;
                        found = new Info(Integer.parseInt(size.group(1)), Integer.parseInt(size.group(2)), r);
                    }
                }
            }
            in.close();
            return found;
        } catch (Throwable t) {
            Ln.e("dumpsys display failed", t);
            return null;
        } finally {
            if (p != null) {
                p.destroy();
            }
        }
    }
}

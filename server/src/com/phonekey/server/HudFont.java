package com.phonekey.server;

import android.graphics.Typeface;

import java.io.File;
import java.lang.reflect.Field;
import java.lang.reflect.Method;

/**
 * A font for the phone HUD inside app_process. Apps get the system fonts from the zygote, which preloads them; a
 * process started with app_process does not, and on Android 12+ (lazy typeface initialization) Typeface.DEFAULT,
 * SANS_SERIF etc. are null there (tester's Redmi, Android 14, 2026-11-28: Typeface.create(SANS_SERIF, BOLD) threw a
 * NullPointerException). Tried in order: the static default after loading the preinstalled font map the way the
 * zygote does (hidden API, by reflection), then a font file read directly. Every step is guarded; null = no font.
 */
final class HudFont {
    private HudFont() {
    }

    /** Where the font came from, for the log. */
    static String source = "none";

    private static final String[] FILES = {
        "/system/fonts/Roboto-Regular.ttf",
        "/system/fonts/RobotoStatic-Regular.ttf",
        "/system/fonts/MiSansVF.ttf",
        "/system/fonts/DroidSans.ttf",
        "/system/fonts/NotoSans-Regular.ttf",
    };

    static Typeface load() {
        Typeface tf = staticDefault();
        if (tf == null) {
            try {
                Method m = Typeface.class.getDeclaredMethod("loadPreinstalledSystemFontMap");
                m.setAccessible(true);
                m.invoke(null);
            } catch (Throwable ignored) {
                // older Android (fonts already loaded statically) or a vendor build without it
            }
            tf = staticDefault();
            if (tf != null) {
                source = "system font map";
            }
        } else {
            source = "system default";
        }
        if (tf == null) {
            for (String path : FILES) {
                try {
                    if (new File(path).canRead()) {
                        tf = Typeface.createFromFile(path);
                        if (tf != null) {
                            source = path;
                            break;
                        }
                    }
                } catch (Throwable ignored) {
                    // try the next file
                }
            }
        }
        return tf;
    }

    /** Typeface.DEFAULT_BOLD, else DEFAULT, read at run time (they may be null, see the class comment). */
    private static Typeface staticDefault() {
        for (String name : new String[] {"DEFAULT_BOLD", "DEFAULT", "SANS_SERIF"}) {
            try {
                Field f = Typeface.class.getField(name);
                Object v = f.get(null);
                if (v instanceof Typeface) {
                    return (Typeface) v;
                }
            } catch (Throwable ignored) {
                // next
            }
        }
        return null;
    }
}

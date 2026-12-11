package android.app;

/**
 * Desktop test stand-in (never part of the server jar): ActivityManagerNative.getDefault() of Android 7 and older.
 */
public final class ActivityManagerNative {
    /** What getDefault() returns; null: no manager. */
    public static Object service;
    /** How often getDefault() was asked. */
    public static int lookups;

    private ActivityManagerNative() {
    }

    public static Object getDefault() {
        lookups++;
        return service;
    }
}

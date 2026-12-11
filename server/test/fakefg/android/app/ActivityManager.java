package android.app;

/**
 * Desktop test stand-in (never part of the server jar): ActivityManager.getService() of Android 8 and later.
 */
public final class ActivityManager {
    /** What getService() returns; null: no manager. */
    public static Object service;
    /** How often getService() was asked. */
    public static int lookups;

    private ActivityManager() {
    }

    public static Object getService() {
        lookups++;
        return service;
    }
}

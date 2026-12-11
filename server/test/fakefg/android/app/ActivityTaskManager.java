package android.app;

/**
 * Desktop test stand-in (never part of the server jar): ActivityTaskManager.getService() of Android 10 and later.
 */
public final class ActivityTaskManager {
    /** What getService() returns; null: no manager, the way a phone without one answers. */
    public static Object service;
    /** How often getService() was asked. */
    public static int lookups;

    private ActivityTaskManager() {
    }

    public static Object getService() {
        lookups++;
        return service;
    }
}

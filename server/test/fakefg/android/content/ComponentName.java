package android.content;

/**
 * Desktop test stand-in (never part of the server jar): the part of ComponentName that ForegroundApp uses.
 */
public final class ComponentName {
    private final String pkg;
    private final String cls;

    public ComponentName(String pkg, String cls) {
        this.pkg = pkg;
        this.cls = cls;
    }

    public String getPackageName() {
        return pkg;
    }

    public String getClassName() {
        return cls;
    }
}

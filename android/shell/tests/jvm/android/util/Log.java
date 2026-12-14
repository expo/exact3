package android.util;

public final class Log {
    public static int e(String tag, String message) { return w(tag, message); }
    public static int i(String tag, String message) { return w(tag, message); }
    public static int w(String tag, String message) {
        System.err.println(tag + ": " + message);
        return 0;
    }
}

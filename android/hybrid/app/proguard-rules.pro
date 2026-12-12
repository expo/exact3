-keep class exact.android.ExactApplication {
    public *;
}
-keep interface exact.android.ExactAppHost {
    public *;
}
-keep interface exact.android.AuthFenceWaker {
    public void onAuthFenceWake();
}
-keep class exact.android.ExactFoldBridge {
    public *;
}
-keep class exact.android.ExactActivity {
    public *;
}
-keep class exact.android.Native {
    public static native <methods>;
    public static <methods>;
}
-keep class exact.android.DialogNative {
    public static native <methods>;
    public static <methods>;
}
-keep class exact.android.TextMeasurer {
    public java.lang.Object tier2Shaper;
    public void measure(java.lang.String, float, int, int, boolean, float, boolean, float, float[]);
}
-keep class exact.android.Tier2Shaper {
    public <methods>;
}
-dontwarn androidx.window.extensions.**
-dontwarn android.net.http.**
-dontwarn kotlin.**
-dontwarn org.jetbrains.**
-dontobfuscate
-keep class dev.exact.shell.ExactWorldSurface {
    private static native <methods>;
    private void onNativeStatus(java.lang.String);
    private void onNativeRecord(java.lang.String);
    private void onNativeHapticsAvailable();
    private byte[] onNativeShapeLine(java.lang.String, float, boolean);
    private byte[] onNativeRasterizeGlyph(int, int, float);
}
-keep class dev.exact.shell.ExactWorldGlyphs {
    *;
}
-keep class exact.android.ExactModule
-keep class exact.android.ExactNativeInstance
-keep class exact.android.ExactNativeEvents
-keep class exact.android.app.GeneratedExactModuleEntry {
    public <init>();
}

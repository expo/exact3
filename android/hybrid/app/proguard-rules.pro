-keep class exact.android.ExactActivity {
    public *;
}
-keep class exact.android.Native {
    public static native <methods>;
    public static <methods>;
}
-keep class exact.android.TextMeasurer {
    public void measure(java.lang.String, float, int, float, boolean, float, float[]);
}
-dontwarn kotlin.**
-dontwarn org.jetbrains.**
-dontobfuscate

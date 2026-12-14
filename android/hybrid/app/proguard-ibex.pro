# Opt-in R8 keep rules for APKs that ship precompiled assets/app.ibc (`--features ibex-carrier`, P9).
-keep class exact.android.IbexNative {
    public static native <methods>;
    public static <methods>;
}

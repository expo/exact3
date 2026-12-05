package dev.exact.core;

/**
 * Native JNI declarations matching {@code android/session/src/jni.rs} ({@code dev.exact.core.ExactJni}).
 */
public final class ExactJni {
    private ExactJni() {}

    public static native long ibexCarrierCreate(long appHandle, byte[] ibcBytes);

    public static native byte[] ibexCarrierCall(long handle, String source, byte[] argsBytes);

    public static native void ibexCarrierDestroy(long handle);
}

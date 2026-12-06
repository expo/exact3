package dev.exact.core;

/**
 * Native JNI declarations matching {@code android/session/src/jni.rs} ({@code dev.exact.core.ExactJni}).
 */
public final class ExactJni {
    private ExactJni() {}

    public static native long ibexCarrierCreate(long appHandle, byte[] ibcBytes);

    public static native byte[] ibexCarrierCall(long handle, String source, byte[] argsBytes);

    public static native void ibexCarrierDestroy(long handle);

    public static native long gestureSessionCreate(double scaledTouchSlop);

    public static native void gestureSessionDestroy(long handle);

    public static native int gestureRegisterDsl(long handle, long nodeId, String dsl);

    public static native int gestureScrollArbitration(long handle, int gestureId, int scrollerAxes);

    public static native int gestureStepPointer(
            long handle,
            int pointerId,
            int phase,
            double x,
            double y,
            double timeS,
            double leadingEdge,
            double trailingEdge,
            long[] hitNodes);

    public static native int gestureAdvance(long handle, double nowS);

    public static native double gestureNextDeadline(long handle);

    public static native void gestureDetachNode(long handle, long nodeId);

    public static native boolean gestureSampleTransform(
            long handle, long nodeId, double nowS, double[] out5);

    public static native boolean gestureHandoffBounds(long handle, long nodeId, double[] out2);

    public static native int[] gestureTakeHaptics(long handle);
}

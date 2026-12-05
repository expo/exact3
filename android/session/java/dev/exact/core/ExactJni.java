package dev.exact.core;

import java.nio.ByteBuffer;

/**
 * Core Android JNI boundary onto {@code engine/core} (LLP 1172.017 E9, LLP 1210.000 D4).
 *
 * <p>Declares the exact 8 native entry points exported by {@code exact-android-session}
 * and verified by {@code exact-android-tool}. Zero Kotlin runtime and zero mutable statics (P12).
 */
public final class ExactJni {
    public static final byte INPUT_PRESS = 0;
    public static final byte INPUT_BACK = 1;

    private ExactJni() {}

    public static native long appCreate(byte[] planBytes, String filesDir, String cacheDir);

    public static native void appDestroy(long appHandle);

    public static native long sessionCreate(
            long appHandle,
            long sessionId,
            float width,
            float height,
            float density,
            float fontScale,
            int[] palette,
            Runnable wake);

    public static native void sessionDestroy(long sessionHandle);

    public static native ByteBuffer sessionDrain(long sessionHandle);

    public static native ByteBuffer sessionRevisionRange(
            long sessionHandle, long ticketLow, long ticketHigh, int arrayId);

    public static native long sessionAcknowledge(
            long sessionHandle,
            long ticketLow,
            long ticketHigh,
            long revision,
            int generation,
            long applyMicros,
            boolean ok);

    public static native long sessionPostInput(long sessionHandle, byte[] inputRecord);

    /** Encode a Press input record (kind 0 + little-endian u32 scene node id). */
    public static byte[] encodePress(int nodeId) {
        return new byte[] {
            INPUT_PRESS,
            (byte) (nodeId & 0xff),
            (byte) ((nodeId >>> 8) & 0xff),
            (byte) ((nodeId >>> 16) & 0xff),
            (byte) ((nodeId >>> 24) & 0xff)
        };
    }

    /** Encode a Back input record (kind 1, no payload). */
    public static byte[] encodeBack() {
        return new byte[] {INPUT_BACK};
    }
}

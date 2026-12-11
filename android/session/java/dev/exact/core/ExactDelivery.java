package dev.exact.core;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Session-owned Android shell wrapper for opt-in signed OTA delivery and crash rollback
 * (LLP 1172.014 E1, E3, E4, E5; LLP 1193 D1; P9, P12).
 *
 * <p>Native entry points live exclusively in this class so non-delivery Android apps
 * omit this file and pay zero DEX bytes.
 *
 * <p>Any thread may call an open instance: background threads stage and activate updates
 * while the UI thread marks first pixel, and a crashing thread calls {@link #markCrashMarker}
 * without waiting on either. Close it once, after every other call has returned.
 *
 * <p>An update streams: {@link #stageMetadata} verifies the signed metadata and names the
 * missing blobs, {@link #stageBlobStream} copies each blob's response body into a file under
 * a running byte cap and stages it from that file, and {@link #activate} promotes the release.
 */
public final class ExactDelivery implements AutoCloseable {
    private static final int CHUNK_BYTES = 64 * 1024;

    private static native long nativeOpen(long appHandle, byte[] configJson, long priorOsBootId);

    private static native long nativeOpenBootstrap(
            long appHandle,
            byte[] bootstrapJson,
            String embeddedDir,
            byte[] embeddedAssetsJson,
            long priorOsBootId);

    private static native byte[] nativeStatus(long handle);

    private static native byte[] nativeOpenAsset(long handle, String name);

    private static native long nativeOpenApp(
            long handle, String planAsset, String filesDir, String cacheDir);

    private static native void nativeMarkFirstPixel(long handle, long nowMs);

    private static native void nativeMarkHealthy(long handle, long nowMs);

    private static native void nativeMarkAbnormalExit(long handle, long nowMs);

    private static native void nativeMarkCleanExit(long handle);

    private static native boolean nativeMarkCrashMarker(long handle, long nowMs);

    private static native byte[] nativeReportUnhealthy(long handle, String reason, long nowMs);

    private static native void nativeSuspend(long handle);

    private static native void nativeResume(long handle);

    private static native void nativeAbandon(long handle);

    private static native byte[] nativeStageMetadata(
            long handle, byte[] metadataJson, long nowSecs);

    private static native void nativeStageBlobFile(
            long handle, long sequence, String manifestSha256, String digestSha256, String path);

    private static native void nativeActivate(long handle, long sequence, String manifestSha256);

    private static native void nativeApplyUpdate(long handle, byte[] bundleJson, long nowSecs);

    private static native void nativeDestroy(long handle);

    private final AtomicLong handle;

    public ExactDelivery(long appHandle, byte[] configJson) {
        this(appHandle, configJson, 0L);
    }

    public ExactDelivery(long appHandle, byte[] configJson, long priorOsBootId) {
        this.handle = new AtomicLong(nativeOpen(appHandle, configJson, priorOsBootId));
    }

    private ExactDelivery(long handle) {
        this.handle = new AtomicLong(handle);
    }

    public static ExactDelivery fromBootstrap(
            long appHandle,
            byte[] bootstrapJson,
            String embeddedDir,
            byte[] embeddedAssetsJson,
            long priorOsBootId) {
        return new ExactDelivery(
                nativeOpenBootstrap(
                        appHandle, bootstrapJson, embeddedDir, embeddedAssetsJson, priorOsBootId));
    }

    public byte[] statusJson() {
        return nativeStatus(requireOpen());
    }

    public byte[] openAsset(String name) {
        return nativeOpenAsset(requireOpen(), name);
    }

    public long openApp(String planAsset, String filesDir, String cacheDir) {
        return nativeOpenApp(requireOpen(), planAsset, filesDir, cacheDir);
    }

    public void markFirstPixel(long nowMs) {
        nativeMarkFirstPixel(requireOpen(), nowMs);
    }

    public void markHealthy(long nowMs) {
        nativeMarkHealthy(requireOpen(), nowMs);
    }

    public void markAbnormalExit(long nowMs) {
        nativeMarkAbnormalExit(requireOpen(), nowMs);
    }

    public void markCleanExit() {
        nativeMarkCleanExit(requireOpen());
    }

    public boolean markCrashMarker(long nowMs) {
        return nativeMarkCrashMarker(requireOpen(), nowMs);
    }

    public byte[] reportUnhealthy(String reason, long nowMs) {
        return nativeReportUnhealthy(requireOpen(), reason, nowMs);
    }

    public void suspend() {
        nativeSuspend(requireOpen());
    }

    public void resume() {
        nativeResume(requireOpen());
    }

    public void abandon() {
        nativeAbandon(requireOpen());
    }

    public byte[] stageMetadata(byte[] metadataJson, long nowSecs) {
        return nativeStageMetadata(requireOpen(), metadataJson, nowSecs);
    }

    /** Stages one missing blob from a downloaded file, verifying its signed length and digest. */
    public void stageBlobFile(
            long sequence, String manifestSha256, String digestSha256, File downloaded) {
        nativeStageBlobFile(
                requireOpen(), sequence, manifestSha256, digestSha256, downloaded.getPath());
    }

    /**
     * Copies {@code body} into a temporary file under {@code directory}, refusing it as soon as
     * it passes {@code declaredBytes}, stages it with {@link #stageBlobFile}, and deletes the file.
     * At most one chunk of the body is held in memory.
     */
    public void stageBlobStream(
            long sequence,
            String manifestSha256,
            String digestSha256,
            long declaredBytes,
            InputStream body,
            File directory)
            throws IOException {
        File download = File.createTempFile("exact-blob-", ".part", directory);
        try {
            copyBoundedBlob(digestSha256, declaredBytes, body, new FileOutputStream(download));
            stageBlobFile(sequence, manifestSha256, digestSha256, download);
        } finally {
            // A file that cannot be deleted stays in the caller's cache directory.
            download.delete();
        }
    }

    /**
     * Copy {@code body} into {@code sink} using try-with-resources so any {@link IOException}
     * raised by {@code sink.close()} is attached as suppressed rather than masking the primary
     * read or oversize {@link IOException}.
     */
    static void copyBoundedBlob(
            String digestSha256, long declaredBytes, InputStream body, OutputStream sink)
            throws IOException {
        try (OutputStream out = sink) {
            byte[] chunk = new byte[CHUNK_BYTES];
            long total = 0;
            for (int read = body.read(chunk); read != -1; read = body.read(chunk)) {
                total += read;
                if (total > declaredBytes) {
                    throw new IOException(
                            "blob " + digestSha256 + " exceeds its signed " + declaredBytes
                                    + " bytes");
                }
                out.write(chunk, 0, read);
            }
        }
    }

    /** Activates against the device clock, which the native side reads after verification. */
    public void activate(long sequence, String manifestSha256) {
        nativeActivate(requireOpen(), sequence, manifestSha256);
    }

    public void applyUpdate(byte[] bundleJson, long nowSecs) {
        nativeApplyUpdate(requireOpen(), bundleJson, nowSecs);
    }

    private long requireOpen() {
        long raw = handle.get();
        if (raw == 0L) {
            throw new IllegalStateException("ExactDelivery is closed");
        }
        return raw;
    }

    static boolean claimClose(AtomicLong slot) {
        return slot.getAndSet(0L) != 0L;
    }

    @Override
    public void close() {
        long raw = handle.getAndSet(0L);
        if (raw != 0L) {
            nativeDestroy(raw);
        }
    }
}

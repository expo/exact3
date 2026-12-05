package dev.exact.core;

/**
 * Session-owned Android shell wrapper for the opt-in {@code ibex3} app carrier (LLP 1208 S1).
 * The native handle runs {@code ibex3} on a dedicated off-UI-thread Rust worker ({@code AndroidIbexWorker});
 * calls on this wrapper stay pinned to its creating thread matching {@code ExactJni} handle rules.
 */
public final class ExactIbexCarrier implements AutoCloseable {
    private long handle;

    public ExactIbexCarrier(long appHandle, byte[] ibcBytes) {
        this.handle = ExactJni.ibexCarrierCreate(appHandle, ibcBytes);
    }

    public byte[] call(String source, byte[] argsBytes) {
        if (handle == 0L) {
            throw new IllegalStateException("ExactIbexCarrier is closed");
        }
        return ExactJni.ibexCarrierCall(handle, source, argsBytes);
    }

    @Override
    public void close() {
        long raw = handle;
        handle = 0L;
        if (raw != 0L) {
            ExactJni.ibexCarrierDestroy(raw);
        }
    }
}

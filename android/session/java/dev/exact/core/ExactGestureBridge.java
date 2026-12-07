package dev.exact.core;

/**
 * Pure Java 8 session-scoped Android hybrid gesture bridge helpers (LLP 1215.002 D2, P9, P12).
 *
 * <p>Negotiates with Android {@code ViewParent.requestDisallowInterceptTouchEvent}, computes
 * RTL-aware system-gesture edge distances, and maps Rust {@code HapticCue} wire codes to
 * zero-permission Android {@code HapticFeedbackConstants} with zero mutable static state.
 */
public final class ExactGestureBridge implements AutoCloseable {
    /** Bitmask matching {@code android/session/src/gestures.rs} {@code SCROLL_ALLOW_SIMULTANEOUS}. */
    public static final int SCROLL_ALLOW_SIMULTANEOUS = 1 << 0;
    /** Bitmask matching {@code SCROLL_REQUIRE_FAILURE}. */
    public static final int SCROLL_REQUIRE_FAILURE = 1 << 1;
    /** Bitmask matching {@code SCROLL_BLOCK_INTERCEPT}. */
    public static final int SCROLL_BLOCK_INTERCEPT = 1 << 2;

    /** Android {@code HapticFeedbackConstants.CLOCK_TICK} (zero permissions). */
    public static final int HAPTIC_CLOCK_TICK = 4;
    /** Android {@code HapticFeedbackConstants.KEYBOARD_TAP} (zero permissions). */
    public static final int HAPTIC_KEYBOARD_TAP = 3;
    /** Android {@code HapticFeedbackConstants.CONTEXT_CLICK} (zero permissions). */
    public static final int HAPTIC_CONTEXT_CLICK = 6;
    /** Android {@code HapticFeedbackConstants.CONFIRM} (API 30+, zero permissions). */
    public static final int HAPTIC_CONFIRM = 16;

    private final double scaledTouchSlopPx;
    private long nativeHandle;
    private boolean closed;

    public ExactGestureBridge(double scaledTouchSlopPx) {
        this(scaledTouchSlopPx, 0L);
    }

    private ExactGestureBridge(double scaledTouchSlopPx, long nativeHandle) {
        this.scaledTouchSlopPx =
                Double.isFinite(scaledTouchSlopPx) && scaledTouchSlopPx > 0.0
                        ? scaledTouchSlopPx
                        : 4.0;
        this.nativeHandle = nativeHandle;
        this.closed = false;
    }

    /**
     * Opens a session-scoped native Rust {@code AndroidGestureSession} backed by {@link ExactJni}.
     */
    public static ExactGestureBridge openNative(double scaledTouchSlopPx) {
        double slop =
                Double.isFinite(scaledTouchSlopPx) && scaledTouchSlopPx > 0.0
                        ? scaledTouchSlopPx
                        : 4.0;
        return new ExactGestureBridge(slop, ExactJni.gestureSessionCreate(slop));
    }

    public double scaledTouchSlopPx() {
        return scaledTouchSlopPx;
    }

    public boolean isClosed() {
        return closed;
    }

    public int registerDsl(long nodeId, String dsl) {
        long handle = requireOpenHandle();
        return ExactJni.gestureRegisterDsl(handle, nodeId, dsl);
    }

    public int scrollArbitration(int gestureId, int scrollerAxes) {
        long handle = requireOpenHandle();
        return ExactJni.gestureScrollArbitration(handle, gestureId, scrollerAxes);
    }

    public int stepPointer(
            int pointerId,
            int phase,
            double x,
            double y,
            double timeS,
            double leadingEdge,
            double trailingEdge,
            long[] hitNodes) {
        long handle = requireOpenHandle();
        return ExactJni.gestureStepPointer(
                handle, pointerId, phase, x, y, timeS, leadingEdge, trailingEdge, hitNodes);
    }

    public int advance(double nowS) {
        long handle = requireOpenHandle();
        return ExactJni.gestureAdvance(handle, nowS);
    }

    public double nextDeadline() {
        long handle = requireOpenHandle();
        return ExactJni.gestureNextDeadline(handle);
    }

    public void detachNode(long nodeId) {
        long handle = requireOpenHandle();
        ExactJni.gestureDetachNode(handle, nodeId);
    }

    public boolean sampleTransform(long nodeId, double nowS, double[] out6) {
        long handle = requireOpenHandle();
        return ExactJni.gestureSampleTransform(handle, nodeId, nowS, out6);
    }

    public boolean handoffBounds(long nodeId, double[] out2) {
        long handle = requireOpenHandle();
        return ExactJni.gestureHandoffBounds(handle, nodeId, out2);
    }

    public int[] takeHaptics() {
        long handle = requireOpenHandle();
        return ExactJni.gestureTakeHaptics(handle);
    }

    public String[] takeCommits() {
        long handle = requireOpenHandle();
        return ExactJni.gestureTakeCommits(handle);
    }

    public boolean observeStyle(long nodeId, int propCode, double x, double y, double nowS) {
        long handle = requireOpenHandle();
        return ExactJni.gestureObserveStyle(handle, nodeId, propCode, x, y, nowS);
    }

    private long requireOpenHandle() {
        if (closed || nativeHandle == 0L) {
            throw new IllegalStateException("gesture bridge is closed or detached from JNI");
        }
        return nativeHandle;
    }

    /**
     * Returns {@code true} when the Rust {@code ScrollDecision} bitmask instructs the Android
     * view to call {@code getParent().requestDisallowInterceptTouchEvent(true)}.
     */
    public static boolean shouldDisallowParentIntercept(int scrollDecisionMask) {
        return (scrollDecisionMask & SCROLL_BLOCK_INTERCEPT) != 0;
    }

    /**
     * Computes {@code [leadingEdgePx, trailingEdgePx]} from viewport coordinates, accounting
     * for RTL layout direction and Android system-gesture edge insets.
     */
    public static double[] edgeDistances(double xPx, double viewportWidthPx, boolean isRtl) {
        double left = Double.isFinite(xPx) ? Math.max(0.0, xPx) : Double.POSITIVE_INFINITY;
        double right =
                Double.isFinite(xPx) && Double.isFinite(viewportWidthPx) && viewportWidthPx > 0.0
                        ? Math.max(0.0, viewportWidthPx - xPx)
                        : Double.POSITIVE_INFINITY;
        return isRtl ? new double[] {right, left} : new double[] {left, right};
    }

    /**
     * Maps a Rust {@code HapticKind} wire code ({@code 0=Selection, 1=Light, 2=Medium, 3=Commit})
     * to a zero-permission Android {@code HapticFeedbackConstants} value.
     */
    public static int hapticFeedbackConstant(int wireKind) {
        switch (wireKind) {
            case 0:
                return HAPTIC_CLOCK_TICK;
            case 1:
                return HAPTIC_KEYBOARD_TAP;
            case 2:
                return HAPTIC_CONTEXT_CLICK;
            default:
                return HAPTIC_CONFIRM;
        }
    }

    @Override
    public void close() {
        if (closed) {
            return;
        }
        closed = true;
        long handle = nativeHandle;
        nativeHandle = 0L;
        if (handle != 0L) {
            ExactJni.gestureSessionDestroy(handle);
        }
    }
}

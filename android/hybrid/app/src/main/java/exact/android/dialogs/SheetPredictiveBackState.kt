package exact.android

/**
 * Pure per-dialog state machine for bottom-sheet / centered-modal Predictive Back previews,
 * self-contained inside the opt-in dialog host so dialog-only APKs never link route-stack code (`P9`).
 */
internal class SheetPredictiveBackState {
    internal enum class Phase {
        IDLE,
        SCRUBBING,
        SETTLING_CANCEL,
        COMMITTING,
    }

    var phase: Phase = Phase.IDLE
        private set
    var progress: Float = 0f
        private set
    var swipeEdge: Int = 0
        private set
    var commitToken: Long = 0L
        private set

    private var cancelStartProgress: Float = 0f
    private var cancelStartMs: Long = 0L
    private var reducedMotion: Boolean = false
    private var swipeActive: Boolean = false
    private var swipeInvalidated: Boolean = false

    val isActive: Boolean
        get() = phase != Phase.IDLE

    fun onStarted(swipeEdge: Int, reducedMotion: Boolean, dismissable: Boolean): Boolean {
        if (phase == Phase.COMMITTING) {
            swipeActive = false
            swipeInvalidated = true
            return false
        }
        if (!dismissable) {
            // A swipe begun while `closedby="none"` must not commit if dismissability turns on
            // mid-gesture before the user releases.
            swipeActive = false
            swipeInvalidated = true
            resetPreviewOnly()
            this.reducedMotion = reducedMotion
            return false
        }
        swipeInvalidated = false
        // Track active gesture even under reduced motion so mid-swipe `closedby` revocations
        // (`any -> none -> any`) still fence the release.
        swipeActive = true
        if (reducedMotion) {
            resetPreviewOnly()
            this.reducedMotion = true
            return false
        }
        this.reducedMotion = false
        this.swipeEdge = swipeEdge
        this.progress = 0f
        this.phase = Phase.SCRUBBING
        return true
    }

    fun onProgressed(progress: Float, swipeEdge: Int): Boolean {
        if (phase != Phase.SCRUBBING) return false
        this.progress = if (progress.isFinite()) progress.coerceIn(0f, 1f) else 0f
        this.swipeEdge = swipeEdge
        return true
    }

    fun onCancelled(nowMs: Long): Boolean {
        swipeActive = false
        swipeInvalidated = false
        if (phase == Phase.COMMITTING) return false
        if (phase != Phase.SCRUBBING) {
            resetPreviewOnly()
            return false
        }
        if (reducedMotion || progress <= 0.001f) {
            resetPreviewOnly()
            return false
        }
        cancelStartProgress = progress
        cancelStartMs = nowMs
        phase = Phase.SETTLING_CANCEL
        return true
    }

    fun stepCancel(nowMs: Long): Boolean {
        if (phase != Phase.SETTLING_CANCEL) return false
        val elapsed = (nowMs - cancelStartMs).coerceAtLeast(0L)
        if (elapsed >= ExactDialogHost.SHEET_CANCEL_SETTLE_MS) {
            resetPreviewOnly()
            return false
        }
        val frac = (elapsed.toFloat() / ExactDialogHost.SHEET_CANCEL_SETTLE_MS.toFloat()).coerceIn(0f, 1f)
        val inv = 1f - frac
        val eased = 1f - inv * inv * inv
        progress = (cancelStartProgress * (1f - eased)).coerceAtLeast(0f)
        return true
    }

    /** Invalidate an active swipe when dismissability is revoked or another dialog stacks above. */
    fun invalidateActiveSwipe() {
        if (phase == Phase.SCRUBBING || swipeActive) {
            swipeInvalidated = true
            swipeActive = false
        }
        resetPreviewOnly()
    }

    fun onInvoked(): Long {
        if (swipeInvalidated || phase == Phase.COMMITTING) {
            swipeActive = false
            swipeInvalidated = false
            if (phase != Phase.COMMITTING) resetPreviewOnly()
            return 0L
        }
        swipeActive = false
        commitToken++
        if (phase != Phase.SCRUBBING) {
            progress = 0f
            cancelStartProgress = 0f
            cancelStartMs = 0L
        }
        phase = Phase.COMMITTING
        return commitToken
    }

    fun onCommitTimeout(token: Long): Boolean {
        if (token <= 0L || token != commitToken || phase != Phase.COMMITTING) return false
        resetPreviewOnly()
        return true
    }

    fun onDismissRefused(token: Long, nowMs: Long): Boolean {
        if (token <= 0L || token != commitToken || phase != Phase.COMMITTING) return false
        if (reducedMotion || progress <= 0.001f) {
            resetPreviewOnly()
            return false
        }
        cancelStartProgress = progress
        cancelStartMs = nowMs
        phase = Phase.SETTLING_CANCEL
        return true
    }

    fun resetImmediate() {
        swipeActive = false
        swipeInvalidated = false
        resetPreviewOnly()
    }

    private fun resetPreviewOnly() {
        phase = Phase.IDLE
        progress = 0f
        cancelStartProgress = 0f
        cancelStartMs = 0L
    }
}

@file:Suppress("UNUSED_PARAMETER")

package exact.android

import android.graphics.Canvas
import android.window.OnBackInvokedCallback

/**
 * Zero-cost Predictive Back stub compiled into Android APKs whose plan declares no router (`P9`).
 * Replaced by `predictiveback/ExactPredictiveBack.kt` and `predictiveback/ExactPredictiveBackRenderer.kt`
 * when `has_routes == 1`. Dialog-only apps handle sheet Predictive Back inside `dialogs/ExactDialogHost.kt`.
 */
internal object ExactPredictiveBack {
    const val ENABLED: Boolean = false
    const val EDGE_LEFT: Int = 0
    const val EDGE_RIGHT: Int = 1
    const val UNSET_VISIT: Long = -1L
    const val COMMIT_SAFETY_TIMEOUT_MS: Long = 500L
    const val SURFACE_DARK: Int = 0xFF0F172A.toInt()
    const val SURFACE_LIGHT: Int = 0xFFF8FAFC.toInt()

    internal enum class Phase {
        IDLE,
        SCRUBBING,
        SETTLING_CANCEL,
        COMMITTING,
        SETTLING_COMMIT,
    }

    internal class StackFrame(
        val outgoingTxPx: Float = 0f,
        val outgoingTyPx: Float = 0f,
        val outgoingScale: Float = 1f,
        val pivotXPx: Float = 0f,
        val pivotYPx: Float = 0f,
        val cornerRadiusPx: Float = 0f,
        val scrimAlpha: Float = 0f,
        val borderAlpha: Float = 0f,
        val incomingTxPx: Float = 0f,
        val incomingScale: Float = 1f,
    )

    fun isReducedMotion(): Boolean = false

    fun absOriginPx(
        scene: SceneState,
        nodeId: Int,
        density: Float,
    ): Long = 0L

    fun unpackOriginX(packed: Long): Float = 0f
    fun unpackOriginY(packed: Long): Float = 0f

    fun isDescendantOrSelf(
        scene: SceneState,
        nodeId: Int,
        ancestorId: Int,
    ): Boolean = false

    fun computeLocalFieldClip(
        scene: SceneState,
        fieldNodeId: Int,
        outgoingRootId: Int,
        fieldLeftPx: Int,
        fieldTopPx: Int,
        fieldWidthPx: Int,
        fieldHeightPx: Int,
        density: Float,
        outClip: IntArray,
        frame: StackFrame? = null,
        outgoingAbsXPx: Float = 0f,
        outgoingAbsYPx: Float = 0f,
    ): Boolean = false
}

internal class PredictiveBackController {
    val phase: ExactPredictiveBack.Phase = ExactPredictiveBack.Phase.IDLE
    val isActive: Boolean = false
    val outgoingNodeId: Int = 0
    val lastInvokedExpectedVisit: Long = ExactPredictiveBack.UNSET_VISIT
    val swipeEdge: Int = ExactPredictiveBack.EDGE_LEFT
    val commitExitProgress: Float = 0f

    fun isIncomingNode(nodeId: Int): Boolean = false
    fun isBypassCacheNode(nodeId: Int): Boolean = false
    fun anyIncomingMatches(predicate: (Int) -> Boolean): Boolean = false

    fun onStarted(
        scene: SceneState,
        swipeEdge: Int,
        touchYPx: Float,
        reducedMotion: Boolean,
        hasOpenDialog: Boolean,
        renderConflict: Boolean = false,
    ): Boolean = false

    fun suppressVisualPreviewKeepSwipe() {}

    fun onProgressed(
        progress: Float,
        swipeEdge: Int,
        touchYPx: Float,
    ): Boolean = false

    fun onCancelled(nowMs: Long): Boolean = false
    fun stepAnimation(nowMs: Long): Boolean = false
    fun onInvoked(): Long = -1L

    fun onSceneUpdated(
        scene: SceneState,
        hasOpenDialog: Boolean,
        nowMs: Long = 0L,
        videoAncestorCheck: ((Int) -> Boolean)? = null,
    ): Boolean = false

    fun onCommitSettled(
        token: Long,
        scene: SceneState,
        hasOpenDialog: Boolean,
        nowMs: Long,
        videoAncestorCheck: ((Int) -> Boolean)? = null,
    ): Boolean = false

    fun onCallbackUnregistered() {}

    fun currentFrame(
        containerWidthPx: Float,
        containerHeightPx: Float,
        density: Float,
    ): ExactPredictiveBack.StackFrame? = null

    fun onCommitTimeout(token: Long): Boolean = false
    fun resetImmediate(clearGestureFence: Boolean = false) {}
}

internal class ExactPredictiveBackRenderer(
    density: Float,
    onStep: () -> Unit,
) {
    val stepRunnable: Runnable = Runnable {}

    fun drawIncomingPreview(
        canvas: Canvas,
        scene: SceneState,
        node: SceneNode,
        isDarkMode: Boolean,
        xPx: Float,
        yPx: Float,
        wPx: Float,
        hPx: Float,
        colClipWPx: Float,
        viewHeightPx: Float,
        density: Float,
        gt: GestureController.TransformState?,
        pbFrame: ExactPredictiveBack.StackFrame,
        drawBody: (Canvas) -> Unit,
    ) {}

    fun drawOutgoingPreview(
        canvas: Canvas,
        scene: SceneState,
        node: SceneNode,
        isDarkMode: Boolean,
        xPx: Float,
        yPx: Float,
        wPx: Float,
        hPx: Float,
        colClipWPx: Float,
        viewHeightPx: Float,
        pbFrame: ExactPredictiveBack.StackFrame,
        hasVideoDescendant: Boolean,
        drawBody: (Canvas) -> Unit,
    ) {}

    fun drawCommitExitOverlay(
        canvas: Canvas,
        density: Float,
        pb: PredictiveBackController,
    ) {}

    fun discardExitSnapshot() {}
}

internal object Api34PredictiveBack {
    fun create(
        onStarted: (swipeEdge: Int, touchYPx: Float) -> Unit,
        onProgressed: (progress: Float, swipeEdge: Int, touchYPx: Float) -> Unit,
        onCancelled: () -> Unit,
        onInvoked: () -> Unit,
    ): OnBackInvokedCallback = OnBackInvokedCallback { onInvoked() }
}

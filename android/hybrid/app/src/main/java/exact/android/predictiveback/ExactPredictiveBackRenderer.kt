package exact.android

import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.RenderNode
import kotlin.math.ceil
import kotlin.math.roundToInt

/**
 * HWUI rendering helper for interactive Predictive Back route stack previews and post-pop commit
 * exit glide/fade overlays. Compiled only when `has_routes == 1` (`P9`).
 */
internal class ExactPredictiveBackRenderer(
    private val density: Float,
    onStep: () -> Unit,
) {
    private val clipPath = Path()
    private val clipRect = RectF()
    private val scrimPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
    private val surfacePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
    private val borderPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = density
    }
    val stepRunnable = Runnable { onStep() }

    private var exitSnapshot: RenderNode? = null
    private var exitHasSnapshot: Boolean = false
    private var exitAbsX: Float = 0f
    private var exitAbsY: Float = 0f
    private var exitW: Float = 0f
    private var exitH: Float = 0f
    private var exitColClipW: Float = 0f
    private var exitViewH: Float = 0f
    private var exitHasAncestorClip: Boolean = false
    private val exitAncestorClip = FloatArray(4)
    private var exitFrame: ExactPredictiveBack.StackFrame? = null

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
    ) {
        val save = canvas.save()
        canvas.translate(xPx, yPx)
        val clipW = if (colClipWPx > 0f) colClipWPx else wPx
        val clipH = if (colClipWPx > 0f) hPx.coerceAtLeast(viewHeightPx) else hPx
        canvas.clipRect(0f, 0f, clipW, clipH)
        // Fill only the incoming route's own bounds [0, 0, clipW, hPx] before parallax/scale so
        // edges never expose raw window slivers and split columns never overpaint past hPx.
        surfacePaint.color = ExactPredictiveBack.resolveCardSurfaceColor(scene, node.id, isDarkMode)
        canvas.drawRect(0f, 0f, clipW, hPx, surfacePaint)
        val innerSave = canvas.save()
        canvas.translate(pbFrame.incomingTxPx, 0f)
        if (pbFrame.incomingScale != 1f) {
            canvas.scale(pbFrame.incomingScale, pbFrame.incomingScale, wPx * 0.5f, hPx * 0.5f)
        }
        if (gt != null && gt.hasNonIdentity()) {
            canvas.translate(gt.tx * density, gt.ty * density)
            if (gt.rotateDeg != 0f) canvas.rotate(gt.rotateDeg, wPx * 0.5f, hPx * 0.5f)
            if (gt.scale != 1f) canvas.scale(gt.scale, gt.scale, wPx * 0.5f, hPx * 0.5f)
            if (gt.opacity < 0.999f && node.kind != KIND_VIDEO) {
                canvas.saveLayerAlpha(0f, 0f, wPx, hPx, (gt.opacity * 255f).roundToInt().coerceIn(0, 255))
            }
        }
        drawBody(canvas)
        canvas.restoreToCount(innerSave)
        if (pbFrame.scrimAlpha > 0.001f) {
            scrimPaint.color = ((pbFrame.scrimAlpha * 255f).roundToInt().coerceIn(0, 255) shl 24)
            canvas.drawRect(0f, 0f, clipW, hPx, scrimPaint)
        }
        canvas.restoreToCount(save)
    }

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
    ) {
        val canCaptureExitSnapshot = !hasVideoDescendant && node.kind != KIND_VIDEO &&
            !hasEditableDescendant(scene, node.id)
        val rw = ceil(wPx).toInt().coerceAtLeast(1)
        val rh = ceil(hPx).toInt().coerceAtLeast(1)
        val recordExit = canCaptureExitSnapshot &&
            canvas.isHardwareAccelerated &&
            rw <= MAX_EXIT_RENDER_NODE_PX &&
            rh <= MAX_EXIT_RENDER_NODE_PX
        val save = canvas.save()
        canvas.translate(xPx, yPx)
        if (colClipWPx > 0f) {
            canvas.clipRect(0f, 0f, colClipWPx, hPx.coerceAtLeast(viewHeightPx))
        }
        canvas.translate(pbFrame.outgoingTxPx, pbFrame.outgoingTyPx)
        canvas.scale(pbFrame.outgoingScale, pbFrame.outgoingScale, pbFrame.pivotXPx, pbFrame.pivotYPx)
        val radius = pbFrame.cornerRadiusPx
        clipRect.set(0f, 0f, wPx, hPx)
        if (radius > 0.5f) {
            clipPath.reset()
            clipPath.addRoundRect(clipRect, radius, radius, Path.Direction.CW)
            canvas.clipPath(clipPath)
        } else {
            canvas.clipRect(clipRect)
        }
        if (recordExit) {
            val rn = exitSnapshot ?: RenderNode("pb-exit").also { exitSnapshot = it }
            rn.setPosition(0, 0, rw, rh)
            val rec = rn.beginRecording(rw, rh)
            try {
                drawOutgoingCardContents(rec, scene, node, isDarkMode, wPx, hPx, radius, pbFrame, drawBody)
            } finally {
                rn.endRecording()
            }
            rn.alpha = 1f
            canvas.drawRenderNode(rn)
            val packedAbs = ExactPredictiveBack.absOriginPx(scene, node.id, density)
            exitHasSnapshot = true
            exitAbsX = ExactPredictiveBack.unpackOriginX(packedAbs)
            exitAbsY = ExactPredictiveBack.unpackOriginY(packedAbs)
            exitW = wPx
            exitH = hPx
            exitColClipW = colClipWPx
            exitViewH = viewHeightPx
            exitHasAncestorClip = ExactPredictiveBack.computeAncestorClipRect(
                scene,
                node.id,
                density,
                exitAncestorClip,
            )
            exitFrame = pbFrame
        } else {
            discardExitSnapshot()
            drawOutgoingCardContents(canvas, scene, node, isDarkMode, wPx, hPx, radius, pbFrame, drawBody)
        }
        canvas.restoreToCount(save)
    }

    private fun drawOutgoingCardContents(
        canvas: Canvas,
        scene: SceneState,
        node: SceneNode,
        isDarkMode: Boolean,
        wPx: Float,
        hPx: Float,
        radius: Float,
        pbFrame: ExactPredictiveBack.StackFrame,
        drawBody: (Canvas) -> Unit,
    ) {
        if ((node.bgColor ushr 24) < 0xFF || node.opacity < 0.999f) {
            surfacePaint.color = ExactPredictiveBack.resolveCardSurfaceColor(scene, node.id, isDarkMode)
            canvas.drawRect(0f, 0f, wPx, hPx, surfacePaint)
        }
        drawBody(canvas)
        if (pbFrame.borderAlpha > 0.001f) {
            val alpha = (pbFrame.borderAlpha * 255f).roundToInt().coerceIn(0, 255)
            val rgb = if (isDarkMode) 0x00FFFFFF else 0x00000000
            borderPaint.color = (alpha shl 24) or rgb
            val inset = borderPaint.strokeWidth * 0.5f
            clipRect.set(inset, inset, wPx - inset, hPx - inset)
            if (radius > 0.5f) {
                val r = (radius - inset).coerceAtLeast(0f)
                canvas.drawRoundRect(clipRect, r, r, borderPaint)
            } else {
                canvas.drawRect(clipRect, borderPaint)
            }
        }
    }

    fun drawCommitExitOverlay(
        canvas: Canvas,
        density: Float,
        pb: PredictiveBackController,
    ) {
        if (pb.phase != ExactPredictiveBack.Phase.SETTLING_COMMIT || !exitHasSnapshot) return
        val rn = exitSnapshot ?: return
        val base = exitFrame ?: return
        if (!canvas.isHardwareAccelerated || !rn.hasDisplayList()) {
            discardExitSnapshot()
            return
        }
        val eased = ExactPredictiveBack.easeProgress(pb.commitExitProgress)
        val alpha = (1f - eased).coerceIn(0f, 1f)
        if (alpha <= 0.005f) return
        val edgeSign = if (pb.swipeEdge == ExactPredictiveBack.EDGE_RIGHT) -1f else 1f
        val extraShift = edgeSign * 36f * density * eased
        val extraScale = (1f - 0.04f * eased).coerceAtLeast(0.8f)
        val save = canvas.save()
        if (exitHasAncestorClip) {
            canvas.clipRect(
                exitAncestorClip[0],
                exitAncestorClip[1],
                exitAncestorClip[2],
                exitAncestorClip[3],
            )
        }
        canvas.translate(exitAbsX, exitAbsY)
        if (exitColClipW > 0f) {
            canvas.clipRect(0f, 0f, exitColClipW, exitH.coerceAtLeast(exitViewH))
        }
        canvas.translate(base.outgoingTxPx + extraShift, base.outgoingTyPx)
        canvas.scale(base.outgoingScale * extraScale, base.outgoingScale * extraScale, base.pivotXPx, base.pivotYPx)
        val radius = base.cornerRadiusPx
        clipRect.set(0f, 0f, exitW, exitH)
        if (radius > 0.5f) {
            clipPath.reset()
            clipPath.addRoundRect(clipRect, radius, radius, Path.Direction.CW)
            canvas.clipPath(clipPath)
        } else {
            canvas.clipRect(clipRect)
        }
        rn.alpha = alpha
        canvas.drawRenderNode(rn)
        canvas.restoreToCount(save)
    }

    private fun hasEditableDescendant(scene: SceneState, rootId: Int): Boolean {
        if (scene.editableIds.isEmpty()) return false
        for (eid in scene.editableIds) {
            if (ExactPredictiveBack.isDescendantOrSelf(scene, eid, rootId)) return true
        }
        return false
    }

    fun discardExitSnapshot() {
        exitHasSnapshot = false
        exitHasAncestorClip = false
        exitFrame = null
        exitSnapshot?.discardDisplayList()
    }

    private companion object {
        const val MAX_EXIT_RENDER_NODE_PX = 4096
    }
}

package exact.android

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RenderNode
import exact.android.images.ImageStore
import android.os.Build
import android.os.SystemClock
import android.view.MotionEvent
import android.view.VelocityTracker
import android.view.View
import android.view.ViewConfiguration
import android.view.accessibility.AccessibilityNodeProvider
import android.widget.EdgeEffect
import android.widget.OverScroller
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.roundToInt

/**
 * HWUI RenderNode-backed scene canvas with native OverScroller physics, API 35+ adaptive
 * refresh rate velocity hints, quiet-interval scroll filtering, hardware BitmapShader
 * rounded imagery, and native AccessibilityNodeProvider.
 */
class ExactCanvasView(
    context: Context,
    private val scene: SceneState,
    private val measurer: TextMeasurer,
    private val images: ImageStore,
    private val vectors: ExactVectorRenderer,
    private val themeState: ExactThemeState,
    private val onPress: (Long, Int, Int) -> Unit,
    private val onScrollReport: (Int, Float) -> Unit,
    private val onGestureCommit: (Long, Int, Int, Int, String) -> Unit,
    // A scroll the view applies itself, before the session hears of it: native fields move.
    private val onLocalScroll: () -> Unit,
) : View(context) {
    private val density = resources.displayMetrics.density
    private val symbols = ExactSymbolRenderer()
    internal fun heightSettlement(id: Int) = gestures.heightSettlement(id)
    internal fun gestureTransform(id: Int): GestureController.TransformState? = gestures.transformFor(id)
    private val touchSlop = ViewConfiguration.get(context).scaledTouchSlop
    private val minFlingVel = ViewConfiguration.get(context).scaledMinimumFlingVelocity
    private val maxFlingVel = ViewConfiguration.get(context).scaledMaximumFlingVelocity
    private val gestures: GestureController = GestureController(
        this,
        scene,
        density,
        touchSlop / density,
        onCommit = { nodeId, wireKind, payload ->
            val node = scene.nodes[nodeId]
            if (node == null) {
                if (wireKind == 17) rejectReorderHold()
                return@GestureController
            }
            onGestureCommit(scene.revision, nodeId, node.generation, wireKind, payload)
        },
        onAutoScroll = { node, force ->
            scrolledLocally(node)
            maybeReportScroll(node, force = force)
        },
        onTransformsChanged = { ax.onVisibilityGeometryChanged() },
    )
    private val ax: CanvasAccessibility = CanvasAccessibility(
        this,
        scene,
        gestures,
        onPress,
        onScrollAction = ::performAccessibilityScroll,
    )

    private val primitives = CanvasPrimitives(density, measurer, vectors, themeState)

    private val scroller = OverScroller(context)
    private val topEdge = EdgeEffect(context)
    private val bottomEdge = EdgeEffect(context)
    private val leftEdge = EdgeEffect(context)
    private val rightEdge = EdgeEffect(context)
    private var velocityTracker: VelocityTracker? = null

    private var activeScrollId: Int = 0
    private var activeScrollAxis: Int = SCROLL_AXIS_NONE
    private var downHit: CanvasHitResult? = null
    private var downTargetId: Int = 0
    private var downTargetGen: Int = 0
    private var downTargetRev: Long = 0L
    private var downTargetLeftPx: Float = 0f
    private var downTargetTopPx: Float = 0f
    private var downTargetRightPx: Float = 0f
    private var downTargetBottomPx: Float = 0f
    private var downX: Float = 0f
    private var downY: Float = 0f
    private var lastX: Float = 0f
    private var lastY: Float = 0f
    private var dragging: Boolean = false
    private var flinging: Boolean = false
    private var deferredScrollNodeId: Int = 0
    private var deferredScrollY: Float = -1f
    private var lastReportedScrollNodeId: Int = 0
    private var lastReportedScrollY: Float = -1f
    private var lastGesturesVersion: Int = -1
    private var scrollReportInFlight: Boolean = false

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_YES
    }

    internal fun syncGesturesFromScene() {
        if (lastGesturesVersion != scene.gesturesVersion) {
            lastGesturesVersion = scene.gesturesVersion
            gestures.syncFromScene()
        }
    }

    fun onSceneUpdated() {
        syncGesturesFromScene()
        if (activeScrollId != 0 && downHit?.live(scene, activeScrollId) == false) {
            activeScrollId = 0
            activeScrollAxis = SCROLL_AXIS_NONE
        }
        if (rippleNodeId != 0 && !isRippleTargetLive(scene, rippleNodeId, rippleNodeGen, renderRootOverride)) {
            clearPressRipple()
        }
        invalidate()
        ax.onSceneUpdated()
    }

    private fun scrolledLocally(node: SceneNode) {
        if (rippleNodeId != 0) clearPressRipple()
        onLocalScroll()
        ax.scrolled(node)
    }

    private fun clearPressRipple() {
        ripple.cancel()
        rippleNodeId = 0
        rippleNodeGen = 0
    }

    private fun cancelActivePress() {
        downTargetId = 0
        downTargetGen = 0
        if (rippleNodeId != 0) clearPressRipple()
    }

    internal fun cancelActiveInteractionForPredictiveBack() {
        cancelActivePress()
        if (flinging) {
            flinging = false
            scroller.abortAnimation()
            removeCallbacks(flingRunnable)
            reportVelocity(0f)
            flushDeferredScroll()
        }
        dragging = false
        activeScrollAxis = SCROLL_AXIS_NONE
        downHit = null
        topEdge.onRelease()
        bottomEdge.onRelease()
        leftEdge.onRelease()
        rightEdge.onRelease()
    }

    private fun ensurePredictiveBack(): PredictiveBackController =
        predictiveBack ?: PredictiveBackController().also { predictiveBack = it }

    private fun ensurePbRender(): ExactPredictiveBackRenderer =
        pbRender ?: ExactPredictiveBackRenderer(density) {
            val pb = predictiveBack
            if (!isAttachedToWindow || pb == null) {
                cancelPredictiveBackImmediate(clearGestureFence = true)
                return@ExactPredictiveBackRenderer
            }
            val more = pb.stepAnimation(SystemClock.uptimeMillis())
            if (!more) pbRender?.discardExitSnapshot()
            notifyPredictiveBackTransform()
            invalidate()
            if (more) pbRender?.stepRunnable?.let { postOnAnimation(it) }
        }.also { pbRender = it }

    private fun currentPredictiveBackFrame(): ExactPredictiveBack.StackFrame? {
        if (!ExactPredictiveBack.ENABLED) return null
        val pb = predictiveBack ?: return null
        if (!pb.isActive) return null
        val outNode = if (pb.outgoingNodeId != 0) scene.nodes[pb.outgoingNodeId] else null
        val wPx = if (outNode != null && outNode.width > 0f) outNode.width * density else width.toFloat()
        val hPx = if (outNode != null && outNode.height > 0f) outNode.height * density else height.toFloat()
        return pb.currentFrame(wPx, hPx, density)
    }

    private fun notifyPredictiveBackTransform() {
        if (!ExactPredictiveBack.ENABLED) return
        val listener = onPredictiveBackTransformChanged ?: return
        val pb = predictiveBack
        val outId = if (renderRootOverride == 0 && pb != null && pb.isActive) pb.outgoingNodeId else 0
        val frame = if (outId != 0) currentPredictiveBackFrame() else null
        if (frame != null) {
            val origin = ExactPredictiveBack.absOriginPx(scene, outId, density)
            listener(frame, outId, ExactPredictiveBack.unpackOriginX(origin), ExactPredictiveBack.unpackOriginY(origin))
        } else {
            listener(null, 0, 0f, 0f)
        }
    }

    private fun outgoingHasRenderConflict(pb: PredictiveBackController): Boolean {
        val outId = pb.outgoingNodeId
        if (outId == 0) return false
        val outNode = scene.nodes[outId] ?: return false
        if (outNode.kind == KIND_VIDEO || videoAncestorCheck?.invoke(outId) == true) return true
        val gt = gestures.transformFor(outId)
        return gt != null && (gt.hasNonIdentity() || !gt.heightOverride.isNaN())
    }

    private var commitSafetyRunnable: Runnable? = null
    private var commitSafetyToken: Long = 0L

    private fun clearCommitSafetyTimer() {
        commitSafetyRunnable?.let { removeCallbacks(it) }
        commitSafetyToken = 0L
    }

    private fun scheduleCommitSafetyTimer(token: Long) {
        commitSafetyRunnable?.let { removeCallbacks(it) }
        commitSafetyToken = token
        val r = commitSafetyRunnable ?: Runnable {
            val pb = predictiveBack
            if (pb != null && pb.onCommitTimeout(commitSafetyToken)) {
                commitSafetyToken = 0L
                pbRender?.discardExitSnapshot()
                swallowingTouchForPredictiveBack = false
                notifyPredictiveBackTransform()
                invalidate()
            }
        }.also { commitSafetyRunnable = it }
        postDelayed(r, ExactPredictiveBack.COMMIT_SAFETY_TIMEOUT_MS)
    }

    fun onPredictiveBackStarted(swipeEdge: Int, touchYPx: Float, hasOpenDialog: Boolean) {
        if (!ExactPredictiveBack.ENABLED) return
        val pb = ensurePredictiveBack()
        val wasActive = pb.isActive
        pbRender?.stepRunnable?.let { removeCallbacks(it) }
        if (pb.phase != ExactPredictiveBack.Phase.COMMITTING) {
            pbRender?.discardExitSnapshot()
        }
        val started = pb.onStarted(scene, swipeEdge, touchYPx, ExactPredictiveBack.isReducedMotion(), hasOpenDialog)
        if (started) {
            if (outgoingHasRenderConflict(pb)) {
                pb.suppressVisualPreviewKeepSwipe()
            } else {
                ensurePbRender()
                cancelActiveInteractionForPredictiveBack()
            }
        }
        if (wasActive || pb.isActive) {
            notifyPredictiveBackTransform()
            invalidate()
        }
    }

    fun onPredictiveBackProgressed(progress: Float, swipeEdge: Int, touchYPx: Float) {
        if (!ExactPredictiveBack.ENABLED) return
        val pb = predictiveBack ?: return
        if (pb.onProgressed(progress, swipeEdge, touchYPx)) {
            if (outgoingHasRenderConflict(pb)) {
                pb.suppressVisualPreviewKeepSwipe()
                pbRender?.discardExitSnapshot()
            }
            notifyPredictiveBackTransform()
            invalidate()
        }
    }

    fun onPredictiveBackCancelled() {
        if (!ExactPredictiveBack.ENABLED) return
        val pb = predictiveBack ?: return
        val wasActive = pb.isActive
        pbRender?.stepRunnable?.let { removeCallbacks(it) }
        if (pb.onCancelled(SystemClock.uptimeMillis())) {
            postOnAnimation(ensurePbRender().stepRunnable)
        } else if (pb.phase != ExactPredictiveBack.Phase.COMMITTING) {
            pbRender?.discardExitSnapshot()
        }
        if (wasActive || pb.isActive) {
            notifyPredictiveBackTransform()
            invalidate()
        }
    }

    fun onPredictiveBackInvoked(): Long {
        if (!ExactPredictiveBack.ENABLED) return -1L
        pbRender?.stepRunnable?.let { removeCallbacks(it) }
        val pb = ensurePredictiveBack()
        val token = pb.onInvoked()
        if (pb.phase == ExactPredictiveBack.Phase.COMMITTING) {
            if (token > 0L) scheduleCommitSafetyTimer(token)
            if (!pb.isActive) pbRender?.discardExitSnapshot()
        } else if (!pb.isActive) {
            clearCommitSafetyTimer()
            pbRender?.discardExitSnapshot()
        }
        notifyPredictiveBackTransform()
        invalidate()
        return token
    }

    fun lastPredictiveBackExpectedVisit(): Long =
        if (ExactPredictiveBack.ENABLED) {
            predictiveBack?.lastInvokedExpectedVisit ?: ExactPredictiveBack.UNSET_VISIT
        } else {
            ExactPredictiveBack.UNSET_VISIT
        }

    fun onPredictiveBackSceneUpdated(hasOpenDialog: Boolean) {
        if (!ExactPredictiveBack.ENABLED) return
        val pb = predictiveBack ?: return
        val transitioned = pb.onSceneUpdated(scene, hasOpenDialog, SystemClock.uptimeMillis(), videoAncestorCheck)
        if (pb.phase != ExactPredictiveBack.Phase.COMMITTING) {
            clearCommitSafetyTimer()
        }
        if (pb.phase == ExactPredictiveBack.Phase.SETTLING_COMMIT) {
            val r = ensurePbRender().stepRunnable
            removeCallbacks(r)
            postOnAnimation(r)
        } else if (transitioned) {
            pbRender?.stepRunnable?.let { removeCallbacks(it) }
            pbRender?.discardExitSnapshot()
        } else if (pb.isActive && outgoingHasRenderConflict(pb)) {
            pbRender?.stepRunnable?.let { removeCallbacks(it) }
            pbRender?.discardExitSnapshot()
            pb.suppressVisualPreviewKeepSwipe()
        }
        notifyPredictiveBackTransform()
    }

    fun onPredictiveBackCommitSettled(token: Long, hasOpenDialog: Boolean) {
        if (!ExactPredictiveBack.ENABLED) return
        val pb = predictiveBack ?: return
        val needsAnim = pb.onCommitSettled(token, scene, hasOpenDialog, SystemClock.uptimeMillis(), videoAncestorCheck)
        if (pb.phase != ExactPredictiveBack.Phase.COMMITTING) {
            clearCommitSafetyTimer()
        }
        if (needsAnim) {
            val r = ensurePbRender().stepRunnable
            removeCallbacks(r)
            postOnAnimation(r)
        } else if (!pb.isActive) {
            pbRender?.discardExitSnapshot()
        }
        notifyPredictiveBackTransform()
        invalidate()
    }

    fun onPredictiveBackCallbackUnregistered() {
        if (!ExactPredictiveBack.ENABLED) return
        val pb = predictiveBack ?: return
        val wasActive = pb.isActive
        pb.onCallbackUnregistered()
        if (!pb.isActive) {
            clearCommitSafetyTimer()
            pbRender?.stepRunnable?.let { removeCallbacks(it) }
            pbRender?.discardExitSnapshot()
            swallowingTouchForPredictiveBack = false
            if (wasActive) {
                notifyPredictiveBackTransform()
                invalidate()
            }
        }
    }

    fun cancelPredictiveBackImmediate(clearGestureFence: Boolean = false) {
        if (!ExactPredictiveBack.ENABLED) return
        clearCommitSafetyTimer()
        pbRender?.stepRunnable?.let { removeCallbacks(it) }
        pbRender?.discardExitSnapshot()
        swallowingTouchForPredictiveBack = false
        val pb = predictiveBack ?: return
        val wasActive = pb.isActive
        pb.resetImmediate(clearGestureFence)
        if (wasActive) {
            notifyPredictiveBackTransform()
            invalidate()
        }
    }

    private fun performAccessibilityScroll(node: SceneNode, step: ScrollStepResult) {
        if (flinging) {
            flinging = false
            scroller.abortAnimation()
            removeCallbacks(flingRunnable)
        }
        val movedY = step.nextY != node.scrollY
        node.scrollX = step.nextX
        node.scrollY = step.nextY
        scrolledLocally(node)
        if (movedY) maybeReportScroll(node, force = true)
        invalidate()
    }

    fun destroyGestures() {
        gestures.destroy()
    }

    fun rejectReorderHold() {
        gestures.rejectReorderHold()
    }

    fun onScrollReportComplete(nodeId: Int, hasDelta: Boolean, quietLo: Float, quietHi: Float) {
        scrollReportInFlight = false
        if (!hasDelta) {
            val node = scene.nodes[nodeId]
            if (node != null && quietLo <= quietHi) {
                node.quietLo = quietLo
                node.quietHi = quietHi
            }
        }
        val deferredId = deferredScrollNodeId
        if (deferredId != 0) {
            val node = scene.nodes[deferredId]
            if (node == null || isUnboundedQuiet(node.quietLo, node.quietHi)) {
                deferredScrollNodeId = 0
                deferredScrollY = -1f
            } else {
                val y = node.scrollY
                val outside = y < node.quietLo || y > node.quietHi
                val settled = !dragging && !flinging && !gestures.isReorderAutoScrolling()
                if (outside || settled) {
                    maybeReportScroll(node, force = settled)
                }
            }
        }
    }

    private fun reportVelocity(pxPerSec: Float) {
        if (Build.VERSION.SDK_INT >= 35) {
            try {
                frameContentVelocity = abs(pxPerSec)
            } catch (_: Throwable) {
            }
        }
    }

    private fun maybeReportScroll(node: SceneNode, force: Boolean) {
        val y = node.scrollY
        if (isUnboundedQuiet(node.quietLo, node.quietHi)) {
            if (deferredScrollNodeId == node.id) {
                deferredScrollNodeId = 0
                deferredScrollY = -1f
            }
            return
        }
        if (!shouldWakeForScroll(y, node.quietLo, node.quietHi, force)) {
            deferredScrollNodeId = node.id
            deferredScrollY = y
            return
        }
        if (scrollReportInFlight) {
            deferredScrollNodeId = node.id
            deferredScrollY = y
            return
        }
        if (lastReportedScrollNodeId == node.id && abs(y - lastReportedScrollY) < 0.5f && !force) return
        deferredScrollNodeId = 0
        deferredScrollY = -1f
        lastReportedScrollNodeId = node.id
        lastReportedScrollY = y
        scrollReportInFlight = true
        onScrollReport(node.id, y)
    }

    private fun flushDeferredScroll() {
        val id = deferredScrollNodeId
        val y = deferredScrollY
        if (id != 0 && y >= 0f) {
            val node = scene.nodes[id] ?: run {
                deferredScrollNodeId = 0
                deferredScrollY = -1f
                return
            }
            if (isUnboundedQuiet(node.quietLo, node.quietHi)) {
                deferredScrollNodeId = 0
                deferredScrollY = -1f
                return
            }
            if (scrollReportInFlight) return
            deferredScrollNodeId = 0
            deferredScrollY = -1f
            if (lastReportedScrollNodeId == id && abs(node.scrollY - lastReportedScrollY) < 0.5f) return
            lastReportedScrollNodeId = id
            lastReportedScrollY = node.scrollY
            scrollReportInFlight = true
            onScrollReport(id, node.scrollY)
        }
    }

    private val flingRunnable = object : Runnable {
        override fun run() {
            if (!flinging) return
            val node = scene.nodes[activeScrollId]
            if (node == null || !scroller.computeScrollOffset()) {
                flinging = false
                reportVelocity(0f)
                flushDeferredScroll()
                invalidate()
                return
            }
            val newX = (scroller.currX / density).coerceIn(0f, node.maxScrollX)
            val newY = (scroller.currY / density).coerceIn(0f, node.maxScrollY)
            val movedX = newX != node.scrollX
            val movedY = newY != node.scrollY
            val moved = movedX || movedY
            if (moved) {
                node.scrollX = newX
                node.scrollY = newY
                scrolledLocally(node)
                reportVelocity(scroller.currVelocity)
                if (movedY) maybeReportScroll(node, force = false)
            }
            if (!scroller.isFinished) {
                postOnAnimation(this)
            } else {
                flinging = false
                reportVelocity(0f)
                flushDeferredScroll()
            }
            if (moved || !topEdge.isFinished || !bottomEdge.isFinished || !leftEdge.isFinished || !rightEdge.isFinished) {
                invalidate()
            }
        }
    }

    private val ripple = PressRipple(this, density)
    private val rippleCorners = FloatArray(4)
    private var rippleNodeId = 0
    private var rippleNodeGen = 0

    private var predictiveBack: PredictiveBackController? = null
    private var pbRender: ExactPredictiveBackRenderer? = null
    internal var onPredictiveBackTransformChanged: ((ExactPredictiveBack.StackFrame?, Int, Float, Float) -> Unit)? = null
    private var drawPbFrame: ExactPredictiveBack.StackFrame? = null
    private var swallowingTouchForPredictiveBack: Boolean = false

    var isDarkMode: Boolean = false
    var passThroughUnclaimedTouches: Boolean = false
    var renderRootOverride: Int = 0
    var isAnnouncementSurfaceActive: () -> Boolean = { true }
    var videoAncestorCheck: ((Int) -> Boolean)? = null
    var videoPreLayerPunch: ((Canvas, SceneNode, Float, Float, Float, Float, Int, (Int) -> GestureController.TransformState?, (Canvas, SceneNode, Float, Float) -> Unit) -> Unit)? = null
    private var clearVideoPaint: Paint? = null
    private fun videoClearPaint(): Paint = clearVideoPaint ?: Paint(Paint.ANTI_ALIAS_FLAG).apply {
        xfermode = android.graphics.PorterDuffXfermode(android.graphics.PorterDuff.Mode.CLEAR)
    }.also { clearVideoPaint = it }

    override fun onDraw(canvas: Canvas) {
        if (gestures.isAnimating()) ax.markGeometryStale()
        val onlyRoot = renderRootOverride
        drawPbFrame = if (ExactPredictiveBack.ENABLED && onlyRoot == 0) {
            val pb = predictiveBack
            if (pb != null && pb.isActive) {
                if (pb.outgoingNodeId != 0 && outgoingHasRenderConflict(pb)) {
                    pb.suppressVisualPreviewKeepSwipe()
                    pbRender?.discardExitSnapshot()
                    post { notifyPredictiveBackTransform() }
                    null
                } else {
                    currentPredictiveBackFrame()
                }
            } else {
                null
            }
        } else {
            null
        }
        try {
            if (onlyRoot != 0) {
                val root = scene.nodes[onlyRoot]
                if (root != null) {
                    val save = canvas.save()
                    val colX = scene.columnOf(onlyRoot)?.colX ?: 0f
                    canvas.translate(-(root.x + colX + scene.transforms.dx(root)) * density, -(root.y + scene.transforms.dy(root)) * density)
                    drawNode(canvas, root, canCache = false, cacheDepth = 0, allowDialogRoot = true)
                    canvas.restoreToCount(save)
                }
            } else {
                for (rootId in scene.roots) {
                    val root = scene.nodes[rootId] ?: continue
                    drawNode(canvas, root, canCache = true, cacheDepth = 0)
                }
                if (ExactPredictiveBack.ENABLED) {
                    val pb = predictiveBack
                    if (pb != null && pb.phase == ExactPredictiveBack.Phase.SETTLING_COMMIT) {
                        pbRender?.drawCommitExitOverlay(canvas, density, pb)
                    }
                }
            }
            gestures.drawReorderOverlay(canvas) { rec, row ->
                drawNodeBody(
                    rec,
                    row,
                    row.width * density,
                    row.height * density,
                    childrenCanCache = false,
                    childCacheDepth = 1,
                )
            }
            drawPressRipple(canvas)
        } finally {
            drawPbFrame = null
        }
    }

    private fun drawPressRipple(canvas: Canvas) {
        if (rippleNodeId == 0) return
        if (!isRippleTargetLive(scene, rippleNodeId, rippleNodeGen, renderRootOverride)) {
            clearPressRipple()
            return
        }
        if (!ripple.draw(canvas)) {
            rippleNodeId = 0
            rippleNodeGen = 0
        }
    }

    /** The scheme's colour for text that names none. */
    private fun ink(dark: Boolean = isDarkMode): Int = themeState.onSurfaceArgb(dark)

    private fun isOccludedByOpaqueChild(node: SceneNode, parentHasRadius: Boolean): Boolean {
        if (parentHasRadius || node.isScrollable || node.children.isEmpty()) return false
        val pbOutId = if (ExactPredictiveBack.ENABLED && drawPbFrame != null) predictiveBack?.outgoingNodeId ?: 0 else 0
        for (cid in node.children) {
            if (ExactPredictiveBack.ENABLED && cid == pbOutId) continue
            val child = scene.nodes[cid] ?: continue
            if (child.isCovered || child.isDialogRoot || child.opacity < 0.999f || scene.transforms.hasTransform(child.id)) continue
            if ((child.bgColor ushr 24) != 0xFF) continue
            if (child.radiusTL > 0f || child.radiusTR > 0f || child.radiusBR > 0f || child.radiusBL > 0f) {
                continue
            }
            if (child.x <= 0.5f &&
                child.y <= 0.5f &&
                child.x + child.width >= node.width - 0.5f &&
                child.y + child.height >= node.height - 0.5f
            ) {
                return true
            }
        }
        return false
    }

    private fun drawNode(
        canvas: Canvas,
        node: SceneNode,
        canCache: Boolean,
        cacheDepth: Int = 0,
        clipLeftDp: Float = Float.NEGATIVE_INFINITY,
        clipRightDp: Float = Float.POSITIVE_INFINITY,
        clipTopDp: Float = Float.NEGATIVE_INFINITY,
        clipBottomDp: Float = Float.POSITIVE_INFINITY,
        allowDialogRoot: Boolean = false,
        suppressVideoPunch: Boolean = false,
    ) {
        val pbFrame = if (ExactPredictiveBack.ENABLED) drawPbFrame else null
        val pb = if (ExactPredictiveBack.ENABLED && pbFrame != null) predictiveBack else null
        val isIncomingPreview = ExactPredictiveBack.ENABLED && pb != null && pb.isIncomingNode(node.id)
        val allowCovered = ExactPredictiveBack.ENABLED && isIncomingPreview && pb.phase != ExactPredictiveBack.Phase.SETTLING_COMMIT
        val isOutgoingPreview = ExactPredictiveBack.ENABLED && pb != null && node.id == pb.outgoingNodeId
        if (!allowCovered) {
            if (node.isCovered || (node.isDialogRoot && !allowDialogRoot) || node.opacity <= 0f || node.id == gestures.hiddenReorderRowId || primitives.isInvisibleLeaf(node)) return
        } else if ((node.isDialogRoot && !allowDialogRoot) || node.opacity <= 0f || node.id == gestures.hiddenReorderRowId || primitives.isInvisibleLeaf(node)) {
            return
        }
        val gt = gestures.transformFor(node.id)
        val colEntry = scene.columnOf(node.id)
        val colOffsetXPx = (colEntry?.colX ?: 0f) * density
        val xPx = (node.x + scene.transforms.dx(node)) * density + colOffsetXPx
        val yPx = (node.y + scene.transforms.dy(node)) * density
        val wPx = node.width * density
        val effHeightDp = gt.heightOr(node.height)
        val hPx = effHeightDp * density
        if (wPx <= 0f && hPx <= 0f && node.children.isEmpty()) return
        val colClipWPx = if (colEntry != null) colEntry.colW * density else 0f
        val hasVideoDescendant = videoAncestorCheck?.invoke(node.id) == true

        val shouldCache = canCache &&
            canvas.isHardwareAccelerated &&
            !node.isScrollable &&
            !scene.scrollAncestors.contains(node.id) &&
            !scene.gestureAncestors.contains(node.id) &&
            (pb == null || !pb.isBypassCacheNode(node.id)) &&
            node.kind != KIND_VIDEO &&
            node.kind != KIND_SVG &&
            !hasVideoDescendant &&
            node.children.isNotEmpty() &&
            wPx >= 1f &&
            hPx >= 1f &&
            wPx <= MAX_RENDER_NODE_PX &&
            hPx <= MAX_RENDER_NODE_PX

        if (shouldCache) {
            val rw = ceil(wPx).toInt().coerceAtLeast(1)
            val rh = ceil(hPx).toInt().coerceAtLeast(1)
            val rn = node.renderNode ?: RenderNode("node-${node.id}").also { node.renderNode = it }
            if (node.renderDirty || rn.width != rw || rn.height != rh || !rn.hasDisplayList()) {
                rn.setPosition(0, 0, rw, rh)
                val rec = rn.beginRecording(rw, rh)
                // Allow one nested RenderNode tier inside tall multi-child containers (e.g. stress branches)
                // so a single leaf mutation re-records only its enclosing group instead of all 64+ leaves.
                val nestChildren = cacheDepth == 0 && node.children.size >= 4 && hPx >= 180f * density
                drawNodeBody(
                    rec,
                    node,
                    wPx,
                    hPx,
                    childrenCanCache = nestChildren,
                    childCacheDepth = cacheDepth + 1,
                )
                rn.endRecording()
                node.renderDirty = false
            }
            val save = canvas.save()
            if (gt != null && gt.hasNonIdentity()) {
                canvas.translate(xPx + gt.tx * density, yPx + gt.ty * density)
                if (gt.rotateDeg != 0f) canvas.rotate(gt.rotateDeg, wPx * 0.5f, hPx * 0.5f)
                if (gt.scale != 1f) canvas.scale(gt.scale, gt.scale, wPx * 0.5f, hPx * 0.5f)
                if (gt.opacity < 0.999f) {
                    canvas.saveLayerAlpha(0f, 0f, wPx, hPx, (gt.opacity * 255f).roundToInt().coerceIn(0, 255))
                }
            } else {
                canvas.translate(xPx.roundToInt().toFloat(), yPx.roundToInt().toFloat())
            }
            if (colClipWPx > 0f) {
                canvas.clipRect(0f, 0f, colClipWPx, hPx.coerceAtLeast(height.toFloat()))
            }
            canvas.drawRenderNode(rn)
            canvas.restoreToCount(save)
            return
        }

        if (ExactPredictiveBack.ENABLED && isIncomingPreview && pbFrame != null) {
            ensurePbRender().drawIncomingPreview(
                canvas, scene, node, isDarkMode, xPx, yPx, wPx, hPx,
                colClipWPx, height.toFloat(), density, gt, pbFrame,
            ) { targetCanvas ->
                drawNodeBody(
                    targetCanvas, node, wPx, hPx,
                    childrenCanCache = canCache, childCacheDepth = cacheDepth,
                    clipLeftDp = clipLeftDp, clipRightDp = clipRightDp,
                    clipTopDp = clipTopDp, clipBottomDp = clipBottomDp,
                    hasVideoDescendant = false, suppressVideoPunch = true,
                )
            }
            return
        }

        if (ExactPredictiveBack.ENABLED && isOutgoingPreview && pbFrame != null) {
            ensurePbRender().drawOutgoingPreview(
                canvas, scene, node, isDarkMode, xPx, yPx, wPx, hPx,
                colClipWPx, height.toFloat(), pbFrame, hasVideoDescendant,
            ) { targetCanvas ->
                drawNodeBody(
                    targetCanvas, node, wPx, hPx,
                    childrenCanCache = canCache, childCacheDepth = cacheDepth,
                    clipLeftDp = clipLeftDp, clipRightDp = clipRightDp,
                    clipTopDp = clipTopDp, clipBottomDp = clipBottomDp,
                    hasVideoDescendant = hasVideoDescendant, suppressVideoPunch = suppressVideoPunch,
                )
            }
            return
        }

        val save = canvas.save()
        if (gt != null && gt.hasNonIdentity()) {
            canvas.translate(xPx + gt.tx * density, yPx + gt.ty * density)
            if (gt.rotateDeg != 0f) canvas.rotate(gt.rotateDeg, wPx * 0.5f, hPx * 0.5f)
            if (gt.scale != 1f) canvas.scale(gt.scale, gt.scale, wPx * 0.5f, hPx * 0.5f)
            if (colClipWPx > 0f) {
                canvas.clipRect(0f, 0f, colClipWPx, hPx.coerceAtLeast(height.toFloat()))
            }
            if (gt.opacity < 0.999f && node.kind != KIND_VIDEO) {
                if (hasVideoDescendant && !suppressVideoPunch) {
                    videoPreLayerPunch?.invoke(
                        canvas,
                        node,
                        wPx,
                        hPx,
                        density,
                        height.toFloat(),
                        gestures.hiddenReorderRowId,
                        gestures::transformFor,
                        ::punchVideoShape,
                    )
                }
                canvas.saveLayerAlpha(0f, 0f, wPx, hPx, (gt.opacity * 255f).roundToInt().coerceIn(0, 255))
            }
        } else {
            canvas.translate(xPx, yPx)
            if (colClipWPx > 0f) {
                canvas.clipRect(0f, 0f, colClipWPx, hPx.coerceAtLeast(height.toFloat()))
            }
        }
        drawNodeBody(
            canvas,
            node,
            wPx,
            hPx,
            childrenCanCache = canCache,
            childCacheDepth = cacheDepth,
            clipLeftDp = clipLeftDp,
            clipRightDp = clipRightDp,
            clipTopDp = clipTopDp,
            clipBottomDp = clipBottomDp,
            hasVideoDescendant = hasVideoDescendant,
            suppressVideoPunch = suppressVideoPunch,
        )
        canvas.restoreToCount(save)
    }

    private fun punchVideoShape(canvas: Canvas, node: SceneNode, wPx: Float, hPx: Float) {
        primitives.punchClearShape(canvas, videoClearPaint(), node, wPx, hPx)
    }

    private fun drawNodeBody(
        canvas: Canvas,
        node: SceneNode,
        wPx: Float,
        hPx: Float,
        childrenCanCache: Boolean,
        childCacheDepth: Int = 0,
        clipLeftDp: Float = Float.NEGATIVE_INFINITY,
        clipRightDp: Float = Float.POSITIVE_INFINITY,
        clipTopDp: Float = Float.NEGATIVE_INFINITY,
        clipBottomDp: Float = Float.POSITIVE_INFINITY,
        hasVideoDescendant: Boolean = videoAncestorCheck?.invoke(node.id) == true,
        suppressVideoPunch: Boolean = false,
    ) {
        // Avoid isolating KIND_VIDEO inside saveLayerAlpha; TextureView applies effective opacity
        // directly. When an ancestor opens saveLayerAlpha around a video descendant, punch the
        // video hole on the enclosing canvas first so restoring the alpha layer does not leave
        // opaque root pixels hiding the TextureView underneath.
        val alphaSave = if (node.opacity < 0.999f && node.kind != KIND_VIDEO) {
            if (hasVideoDescendant && !suppressVideoPunch) {
                videoPreLayerPunch?.invoke(
                    canvas,
                    node,
                    wPx,
                    hPx,
                    density,
                    height.toFloat(),
                    gestures.hiddenReorderRowId,
                    gestures::transformFor,
                    ::punchVideoShape,
                )
            }
            canvas.saveLayerAlpha(0f, 0f, wPx, hPx, (node.opacity * 255f).roundToInt().coerceIn(0, 255))
        } else {
            -1
        }

        val hasRadius = node.radiusTL > 0f || node.radiusTR > 0f || node.radiusBR > 0f || node.radiusBL > 0f
        if (node.kind == KIND_VIDEO && renderRootOverride == 0 && !suppressVideoPunch && wPx > 0f && hPx > 0f) {
            punchVideoShape(canvas, node, wPx, hPx)
        } else if (node.bgColor != 0 && wPx > 0f && hPx > 0f && !isOccludedByOpaqueChild(node, hasRadius)) {
            primitives.drawBackground(canvas, node, wPx, hPx, hasRadius)
        }

        if (node.kind == KIND_IMAGE && node.imageUrl.isNotEmpty() && wPx > 0f && hPx > 0f) {
            if (node.imageUrl.startsWith("exact-vec:")) {
                primitives.drawSymbol(canvas, node, wPx, hPx, symbols, ink())
            } else {
                val bmp = images.getOrFetch(node.imageUrl, ceil(wPx).toInt(), ceil(hPx).toInt(), node.objectFit)
                if (bmp != null) {
                    primitives.drawFittedBitmap(canvas, bmp, node, wPx, hPx, hasRadius)
                }
            }
        }

        if (node.kind == KIND_SVG && wPx > 0f && hPx > 0f) vectors.draw(canvas, node.id, wPx, hPx, density, ink(false), ink(true))
        if (node.kind == KIND_BUTTON && wPx > 0f && hPx > 0f) {
            primitives.drawButtonCaption(canvas, scene, node, wPx, hPx, symbols, ink())
        }
        if (node.kind == KIND_TEXT && wPx > 0f) {
            if (!scene.tier2.draw(canvas, node, density, isDarkMode)) {
                when {
                    INLINE_PARAGRAPHS && node.children.isNotEmpty() -> primitives.drawParagraph(canvas, scene, node, wPx, ink())
                    node.text.isNotEmpty() -> primitives.drawTextFast(canvas, node, wPx, ink())
                }
            }
        }

        if (node.isScrollable) {
            val scSave = canvas.save()
            canvas.clipRect(0f, 0f, wPx, hPx)
            val scrollX = node.scrollX
            val scrollY = node.scrollY
            canvas.translate(-(scrollX * density).roundToInt().toFloat(), -(scrollY * density).roundToInt().toFloat())
            val visLeft = scrollX - 64f
            val visRight = scrollX + node.width + 64f
            val visTop = scrollY - 64f
            val visBottom = scrollY + hPx / density + 64f
            for (cid in node.children) {
                val child = scene.nodes[cid] ?: continue
                if (child.isCovered && !(ExactPredictiveBack.ENABLED && drawPbFrame != null && predictiveBack?.phase != ExactPredictiveBack.Phase.SETTLING_COMMIT && predictiveBack?.isIncomingNode(child.id) == true)) continue
                val cgt = gestures.transformFor(child.id)
                val cdx = scene.transforms.dx(child) + (cgt?.tx ?: 0f)
                val cdy = scene.transforms.dy(child) + (cgt?.ty ?: 0f)
                val ch = cgt.heightOr(child.height)
                if (child.canCull(scene, cgt) && (child.x + cdx + child.width < visLeft ||
                    child.x + cdx > visRight || child.y + cdy + ch < visTop || child.y + cdy > visBottom)) continue
                drawNode(
                    canvas,
                    child,
                    canCache = true,
                    cacheDepth = 0,
                    clipLeftDp = visLeft - (child.x + cdx),
                    clipRightDp = visRight - (child.x + cdx),
                    clipTopDp = visTop - (child.y + cdy),
                    clipBottomDp = visBottom - (child.y + cdy),
                    suppressVideoPunch = suppressVideoPunch,
                )
            }
            canvas.restoreToCount(scSave)

            if (node.id == activeScrollId) {
                if (!topEdge.isFinished) {
                    val es = canvas.save()
                    topEdge.setSize(wPx.roundToInt(), hPx.roundToInt())
                    if (topEdge.draw(canvas)) postInvalidateOnAnimation()
                    canvas.restoreToCount(es)
                }
                if (!bottomEdge.isFinished) {
                    val es = canvas.save()
                    canvas.translate(wPx, hPx)
                    canvas.rotate(180f)
                    bottomEdge.setSize(wPx.roundToInt(), hPx.roundToInt())
                    if (bottomEdge.draw(canvas)) postInvalidateOnAnimation()
                    canvas.restoreToCount(es)
                }
                if (!leftEdge.isFinished) {
                    val es = canvas.save()
                    canvas.rotate(270f)
                    canvas.translate(-hPx, 0f)
                    leftEdge.setSize(hPx.roundToInt(), wPx.roundToInt())
                    if (leftEdge.draw(canvas)) postInvalidateOnAnimation()
                    canvas.restoreToCount(es)
                }
                if (!rightEdge.isFinished) {
                    val es = canvas.save()
                    canvas.rotate(90f)
                    canvas.translate(0f, -wPx)
                    rightEdge.setSize(hPx.roundToInt(), wPx.roundToInt())
                    if (rightEdge.draw(canvas)) postInvalidateOnAnimation()
                    canvas.restoreToCount(es)
                }
            }
        } else if (node.children.isNotEmpty() && node.kind != KIND_SVG) {
            val clipSave = if (node.clipEnabled) {
                canvas.save().also {
                    canvas.clipRect(
                        node.clipX * density,
                        node.clipY * density,
                        (node.clipX + node.clipW) * density,
                        (node.clipY + node.clipH) * density,
                    )
                }
            } else {
                -1
            }
            val cullX = clipLeftDp.isFinite() && clipRightDp.isFinite()
            val cullY = clipTopDp.isFinite() && clipBottomDp.isFinite()
            for (cid in node.children) {
                val child = scene.nodes[cid] ?: continue
                val cgt = gestures.transformFor(child.id)
                val cdx = scene.transforms.dx(child) + (cgt?.tx ?: 0f)
                val cdy = scene.transforms.dy(child) + (cgt?.ty ?: 0f)
                val ch = cgt.heightOr(child.height)
                if (child.canCull(scene, cgt) && ((cullX && (child.x + cdx + child.width < clipLeftDp || child.x + cdx > clipRightDp)) ||
                    (cullY && (child.y + cdy + ch < clipTopDp || child.y + cdy > clipBottomDp)))) continue
                drawNode(
                    canvas,
                    child,
                    canCache = childrenCanCache,
                    cacheDepth = childCacheDepth,
                    clipLeftDp = if (cullX) clipLeftDp - (child.x + cdx) else Float.NEGATIVE_INFINITY,
                    clipRightDp = if (cullX) clipRightDp - (child.x + cdx) else Float.POSITIVE_INFINITY,
                    clipTopDp = if (cullY) clipTopDp - (child.y + cdy) else Float.NEGATIVE_INFINITY,
                    clipBottomDp = if (cullY) clipBottomDp - (child.y + cdy) else Float.POSITIVE_INFINITY,
                    suppressVideoPunch = suppressVideoPunch,
                )
            }
            if (clipSave >= 0) canvas.restoreToCount(clipSave)
        }

        primitives.drawBorders(canvas, node, wPx, hPx, hasRadius)

        if (alphaSave >= 0) canvas.restoreToCount(alphaSave)
    }

    override fun dispatchHoverEvent(event: MotionEvent): Boolean {
        if (ax.dispatchHoverEvent(event)) return true
        return super.dispatchHoverEvent(event)
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (ExactPredictiveBack.ENABLED) {
            val action = event.actionMasked
            if (swallowingTouchForPredictiveBack) {
                if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
                    swallowingTouchForPredictiveBack = false
                }
                return true
            }
            val pb = predictiveBack
            if (pb != null && pb.isActive && action != MotionEvent.ACTION_CANCEL) {
                if ((pb.phase == ExactPredictiveBack.Phase.SETTLING_CANCEL ||
                        pb.phase == ExactPredictiveBack.Phase.SETTLING_COMMIT) &&
                    action == MotionEvent.ACTION_DOWN
                ) {
                    cancelPredictiveBackImmediate()
                } else {
                    if (action == MotionEvent.ACTION_DOWN) {
                        swallowingTouchForPredictiveBack = true
                    }
                    return true
                }
            }
        }
        if (velocityTracker == null) velocityTracker = VelocityTracker.obtain()
        velocityTracker?.addMovement(event)

        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                if (flinging) {
                    flinging = false
                    scroller.abortAnimation()
                    removeCallbacks(flingRunnable)
                    val cur = scene.nodes[activeScrollId]
                    if (cur != null && (cur.scrollY < cur.quietLo || cur.scrollY > cur.quietHi)) {
                        maybeReportScroll(cur, force = false)
                    }
                }
                downX = event.x
                downY = event.y
                lastX = event.x
                lastY = event.y
                dragging = false
                activeScrollAxis = SCROLL_AXIS_NONE
                val hitX = event.x / density
                val hitY = event.y / density
                val hits = hitTest(hitX, hitY)
                downTargetId = hits.pressableId
                downTargetGen = hits.pressableGen
                downTargetRev = scene.revision
                downTargetLeftPx = hits.pressableX * density
                downTargetTopPx = hits.pressableY * density
                downTargetRightPx = (hits.pressableX + hits.pressableW) * density
                downTargetBottomPx = (hits.pressableY + hits.pressableH) * density
                activeScrollId = hits.scrollId
                downHit = hits
                if (passThroughUnclaimedTouches && downTargetId == 0 && activeScrollId == 0 && hits.gestureChain().isEmpty()) {
                    return false
                }
                if (gestures.hasGestures()) {
                    gestures.onTouchEvent(event, hits.gestureChain(), hits.scrollId)
                }
                val pressed = scene.nodes[downTargetId]
                if (downTargetId != 0 && pressed != null && hits.pressableW > 0f && hits.pressableH > 0f) {
                    rippleNodeId = downTargetId
                    rippleNodeGen = downTargetGen
                    rippleCorners[0] = pressed.radiusTL * density
                    rippleCorners[1] = pressed.radiusTR * density
                    rippleCorners[2] = pressed.radiusBR * density
                    rippleCorners[3] = pressed.radiusBL * density
                    ripple.press(
                        event.x,
                        event.y,
                        downTargetLeftPx,
                        downTargetTopPx,
                        hits.pressableW * density,
                        hits.pressableH * density,
                        rippleCorners,
                        primitives.contentColour(scene, pressed, ink()),
                        inScroller = activeScrollId != 0,
                    )
                }
                return true
            }
            MotionEvent.ACTION_POINTER_DOWN, MotionEvent.ACTION_POINTER_UP -> {
                if (gestures.hasGestures()) {
                    val decision = gestures.onTouchEvent(event, SceneNode.EMPTY_INTS, activeScrollId)
                    if (decision == GestureController.TouchDecision.CLAIMED) {
                        dragging = false
                        cancelActivePress()
                    }
                }
                return true
            }
            MotionEvent.ACTION_MOVE -> {
                if (gestures.hasGestures()) {
                    val decision = gestures.onTouchEvent(event, SceneNode.EMPTY_INTS, activeScrollId)
                    if (decision == GestureController.TouchDecision.CLAIMED) {
                        dragging = false
                        cancelActivePress()
                        lastX = event.x
                        lastY = event.y
                        return true
                    }
                }
                val dxPx = event.x - lastX
                val dyPx = event.y - lastY
                val totalDx = abs(event.x - downX)
                val totalDy = abs(event.y - downY)
                if (!dragging && exceededTouchSlop(totalDx, totalDy, touchSlop.toFloat())) {
                    val lock = downHit?.choose(scene, totalDx, totalDy) ?: ScrollAxisLock(0, SCROLL_AXIS_NONE)
                    if (gestures.reserveNamedPan(totalDx, totalDy, lock.nodeId != 0)) {
                        cancelActivePress()
                        return true
                    }
                    if (lock.nodeId != 0) {
                        activeScrollId = lock.nodeId
                        activeScrollAxis = lock.axis
                    }
                    dragging = true
                    cancelActivePress()
                } else if (downTargetId != 0 && !isPointInsideTargetWithSlop(
                        event.x,
                        event.y,
                        downTargetLeftPx,
                        downTargetTopPx,
                        downTargetRightPx,
                        downTargetBottomPx,
                        touchSlop.toFloat(),
                    )
                ) {
                    cancelActivePress()
                }
                if (dragging && activeScrollId != 0 && activeScrollAxis != SCROLL_AXIS_NONE) {
                    val node = scene.nodes[activeScrollId]
                    if (node != null) {
                        if (activeScrollAxis == SCROLL_AXIS_X) {
                            val prev = node.scrollX
                            val next = (prev - dxPx / density).coerceIn(0f, node.maxScrollX)
                            if (next != prev) {
                                node.scrollX = next
                                scrolledLocally(node)
                                reportVelocity(abs(dxPx) * 60f)
                                invalidate()
                            } else if (dxPx > 0 && prev <= 0f) {
                                leftEdge.onPull(dxPx / width.coerceAtLeast(1))
                                invalidate()
                            } else if (dxPx < 0 && prev >= node.maxScrollX) {
                                rightEdge.onPull(-dxPx / width.coerceAtLeast(1))
                                invalidate()
                            }
                        } else {
                            val prev = node.scrollY
                            val next = (prev - dyPx / density).coerceIn(0f, node.maxScrollY)
                            if (next != prev) {
                                node.scrollY = next
                                scrolledLocally(node)
                                maybeReportScroll(node, force = false)
                                reportVelocity(abs(dyPx) * 60f)
                                invalidate()
                            } else if (dyPx > 0 && prev <= 0f) {
                                topEdge.onPull(dyPx / height.coerceAtLeast(1))
                                invalidate()
                            } else if (dyPx < 0 && prev >= node.maxScrollY) {
                                bottomEdge.onPull(-dyPx / height.coerceAtLeast(1))
                                invalidate()
                            }
                        }
                    }
                }
                lastX = event.x
                lastY = event.y
                return true
            }
            MotionEvent.ACTION_UP -> {
                if (gestures.hasGestures()) {
                    val decision = gestures.onTouchEvent(event, SceneNode.EMPTY_INTS, activeScrollId)
                    if (decision == GestureController.TouchDecision.CLAIMED) {
                        dragging = false
                        cancelActivePress()
                        velocityTracker?.recycle()
                        velocityTracker = null
                        return true
                    }
                }
                if (dragging && activeScrollId != 0 && activeScrollAxis != SCROLL_AXIS_NONE) {
                    topEdge.onRelease()
                    bottomEdge.onRelease()
                    leftEdge.onRelease()
                    rightEdge.onRelease()
                    velocityTracker?.computeCurrentVelocity(1000, maxFlingVel.toFloat())
                    val node = scene.nodes[activeScrollId]
                    if (node != null && activeScrollAxis == SCROLL_AXIS_X) {
                        val vx = -(velocityTracker?.xVelocity ?: 0f)
                        if (abs(vx) >= minFlingVel && node.maxScrollX > 0f) {
                            val startXPx = (node.scrollX * density).roundToInt()
                            val startYPx = (node.scrollY * density).roundToInt()
                            val maxXPx = (node.maxScrollX * density).roundToInt()
                            scroller.fling(startXPx, startYPx, vx.roundToInt(), 0, 0, maxXPx, startYPx, startYPx)
                            flinging = true
                            reportVelocity(vx)
                            postOnAnimation(flingRunnable)
                        } else {
                            reportVelocity(0f)
                        }
                    } else if (node != null) {
                        val vy = -(velocityTracker?.yVelocity ?: 0f)
                        if (abs(vy) >= minFlingVel && node.maxScrollY > 0f) {
                            val startXPx = (node.scrollX * density).roundToInt()
                            val startYPx = (node.scrollY * density).roundToInt()
                            val maxYPx = (node.maxScrollY * density).roundToInt()
                            scroller.fling(startXPx, startYPx, 0, vy.roundToInt(), startXPx, startXPx, 0, maxYPx)
                            flinging = true
                            reportVelocity(vy)
                            postOnAnimation(flingRunnable)
                        } else {
                            reportVelocity(0f)
                            flushDeferredScroll()
                        }
                    } else {
                        reportVelocity(0f)
                        flushDeferredScroll()
                    }
                } else if (shouldFirePressOnUp(
                        dragging = dragging,
                        downTargetId = downTargetId,
                        downTargetGen = downTargetGen,
                        scene = scene,
                        downX = downX,
                        downY = downY,
                        upX = event.x,
                        upY = event.y,
                        targetLeftPx = downTargetLeftPx,
                        targetTopPx = downTargetTopPx,
                        targetRightPx = downTargetRightPx,
                        targetBottomPx = downTargetBottomPx,
                        touchSlopPx = touchSlop.toFloat(),
                    )
                ) {
                    ripple.release()
                    onPress(downTargetRev, downTargetId, downTargetGen)
                } else if (downTargetId != 0 && rippleNodeId == downTargetId) {
                    clearPressRipple()
                }
                dragging = false
                activeScrollAxis = SCROLL_AXIS_NONE
                downHit = null
                downTargetId = 0
                downTargetGen = 0
                velocityTracker?.recycle()
                velocityTracker = null
                return true
            }
            MotionEvent.ACTION_CANCEL -> {
                if (gestures.hasGestures()) {
                    gestures.onTouchEvent(event, SceneNode.EMPTY_INTS, activeScrollId)
                }
                dragging = false
                activeScrollAxis = SCROLL_AXIS_NONE
                downHit = null
                cancelActivePress()
                topEdge.onRelease()
                bottomEdge.onRelease()
                leftEdge.onRelease()
                rightEdge.onRelease()
                reportVelocity(0f)
                flushDeferredScroll()
                velocityTracker?.recycle()
                velocityTracker = null
                return true
            }
        }
        return super.onTouchEvent(event)
    }

    private fun hitTest(xDp: Float, yDp: Float): CanvasHitResult =
        hitTestScene(scene, renderRootOverride, gestures::transformFor, xDp, yDp)

    fun enableImmediateLiveAnnouncements() {
        ax.enableImmediateLiveAnnouncements()
    }

    fun syncAccessibilityTrackingBeforeDelta() {
        ax.syncTrackingBeforeDelta()
    }

    fun onSurfaceActivityChanged(active: Boolean) {
        ax.onSurfaceActivityChanged(active)
    }

    override fun onWindowVisibilityChanged(visibility: Int) {
        super.onWindowVisibilityChanged(visibility)
        ax.onSurfaceVisibilityChanged(visibility == VISIBLE)
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        if (ExactPredictiveBack.ENABLED && (w != oldw || h != oldh)) {
            pbRender?.discardExitSnapshot()
            if (predictiveBack?.isActive == true) notifyPredictiveBackTransform()
        }
        if ((w != oldw || h != oldh) && w > 0 && h > 0) {
            ax.onVisibilityGeometryChanged()
        }
    }

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        super.onLayout(changed, left, top, right, bottom)
        if (changed) ax.markGeometryStale()
        if (right > left && bottom > top) {
            ax.onLaidOut()
        }
    }

    override fun onDetachedFromWindow() {
        if (ExactPredictiveBack.ENABLED) cancelPredictiveBackImmediate(clearGestureFence = true)
        clearPressRipple()
        ax.detach()
        super.onDetachedFromWindow()
        symbols.clear()
    }

    override fun getAccessibilityNodeProvider(): AccessibilityNodeProvider = ax

    internal fun focusedAccessibilityTarget(): Long = ax.focusedTarget()

    internal fun restoreAccessibilityTarget(packed: Long): Boolean = ax.restoreFocusTarget(packed)

    internal fun exportAccessibilityLiveState(): CanvasAccessibility.SavedLiveTrackingState = ax.exportLiveState()

    internal fun importAccessibilityLiveState(state: CanvasAccessibility.SavedLiveTrackingState?) = ax.importLiveState(state)

    internal data class ScrollAxisLock(val nodeId: Int, val axis: Int)
    internal data class ScrollStepResult(val nextX: Float, val nextY: Float)

    internal companion object {
        private const val MAX_RENDER_NODE_PX = 4096f
        const val SCROLL_AXIS_NONE = 0
        const val SCROLL_AXIS_Y = 1
        const val SCROLL_AXIS_X = 2

        fun exceededTouchSlop(totalDxPx: Float, totalDyPx: Float, touchSlopPx: Float): Boolean =
            totalDxPx * totalDxPx + totalDyPx * totalDyPx > touchSlopPx * touchSlopPx

        fun isUnboundedQuiet(quietLo: Float, quietHi: Float): Boolean =
            quietLo == Float.NEGATIVE_INFINITY && quietHi == Float.POSITIVE_INFINITY

        fun shouldWakeForScroll(
            y: Float,
            quietLo: Float,
            quietHi: Float,
            force: Boolean,
        ): Boolean {
            if (isUnboundedQuiet(quietLo, quietHi)) return false
            if (force) return true
            return y < quietLo || y > quietHi
        }

        fun isPointInsideTargetWithSlop(
            xPx: Float,
            yPx: Float,
            leftPx: Float,
            topPx: Float,
            rightPx: Float,
            bottomPx: Float,
            slopPx: Float,
        ): Boolean = xPx >= leftPx - slopPx &&
            xPx <= rightPx + slopPx &&
            yPx >= topPx - slopPx &&
            yPx <= bottomPx + slopPx

        /** Walks ancestors up to [rootOverride] (if set) so covered routes and hidden dialog roots end the wave. */
        fun isRippleTargetLive(
            scene: SceneState,
            nodeId: Int,
            generation: Int,
            rootOverride: Int = 0,
        ): Boolean {
            if (nodeId == 0) return false
            var node = scene.nodes[nodeId] ?: return false
            if (node.generation != generation || node.inert) return false
            val maxSteps = scene.nodes.size
            var steps = 0
            while (steps <= maxSteps) {
                val allowDialogRoot = rootOverride != 0 && node.id == rootOverride
                if (node.isCovered ||
                    (node.isDialogRoot && !allowDialogRoot) ||
                    node.opacity <= 0f
                ) {
                    return false
                }
                if (allowDialogRoot) return true
                val pid = node.parentId
                if (pid == 0) return rootOverride == 0
                if (pid == node.id) return false
                node = scene.nodes[pid] ?: return rootOverride == 0
                steps++
            }
            return false
        }

        fun shouldFirePressOnUp(
            dragging: Boolean,
            downTargetId: Int,
            downTargetGen: Int,
            scene: SceneState,
            downX: Float,
            downY: Float,
            upX: Float,
            upY: Float,
            targetLeftPx: Float,
            targetTopPx: Float,
            targetRightPx: Float,
            targetBottomPx: Float,
            touchSlopPx: Float,
        ): Boolean {
            if (dragging || downTargetId == 0) return false
            if (exceededTouchSlop(abs(upX - downX), abs(upY - downY), touchSlopPx)) return false
            if (!isPointInsideTargetWithSlop(upX, upY, targetLeftPx, targetTopPx, targetRightPx, targetBottomPx, touchSlopPx)) {
                return false
            }
            val live = scene.nodes[downTargetId] ?: return false
            return !live.inert && !live.isDisabled && !live.isPointerNone && live.isPressable && live.generation == downTargetGen
        }

        fun pickScrollAxisLock(
            scene: SceneState,
            scrollChain: IntArray,
            fallbackScrollId: Int,
            totalDxPx: Float,
            totalDyPx: Float,
        ): ScrollAxisLock {
            val preferHorizontal = totalDxPx > totalDyPx
            if (preferHorizontal) {
                for (id in scrollChain) {
                    val n = scene.nodes[id] ?: continue
                    if (n.canScrollX) return ScrollAxisLock(id, SCROLL_AXIS_X)
                }
                for (id in scrollChain) {
                    val n = scene.nodes[id] ?: continue
                    if (n.canScrollY) return ScrollAxisLock(id, SCROLL_AXIS_Y)
                }
            } else {
                for (id in scrollChain) {
                    val n = scene.nodes[id] ?: continue
                    if (n.canScrollY) return ScrollAxisLock(id, SCROLL_AXIS_Y)
                }
                for (id in scrollChain) {
                    val n = scene.nodes[id] ?: continue
                    if (n.canScrollX) return ScrollAxisLock(id, SCROLL_AXIS_X)
                }
            }
            val fallback = scene.nodes[fallbackScrollId]
            if (fallback != null && fallback.isScrollable) {
                if (fallback.canScrollX && (!fallback.canScrollY || preferHorizontal)) {
                    return ScrollAxisLock(fallbackScrollId, SCROLL_AXIS_X)
                }
                if (fallback.canScrollY) return ScrollAxisLock(fallbackScrollId, SCROLL_AXIS_Y)
                return ScrollAxisLock(fallbackScrollId, if (preferHorizontal) SCROLL_AXIS_X else SCROLL_AXIS_Y)
            }
            return ScrollAxisLock(0, SCROLL_AXIS_NONE)
        }

        // Forward and backward prefer a vertical page. A directional request never switches axes.
        fun accessibilityScrollAxis(node: SceneNode, forward: Boolean, axis: Int): Int {
            if (axis != SCROLL_AXIS_X && node.canScrollY) {
                val remaining = if (forward) node.maxScrollY - node.scrollY else node.scrollY
                if (remaining > 0.5f) return SCROLL_AXIS_Y
            }
            if (axis != SCROLL_AXIS_Y && node.canScrollX) {
                val remaining = if (forward) node.maxScrollX - node.scrollX else node.scrollX
                if (remaining > 0.5f) return SCROLL_AXIS_X
            }
            return SCROLL_AXIS_NONE
        }

        fun computeAccessibilityScrollStep(
            node: SceneNode,
            forward: Boolean,
            axis: Int = SCROLL_AXIS_NONE,
        ): ScrollStepResult? {
            val direction = if (forward) 1f else -1f
            return when (accessibilityScrollAxis(node, forward, axis)) {
                SCROLL_AXIS_Y -> {
                    val page = (node.height * 0.8f).coerceAtLeast(1f)
                    ScrollStepResult(node.scrollX, (node.scrollY + direction * page).coerceIn(0f, node.maxScrollY))
                }
                SCROLL_AXIS_X -> {
                    val page = (node.width * 0.8f).coerceAtLeast(1f)
                    ScrollStepResult((node.scrollX + direction * page).coerceIn(0f, node.maxScrollX), node.scrollY)
                }
                else -> null
            }
        }
    }
}

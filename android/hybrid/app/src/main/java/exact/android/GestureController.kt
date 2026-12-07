package exact.android

import android.os.Build
import android.os.SystemClock
import android.view.Choreographer
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import kotlin.math.abs
import kotlin.math.ceil

/**
 * UI-thread session-scoped gesture controller for the Android hybrid canvas (LLP 1215.002).
 *
 * Bridges Contract `gesture="..."` specs to Rust `HybridGestureSession`, drives 60/90/120Hz
 * springs via a shared `Choreographer.FrameCallback` (halting cleanly at rest), handles
 * multi-touch transforms in untransformed node-center coordinates, coordinates continuous
 * `scroll=handoff` with `ExactCanvasView`, and triggers zero-permission Android haptics.
 */
class GestureController(
    private val hostView: View,
    private val scene: SceneState,
    private val density: Float,
    private val touchSlopDp: Float,
    private val onCommit: (Int, Int, String) -> Unit,
) {
    class TransformState {
        var tx: Float = 0f
        var ty: Float = 0f
        var scale: Float = 1f
        var rotateDeg: Float = 0f
        var opacity: Float = 1f
        var heightOverride: Float = Float.NaN

        fun hasNonIdentity(): Boolean =
            abs(tx) > 0.01f ||
                abs(ty) > 0.01f ||
                abs(scale - 1f) > 0.0005f ||
                abs(rotateDeg) > 0.01f ||
                abs(opacity - 1f) > 0.002f
    }

    enum class TouchDecision {
        PASS_THROUGH,
        CLAIMED,
        HANDOFF_SCROLL,
    }

    private enum class HandoffMode { NONE, UNDECIDED, SHEET, SCROLL }

    private var handle: Long = 0L
    private val registeredSpecs = HashMap<Int, String>(8)
    private val gestureIds = HashMap<Int, Int>(8)
    private val transforms = HashMap<Int, TransformState>(8)
    private val handoffBounds = HashMap<Int, FloatArray>(4)
    private val tmp6 = DoubleArray(6)
    private val tmp2 = DoubleArray(2)
    private val startNs = SystemClock.uptimeMillis() * 1_000_000L
    private var lastNowS = 0.0

    private var animating = false
    private var activeHitChain: LongArray = EMPTY_LONGS
    private var activeTargetNodeId: Int = 0
    private var anchorCenterXDp: Float = 0f
    private var anchorCenterYDp: Float = 0f
    private var gestureRecognized = false
    private val activePointerIds = ArrayList<Int>(4)

    // Continuous scroll=handoff coordination with ExactCanvasView's inner scrollable.
    private var handoffMode = HandoffMode.NONE
    private var handoffSheetId = 0
    private var handoffScrollId = 0
    private var handoffDownY = 0f
    private var handoffLastY = 0f
    private var handoffPointerId = -1

    private val frameCallback = object : Choreographer.FrameCallback {
        override fun doFrame(frameTimeNanos: Long) {
            if (!animating || handle == 0L) {
                animating = false
                return
            }
            val nowS = nowSeconds()
            Native.gestureAdvance(handle, nowS)
            drainHaptics()
            var anyActive = false
            for (nodeId in registeredSpecs.keys) {
                val active = Native.gestureSampleTransform(handle, nodeId.toLong(), nowS, tmp6)
                val tr = transforms.getOrPut(nodeId) { TransformState() }
                tr.tx = tmp6[0].toFloat()
                tr.ty = tmp6[1].toFloat()
                tr.scale = tmp6[2].toFloat().coerceAtLeast(0.05f)
                tr.rotateDeg = tmp6[3].toFloat()
                tr.opacity = tmp6[4].toFloat().coerceIn(0f, 1f)
                tr.heightOverride = if (tmp6[5].isFinite() && tmp6[5] > 0.0) tmp6[5].toFloat() else Float.NaN
                if (active) anyActive = true
            }
            hostView.invalidate()
            if (anyActive) {
                Choreographer.getInstance().postFrameCallback(this)
            } else {
                animating = false
            }
        }
    }

    fun hasGestures(): Boolean = registeredSpecs.isNotEmpty()

    fun transformFor(nodeId: Int): TransformState? = transforms[nodeId]

    fun syncFromScene() {
        if (scene.gestureNodeIds.isEmpty() && registeredSpecs.isEmpty()) return
        if (handle == 0L && scene.gestureNodeIds.isNotEmpty()) {
            handle = Native.gestureCreate(touchSlopDp.toDouble())
        }
        val h = handle
        if (h == 0L) return

        val it = registeredSpecs.entries.iterator()
        while (it.hasNext()) {
            val (id, oldSpec) = it.next()
            val curSpec = if (scene.gestureNodeIds.contains(id)) scene.nodes[id]?.gestureSpec ?: "" else ""
            if (curSpec.isEmpty() || curSpec != oldSpec) {
                Native.gestureDetachNode(h, id.toLong())
                it.remove()
                gestureIds.remove(id)
                transforms.remove(id)
                handoffBounds.remove(id)
            }
        }

        for (id in scene.gestureNodeIds) {
            val node = scene.nodes[id] ?: continue
            val spec = node.gestureSpec
            if (spec.isEmpty()) continue
            if (registeredSpecs[id] != spec) {
                val gid = Native.gestureRegisterDsl(h, id.toLong(), spec)
                if (gid > 0) {
                    registeredSpecs[id] = spec
                    gestureIds[id] = gid
                    transforms.getOrPut(id) { TransformState() }
                    if (Native.gestureHandoffBounds(h, id.toLong(), tmp2)) {
                        handoffBounds[id] = floatArrayOf(tmp2[0].toFloat(), tmp2[1].toFloat())
                    }
                }
            }
            val smask = node.gestureStyleMask
            if (smask != 0 && registeredSpecs.containsKey(id)) {
                val nowS = nowSeconds()
                var wake = false
                if ((smask and (1 shl 0)) != 0) {
                    if (Native.gestureObserveStyle(h, id.toLong(), 0, node.gestureAuthoredTx.toDouble(), node.gestureAuthoredTy.toDouble(), nowS)) wake = true
                }
                if ((smask and (1 shl 1)) != 0) {
                    if (Native.gestureObserveStyle(h, id.toLong(), 1, node.gestureAuthoredScale.toDouble(), 0.0, nowS)) wake = true
                }
                if ((smask and (1 shl 2)) != 0) {
                    if (Native.gestureObserveStyle(h, id.toLong(), 2, node.gestureAuthoredRot.toDouble(), 0.0, nowS)) wake = true
                }
                if ((smask and (1 shl 3)) != 0) {
                    if (Native.gestureObserveStyle(h, id.toLong(), 3, node.gestureAuthoredOpacity.toDouble(), 0.0, nowS)) wake = true
                }
                if ((smask and (1 shl 4)) != 0) {
                    if (Native.gestureObserveStyle(h, id.toLong(), 4, node.gestureAuthoredHeight.toDouble(), 0.0, nowS)) wake = true
                }
                if (wake) ensureAnimating()
            }
        }

        if (registeredSpecs.isEmpty()) {
            stopAnimation()
        }
    }

    fun onTouchEvent(
        event: MotionEvent,
        hitGestureChain: IntArray,
        hitScrollId: Int,
    ): TouchDecision {
        val h = handle
        if (h == 0L || registeredSpecs.isEmpty()) return TouchDecision.PASS_THROUGH

        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                resetTouchState()
                if (hitGestureChain.isEmpty()) return TouchDecision.PASS_THROUGH

                activeHitChain = LongArray(hitGestureChain.size) { hitGestureChain[it].toLong() }
                activeTargetNodeId = hitGestureChain[0]
                computeUntransformedCenter(activeTargetNodeId)

                val sheetId = findHandoffSheet(hitGestureChain)
                val pid = event.getPointerId(0)
                activePointerIds.add(pid)
                val nowS = nowSeconds()

                if (sheetId != 0 && hitScrollId != 0 && sheetId != hitScrollId) {
                    handoffSheetId = sheetId
                    handoffScrollId = hitScrollId
                    handoffDownY = event.y
                    handoffLastY = event.y
                    handoffPointerId = pid
                    val bounds = handoffBounds[sheetId]!!
                    val minDetent = bounds[0]
                    val sheetTy = transforms[sheetId]?.ty ?: 0f
                    val scrollY = scene.nodes[hitScrollId]?.scrollY ?: 0f
                    val atFull = sheetTy <= minDetent + 2.0f

                    if (atFull && scrollY > 0.5f) {
                        handoffMode = HandoffMode.SCROLL
                        return TouchDecision.HANDOFF_SCROLL
                    } else if (atFull) {
                        handoffMode = HandoffMode.UNDECIDED
                        stepPointer(pid, PHASE_DOWN, event.x, event.y, nowS, activeHitChain)
                        return TouchDecision.HANDOFF_SCROLL
                    } else {
                        handoffMode = HandoffMode.SHEET
                        stepPointer(pid, PHASE_DOWN, event.x, event.y, nowS, activeHitChain)
                        return TouchDecision.PASS_THROUGH
                    }
                }

                stepPointer(pid, PHASE_DOWN, event.x, event.y, nowS, activeHitChain)
                return TouchDecision.PASS_THROUGH
            }

            MotionEvent.ACTION_POINTER_DOWN -> {
                if (activeHitChain.isEmpty()) return TouchDecision.PASS_THROUGH
                val idx = event.actionIndex
                val pid = event.getPointerId(idx)
                if (!activePointerIds.contains(pid)) activePointerIds.add(pid)
                val st = stepPointer(pid, PHASE_DOWN, event.getX(idx), event.getY(idx), nowSeconds(), activeHitChain)
                if (st == STATE_BEGAN || st == STATE_CHANGED || activePointerIds.size >= 2) {
                    gestureRecognized = true
                }
                return if (gestureRecognized) TouchDecision.CLAIMED else TouchDecision.PASS_THROUGH
            }

            MotionEvent.ACTION_MOVE -> {
                if (activeHitChain.isEmpty()) return TouchDecision.PASS_THROUGH
                val nowS = nowSeconds()

                if (handoffMode != HandoffMode.NONE) {
                    return stepHandoffMove(event, nowS)
                }

                var recognizedNow = gestureRecognized
                for (i in 0 until event.pointerCount) {
                    val pid = event.getPointerId(i)
                    if (!activePointerIds.contains(pid)) continue
                    val st = stepPointer(pid, PHASE_MOVE, event.getX(i), event.getY(i), nowS, EMPTY_LONGS)
                    if (st == STATE_BEGAN || st == STATE_CHANGED) {
                        recognizedNow = true
                    }
                }
                gestureRecognized = recognizedNow
                if (gestureRecognized) {
                    sampleAllNow(nowS)
                    ensureAnimating()
                    return TouchDecision.CLAIMED
                }
                return TouchDecision.PASS_THROUGH
            }

            MotionEvent.ACTION_POINTER_UP -> {
                if (activeHitChain.isEmpty()) return TouchDecision.PASS_THROUGH
                val idx = event.actionIndex
                val pid = event.getPointerId(idx)
                activePointerIds.remove(pid)
                val nowS = nowSeconds()
                stepPointer(pid, PHASE_UP, event.getX(idx), event.getY(idx), nowS, EMPTY_LONGS)
                drainCommits()
                sampleAllNow(nowS)
                ensureAnimating()
                return if (gestureRecognized) TouchDecision.CLAIMED else TouchDecision.PASS_THROUGH
            }

            MotionEvent.ACTION_UP -> {
                if (activeHitChain.isEmpty()) return TouchDecision.PASS_THROUGH
                val nowS = nowSeconds()
                if (handoffMode == HandoffMode.SCROLL) {
                    resetTouchState()
                    return TouchDecision.HANDOFF_SCROLL
                }
                if (handoffMode == HandoffMode.UNDECIDED) {
                    val pid = event.getPointerId(0)
                    stepPointer(pid, PHASE_CANCEL, event.x, event.y, nowS, EMPTY_LONGS)
                    resetTouchState()
                    return TouchDecision.PASS_THROUGH
                }
                val wasRecognized = gestureRecognized
                val idx = event.actionIndex
                val pid = event.getPointerId(idx)
                stepPointer(pid, PHASE_UP, event.getX(idx), event.getY(idx), nowS, EMPTY_LONGS)
                drainCommits()
                sampleAllNow(nowS)
                ensureAnimating()
                resetTouchState()
                return if (wasRecognized) TouchDecision.CLAIMED else TouchDecision.PASS_THROUGH
            }

            MotionEvent.ACTION_CANCEL -> {
                if (activeHitChain.isEmpty()) return TouchDecision.PASS_THROUGH
                val nowS = nowSeconds()
                if (handoffMode != HandoffMode.SCROLL) {
                    for (pid in activePointerIds) {
                        stepPointer(pid, PHASE_CANCEL, event.x, event.y, nowS, EMPTY_LONGS)
                    }
                    sampleAllNow(nowS)
                    ensureAnimating()
                }
                resetTouchState()
                return TouchDecision.PASS_THROUGH
            }
        }
        return TouchDecision.PASS_THROUGH
    }

    private fun stepHandoffMove(event: MotionEvent, nowS: Double): TouchDecision {
        val scrollNode = scene.nodes[handoffScrollId]
        val dyPx = event.y - handoffLastY
        handoffLastY = event.y
        val totalDyDp = (event.y - handoffDownY) / density
        val pid = if (handoffPointerId >= 0) handoffPointerId else event.getPointerId(0)

        when (handoffMode) {
            HandoffMode.UNDECIDED -> {
                if (abs(totalDyDp) < touchSlopDp * 0.5f) {
                    stepPointer(pid, PHASE_MOVE, event.x, event.y, nowS, EMPTY_LONGS)
                    return TouchDecision.HANDOFF_SCROLL
                }
                if (totalDyDp < 0f) {
                    // Dragging UP while already at Full -> scroll inner list!
                    stepPointer(pid, PHASE_CANCEL, event.x, event.y, nowS, EMPTY_LONGS)
                    handoffMode = HandoffMode.SCROLL
                    return TouchDecision.HANDOFF_SCROLL
                } else {
                    // Dragging DOWN at top of inner list -> pull sheet down!
                    handoffMode = HandoffMode.SHEET
                    gestureRecognized = true
                    stepPointer(pid, PHASE_MOVE, event.x, event.y, nowS, EMPTY_LONGS)
                    sampleAllNow(nowS)
                    ensureAnimating()
                    return TouchDecision.CLAIMED
                }
            }

            HandoffMode.SCROLL -> {
                val curScrollY = scrollNode?.scrollY ?: 0f
                if (curScrollY <= 0.5f && dyPx > 1f) {
                    // Seamless continuous handoff from top of inner scroll -> pull sheet down!
                    handoffMode = HandoffMode.SHEET
                    gestureRecognized = true
                    stepPointer(pid, PHASE_DOWN, event.x, event.y, nowS, activeHitChain)
                    stepPointer(pid, PHASE_MOVE, event.x, event.y + touchSlopDp * density, nowS, EMPTY_LONGS)
                    sampleAllNow(nowS)
                    ensureAnimating()
                    return TouchDecision.CLAIMED
                }
                return TouchDecision.HANDOFF_SCROLL
            }

            HandoffMode.SHEET -> {
                val st = stepPointer(pid, PHASE_MOVE, event.x, event.y, nowS, EMPTY_LONGS)
                if (st == STATE_BEGAN || st == STATE_CHANGED) {
                    gestureRecognized = true
                }
                sampleAllNow(nowS)
                ensureAnimating()
                return if (gestureRecognized) TouchDecision.CLAIMED else TouchDecision.PASS_THROUGH
            }

            HandoffMode.NONE -> return TouchDecision.PASS_THROUGH
        }
    }

    private fun findHandoffSheet(chain: IntArray): Int {
        for (id in chain) {
            if (handoffBounds.containsKey(id)) return id
        }
        return 0
    }

    private fun computeUntransformedCenter(nodeId: Int) {
        val node = scene.nodes[nodeId] ?: run {
            anchorCenterXDp = 0f
            anchorCenterYDp = 0f
            return
        }
        var ax = node.x + node.width * 0.5f
        var ay = node.y + node.height * 0.5f
        var pid = node.parentId
        var steps = 0
        while (pid != 0 && steps < 64) {
            val p = scene.nodes[pid] ?: break
            ax += p.x
            ay += p.y - if (p.isScrollable) p.scrollY else 0f
            pid = p.parentId
            steps++
        }
        anchorCenterXDp = ax
        anchorCenterYDp = ay
    }

    private fun stepPointer(
        pointerId: Int,
        phase: Int,
        xPx: Float,
        yPx: Float,
        timeS: Double,
        hitNodes: LongArray,
    ): Int {
        val h = handle
        if (h == 0L) return STATE_POSSIBLE
        val xDp = (xPx / density).toDouble()
        val yDp = (yPx / density).toDouble()
        val relX = xDp - anchorCenterXDp.toDouble()
        val relY = yDp - anchorCenterYDp.toDouble()
        val viewWDp = (hostView.width / density).toDouble().coerceAtLeast(1.0)
        val isRtl = hostView.layoutDirection == View.LAYOUT_DIRECTION_RTL
        val left = xDp.coerceAtLeast(0.0)
        val right = (viewWDp - xDp).coerceAtLeast(0.0)
        val leading = if (isRtl) right else left
        val trailing = if (isRtl) left else right
        val state = Native.gestureStepPointer(
            h, pointerId, phase, relX, relY, timeS, leading, trailing, hitNodes,
        )
        drainHaptics()
        drainCommits()
        scheduleDeadline(timeS)
        return state
    }

    private var pendingDeadlineS = -1.0
    private val deadlineRunnable = Runnable {
        val h = handle
        val target = pendingDeadlineS
        pendingDeadlineS = -1.0
        if (h == 0L || target < 0.0) return@Runnable
        val advanceS = maxOf(nowSeconds(), target)
        lastNowS = advanceS
        val st = Native.gestureAdvance(h, advanceS)
        if (st == STATE_BEGAN || st == STATE_CHANGED) {
            gestureRecognized = true
            ensureAnimating()
        }
        drainHaptics()
        drainCommits()
        sampleAllNow(advanceS)
        scheduleDeadline(advanceS)
    }

    private fun scheduleDeadline(nowS: Double) {
        hostView.removeCallbacks(deadlineRunnable)
        pendingDeadlineS = -1.0
        val h = handle
        if (h == 0L) return
        val d = Native.gestureNextDeadline(h)
        if (d < 0.0) return
        pendingDeadlineS = d
        val delayMs = ceil((d - nowS) * 1000.0).toLong().coerceAtLeast(1L)
        hostView.postDelayed(deadlineRunnable, delayMs)
    }

    private fun sampleAllNow(nowS: Double) {
        val h = handle
        if (h == 0L) return
        for (nodeId in registeredSpecs.keys) {
            Native.gestureSampleTransform(h, nodeId.toLong(), nowS, tmp6)
            val tr = transforms.getOrPut(nodeId) { TransformState() }
            tr.tx = tmp6[0].toFloat()
            tr.ty = tmp6[1].toFloat()
            tr.scale = tmp6[2].toFloat().coerceAtLeast(0.05f)
            tr.rotateDeg = tmp6[3].toFloat()
            tr.opacity = tmp6[4].toFloat().coerceIn(0f, 1f)
            tr.heightOverride = if (tmp6[5].isFinite() && tmp6[5] > 0.0) tmp6[5].toFloat() else Float.NaN
        }
        hostView.invalidate()
    }

    private fun drainCommits() {
        val h = handle
        if (h == 0L) return
        val flat = Native.gestureTakeCommits(h) ?: return
        var i = 0
        while (i + 2 < flat.size) {
            val nodeId = flat[i].toIntOrNull()
            val wireKind = flat[i + 1].toIntOrNull()
            val payload = flat[i + 2]
            i += 3
            if (nodeId != null && wireKind != null) {
                onCommit(nodeId, wireKind, payload)
            }
        }
    }

    private fun drainHaptics() {
        val h = handle
        if (h == 0L) return
        val cues = Native.gestureTakeHaptics(h) ?: return
        for (wire in cues) {
            val constant = when (wire) {
                0 -> HapticFeedbackConstants.CLOCK_TICK
                1 -> HapticFeedbackConstants.KEYBOARD_TAP
                2 -> HapticFeedbackConstants.CONTEXT_CLICK
                else -> if (Build.VERSION.SDK_INT >= 30) {
                    HapticFeedbackConstants.CONFIRM
                } else {
                    HapticFeedbackConstants.CONTEXT_CLICK
                }
            }
            hostView.performHapticFeedback(constant)
        }
    }

    private fun ensureAnimating() {
        if (!animating && handle != 0L && registeredSpecs.isNotEmpty()) {
            animating = true
            Choreographer.getInstance().postFrameCallback(frameCallback)
        }
    }

    private fun stopAnimation() {
        if (animating) {
            animating = false
            Choreographer.getInstance().removeFrameCallback(frameCallback)
        }
    }

    private fun resetTouchState() {
        activeHitChain = EMPTY_LONGS
        activeTargetNodeId = 0
        gestureRecognized = false
        activePointerIds.clear()
        handoffMode = HandoffMode.NONE
        handoffSheetId = 0
        handoffScrollId = 0
        handoffPointerId = -1
    }

    private fun nowSeconds(): Double {
        val t = ((SystemClock.uptimeMillis() * 1_000_000L - startNs).coerceAtLeast(0L)) / 1_000_000_000.0
        if (t > lastNowS) lastNowS = t
        return lastNowS
    }

    fun destroy() {
        hostView.removeCallbacks(deadlineRunnable)
        pendingDeadlineS = -1.0
        stopAnimation()
        val h = handle
        handle = 0L
        if (h != 0L) {
            Native.gestureDestroy(h)
        }
        registeredSpecs.clear()
        gestureIds.clear()
        transforms.clear()
        handoffBounds.clear()
    }

    companion object {
        private val EMPTY_LONGS = LongArray(0)
        private const val PHASE_DOWN = 0
        private const val PHASE_MOVE = 1
        private const val PHASE_UP = 2
        private const val PHASE_CANCEL = 3

        private const val STATE_POSSIBLE = 0
        private const val STATE_BEGAN = 1
        private const val STATE_CHANGED = 2
    }
}

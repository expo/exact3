package exact.android

import android.content.Context
import android.graphics.Canvas
import android.graphics.Outline
import android.graphics.Path
import android.graphics.Rect
import android.os.Build
import android.os.SystemClock
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.view.ViewOutlineProvider
import android.view.accessibility.AccessibilityNodeInfo
import android.widget.EditText
import android.widget.FrameLayout
import java.nio.ByteBuffer
import kotlin.math.min
import kotlin.math.roundToInt

internal class ExactNativeContainer(context: Context) : FrameLayout(context) {
    var blockInteraction: Boolean = false
    var touchClipRect: Rect? = null
    var ancestorScrollAxes: (() -> Int)? = null
    var forwardTouchToCanvas: ((MotionEvent) -> Boolean)? = null
    private var clipQuadPx: FloatArray? = null
    private val clipPath = Path()
    private var cornerRadiiPx: FloatArray? = null
    private var clipCornerViaPath: Boolean = false
    private val cornerClipPath = Path()
    private var touchInProgress: Boolean = false
    private var childDisallowedIntercept: Boolean = false
    private var handedOffToCanvas: Boolean = false
    private var downRawX: Float = 0f
    private var downRawY: Float = 0f
    private var downTimeMs: Long = 0L
    private val touchSlopPx: Float = ViewConfiguration.get(context).scaledTouchSlop.toFloat()

    fun setCornerRadiiPx(rTL: Float, rTR: Float, rBR: Float, rBL: Float, drawViaPath: Boolean) {
        val maxPx = maxOf(rTL, rTR, rBR, rBL)
        if (maxPx > 0.5f) {
            cornerRadiiPx = floatArrayOf(rTL, rTL, rTR, rTR, rBR, rBR, rBL, rBL)
            clipCornerViaPath = drawViaPath
        } else {
            cornerRadiiPx = null
            clipCornerViaPath = false
        }
        rebuildCornerClipPath(width, height)
        invalidate()
    }

    private fun rebuildCornerClipPath(w: Int, h: Int) {
        cornerClipPath.reset()
        val radii = cornerRadiiPx
        if (clipCornerViaPath && radii != null && w > 0 && h > 0) {
            cornerClipPath.addRoundRect(0f, 0f, w.toFloat(), h.toFloat(), radii, Path.Direction.CW)
        }
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        if (clipCornerViaPath) rebuildCornerClipPath(w, h)
    }

    fun setClipQuadPx(quad: FloatArray?) {
        clipQuadPx = quad
        clipPath.reset()
        if (quad != null && quad.size >= 6 && quad.size % 2 == 0) {
            clipPath.moveTo(quad[0], quad[1])
            var idx = 2
            while (idx < quad.size) {
                clipPath.lineTo(quad[idx], quad[idx + 1])
                idx += 2
            }
            clipPath.close()
        }
        invalidate()
    }

    override fun requestDisallowInterceptTouchEvent(disallowIntercept: Boolean) {
        childDisallowedIntercept = disallowIntercept
        super.requestDisallowInterceptTouchEvent(disallowIntercept)
    }

    fun cancelActiveTouch() {
        if (!touchInProgress) return
        touchInProgress = false
        val now = SystemClock.uptimeMillis()
        val cancel = MotionEvent.obtain(now, now, MotionEvent.ACTION_CANCEL, 0f, 0f, 0)
        try {
            super.dispatchTouchEvent(cancel)
        } finally {
            cancel.recycle()
        }
    }

    fun cancelHandedOffTouch() {
        if (!handedOffToCanvas) return
        handedOffToCanvas = false
        childDisallowedIntercept = false
        val forward = forwardTouchToCanvas ?: return
        val now = SystemClock.uptimeMillis()
        val cancel = MotionEvent.obtain(downTimeMs, now, MotionEvent.ACTION_CANCEL, downRawX, downRawY, 0)
        try {
            forward(cancel)
        } finally {
            cancel.recycle()
        }
    }

    override fun onDetachedFromWindow() {
        cancelHandedOffTouch()
        super.onDetachedFromWindow()
    }

    private fun pointOutsideClip(x: Float, y: Float): Boolean {
        val radii = cornerRadiiPx
        if (radii != null && width > 0 && height > 0 &&
            pointOutsideRoundedRect(x, y, width.toFloat(), height.toFloat(), radii[0], radii[2], radii[4], radii[6])
        ) {
            return true
        }
        val quad = clipQuadPx
        if (quad != null) return !pointInClipQuad(x, y, quad)
        val clip = touchClipRect ?: return false
        return x < clip.left || x >= clip.right || y < clip.top || y >= clip.bottom
    }

    override fun dispatchDraw(canvas: Canvas) {
        val hasQuad = clipQuadPx != null
        val hasCorner = clipCornerViaPath && cornerRadiiPx != null
        if (hasQuad || hasCorner) {
            val save = canvas.save()
            if (hasQuad) canvas.clipPath(clipPath)
            if (hasCorner) canvas.clipPath(cornerClipPath)
            super.dispatchDraw(canvas)
            canvas.restoreToCount(save)
        } else {
            super.dispatchDraw(canvas)
        }
    }

    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        val action = ev.actionMasked
        if (action == MotionEvent.ACTION_CANCEL) {
            touchInProgress = false
            childDisallowedIntercept = false
            if (handedOffToCanvas) {
                handedOffToCanvas = false
                return forwardTouchToCanvas?.invoke(ev) ?: false
            }
            return super.dispatchTouchEvent(ev)
        }
        if (action == MotionEvent.ACTION_DOWN && handedOffToCanvas) {
            cancelHandedOffTouch()
        }
        // Finish an already-handed-off ancestor scroll stream even if the native child scrolled
        // offscreen and hideBinding() set blockInteraction = true mid-drag.
        if (handedOffToCanvas) {
            val res = forwardTouchToCanvas?.invoke(ev) ?: false
            if (action == MotionEvent.ACTION_UP) {
                handedOffToCanvas = false
                childDisallowedIntercept = false
            }
            return res
        }
        if (blockInteraction) {
            cancelActiveTouch()
            return false
        }
        if (action == MotionEvent.ACTION_DOWN) {
            if (pointOutsideClip(ev.x, ev.y)) return false
            childDisallowedIntercept = false
            handedOffToCanvas = false
            downRawX = ev.rawX
            downRawY = ev.rawY
            downTimeMs = ev.downTime
            val handled = super.dispatchTouchEvent(ev)
            touchInProgress = handled
            return handled
        }
        if (action == MotionEvent.ACTION_MOVE && touchInProgress && !childDisallowedIntercept) {
            val axes = ancestorScrollAxes?.invoke() ?: 0
            val forward = forwardTouchToCanvas
            if (forward != null && shouldHandoffToAncestorScroll(
                    axes = axes,
                    dxPx = ev.rawX - downRawX,
                    dyPx = ev.rawY - downRawY,
                    touchSlopPx = touchSlopPx,
                    childDisallowedIntercept = false,
                )
            ) {
                cancelActiveTouch()
                handedOffToCanvas = true
                val down = MotionEvent.obtain(downTimeMs, downTimeMs, MotionEvent.ACTION_DOWN, downRawX, downRawY, 0)
                try {
                    forward(down)
                } finally {
                    down.recycle()
                }
                return forward(ev)
            }
        }
        if (action == MotionEvent.ACTION_UP) {
            touchInProgress = false
            childDisallowedIntercept = false
        }
        return super.dispatchTouchEvent(ev)
    }

    override fun dispatchHoverEvent(ev: MotionEvent): Boolean {
        if (ev.actionMasked == MotionEvent.ACTION_HOVER_EXIT) {
            return super.dispatchHoverEvent(ev)
        }
        if (blockInteraction) return false
        if (pointOutsideClip(ev.x, ev.y)) return false
        return super.dispatchHoverEvent(ev)
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (blockInteraction) return false
        return super.dispatchKeyEvent(event)
    }

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean {
        if (blockInteraction) return false
        if (pointOutsideClip(ev.x, ev.y)) return false
        return super.dispatchGenericMotionEvent(ev)
    }
}

/** Session-owned module and spec store shared between the main host and open modal sheets (`P12`). */
internal class SharedNativeModuleState(
    val moduleFactory: (ExactModuleContext) -> ExactModule,
    val moduleContext: ExactModuleContext,
) {
    val specs = LinkedHashMap<Int, NativeViewSpec>(4)
    val validatedSpecs = HashMap<Int, Pair<String, String>>(4)
    var module: ExactModule? = null
    var factories: Map<String, ExactNativeFactory>? = null
    val warnedMissingTags = HashSet<String>(4)
    val pendingEvents = ArrayList<() -> Unit>(4)
    var deferringEvents: Boolean = false
    var destroyed: Boolean = false

    fun enqueueEvent(deliver: () -> Unit) {
        // Confine destroyed, deferringEvents, and pendingEvents strictly to the main UI thread.
        moduleContext.postMain {
            if (destroyed) return@postMain
            if (deferringEvents) {
                pendingEvents.add(deliver)
            } else {
                deliver()
            }
        }
    }

    fun flushPendingEvents() {
        deferringEvents = false
        if (pendingEvents.isEmpty()) return
        val batch = ArrayList(pendingEvents)
        pendingEvents.clear()
        for (deliver in batch) {
            if (!destroyed) deliver()
        }
    }

    fun discardPendingEvents() {
        deferringEvents = false
        pendingEvents.clear()
    }

    fun ensureModule(): ExactModule {
        module?.let { return it }
        val created = moduleFactory(moduleContext)
        // Read `views` before publishing `module` so a throwing getter tears down the candidate
        // and never leaves `module != null` with `factories == null` across recovery retries.
        val resolved = try {
            created.views
        } catch (t: Throwable) {
            try {
                created.destroy()
            } catch (_: Throwable) {
            }
            throw t
        }
        module = created
        factories = resolved
        return created
    }

    fun factoryFor(tag: String): ExactNativeFactory? {
        ensureModule()
        return factories?.get(tag)
    }

    fun close() {
        if (destroyed) return
        destroyed = true
        discardPendingEvents()
        specs.clear()
        validatedSpecs.clear()
        try {
            module?.destroy()
        } catch (t: Throwable) {
            android.util.Log.w("Exact", ExactNativeViewHost.formatNativeViewErrorLog("module", "destroy", t))
        }
        module = null
        factories = null
        moduleContext.close()
    }
}

/**
 * Session-owned Android host for app-owned `NativeView` nodes (`LLP 1024`, `P9`, `P12`).
 *
 * Mounts each live `KIND_NATIVE_VIEW` node inside a clipped `FrameLayout` overlay above
 * `ExactCanvasView`, preserving stateful view instances across offscreen scroll, occlusion,
 * `opacity == 0`, and covered routes until node unmount or generation change.
 */
internal class ExactNativeViewHost private constructor(
    private val context: Context,
    private val packageName: String,
    private val rootLayout: FrameLayout,
    private val scene: SceneState,
    private val canvasView: ExactCanvasView,
    private val onNativeEvent: (Long, Int, Int, Int, String) -> Unit,
    private val shared: SharedNativeModuleState,
    private val ownsModule: Boolean,
) {
    constructor(
        context: Context,
        packageName: String,
        rootLayout: FrameLayout,
        scene: SceneState,
        canvasView: ExactCanvasView,
        onNativeEvent: (Long, Int, Int, Int, String) -> Unit,
        moduleFactory: (ExactModuleContext) -> ExactModule = ::loadAppExactModule,
        moduleContext: ExactModuleContext = ExactModuleContext(androidContext = context),
    ) : this(
        context = context,
        packageName = packageName,
        rootLayout = rootLayout,
        scene = scene,
        canvasView = canvasView,
        onNativeEvent = onNativeEvent,
        shared = SharedNativeModuleState(moduleFactory, moduleContext),
        ownsModule = true,
    )

    private class NativeBinding(
        val nodeId: Int,
        val container: ExactNativeContainer,
        var generation: Int,
    ) {
        var tag: String = ""
        var lastPropsJson: String = ""
        var instance: ExactNativeInstance? = null
        var nonce: Long = 0L
        var lastIntrinsicWidthDp: Float = 0f
        var lastIntrinsicHeightDp: Float = 0f
        var leftPx: Int = Int.MIN_VALUE
        var topPx: Int = Int.MIN_VALUE
        var widthPx: Int = -1
        var heightPx: Int = -1
        var rTLPx: Float = -1f
        var rTRPx: Float = -1f
        var rBRPx: Float = -1f
        var rBLPx: Float = -1f
        var alpha: Float = 1f
        var scale: Float = 1f
        var rotation: Float = 0f
        var clipRect: Rect? = null
        var clipQuadPx: FloatArray? = null
        var contentDesc: String = ""
        var testId: String = ""
        var isInert: Boolean = false
        var isDisabled: Boolean = false
        var isAxHidden: Boolean = false
        var isHidden: Boolean = false
        var childOrigImportantForAx: Int = View.IMPORTANT_FOR_ACCESSIBILITY_AUTO
    }

    private val bindings = LinkedHashMap<Int, NativeBinding>(4)
    private val paintOrder = ArrayList<Int>(4)
    private val lastVisibleOrder = ArrayList<Int>(4)
    private val canvasScreenLoc = IntArray(2)
    private var destroyed = false

    fun createSheetHost(sheetCard: FrameLayout, sheetCanvas: ExactCanvasView): ExactNativeViewHost =
        ExactNativeViewHost(
            context = context,
            packageName = packageName,
            rootLayout = sheetCard,
            scene = scene,
            canvasView = sheetCanvas,
            onNativeEvent = onNativeEvent,
            shared = shared,
            ownsModule = false,
        )

    fun clear() {
        shared.specs.clear()
        shared.validatedSpecs.clear()
    }

    fun resetAll() {
        shared.discardPendingEvents()
        shared.specs.clear()
        shared.validatedSpecs.clear()
        retireAllBindings()
    }

    fun beginPublication() {
        shared.deferringEvents = true
    }

    fun flushPendingEvents() {
        shared.flushPendingEvents()
    }

    fun discardPendingEvents() {
        shared.discardPendingEvents()
    }

    /**
     * Run canvas scene update, strict native-view sync, and dialog sync inside one event-deferred
     * publication window. Returns `null` on success or the sync failure after discarding buffered
     * events and resetting scene state; unexpected canvas errors discard events and rethrow.
     */
    fun publishScene(
        rev: Long,
        whole: Boolean,
        onCanvasUpdated: () -> Unit,
        onSyncDialogs: () -> Unit,
    ): Throwable? {
        beginPublication()
        try {
            onCanvasUpdated()
        } catch (t: Throwable) {
            discardPendingEvents()
            throw t
        }
        return try {
            sync(failClosed = true)
            onSyncDialogs()
            null
        } catch (t: Throwable) {
            android.util.Log.e(
                "Exact",
                "native-view scene publish failed rev=$rev whole=$whole error=${t::class.java.simpleName}",
            )
            discardPendingEvents()
            scene.resetOnDecodeFailure()
            t
        }
    }

    /** Parse optional trailing `EXNV` native-view delta block emitted by `native_views.rs`. */
    fun applyTail(buf: ByteBuffer, deltaWhole: Boolean) {
        val parsed = parseNativeViewTail(buf) ?: return
        check(parsed.whole == deltaWhole) {
            "EXNV whole flag ${parsed.whole} disagrees with enclosing delta whole=$deltaWhole"
        }
        if (parsed.whole) {
            shared.specs.clear()
            shared.validatedSpecs.clear()
        }
        for (removedId in parsed.removals) {
            shared.specs.remove(removedId)
            shared.validatedSpecs.remove(removedId)
        }
        for ((nodeId, spec) in parsed.upserts) {
            shared.specs[nodeId] = spec
            shared.validatedSpecs.remove(nodeId)
        }
    }

    private fun validateLiveSpecs(rootOverride: Int) {
        val liveIds = scene.nativeViewIds ?: return
        val specs = shared.specs
        if (rootOverride == 0) {
            for (specId in specs.keys) {
                check(liveIds.contains(specId)) {
                    "orphan EXNV spec for non-live native view node=$specId"
                }
            }
        }
        for (id in liveIds) {
            // Main-host publication (rootOverride == 0) validates EVERY live native view —
            // including closed/open dialog sheets — so malformed specs never slip past ack.
            if (rootOverride != 0 && !belongsToRootSubtree(scene, id, rootOverride)) continue
            val spec = specs[id]
                ?: throw IllegalStateException("native view missing EXNV spec node=$id")
            val key = spec.tag to spec.propsJson
            if (shared.validatedSpecs[id] == key) continue
            resolveFactory(spec.tag)
            if (decodeNativeViewPropsStrict(spec.propsJson) == null) {
                val err = IllegalArgumentException("malformed native view props JSON")
                android.util.Log.e("Exact", formatNativeViewErrorLog(spec.tag, "decodeProps", err))
                throw sanitizedFailure(spec.tag, "decodeProps", err)
            }
            shared.validatedSpecs[id] = key
        }
    }

    fun sync(failClosed: Boolean = false) {
        if (destroyed || shared.destroyed) return
        if (!failClosed && shared.deferringEvents) return
        val specs = shared.specs
        val rootOverride = canvasView.renderRootOverride
        if (failClosed) {
            validateLiveSpecs(rootOverride)
        }
        if (specs.isEmpty() && bindings.isEmpty()) return
        val density = context.resources.displayMetrics.density
        val viewHeightDp = if (density > 0f) canvasView.height / density else 0f
        val hiddenReorderRowId = canvasView.hiddenReorderRowId()

        // Step 1: Retire only bindings whose spec was removed, node disappeared, kind changed,
        // or subtree moved out of this host. Offscreen/occluded/covered-route nodes stay alive.
        val retireIt = bindings.entries.iterator()
        while (retireIt.hasNext()) {
            val entry = retireIt.next()
            val id = entry.key
            if (!specs.containsKey(id) || !belongsToRootSubtree(scene, id, rootOverride)) {
                retireBinding(entry.value)
                retireIt.remove()
            }
        }

        // Step 2: Project visible nodes in paint order.
        paintOrder.clear()
        if (specs.isNotEmpty()) {
            val ancestors = computeNativeViewAncestors(scene, specs.keys)
            collectNativeViewPaintOrder(
                scene,
                specs.keys,
                ancestors,
                paintOrder,
                rootOverride,
                hiddenReorderRowId,
            )
        }

        val visibleIds = ArrayList<Int>(paintOrder.size)
        val visibleSet = HashSet<Int>(paintOrder.size)

        for (id in paintOrder) {
            val spec = specs[id] ?: continue
            val node = scene.nodes[id] ?: continue
            val projection = projectNativeViewGeometry(
                scene = scene,
                node = node,
                rootOverride = rootOverride,
                hiddenReorderRowId = hiddenReorderRowId,
                viewHeightDp = viewHeightDp,
                transformFor = canvasView::gestureTransform,
            ) ?: continue
            if (scene.coveredByLaterSibling(
                    id,
                    projection.visLeft,
                    projection.visTop,
                    projection.visRight,
                    projection.visBottom,
                    canvasView::gestureTransform,
                    viewHeightDp,
                    rootOverride = rootOverride,
                )
            ) {
                continue
            }

            var binding = bindings[id]
            if (binding != null && binding.generation != node.generation) {
                binding.generation = node.generation
                teardownInstance(binding)
            }
            if (binding == null) {
                val created = createAndConfigureBinding(id, node, spec, projection)
                bindings[id] = created
                binding = created
            } else {
                syncAccessibilityAndInert(
                    binding,
                    node,
                    projection.isInert,
                    projection.isDisabled,
                    projection.isAxHidden,
                    force = binding.isHidden,
                )
                configureInstance(binding, spec)
            }

            if (binding.instance != null) {
                if (binding.isHidden || binding.container.visibility != View.VISIBLE) {
                    binding.isHidden = false
                    binding.container.visibility = View.VISIBLE
                }
                syncGeometryAndClip(binding, node, projection, density)
                visibleIds.add(id)
                visibleSet.add(id)
            } else {
                hideBinding(binding, force = true)
            }
        }

        // Step 3: Preserve live offscreen/occluded/covered bindings in View.GONE and keep props fresh.
        for ((id, binding) in bindings) {
            if (visibleSet.contains(id)) continue
            val node = scene.nodes[id] ?: continue
            val spec = specs[id] ?: continue
            val (nodeInert, nodeDisabled) = resolveEffectiveInertAndDisabled(scene, node, rootOverride)
            binding.isInert = nodeInert
            binding.isDisabled = nodeDisabled
            hideBinding(binding)
            if (binding.generation != node.generation) {
                binding.generation = node.generation
                teardownInstance(binding)
            } else if (binding.instance != null && binding.tag != spec.tag) {
                teardownInstance(binding)
            } else if (binding.instance != null && binding.lastPropsJson != spec.propsJson) {
                updateProps(binding, spec)
            }
        }

        syncStackOrder(visibleIds)
    }

    fun onPause() {
        if (ownsModule) shared.moduleContext.onPause()
    }

    fun onResume() {
        if (ownsModule && !destroyed) shared.moduleContext.onResume()
    }

    fun onDestroy() {
        destroyed = true
        retireAllBindings()
        lastVisibleOrder.clear()
        if (ownsModule) {
            shared.close()
        }
    }

    private fun forwardTouchInCanvasCoords(ev: MotionEvent): Boolean {
        canvasView.getLocationOnScreen(canvasScreenLoc)
        val mapped = MotionEvent.obtain(ev)
        return try {
            mapped.setLocation(ev.rawX - canvasScreenLoc[0], ev.rawY - canvasScreenLoc[1])
            canvasView.dispatchTouchEvent(mapped)
        } finally {
            mapped.recycle()
        }
    }

    private fun createAndConfigureBinding(
        id: Int,
        node: SceneNode,
        spec: NativeViewSpec,
        projection: NativeViewProjection,
    ): NativeBinding {
        val factory = resolveFactory(spec.tag)
        val container = ExactNativeContainer(context).apply {
            clipChildren = true
            clipToPadding = false
            ancestorScrollAxes = { scrollableAncestorAxes(scene, id, canvasView.renderRootOverride) }
            forwardTouchToCanvas = ::forwardTouchInCanvasCoords
            accessibilityDelegate = object : View.AccessibilityDelegate() {
                override fun onInitializeAccessibilityNodeInfo(
                    host: View,
                    info: AccessibilityNodeInfo,
                ) {
                    super.onInitializeAccessibilityNodeInfo(host, info)
                    val testId = bindings[id]?.testId.orEmpty()
                    if (testId.isNotEmpty()) info.viewIdResourceName = "$packageName:id/$testId"
                    info.isEnabled = host.isEnabled
                }
            }
        }
        val binding = NativeBinding(nodeId = id, container = container, generation = node.generation)
        syncAccessibilityAndInert(
            binding,
            node,
            projection.isInert,
            projection.isDisabled,
            projection.isAxHidden,
            force = true,
        )
        // Hold event deferral across BOTH factory creation and container attachment so a
        // synchronous `events.load()` in `init` cannot escape if `rootLayout.addView` throws.
        val wasDeferring = shared.deferringEvents
        if (!wasDeferring) shared.deferringEvents = true
        try {
            mountInstance(binding, spec, factory)
        } catch (t: Throwable) {
            if (!wasDeferring) shared.discardPendingEvents()
            throw t
        }
        try {
            rootLayout.addView(container, FrameLayout.LayoutParams(1, 1))
        } catch (t: Throwable) {
            // Invalidate the callback nonce before detach so a detach listener cannot emit into
            // the live session, and always destroy + discard events even if removeView throws.
            binding.nonce += 1L
            try {
                rootLayout.removeView(container)
            } finally {
                teardownInstance(binding)
                if (!wasDeferring) shared.discardPendingEvents()
            }
            android.util.Log.e("Exact", formatNativeViewErrorLog(spec.tag, "attach", t))
            throw sanitizedFailure(spec.tag, "attach", t)
        }
        bindings[id] = binding
        lastVisibleOrder.clear()
        if (!wasDeferring) shared.flushPendingEvents()
        return binding
    }

    private fun sanitizedFailure(tag: String, op: String, t: Throwable): IllegalStateException =
        IllegalStateException(formatNativeViewErrorLog(tag, op, t))

    private fun resolveFactory(tag: String): ExactNativeFactory {
        val factory = try {
            shared.factoryFor(tag)
        } catch (t: Throwable) {
            android.util.Log.e("Exact", formatNativeViewErrorLog(tag, "module", t))
            throw sanitizedFailure(tag, "module", t)
        }
        if (factory == null) {
            val msg = "native view tag `$tag` has no registered Android ExactNativeFactory"
            if (shared.warnedMissingTags.add(tag)) {
                android.util.Log.e("Exact", msg)
            }
            throw IllegalStateException(msg)
        }
        return factory
    }

    private fun updateProps(binding: NativeBinding, spec: NativeViewSpec) {
        val existing = binding.instance ?: return
        val props = decodeNativeViewPropsStrict(spec.propsJson)
        if (props == null) {
            val err = IllegalArgumentException("malformed native view props JSON")
            android.util.Log.e("Exact", formatNativeViewErrorLog(spec.tag, "decodeProps", err))
            throw sanitizedFailure(spec.tag, "decodeProps", err)
        }
        val wasDeferring = shared.deferringEvents
        if (!wasDeferring) shared.deferringEvents = true
        try {
            existing.setProps(props)
            binding.lastPropsJson = spec.propsJson
            if (!wasDeferring) shared.flushPendingEvents()
        } catch (t: Throwable) {
            if (!wasDeferring) shared.discardPendingEvents()
            android.util.Log.e("Exact", formatNativeViewErrorLog(spec.tag, "setProps", t))
            throw sanitizedFailure(spec.tag, "setProps", t)
        }
    }

    private fun configureInstance(binding: NativeBinding, spec: NativeViewSpec) {
        val existing = binding.instance
        if (existing != null && binding.tag == spec.tag) {
            if (binding.lastPropsJson != spec.propsJson) {
                updateProps(binding, spec)
            }
            return
        }
        teardownInstance(binding)
        val factory = resolveFactory(spec.tag)
        mountInstance(binding, spec, factory)
    }

    private fun mountInstance(
        binding: NativeBinding,
        spec: NativeViewSpec,
        factory: ExactNativeFactory,
    ) {
        val props = decodeNativeViewPropsStrict(spec.propsJson)
        if (props == null) {
            val err = IllegalArgumentException("malformed native view props JSON")
            android.util.Log.e("Exact", formatNativeViewErrorLog(spec.tag, "decodeProps", err))
            throw sanitizedFailure(spec.tag, "decodeProps", err)
        }
        val mod = try {
            shared.ensureModule()
        } catch (t: Throwable) {
            android.util.Log.e("Exact", formatNativeViewErrorLog(spec.tag, "module", t))
            throw sanitizedFailure(spec.tag, "module", t)
        }
        binding.nonce += 1L
        val mine = binding.nonce
        val events = ExactNativeEvents(
            emit = { wireKind, value ->
                shared.enqueueEvent {
                    if (!destroyed && !shared.destroyed && binding.nonce == mine) {
                        val liveNode = scene.nodes[binding.nodeId]
                        if (liveNode != null && liveNode.generation == binding.generation && !binding.isInert && !binding.isDisabled) {
                            onNativeEvent(scene.revision, binding.nodeId, binding.generation, wireKind, value)
                        }
                    }
                }
            },
            onIntrinsicSize = { wDp, hDp ->
                shared.enqueueEvent {
                    if (!destroyed && !shared.destroyed && binding.nonce == mine) {
                        binding.lastIntrinsicWidthDp = wDp
                        binding.lastIntrinsicHeightDp = hDp
                    }
                }
            },
        )
        var created: ExactNativeInstance? = null
        val wasDeferring = shared.deferringEvents
        if (!wasDeferring) shared.deferringEvents = true
        try {
            val inst = factory.create(mod, props, events)
            created = inst
            val childView = inst.view
            (childView.parent as? ViewGroup)?.removeView(childView)
            binding.childOrigImportantForAx = childView.importantForAccessibility
            if (binding.isDisabled && !binding.isInert && !binding.isAxHidden) {
                childView.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
            }
            binding.container.removeAllViews()
            binding.container.addView(
                childView,
                FrameLayout.LayoutParams(
                    FrameLayout.LayoutParams.MATCH_PARENT,
                    FrameLayout.LayoutParams.MATCH_PARENT,
                ),
            )
            binding.tag = spec.tag
            binding.lastPropsJson = spec.propsJson
            binding.instance = inst
            if (!wasDeferring) shared.flushPendingEvents()
        } catch (t: Throwable) {
            // Invalidate any event callbacks registered before throwing and discard uncommitted events.
            binding.nonce += 1L
            if (!wasDeferring) shared.discardPendingEvents()
            binding.container.removeAllViews()
            try {
                created?.destroy()
            } catch (_: Throwable) {
            }
            android.util.Log.e("Exact", formatNativeViewErrorLog(spec.tag, "create", t))
            throw sanitizedFailure(spec.tag, "create", t)
        }
    }

    private fun hideBinding(binding: NativeBinding, force: Boolean = false) {
        if (force || !binding.isHidden) {
            binding.isHidden = true
            binding.container.visibility = View.GONE
            binding.container.blockInteraction = true
            binding.container.cancelActiveTouch()
            binding.container.descendantFocusability = ViewGroup.FOCUS_BLOCK_DESCENDANTS
            binding.container.clearFocus()
            binding.container.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        }
    }

    private fun syncGeometryAndClip(
        binding: NativeBinding,
        node: SceneNode,
        projection: NativeViewProjection,
        density: Float,
    ) {
        val leftPx = (projection.leftDp * density).roundToInt()
        val topPx = (projection.topDp * density).roundToInt()
        val widthPx = (projection.widthDp * density).roundToInt().coerceAtLeast(1)
        val heightPx = (projection.heightDp * density).roundToInt().coerceAtLeast(1)
        if (binding.leftPx != leftPx || binding.topPx != topPx || binding.widthPx != widthPx || binding.heightPx != heightPx) {
            binding.leftPx = leftPx
            binding.topPx = topPx
            binding.widthPx = widthPx
            binding.heightPx = heightPx
            val lp = (binding.container.layoutParams as? FrameLayout.LayoutParams)
                ?: FrameLayout.LayoutParams(widthPx, heightPx)
            lp.leftMargin = leftPx
            lp.topMargin = topPx
            lp.width = widthPx
            lp.height = heightPx
            binding.container.layoutParams = lp
        }

        val maxRadius = min(projection.widthDp, projection.heightDp) * 0.5f
        val rTL = node.radiusTL.coerceIn(0f, maxRadius) * density
        val rTR = node.radiusTR.coerceIn(0f, maxRadius) * density
        val rBR = node.radiusBR.coerceIn(0f, maxRadius) * density
        val rBL = node.radiusBL.coerceIn(0f, maxRadius) * density
        if (binding.rTLPx != rTL || binding.rTRPx != rTR || binding.rBRPx != rBR || binding.rBLPx != rBL) {
            binding.rTLPx = rTL
            binding.rTRPx = rTR
            binding.rBRPx = rBR
            binding.rBLPx = rBL
            val maxPx = maxOf(rTL, rTR, rBR, rBL)
            if (maxPx > 0.5f) {
                val uniform = (rTL == rTR && rTR == rBR && rBR == rBL)
                if (uniform) {
                    binding.container.outlineProvider = object : ViewOutlineProvider() {
                        override fun getOutline(view: View, outline: Outline) {
                            outline.setRoundRect(0, 0, view.width, view.height, maxPx)
                        }
                    }
                    binding.container.clipToOutline = true
                    binding.container.setCornerRadiiPx(rTL, rTR, rBR, rBL, drawViaPath = false)
                } else {
                    // Android Outline.setPath does not clip under clipToOutline (canClip() == false);
                    // clip asymmetric corner radii via Path in ExactNativeContainer.dispatchDraw on all APIs.
                    binding.container.clipToOutline = false
                    binding.container.outlineProvider = ViewOutlineProvider.BACKGROUND
                    binding.container.setCornerRadiiPx(rTL, rTR, rBR, rBL, drawViaPath = true)
                }
            } else {
                binding.container.clipToOutline = false
                binding.container.outlineProvider = ViewOutlineProvider.BACKGROUND
                binding.container.setCornerRadiiPx(0f, 0f, 0f, 0f, drawViaPath = false)
            }
        }

        val quadDp = projection.localClipQuadDp
        if (quadDp != null && quadDp.size >= 6 && quadDp.size % 2 == 0) {
            val quadPx = FloatArray(quadDp.size) { idx -> quadDp[idx] * density }
            if (binding.clipRect != null) {
                binding.clipRect = null
                binding.container.clipBounds = null
                binding.container.touchClipRect = null
            }
            if (binding.clipQuadPx == null || !binding.clipQuadPx.contentEquals(quadPx)) {
                binding.clipQuadPx = quadPx
                binding.container.setClipQuadPx(quadPx)
            }
        } else {
            if (binding.clipQuadPx != null) {
                binding.clipQuadPx = null
                binding.container.setClipQuadPx(null)
            }
            val l = (projection.localClipLeftDp * density).roundToInt().coerceIn(0, widthPx)
            val t = (projection.localClipTopDp * density).roundToInt().coerceIn(0, heightPx)
            val r = (projection.localClipRightDp * density).roundToInt().coerceIn(l, widthPx)
            val b = (projection.localClipBottomDp * density).roundToInt().coerceIn(t, heightPx)
            val nextClip = if (l > 0 || t > 0 || r < widthPx || b < heightPx) Rect(l, t, r, b) else null
            if (binding.clipRect != nextClip) {
                binding.clipRect = nextClip
                binding.container.clipBounds = nextClip
                binding.container.touchClipRect = nextClip
            }
        }

        if (binding.alpha != projection.alpha) {
            binding.alpha = projection.alpha
            binding.container.alpha = projection.alpha
        }
        if (binding.scale != projection.scale) {
            binding.scale = projection.scale
            binding.container.scaleX = projection.scale
            binding.container.scaleY = projection.scale
        }
        if (binding.rotation != projection.rotationDeg) {
            binding.rotation = projection.rotationDeg
            binding.container.rotation = projection.rotationDeg
        }
    }

    private fun syncAccessibilityAndInert(
        binding: NativeBinding,
        node: SceneNode,
        isInert: Boolean,
        isDisabled: Boolean,
        isAxHidden: Boolean,
        force: Boolean = false,
    ) {
        val blocked = isInert || isDisabled
        val prevBlocked = binding.isInert || binding.isDisabled
        val prevHideAx = binding.isInert || binding.isAxHidden
        val prevDisabled = binding.isDisabled
        if (force || prevBlocked != blocked || binding.isInert != isInert || prevDisabled != isDisabled) {
            binding.isInert = isInert
            binding.isDisabled = isDisabled
            binding.container.isEnabled = !isDisabled
            binding.container.blockInteraction = blocked
            binding.container.descendantFocusability = if (blocked) {
                ViewGroup.FOCUS_BLOCK_DESCENDANTS
            } else {
                ViewGroup.FOCUS_BEFORE_DESCENDANTS
            }
            if (blocked) {
                binding.container.cancelActiveTouch()
                binding.container.clearFocus()
            }
        }
        val hideAx = isInert || isAxHidden
        if (force || prevHideAx != hideAx || prevDisabled != isDisabled || binding.isAxHidden != isAxHidden ||
            binding.contentDesc != node.label || binding.testId != node.testId
        ) {
            binding.isAxHidden = isAxHidden
            binding.contentDesc = node.label
            binding.testId = node.testId
            binding.container.contentDescription = if (hideAx) null else node.label.ifEmpty { null }
            binding.container.importantForAccessibility = when {
                hideAx -> View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
                isDisabled || node.label.isNotEmpty() || node.testId.isNotEmpty() -> View.IMPORTANT_FOR_ACCESSIBILITY_YES
                else -> View.IMPORTANT_FOR_ACCESSIBILITY_AUTO
            }
            binding.instance?.view?.importantForAccessibility = if (isDisabled && !hideAx) {
                View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
            } else {
                binding.childOrigImportantForAx
            }
        }
    }

    private fun syncStackOrder(visibleIds: List<Int>) {
        if (visibleIds == lastVisibleOrder) return
        lastVisibleOrder.clear()
        lastVisibleOrder.addAll(visibleIds)
        if (visibleIds.isEmpty()) return
        for (id in visibleIds) {
            bindings[id]?.container?.bringToFront()
        }
        // Keep floating native EditText overlays above native views without elevating z above 0.
        val edits = ArrayList<View>(2)
        for (i in 0 until rootLayout.childCount) {
            val child = rootLayout.getChildAt(i)
            if (child is EditText) edits.add(child)
        }
        for (edit in edits) edit.bringToFront()
    }

    private fun teardownInstance(binding: NativeBinding) {
        binding.nonce += 1L
        // Cancel any active touch stream and detach child views before invoking instance.destroy()
        // so framework cancellation callbacks can never fire on an already-destroyed instance.
        binding.container.cancelActiveTouch()
        binding.container.removeAllViews()
        val existing = binding.instance
        if (existing != null) {
            binding.instance = null
            try {
                existing.destroy()
            } catch (t: Throwable) {
                android.util.Log.w("Exact", formatNativeViewErrorLog(binding.tag, "destroy", t))
            }
        }
        binding.tag = ""
        binding.lastPropsJson = ""
        binding.lastIntrinsicWidthDp = 0f
        binding.lastIntrinsicHeightDp = 0f
    }

    private fun retireBinding(binding: NativeBinding) {
        binding.container.cancelHandedOffTouch()
        teardownInstance(binding)
        rootLayout.removeView(binding.container)
    }

    private fun retireAllBindings() {
        for (binding in bindings.values) {
            retireBinding(binding)
        }
        bindings.clear()
    }

    internal companion object {
        const val ENABLED: Boolean = true

        fun install(
            context: Context,
            packageName: String,
            rootLayout: FrameLayout,
            scene: SceneState,
            canvasView: ExactCanvasView,
            onNativeEvent: (Long, Int, Int, Int, String) -> Unit,
            onHardResetSheets: () -> Unit,
        ): ExactNativeViewHost {
            val host = ExactNativeViewHost(
                context = context,
                packageName = packageName,
                rootLayout = rootLayout,
                scene = scene,
                canvasView = canvasView,
                onNativeEvent = onNativeEvent,
            )
            canvasView.setNativeViewTransformListener { host.sync() }
            scene.nativeViewTailHook = { buf, deltaWhole -> host.applyTail(buf, deltaWhole) }
            scene.nativeViewClearHook = { hardReset ->
                if (hardReset) {
                    host.resetAll()
                    onHardResetSheets()
                } else {
                    host.clear()
                }
            }
            return host
        }

        fun formatNativeViewErrorLog(tag: String, op: String, err: Throwable): String =
            "native view $op failed tag=$tag error=${err::class.java.simpleName}"

        fun resolveEffectiveInertAndDisabled(
            scene: SceneState,
            node: SceneNode,
            rootOverride: Int = 0,
        ): Pair<Boolean, Boolean> = resolveEffectiveInertAndDisabledGeometry(scene, node, rootOverride)

        fun belongsToRootSubtree(scene: SceneState, id: Int, rootOverride: Int = 0): Boolean =
            belongsToRootSubtreeGeometry(scene, id, rootOverride)

        fun computeNativeViewAncestors(scene: SceneState, nativeIds: Set<Int>): Set<Int> =
            computeNativeViewAncestorsGeometry(scene, nativeIds)

        fun collectNativeViewPaintOrder(
            scene: SceneState,
            nativeIds: Set<Int>,
            ancestors: Set<Int>,
            out: MutableList<Int>,
            rootOverride: Int = 0,
            hiddenReorderRowId: Int = 0,
        ): Int = collectNativeViewPaintOrderGeometry(
            scene,
            nativeIds,
            ancestors,
            out,
            rootOverride,
            hiddenReorderRowId,
        )

        fun projectNativeViewGeometry(
            scene: SceneState,
            node: SceneNode,
            rootOverride: Int = 0,
            hiddenReorderRowId: Int = 0,
            viewHeightDp: Float = 0f,
            transformFor: (Int) -> GestureController.TransformState? = { null },
        ): NativeViewProjection? = projectNativeViewGeometryCore(
            scene = scene,
            node = node,
            rootOverride = rootOverride,
            hiddenReorderRowId = hiddenReorderRowId,
            viewHeightDp = viewHeightDp,
            transformFor = transformFor,
        )
    }
}

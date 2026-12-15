package exact.android

import android.content.Context
import android.graphics.Canvas
import android.graphics.Rect
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.ViewTreeObserver
import android.view.accessibility.AccessibilityManager
import android.widget.FrameLayout
import java.nio.ByteBuffer
import java.util.IdentityHashMap
import kotlin.math.min
import kotlin.math.roundToInt

internal const val EXACT_NATIVE_VIEWS_ENABLED: Boolean = true

/**
 * Session-owned Android host for app-owned `NativeView` nodes (`LLP 1024`, `P9`, `P12`).
 *
 * Mounts each live `KIND_NATIVE_VIEW` node inside a clipped `FrameLayout` placed behind a
 * hardware-layered punch-hole `ExactCanvasView` (matching `ExactVideoHost`) so partial and
 * semi-transparent Contract overlays paint and hit-test above the native view in true scene order,
 * while preserving stateful view instances across offscreen scroll, occlusion, `opacity == 0`,
 * and covered routes until node unmount or generation change.
 */
internal class ExactNativeViewHost private constructor(
    private val context: Context,
    private val packageName: String,
    private val rootLayout: FrameLayout,
    private val scene: SceneState,
    private val canvasView: ExactCanvasView,
    private val onNativeEvent: (Long, Int, Int, Int, String) -> Unit,
    internal val shared: SharedNativeModuleState,
    private val ownsModule: Boolean,
) {
    constructor(
        context: Context,
        packageName: String,
        rootLayout: FrameLayout,
        scene: SceneState,
        canvasView: ExactCanvasView,
        onNativeEvent: (Long, Int, Int, Int, String) -> Unit,
        onHardResetSheets: () -> Unit = {},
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
    ) {
        scene.trackNativeViews = true
        if (scene.nativeViewIds == null) scene.nativeViewIds = HashSet(4)
        canvasView.setNativeViewTransformListener { sync() }
        scene.nativeViewTailHook = { buf, deltaWhole -> applyTail(buf, deltaWhole) }
        scene.nativeViewClearHook = { hardReset ->
            if (hardReset) {
                try {
                    resetAll()
                } finally {
                    onHardResetSheets()
                }
            } else {
                clear()
            }
        }
    }

    val enabled: Boolean = true

    private val bindings = LinkedHashMap<Int, NativeBinding>(4)
    private val paintOrder = ArrayList<Int>(4)
    private val lastVisibleOrder = ArrayList<Int>(4)
    private val occlusionCache = OcclusionSyncCache()
    private val punchClipScratch = BackdropClipOutScratch()
    private val canvasScreenLoc = IntArray(2)
    private var destroyed = false
    private var hardwareLayerAcquired = false
    private var syncDeferredWhileDeferring = false
    private var lastSyncSpecsVersion: Long = -1L
    private var lastSyncLayoutSeq: Int = Int.MIN_VALUE
    private var lastSyncCanvasW: Int = -1
    private var lastSyncCanvasH: Int = -1
    private var lastSyncRootOverride: Int = Int.MIN_VALUE
    private var lastSyncHiddenReorderId: Int = Int.MIN_VALUE
    private var lastSyncHadGestureTransform: Boolean = false
    private var lastSyncWasFailClosed: Boolean = false
    private var cachedAncestors: Set<Int> = emptySet()
    private var visibleAncestors: HashSet<Int> = HashSet(4)
    private var cachedAncestorsSpecsVersion: Long = -1L
    private var cachedAncestorsTopologySeq: Int = Int.MIN_VALUE
    private var cachedAncestorsRootOverride: Int = Int.MIN_VALUE
    private var cachedZPlan: Map<Int, Float> = emptyMap()
    private var cachedZTopologySeq: Int = Int.MIN_VALUE
    private var cachedZRootOverride: Int = Int.MIN_VALUE
    private val traversalCache = OcclusionSyncCache.TraversalAnchorCache()
    private var accessibilityManager: AccessibilityManager? = null
    private val accessibilityStateListener = AccessibilityManager.AccessibilityStateChangeListener {
        onAccessibilityStateChanged()
    }

    init {
        canvasView.nativeViewAncestorCheck = ::isNativeViewAncestor
        canvasView.nativeViewSpecAncestorCheck = ::isAnyNativeViewSpecAncestor
        canvasView.nativeViewPreLayerPunch = ::punchNativeViewDescendants
        canvasView.nativeViewPunchClipOut = ::applyCanvasPunchClipOut
        canvasView.hasVisibleNativeViewAt = ::hasVisibleNativeViewAt
        canvasView.setOnGenericMotionListener { _, ev -> canvasView.handleNativeGenericMotion(ev) }
        try {
            val am = context.getSystemService(Context.ACCESSIBILITY_SERVICE) as? AccessibilityManager
            accessibilityManager = am
            am?.addAccessibilityStateChangeListener(accessibilityStateListener)
        } catch (_: Throwable) {
            accessibilityManager = null
        }
    }

    private fun isAccessibilityEnabled(): Boolean = try {
        accessibilityManager?.isEnabled == true
    } catch (_: Throwable) {
        false
    }

    private fun onAccessibilityStateChanged() {
        if (destroyed || shared.destroyed) return
        val axOn = isAccessibilityEnabled()
        for (binding in bindings.values) {
            val mv = binding.mountedView ?: continue
            val exposed = !binding.isHidden && !binding.isInert && !binding.isAxHidden
            if (axOn && exposed) ensureRootAccessibilityDelegate(binding, mv)
            if (binding.isDisabled || hasActiveDisabledProtection(binding)) {
                syncDisabledAccessibilityProtection(binding, mv)
            }
        }
    }

    private fun hasActiveDisabledProtection(binding: NativeBinding): Boolean =
        binding.hasBypassedProvider ||
            binding.disabledProxyActive ||
            binding.disabledLayoutListener != null ||
            binding.disabledDescendantDelegates?.isNotEmpty() == true

    fun hasVisibleNativeViewAt(xPx: Float, yPx: Float): Boolean {
        for (binding in bindings.values) {
            if (binding.isHidden || binding.isInert || binding.isPointerNone) continue
            if (pointHitsNativeContainerBox(
                    xPx = xPx,
                    yPx = yPx,
                    leftPx = binding.leftPx.toFloat(),
                    topPx = binding.topPx.toFloat(),
                    widthPx = binding.widthPx.toFloat(),
                    heightPx = binding.heightPx.toFloat(),
                    scale = binding.scale,
                    rotationDeg = binding.rotation,
                    isOutsideLocalClip = binding.container::pointOutsideClip,
                )
            ) {
                return true
            }
        }
        return false
    }

    private fun invalidateSyncCache() {
        lastSyncSpecsVersion = -1L
        lastSyncWasFailClosed = false
        cachedAncestors = emptySet()
        cachedAncestorsSpecsVersion = -1L
        cachedAncestorsTopologySeq = Int.MIN_VALUE
        cachedAncestorsRootOverride = Int.MIN_VALUE
        cachedZPlan = emptyMap()
        cachedZTopologySeq = Int.MIN_VALUE
        cachedZRootOverride = Int.MIN_VALUE
        traversalCache.clear()
    }

    private fun currentAncestors(): Set<Int> {
        val specs = shared.specs
        val rootOverride = canvasView.renderRootOverride
        if (specs.isEmpty()) {
            cachedAncestors = emptySet()
            cachedAncestorsSpecsVersion = shared.specsVersion
            cachedAncestorsTopologySeq = scene.nativeViewTopologySeq
            cachedAncestorsRootOverride = rootOverride
            return cachedAncestors
        }
        val sv = shared.specsVersion
        val ts = scene.nativeViewTopologySeq
        if (cachedAncestorsSpecsVersion != sv || cachedAncestorsTopologySeq != ts || cachedAncestorsRootOverride != rootOverride) {
            cachedAncestors = computeScopedNativeViewAncestors(scene, specs.keys, rootOverride)
            cachedAncestorsSpecsVersion = sv
            cachedAncestorsTopologySeq = ts
            cachedAncestorsRootOverride = rootOverride
        }
        return cachedAncestors
    }

    private fun ensureHardwareLayer() {
        if (!hardwareLayerAcquired) {
            hardwareLayerAcquired = true
            canvasView.acquireHardwareLayer()
        }
    }

    private fun releaseHardwareLayerIfHeld() {
        if (hardwareLayerAcquired) {
            hardwareLayerAcquired = false
            canvasView.releaseHardwareLayer()
        }
    }

    private fun applyCanvasPunchClipOut(
        canvas: Canvas,
        nodeId: Int,
        density: Float,
        wPx: Float,
        hPx: Float,
    ): Int {
        val b = bindings[nodeId] ?: return ExactCanvasView.PUNCH_SKIP_HIDDEN
        if (b.isHidden || b.instance == null) return ExactCanvasView.PUNCH_SKIP_HIDDEN
        return punchClipScratch.clipOutAll(canvas, b.canvasPunchExclusions, density, wPx, hPx)
    }

    private fun isVisibleNativeView(nodeId: Int): Boolean {
        val b = bindings[nodeId] ?: return false
        return !b.isHidden && b.instance != null
    }

    fun punchNativeViewDescendants(
        canvas: Canvas, container: SceneNode, wPx: Float, hPx: Float, density: Float, viewHeightPx: Float,
        hiddenReorderRowId: Int, transformFor: (Int) -> GestureController.TransformState?,
        punchLeaf: (Canvas, SceneNode, Float, Float) -> Unit,
    ) = punchNativeViewDescendantsGeometry(
        canvas, scene, container, wPx, hPx, density, viewHeightPx, hiddenReorderRowId,
        canvasView.renderRootOverride, transformFor, ::isNativeViewAncestor, ::isVisibleNativeView, punchLeaf,
    )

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
        shared.specsVersion++
        invalidateSyncCache()
    }

    fun resetAll() {
        syncDeferredWhileDeferring = false
        shared.clearDeferredSync(this)
        shared.discardPendingEvents()
        shared.specs.clear()
        shared.validatedSpecs.clear()
        shared.specsVersion++
        try {
            retireAllBindings()
        } finally {
            releaseHardwareLayerIfHeld()
            invalidateSyncCache()
        }
    }

    fun isNativeViewAncestor(ancestorId: Int): Boolean = visibleAncestors.contains(ancestorId)

    fun isAnyNativeViewSpecAncestor(ancestorId: Int): Boolean {
        val rootOverride = canvasView.renderRootOverride
        return (shared.specs.containsKey(ancestorId) && belongsToRootSubtree(scene, ancestorId, rootOverride)) ||
            currentAncestors().contains(ancestorId)
    }

    private fun updateVisibleAncestors(visibleIds: List<Int>, rootOverride: Int) {
        val next = computeScopedNativeViewAncestors(scene, visibleIds, rootOverride)
        if (next != visibleAncestors) {
            for (aid in visibleAncestors) {
                if (!next.contains(aid)) scene.nodes[aid]?.renderDirty = true
            }
            for (aid in next) {
                if (!visibleAncestors.contains(aid)) scene.nodes[aid]?.renderDirty = true
            }
            visibleAncestors = next
        }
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

    /** Run `scene.resetOnDecodeFailure()` while unconditionally cancelling any frames/timers scheduled during teardown. */
    fun runDecodeFailureReset(reset: () -> Unit) {
        shared.moduleContext.cancelTicketsDuring(reset)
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
        val hadModuleBefore = shared.module != null
        return try {
            shared.moduleContext.captureTicketsOnFailure {
                try {
                    sync(failClosed = true)
                    onSyncDialogs()
                } catch (t: Throwable) {
                    android.util.Log.e("Exact", formatNativeViewErrorLog("scene", "publish", t))
                    discardPendingEvents()
                    try {
                        scene.resetOnDecodeFailure()
                    } finally {
                        if (!hadModuleBefore) {
                            shared.rollbackInitialModule()
                        }
                    }
                    throw if (t is SanitizedNativeViewException) t else sanitizedFailure("scene", "publish", t)
                }
            }
            null
        } catch (t: Throwable) {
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
        shared.specsVersion++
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

    internal fun runDeferredSync() {
        if (!syncDeferredWhileDeferring || destroyed || shared.destroyed) return
        syncDeferredWhileDeferring = false
        sync(failClosed = false)
    }

    fun sync(failClosed: Boolean = false) {
        if (destroyed || shared.destroyed) return
        if (!failClosed && shared.deferringEvents) {
            syncDeferredWhileDeferring = true
            shared.markDeferredSync(this, ::runDeferredSync)
            return
        }
        syncDeferredWhileDeferring = false
        shared.clearDeferredSync(this)
        val specs = shared.specs
        val rootOverride = canvasView.renderRootOverride
        val viewW = canvasView.width
        val viewH = canvasView.height
        val hiddenReorderRowId = canvasView.hiddenReorderRowId()
        val hasGestureTransform = canvasView.hasActiveGestureTransforms() && (specs.isNotEmpty() || bindings.isNotEmpty())
        val layoutSeq = scene.nativeViewLayoutSeq
        if (lastSyncSpecsVersion == shared.specsVersion &&
            lastSyncLayoutSeq == layoutSeq &&
            lastSyncCanvasW == viewW &&
            lastSyncCanvasH == viewH &&
            lastSyncRootOverride == rootOverride &&
            lastSyncHiddenReorderId == hiddenReorderRowId &&
            !hasGestureTransform &&
            !lastSyncHadGestureTransform &&
            (!failClosed || lastSyncWasFailClosed)
        ) {
            reconcileAccessibilityDelegates()
            return
        }
        if (failClosed) {
            validateLiveSpecs(rootOverride)
        }
        if (specs.isEmpty() && bindings.isEmpty()) {
            releaseHardwareLayerIfHeld()
            val stateChanged = lastSyncSpecsVersion != shared.specsVersion ||
                lastSyncRootOverride != rootOverride ||
                lastSyncLayoutSeq != layoutSeq
            lastSyncSpecsVersion = shared.specsVersion
            lastSyncLayoutSeq = layoutSeq
            lastSyncCanvasW = viewW
            lastSyncCanvasH = viewH
            lastSyncRootOverride = rootOverride
            lastSyncHiddenReorderId = hiddenReorderRowId
            lastSyncHadGestureTransform = hasGestureTransform
            if (failClosed) {
                lastSyncWasFailClosed = true
            } else if (stateChanged) {
                lastSyncWasFailClosed = false
            }
            return
        }
        val density = context.resources.displayMetrics.density
        val viewWidthDp = if (density > 0f) viewW / density else 0f
        val viewHeightDp = if (density > 0f) viewH / density else 0f

        // Step 1: Retire only bindings whose spec was removed, node disappeared, kind changed,
        // or subtree moved out of this host. Offscreen/occluded/covered-route nodes stay alive.
        var punchInvalidationNeeded = false
        val retireIt = bindings.entries.iterator()
        while (retireIt.hasNext()) {
            val entry = retireIt.next()
            val id = entry.key
            if (!specs.containsKey(id) || !belongsToRootSubtree(scene, id, rootOverride)) {
                val toRetire = entry.value
                if (!toRetire.isHidden) punchInvalidationNeeded = true
                retireIt.remove()
                retireBinding(toRetire)
            }
        }

        // Step 2: Project visible nodes in paint order.
        paintOrder.clear()
        if (specs.isNotEmpty()) {
            collectNativeViewPaintOrder(scene, specs.keys, currentAncestors(), paintOrder, rootOverride, hiddenReorderRowId)
        }

        val visibleIds = ArrayList<Int>(paintOrder.size)
        val visibleSet = HashSet<Int>(paintOrder.size)
        occlusionCache.clear()

        for (id in paintOrder) {
            val spec = specs[id] ?: continue
            val node = scene.nodes[id] ?: continue
            val projection = projectNativeViewGeometry(
                scene, node, rootOverride, hiddenReorderRowId, viewHeightDp, viewWidthDp, canvasView::gestureTransform,
            ) ?: continue
            if (scene.coveredByLaterSibling(
                    id, projection.visLeft, projection.visTop, projection.visRight, projection.visBottom,
                    canvasView::gestureTransform, viewHeightDp, rootOverride = rootOverride,
                    hiddenReorderRowId = hiddenReorderRowId, strictOpaqueUnrounded = true,
                    requirePointerOpaque = true, cache = occlusionCache,
                )
            ) {
                continue
            }
            val isAxOccluded = !projection.isAxHidden && scene.coveredByLaterSibling(
                id, projection.visLeft, projection.visTop, projection.visRight, projection.visBottom,
                canvasView::gestureTransform, viewHeightDp, rootOverride = rootOverride,
                forAccessibility = true, hiddenReorderRowId = hiddenReorderRowId, cache = occlusionCache,
            )
            val effectiveAxHidden = projection.isAxHidden || isAxOccluded

            val unsupported = !projection.supportsSeparateSurface() &&
                resolveFactory(spec.tag).requiresSeparateSurface()
            var binding = bindings[id]
            if (binding != null && binding.generation != node.generation) {
                binding.generation = node.generation
                teardownInstance(binding)
            }
            if (binding == null) {
                binding = createAndConfigureBinding(
                    id = id, node = node, spec = spec, isInert = projection.isInert,
                    isDisabled = projection.isDisabled, isAxHidden = effectiveAxHidden, startHidden = false, unsupported = unsupported,
                )
                punchInvalidationNeeded = true
            } else {
                val wasHidden = binding.isHidden
                if (wasHidden) {
                    binding.isHidden = false
                    punchInvalidationNeeded = true
                }
                syncAccessibilityAndInert(
                    binding, node, projection.isInert, projection.isDisabled, effectiveAxHidden, force = wasHidden,
                )
                if (unsupported && binding.instance !is FailedPresentation) {
                    binding.mountedView?.visibility = View.INVISIBLE
                    teardownInstance(binding)
                    mountInstance(binding, spec, fallback(binding))
                } else {
                    configureInstance(binding, spec)
                }
            }

            if (binding.instance != null) {
                binding.mountedView?.let { mv ->
                    ensureRootAccessibilityDelegate(binding, mv)
                    if (binding.isDisabled) syncDisabledAccessibilityProtection(binding, mv)
                }
                binding.container.bgColor = node.bgColor
                if (binding.container.visibility != View.VISIBLE) {
                    binding.container.visibility = View.VISIBLE
                }
                if (syncGeometryAndClip(binding, node, projection, density, hiddenReorderRowId)) {
                    punchInvalidationNeeded = true
                }
                visibleIds.add(id)
                visibleSet.add(id)
            } else {
                hideBinding(binding, force = true)
            }
        }

        // Step 3: Eagerly create/recreate live hidden specs during failClosed publication so
        // throwing factories or generation/tag swaps fail closed before acknowledgeDelta (never
        // escaping onto a later scroll reveal), and keep hidden bindings in View.GONE with fresh props.
        for ((id, spec) in specs) {
            if (visibleSet.contains(id)) continue
            if (!belongsToRootSubtree(scene, id, rootOverride)) continue
            val node = scene.nodes[id] ?: continue
            val (nodeInert, nodeDisabled, nodeAxHidden) =
                resolveEffectiveHiddenMetadata(scene, node, rootOverride)
            val existing = bindings[id]
            if (existing == null) {
                if (failClosed) {
                    createAndConfigureBinding(id, node, spec, nodeInert, nodeDisabled, nodeAxHidden, startHidden = true)
                }
                continue
            }
            existing.isInert = nodeInert
            existing.isDisabled = nodeDisabled
            existing.isAxHidden = nodeAxHidden
            existing.container.bgColor = node.bgColor
            if (!existing.isHidden) punchInvalidationNeeded = true
            hideBinding(existing)
            if (existing.generation != node.generation) {
                existing.generation = node.generation
                teardownInstance(existing)
                if (failClosed) {
                    configureInstance(existing, spec)
                }
            } else if (existing.instance != null && existing.tag != spec.tag) {
                teardownInstance(existing)
                if (failClosed) {
                    configureInstance(existing, spec)
                }
            } else if (existing.instance == null && failClosed) {
                configureInstance(existing, spec)
            } else if (existing.instance != null && existing.lastPropsJson != spec.propsJson) {
                updateProps(existing, spec)
            }
        }

        updateVisibleAncestors(visibleIds, rootOverride)
        syncStackOrder(visibleIds, rootOverride)
        if (visibleIds.isNotEmpty()) {
            ensureHardwareLayer()
        } else {
            releaseHardwareLayerIfHeld()
        }
        if (punchInvalidationNeeded) canvasView.invalidate()
        val stateChanged = lastSyncSpecsVersion != shared.specsVersion ||
            lastSyncRootOverride != rootOverride ||
            lastSyncLayoutSeq != layoutSeq
        lastSyncSpecsVersion = shared.specsVersion
        lastSyncLayoutSeq = layoutSeq
        lastSyncCanvasW = viewW
        lastSyncCanvasH = viewH
        lastSyncRootOverride = rootOverride
        lastSyncHiddenReorderId = hiddenReorderRowId
        lastSyncHadGestureTransform = hasGestureTransform
        if (failClosed) {
            lastSyncWasFailClosed = true
        } else if (stateChanged) {
            lastSyncWasFailClosed = false
        }
    }

    fun onPause() {
        if (ownsModule) shared.moduleContext.onPause()
    }

    fun onResume() {
        if (ownsModule && !destroyed) shared.moduleContext.onResume()
    }

    fun onDestroy() {
        destroyed = true
        syncDeferredWhileDeferring = false
        shared.clearDeferredSync(this)
        try {
            canvasView.setNativeViewTransformListener(null)
            canvasView.nativeViewAncestorCheck = null
            canvasView.nativeViewSpecAncestorCheck = null
            canvasView.nativeViewPreLayerPunch = null
            canvasView.nativeViewPunchClipOut = null
            canvasView.hasVisibleNativeViewAt = null
            canvasView.setOnGenericMotionListener(null)
            accessibilityManager?.removeAccessibilityStateChangeListener(accessibilityStateListener)
        } catch (t: Throwable) {
            android.util.Log.w("Exact", formatNativeViewErrorLog("host", "destroy", t))
        }
        accessibilityManager = null
        try {
            retireAllBindings()
        } finally {
            releaseHardwareLayerIfHeld()
            traversalCache.clear()
            if (ownsModule) {
                shared.close()
            }
        }
    }

    private fun forwardTouchInCanvasCoords(ev: MotionEvent): Boolean {
        canvasView.getLocationOnScreen(canvasScreenLoc)
        val mapped = MotionEvent.obtain(ev)
        return try {
            mapped.setLocation(ev.rawX - canvasScreenLoc[0], ev.rawY - canvasScreenLoc[1])
            canvasView.dispatchNativeViewHandoffTouch(mapped)
        } finally {
            mapped.recycle()
        }
    }

    private fun createAndConfigureBinding(
        id: Int,
        node: SceneNode,
        spec: NativeViewSpec,
        isInert: Boolean,
        isDisabled: Boolean,
        isAxHidden: Boolean,
        startHidden: Boolean,
        unsupported: Boolean = false,
    ): NativeBinding {
        val container = ExactNativeContainer(context).apply {
            logTag = spec.tag
            clipChildren = true
            clipToPadding = false
            bgColor = node.bgColor
            ancestorScrollAxes = { scrollableAncestorAxes(scene, id, canvasView.renderRootOverride) }
            forwardTouchToCanvas = ::forwardTouchInCanvasCoords
        }
        val binding = NativeBinding(nodeId = id, container = container, generation = node.generation).apply {
            this.isHidden = startHidden
        }
        container.onAccessibilityReconcile = {
            if (!binding.isHidden && !binding.isInert && !binding.isAxHidden) {
                binding.mountedView?.let { mv ->
                    ensureRootAccessibilityDelegate(binding, mv)
                    if (binding.isDisabled) syncDisabledAccessibilityProtection(binding, mv)
                }
            }
        }
        syncAccessibilityAndInert(
            binding,
            node,
            isInert,
            isDisabled,
            isAxHidden,
            force = true,
        )
        // Hold event deferral and ticket capture across BOTH factory creation and container
        // attachment so a throwing create() or addView() cancels frames/after tickets and never
        // lets synchronous init events escape.
        val wasDeferring = shared.deferringEvents
        if (!wasDeferring) shared.deferringEvents = true
        try {
            shared.moduleContext.captureTicketsOnFailure {
                mountInstance(binding, spec, if (unsupported) fallback(binding) else resolveFactory(spec.tag))
                try {
                    if (startHidden) {
                        hideBinding(binding, force = true)
                    }
                    // Insert behind canvasView so Contract overlays paint and hit-test on top.
                    val canvasIndex = rootLayout.indexOfChild(canvasView).coerceAtLeast(0)
                    rootLayout.addView(container, canvasIndex, FrameLayout.LayoutParams(1, 1))
                } catch (t: Throwable) {
                    // Invalidate the callback nonce before detach so a detach listener cannot emit
                    // into the live session, and always destroy + discard events even if removeView throws.
                    binding.nonce += 1L
                    try {
                        rootLayout.removeView(container)
                    } catch (rt: Throwable) {
                        android.util.Log.w("Exact", formatNativeViewErrorLog(spec.tag, "removeView", rt))
                    } finally {
                        teardownInstance(binding)
                    }
                    android.util.Log.e("Exact", formatNativeViewErrorLog(spec.tag, "attach", t))
                    throw sanitizedFailure(spec.tag, "attach", t)
                }
            }
        } catch (t: Throwable) {
            if (!wasDeferring) shared.discardPendingEvents()
            throw t
        }
        bindings[id] = binding
        lastVisibleOrder.clear()
        if (!wasDeferring) shared.flushPendingEvents()
        return binding
    }

    private fun fallback(binding: NativeBinding) = ExactNativeFactory { _, _, events ->
        FailedPresentation(context, events) {
            if (!destroyed && !binding.isHidden && !binding.isInert && !binding.isDisabled &&
                bindings[binding.nodeId] === binding && !shared.deferringEvents
            ) {
                teardownInstance(binding)
                invalidateSyncCache()
                sync()
                shared.onRetry?.invoke(captureCommandTargets())
            }
        }
    }

    private class SanitizedNativeViewException(message: String) : IllegalStateException(message)

    private fun sanitizedFailure(tag: String, op: String, t: Throwable): IllegalStateException =
        SanitizedNativeViewException(formatNativeViewErrorLog(tag, op, t))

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
            throw SanitizedNativeViewException(msg)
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
            shared.moduleContext.captureTicketsOnFailure {
                existing.setProps(props)
            }
            if (existing !is FailedPresentation) binding.bindCommand(props["@exact:id"])
            binding.lastPropsJson = spec.propsJson
            binding.mountedView?.let { mv ->
                ensureRootAccessibilityDelegate(binding, mv)
                if (binding.isDisabled) syncDisabledAccessibilityProtection(binding, mv)
            }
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
        var size: Pair<Float, Float>? = null
        val events = ExactNativeEvents(
            emit = { wireKind, value ->
                shared.enqueueEvent {
                    if (!destroyed && !shared.destroyed && binding.nonce == mine) {
                        val liveNode = scene.nodes[binding.nodeId]
                        if (liveNode != null &&
                            liveNode.generation == binding.generation &&
                            !binding.isInert &&
                            !binding.isDisabled
                        ) {
                            onNativeEvent(scene.revision, binding.nodeId, binding.generation, wireKind, value)
                        }
                    }
                }
            },
            onIntrinsicSize = { w, h ->
                require(w.isFinite() && h.isFinite() && w > 0f && h > 0f) {
                    "Intrinsic size must be finite and positive"
                }
                shared.enqueueEvent {
                    if (!destroyed && binding.nonce == mine && !shared.destroyed &&
                        scene.nodes[binding.nodeId]?.generation == binding.generation && size != (w to h)
                    ) {
                        size = w to h
                        shared.onIntrinsicSize?.invoke(scene.revision, binding.nodeId, binding.generation, w, h)
                    }
                }
            },
        )
        var created: ExactNativeInstance? = null
        var mountedView: View? = null
        val wasDeferring = shared.deferringEvents
        if (!wasDeferring) shared.deferringEvents = true
        try {
            shared.moduleContext.captureTicketsOnFailure {
                val inst = factory.create(mod, props, events)
                val instOwner = shared.mountedInstances[inst]
                if (instOwner != null && instOwner !== binding) {
                    throw IllegalStateException(
                        "ExactNativeFactory returned an ExactNativeInstance already mounted by another native view",
                    )
                }
                created = inst
                val childView = inst.view
                val viewOwner = shared.mountedViews[childView]
                if ((viewOwner != null && viewOwner !== binding) ||
                    (childView.parent is ExactNativeContainer && childView.parent !== binding.container)
                ) {
                    throw IllegalStateException("ExactNativeFactory returned a View already mounted by another native view")
                }
                mountedView = childView
                (childView.parent as? ViewGroup)?.removeView(childView)
                ensureRootAccessibilityDelegate(binding, childView)
                shared.mountedInstances[inst] = binding
                shared.mountedViews[childView] = binding
                binding.mountedView = childView
                syncDisabledAccessibilityProtection(binding, childView)
                binding.container.removeAllViews()
                binding.container.addView(
                    childView,
                    FrameLayout.LayoutParams(
                        FrameLayout.LayoutParams.MATCH_PARENT,
                        FrameLayout.LayoutParams.MATCH_PARENT,
                    ),
                )
                binding.bindCommand(if (inst is FailedPresentation) null else props["@exact:id"], fresh = true)
                binding.tag = spec.tag
                binding.container.logTag = spec.tag
                binding.lastPropsJson = spec.propsJson
                binding.instance = inst
            }
            if (!wasDeferring) shared.flushPendingEvents()
        } catch (t: Throwable) {
            // Invalidate any event callbacks registered before throwing and discard uncommitted events.
            binding.nonce += 1L
            if (!wasDeferring) shared.discardPendingEvents()
            cleanupMountedView(binding, spec.tag, mountedView, created, cancelTouch = false)
            android.util.Log.e("Exact", formatNativeViewErrorLog(spec.tag, "create", t))
            throw sanitizedFailure(spec.tag, "create", t)
        }
    }

    private fun hideBinding(binding: NativeBinding, force: Boolean = false) {
        if (force || !binding.isHidden) {
            binding.isHidden = true
            binding.canvasPunchExclusions = emptyList()
            binding.container.visibility = View.GONE
            binding.container.blockInteraction = true
            binding.container.allowExploreHoverWhenDisabled = false
            binding.container.interceptHoverForDisabledProxy = false
            binding.container.hideAccessibilityHover = true
            binding.container.cancelActiveTouch()
            binding.container.descendantFocusability = ViewGroup.FOCUS_BLOCK_DESCENDANTS
            binding.container.clearFocus()
            binding.container.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
            if (hasActiveDisabledProtection(binding)) {
                binding.mountedView?.let { syncDisabledAccessibilityProtection(binding, it) }
            }
        }
    }

    private fun syncGeometryAndClip(
        binding: NativeBinding,
        node: SceneNode,
        projection: NativeViewProjection,
        density: Float,
        hiddenReorderRowId: Int,
    ): Boolean {
        val leftPx = (projection.leftDp * density).roundToInt()
        val topPx = (projection.topDp * density).roundToInt()
        val widthPx = (projection.widthDp * density).roundToInt().coerceAtLeast(1)
        val heightPx = (projection.heightDp * density).roundToInt().coerceAtLeast(1)
        if (binding.leftPx != leftPx || binding.topPx != topPx || binding.widthPx != widthPx || binding.heightPx != heightPx) {
            binding.leftPx = leftPx
            binding.topPx = topPx
            binding.widthPx = widthPx
            binding.heightPx = heightPx
            binding.container.syncedWidthPx = widthPx
            binding.container.syncedHeightPx = heightPx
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
            binding.container.applyCornerRadiiPx(rTL, rTR, rBR, rBL)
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

        val backdropPlan = resolveNativeBackdropPlan(
            scene = scene,
            nodeId = node.id,
            rootOverride = canvasView.renderRootOverride,
            hiddenReorderRowId = hiddenReorderRowId,
            cache = occlusionCache,
            isVideoUnderlay = canvasView.videoLiveSpecCheck ?: { true },
            transformFor = canvasView::gestureTransform,
        )
        val uniformBorderRadiusPx = if (rTL > 0f && rTL == rTR && rTR == rBR && rBR == rBL) rTL else -1f
        binding.container.setBorder(
            btPx = node.borderTop * density,
            brPx = node.borderRight * density,
            bbPx = node.borderBottom * density,
            blPx = node.borderLeft * density,
            cTop = node.borderColorTop,
            cRight = node.borderColorRight,
            cBottom = node.borderColorBottom,
            cLeft = node.borderColorLeft,
            uniformRadiusPx = uniformBorderRadiusPx,
        )
        val prevExcl = binding.canvasPunchExclusions
        val nextExcl = backdropPlan.canvasPunchExclusions
        val punchExclChanged = prevExcl.size != nextExcl.size ||
            nextExcl.indices.any { !prevExcl[it].sameAs(nextExcl[it]) }
        binding.canvasPunchExclusions = nextExcl
        binding.container.setBackdropLayers(
            backdropPlan.layers,
            density,
            backdropPlan.needsRootSaveLayer,
            backdropPlan.finalCutouts,
        )
        binding.container.contentAlpha = backdropPlan.contentAlpha
        val nextContainerAlpha = backdropPlan.containerAlpha
        if (binding.alpha != nextContainerAlpha) {
            binding.alpha = nextContainerAlpha
            binding.container.alpha = nextContainerAlpha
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
        return punchExclChanged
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
        val pointerNone = node.isPointerNone
        val prevBlocked = binding.isInert || binding.isDisabled
        val prevHideAx = binding.isInert || binding.isAxHidden
        val prevDisabled = binding.isDisabled
        val prevInert = binding.isInert
        val prevAxHidden = binding.isAxHidden
        val hideAx = isInert || isAxHidden
        if (force || binding.isPointerNone != pointerNone) {
            binding.isPointerNone = pointerNone
            binding.container.blockPointer = pointerNone
            if (pointerNone) {
                binding.container.cancelActiveTouch()
            }
        }
        val axMetaChanged = force || prevHideAx != hideAx || prevDisabled != isDisabled ||
            prevAxHidden != isAxHidden || binding.contentDesc != node.label || binding.testId != node.testId
        val interactionChanged = force || prevBlocked != blocked || prevInert != isInert || prevDisabled != isDisabled
        binding.isInert = isInert
        binding.isDisabled = isDisabled
        binding.isAxHidden = isAxHidden
        if (axMetaChanged) {
            binding.contentDesc = node.label
            binding.testId = node.testId
            binding.container.contentDescription = null
        }
        if (interactionChanged) {
            val effectiveBlocked = blocked || binding.isHidden
            binding.container.isEnabled = !isDisabled
            binding.container.blockInteraction = effectiveBlocked
            binding.container.descendantFocusability = if (effectiveBlocked) {
                ViewGroup.FOCUS_BLOCK_DESCENDANTS
            } else {
                ViewGroup.FOCUS_BEFORE_DESCENDANTS
            }
            if (effectiveBlocked) {
                binding.container.cancelActiveTouch()
                binding.container.clearFocus()
            }
            binding.mountedView?.let { syncDisabledAccessibilityProtection(binding, it) }
        }
        if (axMetaChanged) {
            if (!interactionChanged && prevHideAx != hideAx && (isDisabled || hasActiveDisabledProtection(binding))) {
                binding.mountedView?.let { syncDisabledAccessibilityProtection(binding, it) }
            }
            applyContainerAccessibilityMode(binding)
        }
    }

    private fun applyContainerAccessibilityMode(binding: NativeBinding) {
        val mv = binding.mountedView
        val mode = resolveNativeContainerAxMode(
            isHidden = binding.isHidden,
            isInert = binding.isInert,
            isAxHidden = binding.isAxHidden,
            isDisabled = binding.isDisabled,
            hasBypassedProvider = binding.hasBypassedProvider,
            hasMountedView = mv != null,
        )
        binding.container.allowExploreHoverWhenDisabled = mode.allowExploreHoverWhenDisabled
        binding.container.hideAccessibilityHover = mode.hideAccessibilityHover
        if (mode.useDisabledProxy && mv != null) {
            if (binding.savedChildImportantForAx == null) {
                binding.savedChildImportantForAx = mv.importantForAccessibility
            }
            mv.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
            val proxy = binding.installedProxyDelegate ?: SharedNativeModuleState.ChildAccessibilityDelegate(
                prev = null,
                packageName = packageName,
                canvasView = canvasView,
                getTestId = { binding.testId },
                getLabel = { binding.contentDesc.ifEmpty { binding.mountedView?.contentDescription?.toString().orEmpty() } },
                isDisabled = { true },
                getAnchor = { traversalAnchorFor(binding.nodeId) },
                getAfterNativeView = ::exposedViewForAfterNative,
                clipBounds = binding::clipAccessibility,
            ).also { binding.installedProxyDelegate = it }
            if (binding.container.accessibilityDelegate !== proxy) {
                binding.container.accessibilityDelegate = proxy
            }
            binding.disabledProxyActive = true
            binding.container.interceptHoverForDisabledProxy = true
        } else {
            val savedImp = binding.savedChildImportantForAx
            if (savedImp != null && mv != null) {
                binding.savedChildImportantForAx = null
                try {
                    mv.importantForAccessibility = savedImp
                } catch (_: Throwable) {
                }
            }
            if (binding.installedProxyDelegate != null &&
                binding.container.accessibilityDelegate === binding.installedProxyDelegate
            ) {
                binding.container.accessibilityDelegate = null
            }
            binding.disabledProxyActive = false
            binding.container.interceptHoverForDisabledProxy = false
        }
        // Keep container non-focusable (`NO`) when exposed so TalkBack stops once on the live
        // child view (preserving child role/state/name via AccessibilityDelegate even when disabled),
        // `YES` when proxying a disabled provider-backed child, and `NO_HIDE_DESCENDANTS` when
        // hidden, inert, or aria-hidden.
        binding.container.importantForAccessibility = mode.containerImportantForAx
    }

    private fun exposedViewForAfterNative(afterId: Int): View? {
        val prevBinding = bindings[afterId]
        return if (prevBinding != null && !prevBinding.isHidden && !prevBinding.isInert && !prevBinding.isAxHidden) {
            if (prevBinding.disabledProxyActive) prevBinding.container else prevBinding.mountedView
        } else {
            null
        }
    }

    private fun reconcileAccessibilityDelegates() {
        if (bindings.isEmpty() || !isAccessibilityEnabled()) return
        for (binding in bindings.values) {
            if (binding.isHidden || binding.isInert || binding.isAxHidden) continue
            binding.mountedView?.let { mv ->
                ensureRootAccessibilityDelegate(binding, mv)
                if (binding.isDisabled) syncDisabledAccessibilityProtection(binding, mv)
            }
        }
    }

    private fun ensureRootAccessibilityDelegate(binding: NativeBinding, childView: View) {
        val curDelegate = childView.accessibilityDelegate
        if (curDelegate === binding.installedChildDelegate && curDelegate != null) return
        val prevDelegate = if (curDelegate is SharedNativeModuleState.ChildAccessibilityDelegate) {
            binding.prevChildDelegate
        } else {
            curDelegate
        }
        val installedDelegate = SharedNativeModuleState.ChildAccessibilityDelegate(
            prev = prevDelegate,
            packageName = packageName,
            canvasView = canvasView,
            getTestId = { binding.testId },
            getLabel = { binding.contentDesc },
            isDisabled = { binding.isDisabled },
            getAnchor = { traversalAnchorFor(binding.nodeId) },
            getAfterNativeView = ::exposedViewForAfterNative,
            clipBounds = binding::clipAccessibility,
        )
        binding.prevChildDelegate = prevDelegate
        binding.installedChildDelegate = installedDelegate
        childView.accessibilityDelegate = installedDelegate
    }

    private fun syncDisabledAccessibilityProtection(binding: NativeBinding, childView: View) {
        if (binding.isDisabled && !binding.isHidden && !binding.isInert && !binding.isAxHidden) {
            val saved = binding.disabledDescendantDelegates
                ?: IdentityHashMap<View, Pair<View.AccessibilityDelegate?, View.AccessibilityDelegate>>().also {
                    binding.disabledDescendantDelegates = it
                }
            SharedNativeModuleState.installDisabledDescendantDelegates(
                root = childView,
                packageName = packageName,
                canvasView = canvasView,
                isDisabled = { binding.isDisabled },
                saved = saved,
            )
            if (isAccessibilityEnabled()) {
                val savedEnabled = binding.disabledBypassEnabled
                    ?: IdentityHashMap<View, Boolean>().also { binding.disabledBypassEnabled = it }
                binding.hasBypassedProvider = SharedNativeModuleState.syncDisabledBypassProviders(
                    root = childView,
                    savedEnabled = savedEnabled,
                )
                binding.disabledLayoutListener = SharedNativeModuleState.attachDisabledLayoutListener(
                    binding.container,
                    binding.disabledLayoutListener,
                ) {
                    if (!destroyed && !shared.destroyed && !binding.isHidden && !binding.isInert && !binding.isAxHidden && binding.isDisabled) {
                        binding.mountedView?.let { mv ->
                            ensureRootAccessibilityDelegate(binding, mv)
                            syncDisabledAccessibilityProtection(binding, mv)
                        }
                    }
                }
            } else {
                SharedNativeModuleState.detachDisabledLayoutListener(binding.container, binding.disabledLayoutListener)
                binding.disabledLayoutListener = null
                binding.disabledBypassEnabled?.let {
                    SharedNativeModuleState.restoreDisabledBypassProviders(it)
                }
                binding.hasBypassedProvider = false
            }
        } else {
            SharedNativeModuleState.detachDisabledLayoutListener(binding.container, binding.disabledLayoutListener)
            binding.disabledLayoutListener = null
            binding.disabledDescendantDelegates?.let {
                SharedNativeModuleState.restoreDisabledDescendantDelegates(it)
            }
            binding.disabledBypassEnabled?.let {
                SharedNativeModuleState.restoreDisabledBypassProviders(it)
            }
            binding.hasBypassedProvider = false
        }
        applyContainerAccessibilityMode(binding)
    }

    private fun traversalAnchorFor(nodeId: Int): NativeViewProjection.TraversalAnchor {
        if (lastVisibleOrder.isEmpty()) return NativeViewProjection.TraversalAnchor()
        val exposedNativeOrder = ArrayList<Int>(lastVisibleOrder.size)
        for (id in lastVisibleOrder) {
            val b = bindings[id]
            if (b != null && !b.isHidden && !b.isInert && !b.isAxHidden) exposedNativeOrder.add(id)
        }
        if (exposedNativeOrder.isEmpty()) return NativeViewProjection.TraversalAnchor()
        return traversalCache.lookup(
            nodeId = nodeId,
            scene = scene,
            exposedNativeOrder = exposedNativeOrder,
            canvasExposed = canvasView.exposedAccessibilityIds(),
            rootOverride = canvasView.renderRootOverride,
            reorderId = canvasView.hiddenReorderRowId(),
            hasGesture = canvasView.hasActiveGestureTransforms(),
        )
    }

    private fun syncStackOrder(visibleIds: List<Int>, rootOverride: Int) {
        val topoSeq = scene.nativeViewTopologySeq
        if (visibleIds == lastVisibleOrder &&
            cachedZTopologySeq == topoSeq &&
            cachedZRootOverride == rootOverride
        ) {
            return
        }
        lastVisibleOrder.clear()
        lastVisibleOrder.addAll(visibleIds)
        if (visibleIds.isEmpty()) return
        val zPlan = if (rootOverride == 0) {
            cachedZTopologySeq = topoSeq
            cachedZRootOverride = rootOverride
            scene.rootUnderlayStackZ()
        } else {
            if (cachedZTopologySeq != topoSeq || cachedZRootOverride != rootOverride) {
                cachedZPlan = computeUnderlayStackZ(scene, rootOverride)
                cachedZTopologySeq = topoSeq
                cachedZRootOverride = rootOverride
            }
            cachedZPlan
        }
        // Assign strictly increasing negative z-order behind ExactCanvasView (z == 0f) using the
        // unified video + native-view scene paint order so overlapping underlays stack consistently
        // without detaching surfaces or lifting above Contract overlays or floating EditText fields.
        for (id in visibleIds) {
            val binding = bindings[id] ?: continue
            val targetZ = zPlan[id] ?: continue
            if (binding.container.z != targetZ) {
                binding.container.z = targetZ
            }
        }
    }

    private fun cleanupMountedView(
        binding: NativeBinding,
        tag: String,
        childView: View?,
        existing: ExactNativeInstance?,
        cancelTouch: Boolean,
    ) {
        val prevDelegate = binding.prevChildDelegate
        val installedDelegate = binding.installedChildDelegate
        val savedImportant = binding.savedChildImportantForAx
        binding.instance = null
        binding.mountedView = null
        if (childView != null && shared.mountedViews[childView] === binding) {
            shared.mountedViews.remove(childView)
        }
        if (existing != null && shared.mountedInstances[existing] === binding) {
            shared.mountedInstances.remove(existing)
        }
        binding.prevChildDelegate = null
        binding.installedChildDelegate = null
        binding.savedChildImportantForAx = null
        binding.hasBypassedProvider = false
        binding.disabledProxyActive = false
        binding.canvasPunchExclusions = emptyList()
        SharedNativeModuleState.detachDisabledLayoutListener(binding.container, binding.disabledLayoutListener)
        binding.disabledLayoutListener = null
        try {
            if (binding.installedProxyDelegate != null &&
                binding.container.accessibilityDelegate === binding.installedProxyDelegate
            ) {
                binding.container.accessibilityDelegate = null
            }
            binding.container.interceptHoverForDisabledProxy = false
        } catch (_: Throwable) {
        }
        if (cancelTouch) {
            binding.container.cancelActiveTouch()
        }
        try {
            binding.container.removeAllViews()
        } catch (t: Throwable) {
            android.util.Log.w("Exact", formatNativeViewErrorLog(tag, "detach", t))
        } finally {
            try {
                binding.disabledBypassEnabled?.let {
                    SharedNativeModuleState.restoreDisabledBypassProviders(it)
                }
            } catch (t: Throwable) {
                android.util.Log.w("Exact", formatNativeViewErrorLog(tag, "restoreEnabled", t))
            }
            try {
                binding.disabledDescendantDelegates?.let {
                    SharedNativeModuleState.restoreDisabledDescendantDelegates(it)
                }
            } catch (t: Throwable) {
                android.util.Log.w("Exact", formatNativeViewErrorLog(tag, "restoreDelegates", t))
            }
            if (childView != null) {
                if (savedImportant != null) {
                    try {
                        childView.importantForAccessibility = savedImportant
                    } catch (_: Throwable) {
                    }
                }
                try {
                    if (childView.accessibilityDelegate === installedDelegate) {
                        childView.accessibilityDelegate = prevDelegate
                    }
                } catch (t: Throwable) {
                    android.util.Log.w("Exact", formatNativeViewErrorLog(tag, "restoreDelegate", t))
                }
            }
            if (existing != null) {
                try {
                    existing.destroy()
                } catch (t: Throwable) {
                    android.util.Log.w("Exact", formatNativeViewErrorLog(tag, "destroy", t))
                }
            }
            binding.tag = ""
            binding.container.logTag = ""
            binding.lastPropsJson = ""
        }
    }

    private fun teardownInstance(binding: NativeBinding) {
        binding.nonce += 1L
        // Cancel any active touch stream and detach child views before invoking instance.destroy()
        // so framework cancellation callbacks can never fire on an already-destroyed instance,
        // and guarantee delegate restoration + instance.destroy() even if a detach listener throws.
        cleanupMountedView(binding, binding.tag, binding.mountedView, binding.instance, cancelTouch = true)
    }

    private fun retireBinding(binding: NativeBinding) {
        val tag = binding.tag
        try {
            binding.container.cancelHandedOffTouch()
        } catch (t: Throwable) {
            android.util.Log.w("Exact", formatNativeViewErrorLog(tag, "cancelTouch", t))
        }
        try {
            teardownInstance(binding)
        } catch (t: Throwable) {
            android.util.Log.w("Exact", formatNativeViewErrorLog(tag, "teardown", t))
        }
        try {
            rootLayout.removeView(binding.container)
        } catch (t: Throwable) {
            android.util.Log.w("Exact", formatNativeViewErrorLog(tag, "removeView", t))
        }
    }

    private fun retireAllBindings() {
        val snapshot = ArrayList(bindings.values)
        bindings.clear()
        lastVisibleOrder.clear()
        for (aid in visibleAncestors) scene.nodes[aid]?.renderDirty = true
        visibleAncestors.clear()
        for (binding in snapshot) {
            try {
                retireBinding(binding)
            } catch (t: Throwable) {
                android.util.Log.w("Exact", formatNativeViewErrorLog(binding.tag, "retire", t))
            }
        }
    }

    internal companion object {
        fun formatNativeViewErrorLog(tag: String, op: String, err: Throwable): String =
            formatNativeViewErrorLogCore(tag, op, err)

        fun resolveEffectiveInertAndDisabled(scene: SceneState, node: SceneNode, rootOverride: Int = 0): Pair<Boolean, Boolean> =
            resolveEffectiveInertAndDisabledGeometry(scene, node, rootOverride)

        fun belongsToRootSubtree(scene: SceneState, id: Int, rootOverride: Int = 0): Boolean =
            belongsToRootSubtreeGeometry(scene, id, rootOverride)

        fun computeNativeViewAncestors(scene: SceneState, nativeIds: Set<Int>): Set<Int> =
            computeNativeViewAncestorsGeometry(scene, nativeIds)

        fun collectNativeViewPaintOrder(
            scene: SceneState, nativeIds: Set<Int>, ancestors: Set<Int>, out: MutableList<Int>,
            rootOverride: Int = 0, hiddenReorderRowId: Int = 0,
        ): Int = collectNativeViewPaintOrderGeometry(scene, nativeIds, ancestors, out, rootOverride, hiddenReorderRowId)

        fun projectNativeViewGeometry(
            scene: SceneState, node: SceneNode, rootOverride: Int = 0, hiddenReorderRowId: Int = 0,
            viewHeightDp: Float = 0f, viewWidthDp: Float = 0f,
            transformFor: (Int) -> GestureController.TransformState? = { null },
        ): NativeViewProjection? = projectNativeViewGeometryCore(
            scene, node, rootOverride, hiddenReorderRowId, viewHeightDp, viewWidthDp, transformFor,
        )
    }
}

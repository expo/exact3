package exact.android

import android.app.Activity
import android.content.Context
import android.graphics.Rect
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.Choreographer
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import org.json.JSONObject
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.roundToInt

/**
 * Cancellation handle for frame and timer subscriptions owned by an [ExactModuleContext].
 */
class ExactTicket(private val onStop: () -> Unit) {
    private val stopped = AtomicBoolean(false)

    fun stop() {
        if (stopped.compareAndSet(false, true)) {
            onStop()
        }
    }
}

/** Frame tick delivered to [ExactModuleContext.frames]. */
data class ExactFrameTick(val now: Double, val dt: Double)

/**
 * Session-scoped Android context and scheduler passed to app-owned [ExactModule] subclasses (`P12`).
 */
class ExactModuleContext(
    val activity: Activity,
    private val onBackStateChanged: () -> Unit = {},
) {
    val context: Context get() = activity
    private val mainHandler = Handler(Looper.getMainLooper())
    private val timers = HashSet<Runnable>(8)
    private val frameCallbacks = LinkedHashMap<Long, (ExactFrameTick) -> Unit>(4)
    private var nextFrameId = 1L
    private var frameScheduled = false
    private var lastFrameNanos = 0L
    @Volatile
    private var closed = false

    private val choreographerCallback = object : Choreographer.FrameCallback {
        override fun doFrame(frameTimeNanos: Long) {
            frameScheduled = false
            if (closed || frameCallbacks.isEmpty()) {
                lastFrameNanos = 0L
                return
            }
            val nowMs = frameTimeNanos / 1_000_000.0
            val dtMs = if (lastFrameNanos == 0L) 0.0 else ((frameTimeNanos - lastFrameNanos).coerceAtLeast(0L)) / 1_000_000.0
            lastFrameNanos = frameTimeNanos
            val snapshot = ArrayList(frameCallbacks.entries)
            for ((id, cb) in snapshot) {
                if (closed) break
                if (!frameCallbacks.containsKey(id)) continue
                cb(ExactFrameTick(nowMs, dtMs))
            }
            if (!closed && frameCallbacks.isNotEmpty() && !frameScheduled) {
                frameScheduled = true
                Choreographer.getInstance().postFrameCallback(this)
            } else if (frameCallbacks.isEmpty()) {
                lastFrameNanos = 0L
            }
        }
    }

    private fun runOnMain(block: () -> Unit) {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            block()
        } else {
            mainHandler.post(block)
        }
    }

    /** Notify the host activity that a native view instance's [ExactNativeInstance.canHandleBack] changed. */
    fun notifyBackStateChanged() {
        if (closed) return
        runOnMain {
            if (!closed) onBackStateChanged()
        }
    }

    fun after(ms: Double, body: () -> Unit): ExactTicket {
        require(ms.isFinite()) { "after() delay must be finite: $ms" }
        if (closed) return ExactTicket {}
        val cancelled = AtomicBoolean(false)
        val delayMs = ms.coerceIn(0.0, 86_400_000.0).toLong()
        lateinit var task: Runnable
        task = Runnable {
            timers.remove(task)
            if (!closed && !cancelled.get()) body()
        }
        runOnMain {
            if (!closed && !cancelled.get()) {
                timers.add(task)
                mainHandler.postDelayed(task, delayMs)
            }
        }
        return ExactTicket {
            cancelled.set(true)
            runOnMain {
                timers.remove(task)
                mainHandler.removeCallbacks(task)
            }
        }
    }

    fun frames(body: (ExactFrameTick) -> Unit): ExactTicket {
        if (closed) return ExactTicket {}
        val cancelled = AtomicBoolean(false)
        var registeredId = 0L
        runOnMain {
            if (!closed && !cancelled.get()) {
                val id = nextFrameId++
                registeredId = id
                frameCallbacks[id] = body
                if (!frameScheduled) {
                    frameScheduled = true
                    lastFrameNanos = 0L
                    Choreographer.getInstance().postFrameCallback(choreographerCallback)
                }
            }
        }
        return ExactTicket {
            cancelled.set(true)
            runOnMain {
                if (registeredId != 0L) {
                    frameCallbacks.remove(registeredId)
                }
                if (frameCallbacks.isEmpty()) {
                    lastFrameNanos = 0L
                    if (frameScheduled) {
                        frameScheduled = false
                        Choreographer.getInstance().removeFrameCallback(choreographerCallback)
                    }
                }
            }
        }
    }

    internal fun close() {
        closed = true
        runOnMain {
            for (task in ArrayList(timers)) mainHandler.removeCallbacks(task)
            timers.clear()
            frameCallbacks.clear()
            lastFrameNanos = 0L
            if (frameScheduled) {
                frameScheduled = false
                Choreographer.getInstance().removeFrameCallback(choreographerCallback)
            }
        }
    }
}

/**
 * Event emitter passed to each [ExactNativeInstance] (`LLP 1024`, ordinals from `scene/tables/scene.json`).
 */
class ExactNativeEvents internal constructor(
    private val emit: (wireKind: Int, value: String) -> Unit,
) {
    fun press() = emit(0, "")
    fun change(value: String) = emit(20, value)
    fun focus() = emit(4, "")
    fun blur() = emit(5, "")
    fun key(chord: String) = emit(6, chord)
    fun hover(over: Boolean) = emit(if (over) 7 else 8, "")
    fun load() = emit(21, "")
    fun message(text: String) = emit(22, text)
    fun submit() = emit(23, "")
}

/**
 * Base class for an app-owned Android native view instance (`modules/android/Exact*.kt`).
 */
abstract class ExactNativeInstance(val events: ExactNativeEvents) {
    abstract val view: View
    open fun setProps(props: Map<String, String>) {}
    open fun onDarkModeChanged(dark: Boolean) {}
    open fun canHandleBack(): Boolean = false
    open fun onBackPressed(): Boolean = false
    open fun destroy() {}
}

/**
 * Factory registering one custom hyphenated native tag on an [ExactModule].
 */
class ExactNativeFactory(
    internal val builder: (ExactModule, Map<String, String>, ExactNativeEvents) -> ExactNativeInstance,
) {
    companion object {
        inline fun <reified M : ExactModule> create(
            crossinline make: (M, Map<String, String>, ExactNativeEvents) -> ExactNativeInstance,
        ): ExactNativeFactory = ExactNativeFactory { module, props, events ->
            make(module as M, props, events)
        }
    }
}

/**
 * Base class for an app-owned Android native module in `modules/android/Exact*.kt`.
 */
abstract class ExactModule(val context: ExactModuleContext) {
    abstract val views: Map<String, ExactNativeFactory>
    open fun destroy() {}
}

/**
 * Session-owned Android host mounting `Kind::NativeView` (`EXNV` tail) views alongside
 * [ExactFieldHost] inside `rootLayout`, synchronized on scene deltas and scrolls.
 */
internal class ExactNativeViewHost(
    private val activity: Activity,
    private val rootLayout: FrameLayout,
    private val scene: SceneState,
    private val canvasView: ExactCanvasView,
    private val onDispatchNativeEvent: (nodeId: Int, generation: Int, wireKind: Int, value: String) -> Unit,
    private val onBackStateChanged: () -> Unit,
    private val isDialogOpen: (Int) -> Boolean,
) {
    private class NativeNodeData(
        val tag: String,
        val propsJson: String,
    )

    private class NativeViewContainer(context: Context) : FrameLayout(context) {
        var pointerBlocked: Boolean = false
        var focusBlocked: Boolean = false
        private var touchActive: Boolean = false
        private var hoverActive: Boolean = false

        private fun outsideClip(x: Float, y: Float): Boolean {
            val clip = clipBounds ?: return false
            return x < clip.left || x >= clip.right || y < clip.top || y >= clip.bottom
        }

        fun cancelActiveInput() {
            val now = SystemClock.uptimeMillis()
            if (touchActive) {
                touchActive = false
                val cancel = MotionEvent.obtain(now, now, MotionEvent.ACTION_CANCEL, 0f, 0f, 0)
                try {
                    super.dispatchTouchEvent(cancel)
                } finally {
                    cancel.recycle()
                }
            }
            if (hoverActive) {
                hoverActive = false
                val exit = MotionEvent.obtain(now, now, MotionEvent.ACTION_HOVER_EXIT, 0f, 0f, 0)
                try {
                    super.dispatchHoverEvent(exit)
                } finally {
                    exit.recycle()
                }
            }
        }

        override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
            if (pointerBlocked) {
                cancelActiveInput()
                return false
            }
            val action = ev.actionMasked
            if (action == MotionEvent.ACTION_DOWN) {
                if (outsideClip(ev.x, ev.y)) return false
                touchActive = true
            } else if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
                touchActive = false
            }
            val handled = super.dispatchTouchEvent(ev)
            if (action == MotionEvent.ACTION_DOWN && !handled) {
                touchActive = false
            }
            return handled
        }

        override fun onInterceptTouchEvent(ev: MotionEvent): Boolean {
            if (pointerBlocked) return true
            return super.onInterceptTouchEvent(ev)
        }

        override fun dispatchHoverEvent(event: MotionEvent): Boolean {
            val action = event.actionMasked
            if (action == MotionEvent.ACTION_HOVER_EXIT) {
                hoverActive = false
                return super.dispatchHoverEvent(event)
            }
            if (pointerBlocked || outsideClip(event.x, event.y)) {
                if (hoverActive) {
                    hoverActive = false
                    val exit = MotionEvent.obtain(event)
                    exit.action = MotionEvent.ACTION_HOVER_EXIT
                    try {
                        super.dispatchHoverEvent(exit)
                    } finally {
                        exit.recycle()
                    }
                }
                return false
            }
            hoverActive = true
            return super.dispatchHoverEvent(event)
        }

        override fun dispatchKeyEvent(event: KeyEvent): Boolean {
            if (focusBlocked) return false
            return super.dispatchKeyEvent(event)
        }

        override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
            val action = event.actionMasked
            if (
                action == MotionEvent.ACTION_HOVER_ENTER ||
                action == MotionEvent.ACTION_HOVER_MOVE ||
                action == MotionEvent.ACTION_HOVER_EXIT
            ) {
                return super.dispatchGenericMotionEvent(event)
            }
            if (pointerBlocked || outsideClip(event.x, event.y)) return false
            return super.dispatchGenericMotionEvent(event)
        }

        override fun dispatchTrackballEvent(event: MotionEvent): Boolean {
            if (focusBlocked) return false
            return super.dispatchTrackballEvent(event)
        }
    }

    private class Binding(
        val nodeId: Int,
        val tag: String,
        val container: NativeViewContainer,
        val instance: ExactNativeInstance,
        var propsJson: String,
        var generation: Int,
        var leftPx: Int = Int.MIN_VALUE,
        var topPx: Int = Int.MIN_VALUE,
        var widthPx: Int = -1,
        var heightPx: Int = -1,
        var visible: Boolean = true,
        var inert: Boolean = false,
        var pointerBlocked: Boolean = false,
        var focusBlocked: Boolean = false,
    )

    private val mainHandler = Handler(Looper.getMainLooper())
    private val nodeData = LinkedHashMap<Int, NativeNodeData>(8)
    private val bindings = LinkedHashMap<Int, Binding>(8)
    private var moduleContext: ExactModuleContext? = null
    private var module: ExactModule? = null
    private var inSync = false
    private var lastDarkMode = false
    @Volatile
    private var destroyed = false

    val hasNativeViews: Boolean get() = bindings.isNotEmpty() || nodeData.isNotEmpty()

    fun attach(targetScene: SceneState) {
        targetScene.nativeViewTailHook = { buf -> applyTail(buf) }
        targetScene.nativeViewClearHook = { clear() }
        targetScene.nativeViewRemoveHook = { id -> removeNode(id) }
    }

    fun clear() {
        nodeData.clear()
    }

    fun removeNode(nodeId: Int) {
        nodeData.remove(nodeId)
    }

    fun applyTail(buf: ByteBuffer) {
        if (buf.remaining() < 4) return
        val startPos = buf.position()
        val magic = buf.int
        if (magic != NATIVE_VIEW_TAIL_MAGIC) {
            buf.position(startPos)
            return
        }
        check(buf.remaining() >= 9) { "truncated EXNV tail header" }
        val whole = buf.get().toInt() != 0
        val remCount = buf.int
        check(remCount >= 0 && remCount <= buf.remaining() / 4) {
            "truncated EXNV removals: count=$remCount remaining=${buf.remaining()}"
        }
        val removed = IntArray(remCount) { buf.int }
        check(buf.remaining() >= 4) { "truncated EXNV upsert count" }
        val upsertCount = buf.int
        check(upsertCount >= 0 && upsertCount <= buf.remaining() / 12) {
            "truncated EXNV upserts: count=$upsertCount remaining=${buf.remaining()}"
        }

        val upserts = ArrayList<Pair<Int, NativeNodeData>>(upsertCount)
        for (i in 0 until upsertCount) {
            check(buf.remaining() >= 12) { "truncated EXNV upsert header" }
            val nodeId = buf.int
            val tag = readUtf8Checked(buf)
            val propsJson = readUtf8Checked(buf)
            upserts.add(nodeId to NativeNodeData(tag, propsJson))
        }

        if (whole) nodeData.clear()
        for (id in removed) nodeData.remove(id)
        for ((id, data) in upserts) nodeData[id] = data
    }

    fun canHandleBack(): Boolean {
        if (destroyed || bindings.isEmpty()) return false
        for (b in ArrayList(bindings.values)) {
            if (b.visible && !b.focusBlocked && b.instance.canHandleBack()) return true
        }
        return false
    }

    fun onBackPressed(): Boolean {
        if (destroyed || bindings.isEmpty()) return false
        val list = ArrayList(bindings.values)
        for (i in list.size - 1 downTo 0) {
            val b = list[i]
            if (b.visible && !b.focusBlocked && b.instance.onBackPressed()) return true
        }
        return false
    }

    fun onDarkModeChanged(dark: Boolean) {
        lastDarkMode = dark
        for (b in ArrayList(bindings.values)) {
            b.instance.onDarkModeChanged(dark)
        }
    }

    fun sync(darkMode: Boolean) {
        if (destroyed) return
        lastDarkMode = darkMode
        if (nodeData.isEmpty() && bindings.isEmpty()) return
        val density = activity.resources.displayMetrics.density
        val vpW = (canvasView.width / density).takeIf { it > 0f }
            ?: (activity.resources.displayMetrics.widthPixels / density)
        val vpH = (canvasView.height / density).takeIf { it > 0f }
            ?: (activity.resources.displayMetrics.heightPixels / density)
        val live = HashSet<Int>(nodeData.size)

        inSync = true
        try {
            for ((id, data) in nodeData) {
                val node = scene.nodes[id] ?: continue
                if (node.kind != KIND_NATIVE_VIEW || node.isCovered || node.isDialogRoot) continue

                var hiddenByAncestor = false
                var isInert = node.inert
                var pid = node.parentId
                val ancestors = ArrayList<SceneNode>(16)
                var depth = 0
                while (pid != 0 && depth < MAX_SCENE_DEPTH) {
                    val p = scene.nodes[pid]
                    if (p == null || p.isCovered) {
                        hiddenByAncestor = true
                        break
                    }
                    if (p.inert) isInert = true
                    if (p.isDialogRoot) {
                        if (isDialogOpen(p.id)) {
                            android.util.Log.e(
                                "Exact",
                                "refusal: Kind::NativeView (`${data.tag}`) inside an open <dialog> sheet is not supported on Android",
                            )
                        }
                        hiddenByAncestor = true
                        break
                    }
                    ancestors.add(p)
                    pid = p.parentId
                    depth++
                }
                if (pid != 0) hiddenByAncestor = true
                if (hiddenByAncestor) continue

                var absX = 0f
                var absY = 0f
                var clipL = Float.NEGATIVE_INFINITY
                var clipT = Float.NEGATIVE_INFINITY
                var clipR = Float.POSITIVE_INFINITY
                var clipB = Float.POSITIVE_INFINITY
                var effAlpha = 1f

                for (i in ancestors.size - 1 downTo 0) {
                    val anc = ancestors[i]
                    val gt = canvasView.gestureTransform(anc.id)
                    val colX = scene.columnOf(anc.id)?.colX ?: 0f
                    val ancX = absX + anc.x + colX + (gt?.tx ?: 0f)
                    val ancY = absY + anc.y + (gt?.ty ?: 0f)
                    effAlpha *= anc.opacity * (gt?.opacity ?: 1f)
                    if (anc.isScrollable) {
                        clipL = maxOf(clipL, ancX)
                        clipT = maxOf(clipT, ancY)
                        clipR = minOf(clipR, ancX + anc.width)
                        clipB = minOf(clipB, ancY + anc.height)
                        absX = ancX - anc.scrollX
                        absY = ancY - anc.scrollY
                    } else {
                        if (anc.clipEnabled) {
                            clipL = maxOf(clipL, ancX + anc.clipX)
                            clipT = maxOf(clipT, ancY + anc.clipY)
                            clipR = minOf(clipR, ancX + anc.clipX + anc.clipW)
                            clipB = minOf(clipB, ancY + anc.clipY + anc.clipH)
                        }
                        absX = ancX
                        absY = ancY
                    }
                }

                val ownGt = canvasView.gestureTransform(id)
                val ownColX = scene.columnOf(id)?.colX ?: 0f
                absX += node.x + ownColX + (ownGt?.tx ?: 0f)
                absY += node.y + (ownGt?.ty ?: 0f)
                effAlpha *= node.opacity * (ownGt?.opacity ?: 1f)

                live.add(id)
                var binding = bindings[id]
                if (binding != null && (binding.tag != data.tag || binding.generation != node.generation)) {
                    retireBinding(binding)
                    bindings.remove(id)
                    binding = null
                }
                if (binding == null) {
                    binding = createBinding(id, node.generation, data)
                    bindings[id] = binding
                    binding.instance.onDarkModeChanged(darkMode)
                } else if (binding.propsJson != data.propsJson) {
                    val parsedProps = decodeProps(data.propsJson)
                    binding.instance.setProps(parsedProps)
                    binding.propsJson = data.propsJson
                }

                val wDp = node.width.coerceAtLeast(0f)
                val hDp = node.height.coerceAtLeast(0f)
                val clipValid = !clipL.isNaN() && !clipT.isNaN() && !clipR.isNaN() && !clipB.isNaN()
                val finiteGeom = clipValid && absX.isFinite() && absY.isFinite() &&
                    wDp.isFinite() && hDp.isFinite() &&
                    density.isFinite() && density > 0f &&
                    (absX * density).isFinite() && (absY * density).isFinite() &&
                    (wDp * density).isFinite() && (hDp * density).isFinite()
                val safeAlpha = if (effAlpha.isFinite()) effAlpha.coerceIn(0f, 1f) else 0f
                val clippedOut = !finiteGeom || wDp <= 0f || hDp <= 0f ||
                    clipR <= clipL || clipB <= clipT ||
                    clipR <= absX || clipB <= absY ||
                    clipL >= absX + wDp || clipT >= absY + hDp
                val occluded = safeAlpha <= 0f || clippedOut || scene.coveredByLaterSibling(
                    id = id,
                    l = maxOf(absX, clipL).coerceIn(0f, vpW),
                    t = maxOf(absY, clipT).coerceIn(0f, vpH),
                    r = minOf(absX + wDp, clipR).coerceIn(0f, vpW),
                    b = minOf(absY + hDp, clipB).coerceIn(0f, vpH),
                    transformFor = canvasView::gestureTransform,
                    viewHeightDp = vpH,
                    rootOverride = canvasView.renderRootOverride,
                )

                val isFocusBlocked = isInert || node.isDisabled
                val isPointerBlocked = isFocusBlocked || node.isPointerNone
                val container = binding.container
                if (binding.pointerBlocked != isPointerBlocked) {
                    binding.pointerBlocked = isPointerBlocked
                    container.pointerBlocked = isPointerBlocked
                    if (isPointerBlocked) {
                        container.cancelActiveInput()
                    }
                }
                if (binding.focusBlocked != isFocusBlocked) {
                    binding.focusBlocked = isFocusBlocked
                    container.focusBlocked = isFocusBlocked
                    container.isEnabled = !isFocusBlocked
                    container.descendantFocusability = if (isFocusBlocked) {
                        ViewGroup.FOCUS_BLOCK_DESCENDANTS
                    } else {
                        ViewGroup.FOCUS_AFTER_DESCENDANTS
                    }
                    if (isFocusBlocked) {
                        container.clearFocus()
                    }
                }
                if (binding.inert != isInert) {
                    binding.inert = isInert
                    container.importantForAccessibility = if (isInert) {
                        View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
                    } else {
                        View.IMPORTANT_FOR_ACCESSIBILITY_AUTO
                    }
                }
                if (occluded) {
                    if (binding.visible) {
                        binding.visible = false
                        container.cancelActiveInput()
                        container.visibility = View.GONE
                    }
                } else {
                    if (!binding.visible) {
                        binding.visible = true
                        container.visibility = View.VISIBLE
                    }
                    if (container.alpha != safeAlpha) {
                        container.alpha = safeAlpha
                    }
                    val lPx = (absX * density).coerceIn(-MAX_NATIVE_POS_PX, MAX_NATIVE_POS_PX).roundToInt()
                    val tPx = (absY * density).coerceIn(-MAX_NATIVE_POS_PX, MAX_NATIVE_POS_PX).roundToInt()
                    val wPx = (wDp * density).coerceIn(1f, MAX_NATIVE_SIZE_PX).roundToInt()
                    val hPx = (hDp * density).coerceIn(1f, MAX_NATIVE_SIZE_PX).roundToInt()
                    if (binding.leftPx != lPx || binding.topPx != tPx || binding.widthPx != wPx || binding.heightPx != hPx) {
                        binding.leftPx = lPx
                        binding.topPx = tPx
                        binding.widthPx = wPx
                        binding.heightPx = hPx
                        val lp = (container.layoutParams as? FrameLayout.LayoutParams)
                            ?: FrameLayout.LayoutParams(wPx, hPx)
                        lp.width = wPx
                        lp.height = hPx
                        lp.leftMargin = lPx
                        lp.topMargin = tPx
                        container.layoutParams = lp
                    }
                    val cl = if (clipL.isFinite()) ((clipL - absX) * density).roundToInt().coerceIn(0, wPx) else 0
                    val ct = if (clipT.isFinite()) ((clipT - absY) * density).roundToInt().coerceIn(0, hPx) else 0
                    val cr = if (clipR.isFinite()) ((clipR - absX) * density).roundToInt().coerceIn(cl, wPx) else wPx
                    val cb = if (clipB.isFinite()) ((clipB - absY) * density).roundToInt().coerceIn(ct, hPx) else hPx
                    if (cl > 0 || ct > 0 || cr < wPx || cb < hPx) {
                        container.clipBounds = Rect(cl, ct, cr, cb)
                    } else if (container.clipBounds != null) {
                        container.clipBounds = null
                    }
                }
            }

            val it = bindings.entries.iterator()
            while (it.hasNext()) {
                val entry = it.next()
                if (!live.contains(entry.key)) {
                    retireBinding(entry.value)
                    it.remove()
                }
            }
        } finally {
            inSync = false
        }
    }

    fun onDestroy() {
        destroyed = true
        val existing = ArrayList(bindings.values)
        bindings.clear()
        for (b in existing) retireBinding(b)
        nodeData.clear()
        module?.destroy()
        module = null
        moduleContext?.close()
        moduleContext = null
    }

    private fun ensureModule(): ExactModule {
        module?.let { return it }
        val ctx = ExactModuleContext(activity = activity, onBackStateChanged = onBackStateChanged)
        val created = try {
            createExactModule(ctx)
        } catch (e: Throwable) {
            ctx.close()
            throw e
        }
        moduleContext = ctx
        module = created
        return created
    }

    private fun createBinding(id: Int, generation: Int, data: NativeNodeData): Binding {
        val mod = ensureModule()
        val factory = checkNotNull(mod.views[data.tag]) {
            "no ExactNativeFactory registered in ExactModule.views for tag `${data.tag}`"
        }
        var bindingRef: Binding? = null
        val events = ExactNativeEvents { wireKind, value ->
            val deliver = {
                val cur = bindingRef
                val allowed = when (wireKind) {
                    WIRE_LOAD, WIRE_MESSAGE, WIRE_BLUR, WIRE_HOVER_LEAVE -> true
                    WIRE_FOCUS, WIRE_KEY -> cur != null && !cur.focusBlocked
                    else -> cur != null && !cur.pointerBlocked
                }
                if (
                    !destroyed &&
                    cur != null &&
                    bindings[id] === cur &&
                    cur.generation == generation &&
                    allowed
                ) {
                    onDispatchNativeEvent(id, generation, wireKind, value)
                }
            }
            if (Looper.myLooper() != Looper.getMainLooper() || inSync) {
                mainHandler.post(deliver)
            } else {
                deliver()
            }
        }
        val instance = factory.builder(mod, decodeProps(data.propsJson), events)
        val container = NativeViewContainer(activity).apply {
            clipChildren = true
            clipToPadding = true
            addView(
                instance.view,
                FrameLayout.LayoutParams(
                    FrameLayout.LayoutParams.MATCH_PARENT,
                    FrameLayout.LayoutParams.MATCH_PARENT,
                ),
            )
        }
        rootLayout.addView(container, FrameLayout.LayoutParams(1, 1))
        val binding = Binding(
            nodeId = id,
            tag = data.tag,
            container = container,
            instance = instance,
            propsJson = data.propsJson,
            generation = generation,
        )
        bindingRef = binding
        return binding
    }

    private fun retireBinding(binding: Binding) {
        binding.instance.destroy()
        rootLayout.removeView(binding.container)
    }

    private companion object {
        const val WIRE_FOCUS = 4
        const val WIRE_BLUR = 5
        const val WIRE_KEY = 6
        const val WIRE_HOVER_LEAVE = 8
        const val WIRE_LOAD = 21
        const val WIRE_MESSAGE = 22
        const val MAX_NATIVE_SIZE_PX = 16_384f
        const val MAX_NATIVE_POS_PX = 65_536f

        fun readUtf8Checked(buf: ByteBuffer): String {
            check(buf.remaining() >= 4) { "truncated EXNV string length" }
            val len = buf.int
            check(len >= 0 && len <= buf.remaining()) {
                "truncated EXNV string: len=$len remaining=${buf.remaining()}"
            }
            if (len == 0) return ""
            val bytes = ByteArray(len)
            buf.get(bytes)
            val decoder = StandardCharsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
            return decoder.decode(ByteBuffer.wrap(bytes)).toString()
        }

        fun decodeProps(json: String): Map<String, String> {
            if (json.isEmpty() || json == "{}") return emptyMap()
            return try {
                val obj = JSONObject(json)
                val out = HashMap<String, String>(obj.length())
                val keys = obj.keys()
                while (keys.hasNext()) {
                    val k = keys.next()
                    val v = obj.opt(k)
                    if (v != null && v !== JSONObject.NULL) {
                        out[k] = v.toString()
                    }
                }
                out
            } catch (e: Throwable) {
                throw IllegalStateException("malformed EXNV props JSON", e)
            }
        }
    }
}

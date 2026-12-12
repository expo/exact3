package exact.android

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.view.Choreographer
import android.view.View
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.max

/** Platform view type exposed to app-owned Kotlin native views (`LLP 1024`). */
typealias ExactNativeView = View

/** Entry point generated in the app's isolated Kotlin module (`-module-name exact-app-modules`). */
interface ExactModuleEntry {
    fun create(context: ExactModuleContext): ExactModule
}

/** Thread-safe idempotent cancellation handle for frame and timer subscriptions. */
class ExactTicket internal constructor(onStop: () -> Unit) {
    private val cancel = AtomicReference<(() -> Unit)?>(onStop)

    fun stop() {
        cancel.getAndSet(null)?.invoke()
    }
}

/** Frame tick delivered to [ExactModuleContext.frames]. */
data class ExactFrameTick(val now: Double, val dt: Double)

/**
 * Session-scoped timing and scheduling surface passed to [ExactModule] (`P12`: zero
 * process-wide mutable state). Safe to invoke `frames()`, `after()`, and `ExactTicket.stop()`
 * from worker threads as well as the main UI thread.
 */
class ExactModuleContext internal constructor(
    androidContext: Context? = null,
    private val postDelayedHook: ((Long, Runnable) -> Unit)? = null,
    private val removeCallbacksHook: ((Runnable) -> Unit)? = null,
    private val scheduleFrameHook: ((Choreographer.FrameCallback) -> Unit)? = null,
    private val cancelFrameHook: ((Choreographer.FrameCallback) -> Unit)? = null,
    private val postMainHook: ((() -> Unit) -> Unit)? = null,
) {
    constructor() : this(androidContext = null)

    private class FrameEntry(
        val stopped: AtomicBoolean,
        val body: (ExactFrameTick) -> Unit,
    )

    @Volatile private var contextRef: Context? = androidContext
    private val mainHandler: Handler by lazy { Handler(Looper.getMainLooper()) }
    private val nextId = AtomicLong(1L)
    private val frameCallbacks = LinkedHashMap<Long, FrameEntry>(4)
    private val timers = HashMap<Long, Runnable>(4)
    private var frameScheduled = false
    private var dispatchingFrame = false
    private var paused = false
    @Volatile private var closed = false
    private var lastFrameNanos = 0L

    internal val androidContext: Context?
        get() = contextRef

    internal fun requireAndroidContext(): Context =
        contextRef ?: throw IllegalStateException("ExactModuleContext has no active Android Context")

    private val choreographerCallback = object : Choreographer.FrameCallback {
        override fun doFrame(frameTimeNanos: Long) {
            if (closed || paused || frameCallbacks.isEmpty()) {
                frameScheduled = false
                lastFrameNanos = 0L
                return
            }
            val nowMs = frameTimeNanos / 1_000_000.0
            val dtMs = if (lastFrameNanos == 0L) 0.0 else max(0.0, (frameTimeNanos - lastFrameNanos) / 1_000_000.0)
            lastFrameNanos = frameTimeNanos
            val tick = ExactFrameTick(now = nowMs, dt = dtMs)
            val snapshot = ArrayList(frameCallbacks.entries)
            dispatchingFrame = true
            try {
                for ((id, entry) in snapshot) {
                    if (closed) return
                    if (!entry.stopped.get() && frameCallbacks.containsKey(id)) {
                        entry.body(tick)
                    }
                }
            } finally {
                dispatchingFrame = false
                frameScheduled = false
            }
            if (!closed && !paused && frameCallbacks.isNotEmpty()) {
                frameScheduled = true
                scheduleFrame(this)
            } else {
                lastFrameNanos = 0L
            }
        }
    }

    fun frames(body: (ExactFrameTick) -> Unit): ExactTicket {
        if (closed) return ExactTicket {}
        val id = nextId.getAndIncrement()
        val stopped = AtomicBoolean(false)
        postMain {
            if (closed || stopped.get()) return@postMain
            frameCallbacks[id] = FrameEntry(stopped, body)
            ensureFrameLoop()
        }
        return ExactTicket {
            if (stopped.compareAndSet(false, true)) {
                postMain { removeFrame(id) }
            }
        }
    }

    fun after(ms: Double, body: () -> Unit): ExactTicket {
        if (closed) return ExactTicket {}
        val id = nextId.getAndIncrement()
        val delayMs = if (ms.isFinite() && ms > 0.0) ms.toLong() else 0L
        val stopped = AtomicBoolean(false)
        postMain {
            if (closed || stopped.get()) return@postMain
            val runnable = Runnable {
                if (closed || stopped.get()) return@Runnable
                if (timers.remove(id) == null) return@Runnable
                body()
            }
            timers[id] = runnable
            postDelayed(delayMs, runnable)
        }
        return ExactTicket {
            if (stopped.compareAndSet(false, true)) {
                postMain {
                    timers.remove(id)?.let(::removeCallbacks)
                }
            }
        }
    }

    internal fun postMain(block: () -> Unit) {
        if (closed) return
        val hook = postMainHook
        if (hook != null) {
            hook(block)
            return
        }
        if (Looper.myLooper() == Looper.getMainLooper()) {
            block()
        } else {
            mainHandler.post { if (!closed) block() }
        }
    }

    internal fun onPause() {
        paused = true
        if (frameScheduled && !dispatchingFrame) {
            frameScheduled = false
            cancelFrame(choreographerCallback)
        }
        lastFrameNanos = 0L
    }

    internal fun onResume() {
        paused = false
        ensureFrameLoop()
    }

    internal fun close() {
        closed = true
        frameCallbacks.clear()
        if (frameScheduled && !dispatchingFrame) {
            frameScheduled = false
            cancelFrame(choreographerCallback)
        }
        lastFrameNanos = 0L
        for (r in timers.values) removeCallbacks(r)
        timers.clear()
        contextRef = null
    }

    private fun postDelayed(ms: Long, runnable: Runnable) {
        val hook = postDelayedHook
        if (hook != null) hook(ms, runnable) else mainHandler.postDelayed(runnable, ms)
    }

    private fun removeCallbacks(runnable: Runnable) {
        val hook = removeCallbacksHook
        if (hook != null) hook(runnable) else mainHandler.removeCallbacks(runnable)
    }

    private fun scheduleFrame(cb: Choreographer.FrameCallback) {
        val hook = scheduleFrameHook
        if (hook != null) hook(cb) else Choreographer.getInstance().postFrameCallback(cb)
    }

    private fun cancelFrame(cb: Choreographer.FrameCallback) {
        val hook = cancelFrameHook
        if (hook != null) hook(cb) else Choreographer.getInstance().removeFrameCallback(cb)
    }

    private fun ensureFrameLoop() {
        if (!closed && !paused && !dispatchingFrame && !frameScheduled && frameCallbacks.isNotEmpty()) {
            frameScheduled = true
            lastFrameNanos = 0L
            scheduleFrame(choreographerCallback)
        }
    }

    private fun removeFrame(id: Long) {
        frameCallbacks.remove(id)
        if (!dispatchingFrame && frameCallbacks.isEmpty() && frameScheduled) {
            frameScheduled = false
            cancelFrame(choreographerCallback)
            lastFrameNanos = 0L
        }
    }
}

/** Asynchronous one-shot reply channel reserved for [ExactModule.later] parity (`LLP 1024`). */
class ExactReply(completion: (Result<Map<String, Any?>>) -> Unit) {
    private val callback = AtomicReference<((Result<Map<String, Any?>>) -> Unit)?>(completion)

    fun send(value: Map<String, Any?>) {
        callback.getAndSet(null)?.invoke(Result.success(value))
    }

    fun fail(message: String) {
        callback.getAndSet(null)?.invoke(Result.failure(IllegalStateException(message)))
    }
}

/**
 * Event emitter passed to each [ExactNativeInstance], matching `scene/tables/scene.json`
 * `native_events` wire ordinals (`LLP 1024`). Safe to call from worker threads as well as the
 * main UI thread: all emissions marshal onto the main UI thread before queuing into the session.
 * `intrinsicSize` is reserved for cross-platform parity.
 */
class ExactNativeEvents internal constructor(
    private val emit: (wireKind: Int, value: String) -> Unit,
    private val onIntrinsicSize: (widthDp: Float, heightDp: Float) -> Unit,
) {
    fun press() = emit(WIRE_ACTIVATE, "")
    fun change(value: String) = emit(WIRE_CONTROL_CHANGE, value)
    fun hover(over: Boolean) = emit(if (over) WIRE_HOVER_ENTER else WIRE_HOVER_LEAVE, "")
    fun focus() = emit(WIRE_FOCUS, "")
    fun blur() = emit(WIRE_BLUR, "")
    fun key(chord: String) = emit(WIRE_KEY, chord)
    fun submit() = emit(WIRE_SUBMIT, "")
    fun load() = emit(WIRE_LOAD, "")
    fun message(text: String) = emit(WIRE_MESSAGE, text)
    fun intrinsicSize(widthDp: Float, heightDp: Float) = onIntrinsicSize(widthDp, heightDp)

    internal companion object {
        const val WIRE_ACTIVATE = 0
        const val WIRE_FOCUS = 4
        const val WIRE_BLUR = 5
        const val WIRE_KEY = 6
        const val WIRE_HOVER_ENTER = 7
        const val WIRE_HOVER_LEAVE = 8
        const val WIRE_CONTROL_CHANGE = 20
        const val WIRE_LOAD = 21
        const val WIRE_MESSAGE = 22
        const val WIRE_SUBMIT = 23
    }
}

/** Base class for an app-owned Android native view instance (`modules/android/`). */
abstract class ExactNativeInstance(val events: ExactNativeEvents) {
    abstract val view: ExactNativeView
    open fun setProps(props: Map<String, String>) {}
    open fun destroy() {}
}

/**
 * Factory registering one custom hyphenated tag on an [ExactModule].
 * `firstFrame` is reserved for cross-platform `LLP 1024` parity.
 */
class ExactNativeFactory(
    val firstFrame: Boolean = false,
    private val builder: (ExactModule, Map<String, String>, ExactNativeEvents) -> ExactNativeInstance,
) {
    internal fun create(
        module: ExactModule,
        props: Map<String, String>,
        events: ExactNativeEvents,
    ): ExactNativeInstance = builder(module, props, events)

    companion object {
        inline fun <reified M : ExactModule> of(
            firstFrame: Boolean = false,
            crossinline make: (M, Map<String, String>, ExactNativeEvents) -> ExactNativeInstance,
        ): ExactNativeFactory = ExactNativeFactory(firstFrame) { module, props, events ->
            val typed = module as? M
                ?: throw IllegalStateException("ExactNativeFactory expected ${M::class.java.name}, got ${module::class.java.name}")
            make(typed, props, events)
        }
    }
}

/**
 * Base class for an app's Android Kotlin module in `modules/android/`.
 *
 * Apps expose a top-level `fun exactModule(context: ExactModuleContext): ExactModule` in their
 * own package (compiled into an isolated Kotlin module). `call` and `later` are reserved for
 * cross-platform `LLP 1024` parity.
 */
abstract class ExactModule(val context: ExactModuleContext) {
    val androidContext: Context
        get() = context.requireAndroidContext()

    open val views: Map<String, ExactNativeFactory> = emptyMap()
    open fun call(request: Map<String, Any?>): Map<String, Any?> = emptyMap()
    open fun later(request: Map<String, Any?>, reply: ExactReply) {
        try {
            reply.send(call(request))
        } catch (t: Throwable) {
            reply.fail(t.message ?: t::class.java.simpleName)
        }
    }
    open fun destroy() {}
}

internal fun loadAppExactModule(context: ExactModuleContext): ExactModule {
    val entryClass = Class.forName("exact.android.app.GeneratedExactModuleEntry")
    val entry = entryClass.getDeclaredConstructor().newInstance() as ExactModuleEntry
    return entry.create(context)
}

/** Decoded `Table::NativeViewData` row received over the `EXNV` delta tail. */
internal data class NativeViewSpec(
    val tag: String,
    val propsJson: String,
)

/** Parsed `EXNV` tail block (`android/hybrid/src/native_views.rs`). */
internal data class ParsedNativeViewTail(
    val whole: Boolean,
    val removals: IntArray,
    val upserts: Map<Int, NativeViewSpec>,
)

/** Projected layout, clip, transform, interaction, and accessibility state for a `KIND_NATIVE_VIEW` node. */
internal class NativeViewProjection(
    val leftDp: Float,
    val topDp: Float,
    val widthDp: Float,
    val heightDp: Float,
    val visLeft: Float,
    val visTop: Float,
    val visRight: Float,
    val visBottom: Float,
    val localClipLeftDp: Float,
    val localClipTopDp: Float,
    val localClipRightDp: Float,
    val localClipBottomDp: Float,
    val localClipQuadDp: FloatArray? = null,
    val alpha: Float,
    val scale: Float,
    val rotationDeg: Float,
    val isInert: Boolean,
    val isDisabled: Boolean = false,
    val isAxHidden: Boolean = false,
)

internal const val NATIVE_VIEW_TAIL_MAGIC: Int = 0x45584E56 // "EXNV"

private fun decodeStrictUtf8(bytes: ByteArray, label: String): String {
    if (bytes.isEmpty()) return ""
    val decoder = StandardCharsets.UTF_8.newDecoder()
        .onMalformedInput(CodingErrorAction.REPORT)
        .onUnmappableCharacter(CodingErrorAction.REPORT)
    return try {
        decoder.decode(ByteBuffer.wrap(bytes)).toString()
    } catch (e: CharacterCodingException) {
        throw IllegalStateException("invalid UTF-8 in EXNV $label", e)
    }
}

/** Decode an `EXNV` tail block if present at [buf]'s current position; leaves position unchanged otherwise. */
internal fun parseNativeViewTail(buf: ByteBuffer): ParsedNativeViewTail? {
    if (buf.remaining() < 4) return null
    val pos = buf.position()
    val magic = buf.int
    if (magic != NATIVE_VIEW_TAIL_MAGIC) {
        buf.position(pos)
        return null
    }
    check(buf.remaining() >= 9) { "truncated EXNV native-view tail header" }
    val wholeByte = buf.get().toInt() and 0xFF
    check(wholeByte == 0 || wholeByte == 1) { "invalid EXNV whole flag $wholeByte" }
    val whole = wholeByte == 1
    val remCount = buf.int
    check(remCount >= 0 && remCount.toLong() * 4L <= buf.remaining().toLong()) {
        "invalid EXNV removal count $remCount"
    }
    val removals = IntArray(remCount)
    val seenRemovals = HashSet<Int>(remCount.coerceAtMost(64))
    for (i in 0 until remCount) {
        val remId = buf.int
        check(seenRemovals.add(remId)) { "duplicate EXNV removal nodeId $remId" }
        removals[i] = remId
    }
    check(buf.remaining() >= 4) { "truncated EXNV upsert count" }
    val upsertCount = buf.int
    check(upsertCount >= 0) { "invalid EXNV upsert count $upsertCount" }
    val upserts = LinkedHashMap<Int, NativeViewSpec>(upsertCount.coerceAtMost(64))
    for (i in 0 until upsertCount) {
        check(buf.remaining() >= 12) { "truncated EXNV upsert row $i" }
        val nodeId = buf.int
        check(!seenRemovals.contains(nodeId)) { "EXNV nodeId $nodeId appears in both removals and upserts" }
        val tagLen = buf.int
        check(tagLen >= 0 && tagLen.toLong() <= buf.remaining().toLong()) {
            "invalid EXNV tag length $tagLen"
        }
        val tagBytes = ByteArray(tagLen)
        buf.get(tagBytes)
        check(buf.remaining() >= 4) { "truncated EXNV props length at row $i" }
        val propsLen = buf.int
        check(propsLen >= 0 && propsLen.toLong() <= buf.remaining().toLong()) {
            "invalid EXNV props length $propsLen"
        }
        val propsBytes = ByteArray(propsLen)
        buf.get(propsBytes)
        check(!upserts.containsKey(nodeId)) { "duplicate EXNV nodeId $nodeId" }
        upserts[nodeId] = NativeViewSpec(
            tag = decodeStrictUtf8(tagBytes, "tag"),
            propsJson = decodeStrictUtf8(propsBytes, "props"),
        )
    }
    return ParsedNativeViewTail(whole = whole, removals = removals, upserts = upserts)
}

/**
 * Strict RFC 8259 flat JSON object decoder producing string props (matching Apple & Web).
 * Returns `null` on any malformed JSON input (including raw controls, signed unicode escapes,
 * lone surrogates, invalid numbers, trailing commas, malformed nested values, or trailing tokens).
 */
internal fun decodeNativeViewPropsStrict(propsJson: String): Map<String, String>? {
    val n = propsJson.length
    var i = 0
    fun skipWs() {
        while (i < n && (propsJson[i] == ' ' || propsJson[i] == '\t' || propsJson[i] == '\r' || propsJson[i] == '\n')) {
            i++
        }
    }
    fun parseHex4(): Int {
        if (i + 4 > n) return -1
        var acc = 0
        for (k in 0 until 4) {
            val c = propsJson[i + k]
            val d = when (c) {
                in '0'..'9' -> c - '0'
                in 'a'..'f' -> c - 'a' + 10
                in 'A'..'F' -> c - 'A' + 10
                else -> return -1
            }
            acc = (acc shl 4) or d
        }
        i += 4
        return acc
    }
    fun parseString(): String? {
        if (i >= n || propsJson[i] != '"') return null
        i++
        val sb = StringBuilder()
        while (i < n) {
            val ch = propsJson[i++]
            if (ch == '"') return sb.toString()
            if (ch.code < 0x20) return null
            if (ch == '\\') {
                if (i >= n) return null
                when (val esc = propsJson[i++]) {
                    '"', '\\', '/' -> sb.append(esc)
                    'b' -> sb.append('\b')
                    'f' -> sb.append('\u000C')
                    'n' -> sb.append('\n')
                    'r' -> sb.append('\r')
                    't' -> sb.append('\t')
                    'u' -> {
                        val code = parseHex4()
                        if (code < 0) return null
                        if (code in 0xDC00..0xDFFF) return null
                        if (code in 0xD800..0xDBFF) {
                            if (i + 2 > n || propsJson[i] != '\\' || propsJson[i + 1] != 'u') return null
                            i += 2
                            val low = parseHex4()
                            if (low !in 0xDC00..0xDFFF) return null
                            sb.append(code.toChar())
                            sb.append(low.toChar())
                        } else {
                            sb.append(code.toChar())
                        }
                    }
                    else -> return null
                }
            } else {
                sb.append(ch)
            }
        }
        return null
    }
    fun parseNumber(): String? {
        val start = i
        if (i < n && propsJson[i] == '-') i++
        if (i >= n) return null
        if (propsJson[i] == '0') {
            i++
            if (i < n && propsJson[i] in '0'..'9') return null
        } else if (propsJson[i] in '1'..'9') {
            while (i < n && propsJson[i] in '0'..'9') i++
        } else {
            return null
        }
        if (i < n && propsJson[i] == '.') {
            i++
            if (i >= n || propsJson[i] !in '0'..'9') return null
            while (i < n && propsJson[i] in '0'..'9') i++
        }
        if (i < n && (propsJson[i] == 'e' || propsJson[i] == 'E')) {
            i++
            if (i < n && (propsJson[i] == '+' || propsJson[i] == '-')) i++
            if (i >= n || propsJson[i] !in '0'..'9') return null
            while (i < n && propsJson[i] in '0'..'9') i++
        }
        return propsJson.substring(start, i)
    }
    fun skipValue(depth: Int): Boolean {
        if (depth > 128) return false
        skipWs()
        if (i >= n) return false
        when (propsJson[i]) {
            '"' -> return parseString() != null
            't' -> return if (propsJson.startsWith("true", i)) { i += 4; true } else false
            'f' -> return if (propsJson.startsWith("false", i)) { i += 5; true } else false
            'n' -> return if (propsJson.startsWith("null", i)) { i += 4; true } else false
            '{' -> {
                i++
                skipWs()
                if (i < n && propsJson[i] == '}') {
                    i++
                    return true
                }
                while (true) {
                    skipWs()
                    if (parseString() == null) return false
                    skipWs()
                    if (i >= n || propsJson[i] != ':') return false
                    i++
                    if (!skipValue(depth + 1)) return false
                    skipWs()
                    if (i < n && propsJson[i] == ',') {
                        i++
                        continue
                    }
                    if (i < n && propsJson[i] == '}') {
                        i++
                        return true
                    }
                    return false
                }
            }
            '[' -> {
                i++
                skipWs()
                if (i < n && propsJson[i] == ']') {
                    i++
                    return true
                }
                while (true) {
                    if (!skipValue(depth + 1)) return false
                    skipWs()
                    if (i < n && propsJson[i] == ',') {
                        i++
                        continue
                    }
                    if (i < n && propsJson[i] == ']') {
                        i++
                        return true
                    }
                    return false
                }
            }
            else -> return parseNumber() != null
        }
    }

    skipWs()
    if (i >= n || propsJson[i] != '{') return null
    i++
    skipWs()
    if (i < n && propsJson[i] == '}') {
        i++
        skipWs()
        return if (i == n) emptyMap() else null
    }

    val out = LinkedHashMap<String, String>()
    while (true) {
        skipWs()
        val key = parseString() ?: return null
        skipWs()
        if (i >= n || propsJson[i] != ':') return null
        i++
        skipWs()
        if (i >= n) return null
        when (propsJson[i]) {
            '"' -> out[key] = parseString() ?: return null
            't' -> {
                if (!propsJson.startsWith("true", i)) return null
                i += 4
                out[key] = "true"
            }
            'f' -> {
                if (!propsJson.startsWith("false", i)) return null
                i += 5
                out[key] = "false"
            }
            'n' -> {
                if (!propsJson.startsWith("null", i)) return null
                i += 4
                out.remove(key)
            }
            '{', '[' -> {
                if (!skipValue(1)) return null
                out.remove(key)
            }
            else -> out[key] = parseNumber() ?: return null
        }
        skipWs()
        if (i < n && propsJson[i] == ',') {
            i++
            continue
        }
        if (i < n && propsJson[i] == '}') {
            i++
            break
        }
        return null
    }
    skipWs()
    return if (i == n) out else null
}


package exact.android

import android.graphics.Typeface
import android.text.Layout
import android.text.StaticLayout
import android.text.TextPaint
import kotlin.math.ceil

object Native {
    @Volatile
    private var loaded = false

    fun ensureLoaded() {
        if (!loaded) {
            synchronized(this) {
                if (!loaded) {
                    System.loadLibrary("exact_android")
                    loaded = true
                }
            }
        }
    }

    @JvmStatic external fun launchUrls(planBytes: ByteArray, url: String): Array<String>
    @JvmStatic external fun launchRequests(planBytes: ByteArray, url: String): ByteArray?

    @JvmStatic external fun create(
        planBytes: ByteArray,
        width: Float,
        height: Float,
        font: Float,
        insetTop: Float,
        insetRight: Float,
        insetBottom: Float,
        insetLeft: Float,
        measurer: TextMeasurer,
    ): Long
    @JvmStatic external fun createWithKept(
        planBytes: ByteArray,
        keptBytes: ByteArray?,
        width: Float,
        height: Float,
        font: Float,
        insetTop: Float,
        insetRight: Float,
        insetBottom: Float,
        insetLeft: Float,
        measurer: TextMeasurer,
    ): Long
    @JvmStatic external fun takeKept(handle: Long): ByteArray?

    @JvmStatic external fun takeDelta(handle: Long): ByteArray?
    @JvmStatic external fun inFlightSeq(handle: Long): Long
    @JvmStatic external fun hasPendingRevision(handle: Long): Boolean
    @JvmStatic external fun acknowledgeDelta(handle: Long, flightSeq: Long, revision: Long, generation: Int): Boolean
    @JvmStatic external fun refuseDelta(handle: Long, flightSeq: Long, revision: Long, generation: Int): Boolean
    @JvmStatic external fun takeHttpRequests(handle: Long): ByteArray?
    @JvmStatic external fun takeAbortedHttp(handle: Long): ByteArray?
    @JvmStatic external fun viewportCover(handle: Long): Boolean
    @JvmStatic external fun completeHttp(
        handle: Long,
        id: Long,
        status: Int,
        headersFrame: ByteArray,
        body: ByteArray,
        nowMs: Long,
    ): Boolean
    @JvmStatic external fun failHttp(
        handle: Long,
        id: Long,
        kind: Int,
        message: String,
        nowMs: Long,
    ): Boolean
    @JvmStatic external fun press(handle: Long, revision: Long, node: Int, generation: Int, nowMs: Long): Boolean
    @JvmStatic external fun text(handle: Long, revision: Long, node: Int, generation: Int, value: String, secure: Boolean, nowMs: Long): Boolean
    @JvmStatic external fun submit(handle: Long, revision: Long, node: Int, generation: Int, nowMs: Long): Boolean
    @JvmStatic external fun fieldEditQueued(handle: Long, revision: Long, node: Int, generation: Int): Boolean
    @JvmStatic external fun nativeEvent(handle: Long, revision: Long, node: Int, generation: Int, wireKind: Int, value: String, nowMs: Long): Boolean
    @JvmStatic external fun scroll(handle: Long, node: Int, offsetY: Float, nowMs: Long): Boolean
    @JvmStatic external fun quietInterval(handle: Long, node: Int, out: FloatArray): Boolean
    @JvmStatic external fun back(handle: Long, nowMs: Long, expectedVisit: Long): Boolean
    @JvmStatic external fun resizeWindow(
        handle: Long,
        width: Float,
        height: Float,
        font: Float,
        insetTop: Float,
        insetRight: Float,
        insetBottom: Float,
        insetLeft: Float,
        keyboard: Float,
        nowMs: Long,
    ): Float
    @JvmStatic external fun setDark(handle: Long, dark: Boolean): Boolean
    @JvmStatic external fun invalidateTier2Env(handle: Long): Long
    @JvmStatic external fun setSurfaceRecord(handle: Long, name: String, json: String): Boolean
    @JvmStatic external fun takeSurfaceMessage(handle: Long): Array<String>?
    @JvmStatic external fun nextDeadline(handle: Long, out2: DoubleArray): Long
    @JvmStatic external fun wakeDeadline(handle: Long, token: Long, loaderNowMs: Long): Int
    @JvmStatic external fun setClockPaused(handle: Long, paused: Boolean)
    @JvmStatic external fun lastError(handle: Long): String
    @JvmStatic external fun destroy(handle: Long)

    @JvmStatic external fun gestureCreate(scaledTouchSlopDp: Double): Long
    @JvmStatic external fun gestureDestroy(handle: Long)
    @JvmStatic external fun gestureRegisterDsl(handle: Long, nodeId: Long, dsl: String, heightHandle: Boolean): Int
    @JvmStatic external fun gestureSetScale(
        handle: Long, nodeId: Long, scale: Double, curve: Int, duration: Double,
        delay: Double, stiffness: Double, damping: Double, mass: Double, nowS: Double,
    ): Boolean
    @JvmStatic external fun gestureScrollArbitration(handle: Long, gestureId: Int, scrollerAxes: Int): Int
    @JvmStatic external fun gestureStepPointer(
        handle: Long,
        pointerId: Int,
        phase: Int,
        x: Double,
        y: Double,
        timeS: Double,
        leadingEdge: Double,
        trailingEdge: Double,
        hitNodes: LongArray,
    ): Int
    @JvmStatic external fun gestureAdvance(handle: Long, nowS: Double): Int
    @JvmStatic external fun gestureNextDeadline(handle: Long): Double
    @JvmStatic external fun gestureDetachNode(handle: Long, nodeId: Long)
    @JvmStatic external fun gestureSampleTransform(handle: Long, nodeId: Long, nowS: Double, out6: DoubleArray): Boolean
    @JvmStatic external fun gestureHandoffBounds(handle: Long, nodeId: Long, out2: DoubleArray): Boolean
    @JvmStatic external fun gestureTakeHaptics(handle: Long): IntArray?
    @JvmStatic external fun gestureTakeCommits(handle: Long): Array<String>?
    @JvmStatic external fun gestureObserveStyle(handle: Long, nodeId: Long, propCode: Int, x: Double, y: Double, nowS: Double): Boolean
    @JvmStatic external fun gestureSyncReorder(handle: Long, data: ByteArray, nowS: Double): Boolean
    @JvmStatic external fun gestureReorderStepPointer(
        handle: Long,
        pointerId: Int,
        phase: Int,
        rootX: Double,
        rootY: Double,
        timeS: Double,
        hitNodes: LongArray,
    ): Int
    @JvmStatic external fun gestureReorderStepScroll(handle: Long, listNode: Long, scrollY: Double, nowS: Double): Boolean
    @JvmStatic external fun gestureReorderRejectHold(handle: Long, nowS: Double)
    @JvmStatic external fun gestureReorderCancel(handle: Long, nowS: Double)
    @JvmStatic external fun gestureReorderAutoscroll(handle: Long, out3: DoubleArray): Boolean
    @JvmStatic external fun gestureReorderLifted(handle: Long, nowS: Double, outNodes4: LongArray, outVals9: DoubleArray): Boolean
    @JvmStatic external fun gestureReorderSiblingOffsets(handle: Long, nowS: Double): DoubleArray?
    @JvmStatic external fun gestureReorderActions(handle: Long, handleNode: Long): Array<String>?
    @JvmStatic external fun gestureReorderStepAction(handle: Long, handleNode: Long, kind: Int, targetListNode: Long, nowS: Double): Boolean

    // Multi-window ExactApp, NavSnapshot, WindowIntent, auth-fence, and foldable hinge bindings (LLP 1212.003 D3).
    @JvmStatic external fun appCreate(planBytes: ByteArray): Long
    @JvmStatic external fun appDestroy(appHandle: Long)
    @JvmStatic external fun appFindWindowByTarget(appHandle: Long, target: String): Long
    @JvmStatic external fun appAuthEpoch(appHandle: Long): Long
    @JvmStatic external fun createInApp(
        appHandle: Long,
        sessionId: Long,
        isPrimary: Boolean,
        rooted: Boolean,
        initialUrl: String,
        savedNav: ByteArray?,
        keptBytes: ByteArray?,
        width: Float,
        height: Float,
        font: Float,
        insetTop: Float,
        insetRight: Float,
        insetBottom: Float,
        insetLeft: Float,
        measurer: TextMeasurer,
        waker: AuthFenceWaker,
    ): Long
    @JvmStatic external fun open(handle: Long, url: String, nowMs: Long): Boolean
    @JvmStatic external fun exportNav(handle: Long): ByteArray?
    @JvmStatic external fun restoreNav(handle: Long, bytes: ByteArray): Boolean
    @JvmStatic external fun syncAuthFence(handle: Long): Boolean
    @JvmStatic external fun takeWindowIntents(handle: Long): Array<String>?
    @JvmStatic external fun setFoldGeometry(
        handle: Long,
        dualScreen: Boolean,
        horizontal: Boolean,
        hingeXDp: Int,
        hingeWDp: Int,
        hingeYDp: Int,
        hingeHDp: Int,
    )
}

/**
 * Callback target held behind a JNI GlobalRef inside `WindowWaker` for lock-free in-process
 * cross-window `auth-fence` wakes (`LLP 1212.003` D3).
 */
interface AuthFenceWaker {
    fun onAuthFenceWake()
}

/**
 * Synchronous Android text measurer called from the owner thread during layout.
 * Caches Typeface and TextPaint instances per session so repeated measurements avoid allocation.
 */
open class TextMeasurer(
    protected val density: Float,
    private val fonts: ExactFontRegistry? = null,
    @JvmField val tier2Shaper: Any? = null,
) {
    // Separate caches per thread: owner thread calls measure()/paintFor(); UI thread calls drawPaintFor().
    private val typefaces = HashMap<Long, Typeface>(16)
    private val paints = HashMap<Long, TextPaint>(32)
    private val drawTypefaces = HashMap<Long, Typeface>(16)
    private val drawPaints = HashMap<Long, TextPaint>(64)

    private fun typefaceKey(fontFamily: Int, weight: Int, italic: Boolean): Long {
        return ((fontFamily.toLong() and 0xFFFFL) shl 16) or
            ((weight.toLong() and 0x7FFFL) shl 1) or
            (if (italic) 1L else 0L)
    }

    private fun typefaceFor(cache: HashMap<Long, Typeface>, fontFamily: Int, weight: Int, italic: Boolean): Typeface {
        val clamped = weight.coerceIn(100, 900)
        val key = typefaceKey(fontFamily, clamped, italic)
        return cache.getOrPut(key) {
            fonts?.resolveTypeface(fontFamily, clamped, italic)
                ?: Typeface.create(Typeface.SANS_SERIF, clamped, italic)
        }
    }

    private fun paintKey(size: Float, weight: Int, fontFamily: Int, italic: Boolean, tabularNums: Boolean): Long {
        return (size.toRawBits().toLong() shl 32) xor
            ((fontFamily.toLong() and 0xFFFFL) shl 16) xor
            ((weight and 0x3FFF).toLong() shl 2) xor
            (if (italic) 2L else 0L) xor
            (if (tabularNums) 1L else 0L)
    }

    fun paintFor(
        fontSizeDp: Float,
        fontWeight: Int,
        fontFamily: Int,
        italic: Boolean,
        tabularNums: Boolean,
    ): TextPaint {
        val size = if (fontSizeDp > 0f) fontSizeDp else 14f
        val weight = if (fontWeight > 0) fontWeight else 400
        val scale = this.density
        val key = paintKey(size, weight, fontFamily, italic, tabularNums)
        return paints.getOrPut(key) {
            TextPaint(TextPaint.ANTI_ALIAS_FLAG).apply {
                textSize = size * scale
                typeface = typefaceFor(typefaces, fontFamily, weight, italic)
                if (tabularNums) fontFeatureSettings = "tnum"
            }
        }
    }

    fun drawPaintFor(
        fontSizeDp: Float,
        fontWeight: Int,
        fontFamily: Int,
        italic: Boolean,
        tabularNums: Boolean,
        argb: Int,
    ): TextPaint {
        val size = if (fontSizeDp > 0f) fontSizeDp else 14f
        val weight = if (fontWeight > 0) fontWeight else 400
        val scale = this.density
        val baseKey = paintKey(size, weight, fontFamily, italic, tabularNums)
        val fullKey = baseKey xor (argb.toLong() * 0x9E3779B97F4A7C15UL.toLong())
        // The fields of `baseKey` do not overlap, so the same colour under the same key is the same style.
        drawPaints[fullKey]?.let { if (it.color == argb) return it }
        val created = TextPaint(TextPaint.ANTI_ALIAS_FLAG).apply {
            textSize = size * scale
            typeface = typefaceFor(drawTypefaces, fontFamily, weight, italic)
            if (tabularNums) fontFeatureSettings = "tnum"
            color = argb
        }
        drawPaints[fullKey] = created
        return created
    }

    @Suppress("unused")
    fun measure(
        text: String,
        fontSize: Float,
        fontWeight: Int,
        fontFamily: Int,
        italic: Boolean,
        lineHeight: Float,
        tabularNums: Boolean,
        maxWidth: Float,
        out: FloatArray,
    ) {
        val paint = paintFor(fontSize, fontWeight, fontFamily, italic, tabularNums)
        val width = if (maxWidth.isFinite() && maxWidth <= 1e6f) ceil(maxWidth.coerceAtLeast(0f) * density).toInt() else Int.MAX_VALUE
        if (text.indexOf('\n') < 0) {
            val natural = paint.measureText(text)
            if (natural <= width) {
                val fm = paint.fontMetrics
                out[0] = ceil(natural / density)
                val height = if (lineHeight > 0f) lineHeight * density else fm.descent - fm.ascent
                out[1] = ceil(height / density)
                out[2] = -fm.ascent / density
                return
            }
        }
        measureLines(text, paint, width, lineHeight, out)
    }

    protected fun measureLines(
        content: CharSequence,
        paint: TextPaint,
        widthPx: Int,
        lineHeight: Float,
        out: FloatArray,
    ) {
        val fm = paint.fontMetrics
        val naturalLinePx = fm.descent - fm.ascent
        val targetLinePx = if (lineHeight > 0f) lineHeight * density else naturalLinePx
        val builder = StaticLayout.Builder.obtain(content, 0, content.length, paint, widthPx.coerceAtLeast(1))
            .setAlignment(Layout.Alignment.ALIGN_NORMAL)
            .setIncludePad(false)
        if (lineHeight > 0f && naturalLinePx > 0f) {
            builder.setLineSpacing(targetLinePx - naturalLinePx, 1f)
        }
        val layout = builder.build()
        var widest = 0f
        for (i in 0 until layout.lineCount) {
            val lw = layout.getLineWidth(i)
            if (lw > widest) widest = lw
        }
        val heightPx = paragraphHeight(
            layout.height, layout.lineCount, targetLinePx, lineHeight > 0f, content is android.text.Spanned,
        )
        out[0] = ceil(widest / density)
        out[1] = ceil(heightPx / density)
        out[2] = layout.getLineBaseline(0) / density
    }
}

internal fun paragraphHeight(
    layoutPx: Int, lines: Int, targetPx: Float, explicit: Boolean, styled: Boolean,
): Float {
    if (!explicit) return layoutPx.toFloat()
    val requested = lines * targetPx
    // StaticLayout includes the ascent and descent of every span, including later runs.
    return if (styled) maxOf(requested, layoutPx.toFloat()) else requested
}

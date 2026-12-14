package exact.android

import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.os.SystemClock
import android.view.View
import android.view.ViewConfiguration
import android.view.animation.PathInterpolator
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.roundToInt

/**
 * A press as Material 3 draws it: a bounded ripple in the pressed node's content colour at the
 * pressed state layer's 10% (developer.android.com/develop/ui/compose/touch-input/user-interactions/migrate-indication-ripple,
 * m3.material.io/foundations/interaction/states/state-layers).
 *
 * The wave starts at the touch at 30% of the node's longer side, spreads in 225 ms (fast out,
 * slow in) to cover the node and 10 dp past its corners while its centre moves to the node's
 * middle, and fades in over the first 75 ms. Once the finger lifts and the spread is done it
 * fades out in 150 ms. It is clipped to the node's rounded corners. Inside a scroller it waits
 * the platform's tap timeout, so a touch that becomes a scroll shows none; a tap released
 * sooner shows it at once.
 */
internal class PressRipple(private val view: View, private val density: Float) {
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
    private val ease = PathInterpolator(0.4f, 0f, 0.2f, 1f)
    private val path = Path()
    private val rect = RectF()
    private val radii = FloatArray(8)
    private var hasRadius = false
    private var touchX = 0f
    private var touchY = 0f
    private var rotation = 0f
    private var scale = 1f
    private var colour = 0
    private var startMs = UNSET_MS
    private var releaseMs = UNSET_MS
    private val begin = Runnable { start() }
    private var waiting = false

    val isActive: Boolean
        get() = waiting || startMs != UNSET_MS

    /**
     * Press a node at ([x], [y]) whose box is ([left], [top], [width], [height]) with corner radii
     * [corners] (top left, top right, bottom right, bottom left), all in px, in [content].
     * [inScroller] defers the wave by the tap timeout.
     */
    fun press(
        x: Float,
        y: Float,
        left: Float,
        top: Float,
        width: Float,
        height: Float,
        corners: FloatArray,
        content: Int,
        transform: GestureController.TransformState?,
        inScroller: Boolean,
    ) {
        cancel()
        rotation = transform?.rotateDeg ?: 0f
        scale = transform?.scale ?: 1f
        touchX = x
        touchY = y
        rect.set(left, top, left + width, top + height)
        var anyRadius = false
        for (i in 0 until 4) {
            val r = corners[i].coerceAtLeast(0f)
            if (r > 0f) anyRadius = true
            radii[i * 2] = r
            radii[i * 2 + 1] = r
        }
        hasRadius = anyRadius
        colour = content
        if (inScroller) {
            waiting = true
            view.postDelayed(begin, ViewConfiguration.getTapTimeout().toLong())
        } else {
            start()
        }
    }

    /** The finger lifted on the node: the wave finishes spreading, then fades. */
    fun release() {
        val startedNow = waiting
        if (waiting) start()
        if (startMs == UNSET_MS || releaseMs != UNSET_MS) return
        releaseMs = SystemClock.uptimeMillis()
        if (!startedNow) view.postInvalidateOnAnimation()
    }

    /** The press became a scroll or a gesture, or the node went away: no wave. */
    fun cancel() {
        if (waiting) view.removeCallbacks(begin)
        waiting = false
        if (startMs != UNSET_MS) view.invalidate()
        startMs = UNSET_MS
        releaseMs = UNSET_MS
    }

    private fun start() {
        view.removeCallbacks(begin)
        waiting = false
        startMs = SystemClock.uptimeMillis()
        releaseMs = UNSET_MS
        view.postInvalidateOnAnimation()
    }

    /** Draw the active ripple frame. Returns `true` while the ripple remains active. */
    fun draw(canvas: Canvas): Boolean {
        if (startMs == UNSET_MS || rect.isEmpty) return waiting
        val now = SystemClock.uptimeMillis()
        val elapsed = (now - startMs).coerceAtLeast(0L).toFloat()
        val spread = (elapsed / SPREAD_MS).coerceIn(0f, 1f)
        var opacity = (elapsed / FADE_IN_MS).coerceIn(0f, 1f)
        if (releaseMs != UNSET_MS) {
            val fadeFrom = max(releaseMs, startMs + SPREAD_MS.toLong())
            val fade = ((now - fadeFrom) / FADE_OUT_MS).coerceAtLeast(0f)
            if (fade >= 1f) {
                startMs = UNSET_MS
                releaseMs = UNSET_MS
                return false
            }
            opacity *= 1f - fade
        }
        val w = rect.width()
        val h = rect.height()
        val from = max(w, h) * 0.3f
        val to = hypot(w, h) / 2f + BOUNDED_EXTRA_DP * density
        val radius = from + (to - from) * ease.getInterpolation(spread)
        val cx = touchX + (rect.centerX() - touchX) * spread
        val cy = touchY + (rect.centerY() - touchY) * spread
        // The state layer's opacity replaces the content colour's own alpha.
        val alpha = (255 * PRESSED_OPACITY * opacity).roundToInt().coerceIn(0, 255)
        paint.color = (alpha shl 24) or (colour and 0x00FFFFFF)
        val save = canvas.save()
        if (rotation != 0f) canvas.rotate(rotation, rect.centerX(), rect.centerY())
        if (scale != 1f) canvas.scale(scale, scale, rect.centerX(), rect.centerY())
        if (hasRadius) {
            path.rewind()
            path.addRoundRect(rect, radii, Path.Direction.CW)
            canvas.clipPath(path)
        } else {
            canvas.clipRect(rect)
        }
        canvas.drawCircle(cx, cy, radius, paint)
        canvas.restoreToCount(save)
        if (spread < 1f || opacity < 1f || releaseMs != UNSET_MS) view.postInvalidateOnAnimation()
        return true
    }

    private companion object {
        const val UNSET_MS = Long.MIN_VALUE
        const val FADE_IN_MS = 75f
        const val SPREAD_MS = 225f
        const val FADE_OUT_MS = 150f
        const val BOUNDED_EXTRA_DP = 10f
        const val PRESSED_OPACITY = 0.1f
    }
}

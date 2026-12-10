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
    private val path = Path()
    private val rect = RectF()
    private val radii = FloatArray(8)
    private var touchX = 0f
    private var touchY = 0f
    private var colour = 0
    private var startMs = 0L
    private var releaseMs = 0L
    private val begin = Runnable { start() }
    private var waiting = false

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
        inScroller: Boolean,
    ) {
        cancel()
        touchX = x
        touchY = y
        rect.set(left, top, left + width, top + height)
        for (i in 0 until 4) {
            radii[i * 2] = corners[i]
            radii[i * 2 + 1] = corners[i]
        }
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
        if (waiting) start()
        if (startMs == 0L || releaseMs != 0L) return
        releaseMs = SystemClock.uptimeMillis()
        view.postInvalidateOnAnimation()
    }

    /** The press became a scroll or a gesture, or the node went away: no wave. */
    fun cancel() {
        if (waiting) view.removeCallbacks(begin)
        waiting = false
        if (startMs != 0L) view.invalidate()
        startMs = 0L
        releaseMs = 0L
    }

    private fun start() {
        view.removeCallbacks(begin)
        waiting = false
        startMs = SystemClock.uptimeMillis()
        releaseMs = 0L
        view.postInvalidateOnAnimation()
    }

    fun draw(canvas: Canvas) {
        if (startMs == 0L || rect.isEmpty) return
        val now = SystemClock.uptimeMillis()
        val elapsed = (now - startMs).toFloat()
        val spread = (elapsed / SPREAD_MS).coerceIn(0f, 1f)
        var opacity = (elapsed / FADE_IN_MS).coerceIn(0f, 1f)
        if (releaseMs != 0L) {
            val fadeFrom = max(releaseMs, startMs + SPREAD_MS.toLong())
            val fade = ((now - fadeFrom) / FADE_OUT_MS).coerceAtLeast(0f)
            if (fade >= 1f) {
                startMs = 0L
                releaseMs = 0L
                return
            }
            opacity *= 1f - fade
        }
        val w = rect.width()
        val h = rect.height()
        val from = max(w, h) * 0.3f
        val to = hypot(w, h) / 2f + BOUNDED_EXTRA_DP * density
        val radius = from + (to - from) * EASE.getInterpolation(spread)
        val cx = touchX + (rect.centerX() - touchX) * spread
        val cy = touchY + (rect.centerY() - touchY) * spread
        // The state layer's opacity replaces the content colour's own alpha.
        val alpha = (255 * PRESSED_OPACITY * opacity).roundToInt().coerceIn(0, 255)
        paint.color = (alpha shl 24) or (colour and 0x00FFFFFF)
        val save = canvas.save()
        path.rewind()
        path.addRoundRect(rect, radii, Path.Direction.CW)
        canvas.clipPath(path)
        canvas.drawCircle(cx, cy, radius, paint)
        canvas.restoreToCount(save)
        if (spread < 1f || opacity < 1f || releaseMs != 0L) view.postInvalidateOnAnimation()
    }

    private companion object {
        const val FADE_IN_MS = 75f
        const val SPREAD_MS = 225f
        const val FADE_OUT_MS = 150f
        const val BOUNDED_EXTRA_DP = 10f
        const val PRESSED_OPACITY = 0.1f
        val EASE = PathInterpolator(0.4f, 0f, 0.2f, 1f)
    }
}

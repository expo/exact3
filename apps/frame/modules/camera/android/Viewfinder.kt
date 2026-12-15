package exact.local.camera

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Matrix
import android.graphics.Outline
import android.graphics.Paint
import android.graphics.Typeface
import android.view.MotionEvent
import android.view.TextureView
import android.view.View
import android.view.ViewOutlineProvider
import android.widget.FrameLayout
import kotlin.math.max
import kotlin.math.min

internal class Viewfinder(context: Context) : FrameLayout(context) {
    val preview = TextureView(context)
    var onTap: (Float, Float) -> Unit = { _, _ -> }
    var onVisible: (Boolean) -> Unit = {}
    private val dp = resources.displayMetrics.density
    private val landscape by lazy { sampleScene() }
    private var still: Bitmap? = null
    private val ink = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
    private var markerX = 0f
    private var markerY = 0f
    private var marker = false
    private val hide = Runnable { clearMarker() }
    var phase = ""
        set(value) {
            field = value
            contentDescription = when (value) {
                "live" -> "Camera preview. Tap to focus"
                "review" -> "Photo. Tap to pick a color"
                "busy" -> "Capturing"
                else -> "Sample landscape"
            }
            isClickable = value == "review" || value == "live"
            invalidate()
        }
    var obscured = true
        set(value) {
            field = value
            invalidate()
        }
    var grid = false
        set(value) {
            field = value
            invalidate()
        }
    var count = 0
        set(value) {
            field = value
            invalidate()
        }

    init {
        clipToOutline = true
        outlineProvider = object : ViewOutlineProvider() {
            override fun getOutline(view: View, outline: Outline) {
                outline.setRoundRect(0, 0, width, height, 26 * dp)
            }
        }
        setBackgroundColor(Color.BLACK)
        isFocusable = true
        preview.visibility = INVISIBLE
        addView(preview)
    }

    override fun onVisibilityAggregated(visible: Boolean) {
        super.onVisibilityAggregated(visible)
        onVisible(visible)
    }

    private fun scale(image: Bitmap) = max(width.toFloat() / image.width, height.toFloat() / image.height)

    private fun drawCentered(canvas: Canvas, image: Bitmap) {
        canvas.save()
        val factor = scale(image)
        canvas.translate((width - image.width * factor) / 2f, (height - image.height * factor) / 2f)
        canvas.scale(factor, factor)
        canvas.drawBitmap(image, 0f, 0f, ink)
        canvas.restore()
    }

    override fun dispatchDraw(canvas: Canvas) {
        if (obscured) return
        ink.color = Color.WHITE
        ink.style = Paint.Style.FILL
        when {
            phase == "review" -> still?.let { drawCentered(canvas, it) }
            hasCamera -> super.dispatchDraw(canvas)
            else -> drawCentered(canvas, landscape)
        }
        if (grid && phase != "review") {
            ink.color = 0xA6FFFFFF.toInt()
            ink.strokeWidth = 1f
            for (i in 1..2) {
                val x = width * i / 3f
                val y = height * i / 3f
                canvas.drawLine(x, 0f, x, height.toFloat(), ink)
                canvas.drawLine(0f, y, width.toFloat(), y, ink)
            }
        }
        ink.color = Color.WHITE
        if (count > 0) {
            ink.typeface = Typeface.DEFAULT_BOLD
            ink.textSize = 96 * dp
            ink.textAlign = Paint.Align.CENTER
            ink.setShadowLayer(3 * dp, 0f, dp, 0x77000000)
            canvas.drawText(count.toString(), width / 2f, (height - ink.ascent() - ink.descent()) / 2f, ink)
            ink.clearShadowLayer()
        }
        if (marker) {
            ink.style = Paint.Style.STROKE
            ink.strokeWidth = 3 * dp
            ink.color = 0x88000000.toInt()
            canvas.drawCircle(markerX, markerY + dp, 17 * dp, ink)
            ink.color = Color.WHITE
            canvas.drawCircle(markerX, markerY, 17 * dp, ink)
        }
    }

    var hasCamera = false
        set(value) {
            field = value
            preview.visibility = if (value) VISIBLE else INVISIBLE
        }

    fun freeze(live: Boolean): Boolean {
        if (width <= 0 || height <= 0) return false
        // TextureView.bitmap returns the untransformed buffer. Apply the same crop as the
        // live preview without including the grid, countdown or focus marker.
        val frame = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(frame)
        ink.color = Color.WHITE
        if (live) {
            val pixels = preview.bitmap ?: return false
            canvas.drawBitmap(pixels, preview.getTransform(Matrix()), ink)
        } else {
            drawCentered(canvas, landscape)
        }
        still = frame
        return true
    }

    fun discard() {
        still = null
    }

    fun sample(x: Float, y: Float): String? {
        val image = still ?: return null
        val scale = scale(image)
        val u = ((x - width / 2f) / scale + image.width / 2f).toInt().coerceIn(0, image.width - 1)
        val v = ((y - height / 2f) / scale + image.height / 2f).toInt().coerceIn(0, image.height - 1)
        var r = 0
        var g = 0
        var b = 0
        var n = 0
        for (row in max(0, v - 2)..min(image.height - 1, v + 2)) {
            for (column in max(0, u - 2)..min(image.width - 1, u + 2)) {
                val pixel = image.getPixel(column, row)
                r += Color.red(pixel)
                g += Color.green(pixel)
                b += Color.blue(pixel)
                n++
            }
        }
        return "#%02X%02X%02X".format((r + n / 2) / n, (g + n / 2) / n, (b + n / 2) / n)
    }

    fun mark(x: Float, y: Float, transient: Boolean) {
        removeCallbacks(hide)
        markerX = x
        markerY = y
        marker = true
        invalidate()
        if (transient) postDelayed(hide, 900)
    }

    fun clearMarker() {
        removeCallbacks(hide)
        marker = false
        count = 0
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (!isClickable) return false
        if (event.actionMasked == MotionEvent.ACTION_UP) onTap(event.x, event.y)
        return true
    }

    override fun performClick(): Boolean {
        super.performClick()
        onTap(width / 2f, height / 2f)
        return true
    }
}

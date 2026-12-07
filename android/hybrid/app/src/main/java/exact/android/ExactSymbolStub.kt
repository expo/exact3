package exact.android

import android.graphics.Canvas

/**
 * Minimal stub linked into image-free Android apps (P9, LLP 1224.000 D2).
 */
internal class ExactSymbolRenderer {
    fun draw(canvas: Canvas, spec: String, tintColor: Int, wPx: Float, hPx: Float): Boolean = false
    fun clear() {}
}

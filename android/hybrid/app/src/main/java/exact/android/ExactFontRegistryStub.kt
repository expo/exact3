package exact.android

import android.content.res.AssetManager
import android.graphics.Typeface
import android.graphics.fonts.Font

/**
 * Zero-cost stub linked when an Android APK uses no `font-family` or bundled fonts (`P9`).
 */
@Suppress("UNUSED_PARAMETER")
class ExactFontRegistry(assets: AssetManager) {
    fun assetPathForFamily(familyName: String, weight: Int = 400, italic: Boolean = false): String? = null

    fun resolveTypeface(fontFamily: Int, weight: Int, italic: Boolean): Typeface {
        val clamped = weight.coerceIn(100, 900)
        val base = when (fontFamily) {
            3, 4 -> Typeface.SERIF
            5, 6 -> Typeface.MONOSPACE
            else -> Typeface.SANS_SERIF
        }
        return Typeface.create(base, clamped, italic)
    }

    fun resolveTypefaceByName(familyName: String, weight: Int, italic: Boolean): Typeface? = null

    fun resolveStackKeyTypeface(stackKey: String, weight: Int, italic: Boolean): Typeface? = null

    fun resolveApi31Font(faceKey: String): Font? = null
}

package exact.android

import android.content.Context
import android.graphics.Color

/**
 * Zero-field theme state stub compiled into Android APKs whose plan declares no semantic colour
 * roles or `accent-color` (`P9`). Even without R8 shrinking (e.g. D8 packaging), this class holds
 * zero palette storage, arrays, or JNI methods. Replaced by `colours/ExactDynamicPalette.kt` when
 * `--has-colour-roles` is `1`.
 */
class ExactThemeState {
    fun initFrom(@Suppress("UNUSED_PARAMETER") context: Context) {}

    fun updateFrom(@Suppress("UNUSED_PARAMETER") context: Context): Boolean = false

    fun applyToSession(@Suppress("UNUSED_PARAMETER") handle: Long): Boolean = false

    fun surfaceArgb(dark: Boolean): Int = if (dark) 0xFF0F172A.toInt() else 0xFFF8FAFC.toInt()

    fun safeAreaArgb(dark: Boolean): Int = if (dark) Color.BLACK else Color.WHITE

    fun sheetSurfaceArgb(dark: Boolean): Int = if (dark) 0xFF1C1B1F.toInt() else 0xFFFFFFFF.toInt()

    fun onSurfaceArgb(dark: Boolean): Int = if (dark) 0xFFF8FAFC.toInt() else 0xFF0F172A.toInt()
}

package exact.android

import android.R.color as system
import android.content.Context
import android.content.res.ColorStateList
import android.content.res.Resources
import android.os.Build

/**
 * Opt-in JNI bridge pushing Android's 24-word Material 3 dynamic palette into one `Session` (`P9`, `P12`).
 * Compiled only when `--has-colour-roles == 1` (`--cfg exact_dynamic_colours`) so `apps/hello`
 * carries zero dynamic-colour DEX classes or native exports.
 */
internal object DynamicPaletteNative {
    @JvmStatic external fun setDynamicPalette(handle: Long, roles24: IntArray): Boolean
}

/**
 * Reads Android's OS Material You dynamic colour scheme (light and dark, 12 roles each) using
 * public Android SDK resources (`LLP 1095`, `LLP 1115.001`, zero external library dependencies):
 *
 * - API 34+ (Android 14+): reads `android.R.color.system_*_{light,dark}` directly so OS contrast
 *   and expressive/vibrant/monochrome wallpaper styles apply natively with zero derivation.
 * - API 31–33 (Android 12–13): derives the 12 Material 3 tonal-spot roles from
 *   `android.R.color.system_{accent1,accent2,neutral1,neutral2}_*` via `ColorStateList.withLStar`.
 * - API 29–30 (or devices such as TV images without dynamic resources): returns Material 3's
 *   published baseline light/dark scheme.
 */
internal object ExactDynamicPalette {
    const val ROLES_PER_SCHEME = 12
    const val TOTAL_WORDS = ROLES_PER_SCHEME * 2

    internal const val IDX_SURFACE = 3
    internal const val IDX_ON_SURFACE = 4

    fun read(context: Context): IntArray {
        if (Build.VERSION.SDK_INT < 31) return baseline()
        return try {
            if (Build.VERSION.SDK_INT >= 34) readApi34(context) else readApi31(context)
        } catch (_: Resources.NotFoundException) {
            baseline()
        }
    }

    /** Android 14+ direct OS role resources (light `0..11`, dark `12..23`). */
    private fun readApi34(context: Context): IntArray {
        val ids = intArrayOf(
            // Light
            system.system_primary_light,
            system.system_on_primary_light,
            system.system_secondary_container_light,
            system.system_surface_light,
            system.system_on_surface_light,
            system.system_on_surface_variant_light,
            system.system_surface_container_low_light,
            system.system_surface_container_light,
            system.system_surface_container_high_light,
            system.system_surface_container_highest_light,
            system.system_outline_variant_light,
            system.system_error_light,
            // Dark
            system.system_primary_dark,
            system.system_on_primary_dark,
            system.system_secondary_container_dark,
            system.system_surface_dark,
            system.system_on_surface_dark,
            system.system_on_surface_variant_dark,
            system.system_surface_container_low_dark,
            system.system_surface_container_dark,
            system.system_surface_container_high_dark,
            system.system_surface_container_highest_dark,
            system.system_outline_variant_dark,
            system.system_error_dark,
        )
        return IntArray(TOTAL_WORDS) { i -> context.getColor(ids[i]) }
    }

    /** Android 12–13 tonal-spot derivation from platform dynamic palettes. */
    private fun readApi31(context: Context): IntArray {
        val c = { id: Int -> context.getColor(id) }
        val neutral600 = c(system.system_neutral1_600)
        val neutral = { tone: Float ->
            ColorStateList.valueOf(neutral600).withLStar(tone).defaultColor
        }
        return intArrayOf(
            // Light: primary(40), onPrimary(100), secondaryContainer(90), surface(98),
            // onSurface(10), onSurfaceVariant(30), surfaceContainer{Low,Plain,High,Highest},
            // outlineVariant(80), error(baseline)
            c(system.system_accent1_600),
            c(system.system_accent1_0),
            c(system.system_accent2_100),
            neutral(98f),
            c(system.system_neutral1_900),
            c(system.system_neutral2_700),
            neutral(96f),
            neutral(94f),
            neutral(92f),
            c(system.system_neutral1_100),
            c(system.system_neutral2_200),
            0xFFB3261E.toInt(),
            // Dark: primary(80), onPrimary(20), secondaryContainer(30), surface(6),
            // onSurface(90), onSurfaceVariant(80), surfaceContainer{Low,Plain,High,Highest},
            // outlineVariant(30), error(baseline)
            c(system.system_accent1_200),
            c(system.system_accent1_800),
            c(system.system_accent2_700),
            neutral(6f),
            c(system.system_neutral1_100),
            c(system.system_neutral2_200),
            c(system.system_neutral1_900),
            neutral(12f),
            neutral(17f),
            neutral(22f),
            c(system.system_neutral2_700),
            0xFFF2B8B5.toInt(),
        )
    }

    /** Material 3 baseline light/dark 12-role scheme (API 29–30 and non-dynamic devices). */
    fun baseline(): IntArray = intArrayOf(
        // Light
        0xFF6750A4.toInt(),
        0xFFFFFFFF.toInt(),
        0xFFE8DEF8.toInt(),
        0xFFFEF7FF.toInt(),
        0xFF1D1B20.toInt(),
        0xFF49454F.toInt(),
        0xFFF7F2FA.toInt(),
        0xFFF3EDF7.toInt(),
        0xFFECE6F0.toInt(),
        0xFFE6E0E9.toInt(),
        0xFFCAC4D0.toInt(),
        0xFFB3261E.toInt(),
        // Dark
        0xFFD0BCFF.toInt(),
        0xFF381E72.toInt(),
        0xFF4A4458.toInt(),
        0xFF141218.toInt(),
        0xFFE6E0E9.toInt(),
        0xFFCAC4D0.toInt(),
        0xFF1D1B20.toInt(),
        0xFF211F26.toInt(),
        0xFF2B2930.toInt(),
        0xFF36343B.toInt(),
        0xFF49454F.toInt(),
        0xFFF2B8B5.toInt(),
    )
}

/**
 * Single Activity-owned holder for the live 24-word Material You palette (`P12`), shared by
 * `ExactActivity`, `ExactCanvasView`, and `ExactDialogHost`. Replaced by the zero-field stub in
 * `ExactDynamicPaletteStub.kt` when `--has-colour-roles == 0` (`P9`).
 */
class ExactThemeState {
    @Volatile
    private var palette: IntArray = ExactDynamicPalette.baseline()

    fun initFrom(context: Context) {
        palette = ExactDynamicPalette.read(context)
    }

    fun updateFrom(context: Context): Boolean {
        val next = ExactDynamicPalette.read(context)
        if (java.util.Arrays.equals(palette, next)) return false
        palette = next
        return true
    }

    fun applyToSession(handle: Long): Boolean {
        if (handle == 0L) return false
        return DynamicPaletteNative.setDynamicPalette(handle, palette)
    }

    fun surfaceArgb(dark: Boolean): Int =
        palette[(if (dark) ExactDynamicPalette.ROLES_PER_SCHEME else 0) + ExactDynamicPalette.IDX_SURFACE]

    fun safeAreaArgb(dark: Boolean): Int = surfaceArgb(dark)

    fun sheetSurfaceArgb(dark: Boolean): Int = surfaceArgb(dark)

    fun onSurfaceArgb(dark: Boolean): Int =
        palette[(if (dark) ExactDynamicPalette.ROLES_PER_SCHEME else 0) + ExactDynamicPalette.IDX_ON_SURFACE]
}

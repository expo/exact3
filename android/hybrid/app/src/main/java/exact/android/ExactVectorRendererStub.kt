package exact.android

import android.content.res.AssetManager
import android.graphics.Canvas
import java.nio.ByteBuffer

/**
 * Zero-cost inline-SVG vector renderer stub compiled into Android APKs with no `<svg>` nodes (`P9`).
 */
class ExactVectorRenderer(
    @Suppress("UNUSED_PARAMETER") assets: AssetManager,
) {
    fun attach(@Suppress("UNUSED_PARAMETER") scene: SceneState) {}
    fun clear() {}
    fun removeNode(@Suppress("UNUSED_PARAMETER") nodeId: Int) {}
    fun applyTail(
        @Suppress("UNUSED_PARAMETER") buf: ByteBuffer,
        @Suppress("UNUSED_PARAMETER") markDirty: (Int) -> Unit,
    ) {}
    fun currentColorOf(
        @Suppress("UNUSED_PARAMETER") nodeId: Int,
        fallbackInk: Int,
        @Suppress("UNUSED_PARAMETER") lightInk: Int,
        @Suppress("UNUSED_PARAMETER") darkInk: Int,
    ): Int = fallbackInk
    fun draw(
        @Suppress("UNUSED_PARAMETER") canvas: Canvas,
        @Suppress("UNUSED_PARAMETER") nodeId: Int,
        @Suppress("UNUSED_PARAMETER") wPx: Float,
        @Suppress("UNUSED_PARAMETER") hPx: Float,
        @Suppress("UNUSED_PARAMETER") density: Float,
        @Suppress("UNUSED_PARAMETER") lightInk: Int,
        @Suppress("UNUSED_PARAMETER") darkInk: Int,
    ) {}
}

package exact.android

import android.graphics.Canvas
import java.nio.ByteBuffer
import java.util.concurrent.Executor

/**
 * Zero-cost Tier-2 text host stub linked into Tier-1 Android APKs (P9, LLP 1236.000 D4).
 * Carries zero fields, maps, DEX classes, or JNI calls for Tier-2 shaping/rendering.
 */
internal class Tier2Host {
    fun attachFonts(registry: ExactFontRegistry?) {}

    fun createShaper(): Any? = null

    fun clear() {}

    fun removeNode(id: Int) {}

    fun applyTail(buf: ByteBuffer, scene: SceneState, markDirty: (Int) -> Unit) {}

    fun draw(canvas: Canvas, node: SceneNode, density: Float, isDarkMode: Boolean): Boolean = false

    fun seedConfig(fontScale: Float, localeTags: String) {}

    fun onConfigChanged(
        fontScale: Float,
        localeTags: String,
        owner: Executor,
        getHandle: () -> Long,
        onInvalidated: (Long) -> Unit,
    ) {}
}

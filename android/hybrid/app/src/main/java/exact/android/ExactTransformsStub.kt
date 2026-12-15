package exact.android

import java.nio.ByteBuffer

/**
 * Zero-cost `Table::Transform` (`EXTF`) stub compiled into Android APKs with no translation or rotation
 * bindings (`P9`). Replaced by `transforms/ExactTransforms.kt` when `--has-transforms` is `1`.
 */
internal class ExactTransforms {
    internal val version: Int get() = 0
    fun clear() {}
    fun removeNode(@Suppress("UNUSED_PARAMETER") id: Int): Boolean = false
    fun applyTail(
        @Suppress("UNUSED_PARAMETER") buf: ByteBuffer,
        @Suppress("UNUSED_PARAMETER") scene: SceneState,
    ): Boolean = false
    fun hasTransform(@Suppress("UNUSED_PARAMETER") id: Int): Boolean = false
    fun visual(@Suppress("UNUSED_PARAMETER") id: Int, base: GestureController.TransformState?) = base
    fun dx(@Suppress("UNUSED_PARAMETER") node: SceneNode): Float = 0f
    fun dy(@Suppress("UNUSED_PARAMETER") node: SceneNode): Float = 0f
    fun forEachNodeId(@Suppress("UNUSED_PARAMETER") fn: (Int) -> Unit) {}
}

package exact.android

import android.content.Context
import android.widget.FrameLayout
import java.nio.ByteBuffer

/**
 * Zero-cost video host stub compiled into Android APKs that declare no `<video>` nodes (`P9`).
 */
internal class ExactVideoHost(
    @Suppress("UNUSED_PARAMETER") context: Context,
    @Suppress("UNUSED_PARAMETER") rootLayout: FrameLayout,
    @Suppress("UNUSED_PARAMETER") scene: SceneState,
    @Suppress("UNUSED_PARAMETER") canvasView: ExactCanvasView,
    @Suppress("UNUSED_PARAMETER") address: (String) -> String,
) {
    val enabled: Boolean = false
    fun clear() {}
    fun applyTail(@Suppress("UNUSED_PARAMETER") buf: ByteBuffer) {}
    fun isVideoAncestor(@Suppress("UNUSED_PARAMETER") nodeId: Int): Boolean = false
    fun sync() {}
    fun onPause() {}
    fun onResume() {}
    fun onDestroy() {}
}

package exact.android

import android.content.Context
import android.widget.FrameLayout
import java.nio.ByteBuffer

/**
 * Zero-cost native-view host stub compiled into Android APKs that declare no `NativeView` nodes
 * (`LLP 1024`, `P9`).
 */
internal class ExactNativeViewHost(
    @Suppress("UNUSED_PARAMETER") context: Context,
    @Suppress("UNUSED_PARAMETER") packageName: String,
    @Suppress("UNUSED_PARAMETER") rootLayout: FrameLayout,
    @Suppress("UNUSED_PARAMETER") scene: SceneState,
    @Suppress("UNUSED_PARAMETER") canvasView: ExactCanvasView,
    @Suppress("UNUSED_PARAMETER") onNativeEvent: (Long, Int, Int, Int, String) -> Unit,
) {
    fun clear() {}
    fun resetAll() {}
    fun applyTail(
        @Suppress("UNUSED_PARAMETER") buf: ByteBuffer,
        @Suppress("UNUSED_PARAMETER") deltaWhole: Boolean,
    ) {}
    fun beginPublication() {}
    fun sync(@Suppress("UNUSED_PARAMETER") failClosed: Boolean = false) {}
    fun flushPendingEvents() {}
    fun discardPendingEvents() {}
    fun publishScene(
        @Suppress("UNUSED_PARAMETER") rev: Long,
        @Suppress("UNUSED_PARAMETER") whole: Boolean,
        @Suppress("UNUSED_PARAMETER") onCanvasUpdated: () -> Unit,
        @Suppress("UNUSED_PARAMETER") onSyncDialogs: () -> Unit,
    ): Throwable? = null
    fun createSheetHost(
        @Suppress("UNUSED_PARAMETER") sheetCard: FrameLayout,
        @Suppress("UNUSED_PARAMETER") sheetCanvas: ExactCanvasView,
    ): ExactNativeViewHost = this
    fun onPause() {}
    fun onResume() {}
    fun onDestroy() {}

    internal companion object {
        const val ENABLED: Boolean = false

        fun install(
            context: Context,
            packageName: String,
            rootLayout: FrameLayout,
            scene: SceneState,
            canvasView: ExactCanvasView,
            onNativeEvent: (Long, Int, Int, Int, String) -> Unit,
            @Suppress("UNUSED_PARAMETER") onHardResetSheets: () -> Unit,
        ): ExactNativeViewHost = ExactNativeViewHost(
            context,
            packageName,
            rootLayout,
            scene,
            canvasView,
            onNativeEvent,
        )
    }
}

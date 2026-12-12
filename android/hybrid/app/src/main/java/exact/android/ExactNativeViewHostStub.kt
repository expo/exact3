package exact.android

import android.app.Activity
import android.widget.FrameLayout
import java.nio.ByteBuffer

/**
 * Zero-cost native-view host stub compiled into Android APKs that declare no `Kind::NativeView`
 * nodes (`P9`). Replaced by `native_views/ExactNativeViewHost.kt` when `--has-native-views` is `1`.
 */
internal class ExactNativeViewHost(
    @Suppress("UNUSED_PARAMETER") activity: Activity,
    @Suppress("UNUSED_PARAMETER") rootLayout: FrameLayout,
    @Suppress("UNUSED_PARAMETER") scene: SceneState,
    @Suppress("UNUSED_PARAMETER") canvasView: ExactCanvasView,
    @Suppress("UNUSED_PARAMETER") onDispatchNativeEvent: (nodeId: Int, generation: Int, wireKind: Int, value: String) -> Unit,
    @Suppress("UNUSED_PARAMETER") onBackStateChanged: () -> Unit,
    @Suppress("UNUSED_PARAMETER") isDialogOpen: (Int) -> Boolean,
) {
    val hasNativeViews: Boolean get() = false
    fun attach(@Suppress("UNUSED_PARAMETER") scene: SceneState) {}
    fun clear() {}
    fun removeNode(@Suppress("UNUSED_PARAMETER") nodeId: Int) {}
    fun applyTail(@Suppress("UNUSED_PARAMETER") buf: ByteBuffer) {}
    fun canHandleBack(): Boolean = false
    fun onBackPressed(): Boolean = false
    fun onDarkModeChanged(@Suppress("UNUSED_PARAMETER") dark: Boolean) {}
    fun sync(@Suppress("UNUSED_PARAMETER") darkMode: Boolean) {}
    fun onDestroy() {}
}

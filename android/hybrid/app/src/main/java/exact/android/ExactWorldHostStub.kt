package exact.android

import android.app.Activity
import android.view.KeyEvent
import android.widget.FrameLayout

/**
 * Zero-cost world host stub linked into apps without embedded worlds (P9).
 */
internal class ExactWorldHost {
    fun attach(
        activity: Activity,
        rootLayout: FrameLayout,
        canvasView: ExactCanvasView,
        onRecord: (String, String) -> Unit,
    ) {}

    fun latestRecord(): String? = null
    fun postMessage(target: String, text: String) {}
    fun onStart() {}
    fun onStop() {}
    fun onPause() {}
    fun onResume() {}
    fun onDestroy() {}
    fun onWindowFocusChanged(hasFocus: Boolean) {}
    fun onTrimMemory(level: Int) {}
    fun dispatchKeyEvent(event: KeyEvent): Boolean = false
}

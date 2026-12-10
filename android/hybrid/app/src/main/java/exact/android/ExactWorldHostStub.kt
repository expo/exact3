package exact.android

import android.app.Activity
import android.view.KeyEvent
import android.view.MotionEvent
import android.widget.FrameLayout

/**
 * Zero-cost world host stub linked into apps without embedded worlds (P9).
 */
internal class ExactWorldHost {
    companion object {
        const val POST_ACCEPTED: Int = 0
        const val POST_FULL: Int = 1
        const val POST_OVERSIZED: Int = 2
        const val POST_CLOSED: Int = 3
    }

    fun attach(
        activity: Activity,
        rootLayout: FrameLayout,
        canvasView: ExactCanvasView,
        onRecord: (String, String) -> Unit,
        onWake: () -> Unit = {},
    ) {}

    fun latestRecord(): String? = null
    fun postMessage(target: String, text: String): Int = POST_ACCEPTED
    fun onStart() {}
    fun onStop() {}
    fun onPause() {}
    fun onResume() {}
    fun onDestroy() {}
    fun onWindowFocusChanged(hasFocus: Boolean) {}
    fun onTrimMemory(level: Int) {}
    fun dispatchKeyEvent(event: KeyEvent): Boolean = false
    fun dispatchGenericMotionEvent(event: MotionEvent): Boolean = false
}

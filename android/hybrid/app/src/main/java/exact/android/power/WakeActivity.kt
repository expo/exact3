package exact.android.power

import android.view.View
import android.view.ViewGroup
import exact.android.orientation.ScreenActivity

internal const val SCREEN_WAKE = true

internal object WakeNative {
    @JvmStatic external fun takeDelta(handle: Long, stamp: LongArray): ByteArray?
}

open class WakeActivity : ScreenActivity() {
    private data class Request(val incarnation: Long, val revision: Long, val held: Boolean)

    // The engine owner writes the stamp. The UI thread always applies the latest request.
    private val stamp = LongArray(3)
    @Volatile private var latest = Request(0, 0, false)
    private var resumed = false
    private var contribution: View? = null

    internal fun takeWakeDelta(handle: Long): ByteArray? {
        val delta = WakeNative.takeDelta(handle, stamp)
        val held = stamp[2] != 0L
        val previous = latest
        if (stamp[0] > previous.incarnation ||
            (stamp[0] == previous.incarnation && stamp[1] > previous.revision)) {
            latest = Request(stamp[0], stamp[1], held)
            if (previous.held != held) runOnUiThread { applyWake() }
        }
        return delta
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        // The first traversal attaches the decor and its children before this callback runs.
        window.decorView.post { applyWake() }
    }

    override fun onResume() {
        super.onResume()
        resumed = true
        applyWake()
    }

    override fun onPause() {
        resumed = false
        applyWake()
        super.onPause()
    }

    private fun applyWake() {
        if (!window.decorView.isAttachedToWindow) return
        val held = resumed && latest.held
        if ((contribution?.keepScreenOn == true) == held) return
        // Android combines visible views and the window's own flag. Release only our view.
        val view = contribution ?: View(this).also {
            it.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            addContentView(it, ViewGroup.LayoutParams(0, 0))
            contribution = it
        }
        view.keepScreenOn = held
    }
}

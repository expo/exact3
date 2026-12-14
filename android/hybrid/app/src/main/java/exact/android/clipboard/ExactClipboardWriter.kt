package exact.android

import android.app.Activity
import android.content.ClipboardManager
import android.content.Context
import exact.modules.exact_clipboard.writeClipboardText

internal object ClipboardNative {
    @JvmStatic external fun next(handle: Long, lifecycle: Long, account: Long, ticket: LongArray): String?
    @JvmStatic external fun finish(handle: Long, ticket: Long, success: Boolean)
}

internal class ExactClipboardWriter(
    private val activity: Activity,
    private val owner: OwnerGate,
    private val handle: () -> Long,
    private val app: () -> Long,
) {
    companion object { const val selected = true }
    private val stamp = LongArray(1)
    @Volatile private var issued = 0L
    @Volatile private var lifecycle = 0L

    fun setResumed(resumed: Boolean) {
        if ((lifecycle and 1L == 1L) != resumed) lifecycle++
    }

    private fun account(): Long {
        val shared = app()
        return if (shared == 0L) 0L else Native.appAuthEpoch(shared)
    }

    fun drain() {
        val session = handle()
        if (session == 0L) return
        val mount = lifecycle
        val epoch = account()
        val text = ClipboardNative.next(session, mount, epoch, stamp)
        val ticket = stamp[0]
        issued = ticket
        if (text == null) return
        activity.runOnUiThread {
            var success = false
            try {
                if (ticket == issued && mount == lifecycle && mount and 1L == 1L && session == handle() &&
                    !activity.isDestroyed && !activity.isFinishing && activity.hasWindowFocus() && epoch == account()) {
                    val manager = activity.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                    writeClipboardText(manager, text)
                    success = true
                }
            } catch (e: RuntimeException) {
                android.util.Log.w("Exact", "Clipboard write refused by Android: ${e.javaClass.simpleName}")
            } finally {
                owner.post {
                    if (session == handle()) {
                        ClipboardNative.finish(session, ticket, success)
                        drain()
                    }
                }
            }
        }
    }
}

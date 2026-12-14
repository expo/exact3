package exact.android

import android.app.Activity

@Suppress("UNUSED_PARAMETER")
internal class ExactClipboardWriter(activity: Activity, owner: OwnerGate, handle: () -> Long, app: () -> Long) {
    companion object { const val selected = false }
    fun setResumed(resumed: Boolean) {}
    fun drain() {}
}

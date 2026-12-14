package exact.android

@Suppress("UNUSED_PARAMETER")
internal class ExactClipboardWriter(activity: ExactActivity, owner: OwnerGate, handle: () -> Long, app: () -> Long) {
    companion object { const val selected = false }
    fun setResumed(resumed: Boolean) {}
    fun drain() {}
}

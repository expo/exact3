package exact.android

/**
 * Zero-cost deadline wake stub compiled into Android APKs whose plan never wakes (`P9`).
 * Carries zero `Handler`, scratch buffers, JNI calls, or pause/resume owner posts.
 */
internal class DeadlineWake(
    @Suppress("UNUSED_PARAMETER") owner: OwnerGate,
    @Suppress("UNUSED_PARAMETER") handleProvider: () -> Long,
    @Suppress("UNUSED_PARAMETER") elapsedMs: () -> Long,
    @Suppress("UNUSED_PARAMETER") onDrained: () -> Unit,
) {
    fun syncOnOwner(@Suppress("UNUSED_PARAMETER") handle: Long) {}
    fun onPause() {}
    fun onResume() {}
    fun onDestroy() {}
}

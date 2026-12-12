package exact.android

import android.app.Activity

/**
 * Zero-cost external `href` stub compiled into Android APKs with no external `href` bindings
 * (`P9`). Replaced by `links/ExactExternalLink.kt` when `--has-hrefs` is `1`.
 */
internal class ExactExternalLink {
    fun dispatchPress(
        @Suppress("UNUSED_PARAMETER") activity: Activity,
        @Suppress("UNUSED_PARAMETER") appHandle: Long,
        handle: Long,
        rev: Long,
        nodeId: Int,
        gen: Int,
        nowMs: Long,
    ) {
        Native.press(handle, rev, nodeId, gen, nowMs)
    }
}

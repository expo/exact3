package exact.android

import android.content.res.AssetManager

/**
 * Zero-cost session boot helper compiled into Android APKs with no `app.ibc` (`P9`).
 * Replaced by `ibex/ExactIbexBoot.kt` when `assets/app.ibc` is packaged (`--features ibex-carrier`).
 */
internal object ExactIbexBoot {
    fun createSessionHandle(
        @Suppress("UNUSED_PARAMETER") assets: AssetManager,
        sharedApp: Long,
        sidArg: Long,
        primaryArg: Boolean,
        rootedArg: Boolean,
        initialUrl: String,
        savedNav: ByteArray?,
        plan: ByteArray,
        keptBytes: ByteArray?,
        initW: Float,
        initH: Float,
        bootTop: Float,
        bootRight: Float,
        bootBottom: Float,
        bootLeft: Float,
        measurer: TextMeasurer,
        waker: AuthFenceWaker,
    ): Long {
        val created = if (sharedApp != 0L) {
            try {
                Native.createInApp(
                    sharedApp, sidArg, primaryArg, rootedArg, initialUrl,
                    savedNav, keptBytes,
                    initW, initH, 16f, bootTop, bootRight, bootBottom, bootLeft,
                    measurer, waker,
                )
            } catch (_: UnsatisfiedLinkError) {
                0L
            }
        } else {
            0L
        }
        if (created != 0L) return created
        if (keptBytes != null) {
            return try {
                Native.createWithKept(
                    plan, keptBytes,
                    initW, initH, 16f, bootTop, bootRight, bootBottom, bootLeft,
                    measurer,
                )
            } catch (_: UnsatisfiedLinkError) {
                Native.create(
                    plan, initW, initH, 16f, bootTop, bootRight, bootBottom, bootLeft, measurer,
                )
            }
        }
        return Native.create(
            plan, initW, initH, 16f, bootTop, bootRight, bootBottom, bootLeft, measurer,
        )
    }
}

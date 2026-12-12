package exact.android

import android.content.res.AssetManager

/**
 * Opt-in JNI bridge for precompiled `app.ibc` session boot (`LLP 1208`). Linked only into APKs
 * packaging `assets/app.ibc` (`--features ibex-carrier`) so non-IBC APKs carry zero IBC JNI
 * symbols in DEX or `libexact_android.so` (`P9`).
 */
internal object IbexNative {
    @JvmStatic external fun createWithKeptAndIbc(
        plan: ByteArray,
        kept: ByteArray?,
        ibc: ByteArray,
        width: Float,
        height: Float,
        font: Float,
        insetTop: Float,
        insetRight: Float,
        insetBottom: Float,
        insetLeft: Float,
        measurer: TextMeasurer,
    ): Long

    @JvmStatic external fun createInAppWithIbc(
        appHandle: Long,
        sessionId: Long,
        isPrimary: Boolean,
        rooted: Boolean,
        initialUrl: String,
        savedNav: ByteArray?,
        kept: ByteArray?,
        ibc: ByteArray,
        width: Float,
        height: Float,
        font: Float,
        insetTop: Float,
        insetRight: Float,
        insetBottom: Float,
        insetLeft: Float,
        measurer: TextMeasurer,
        waker: AuthFenceWaker,
    ): Long
}

/**
 * Fail-closed session boot loader for Android APKs packaging `assets/app.ibc` (`P9`, `P13`).
 */
internal object ExactIbexBoot {
    fun createSessionHandle(
        assets: AssetManager,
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
        val ibcBytes = assets.open("app.ibc").use { it.readBytes() }
        check(ibcBytes.isNotEmpty()) { "assets/app.ibc is empty" }
        if (sharedApp != 0L) {
            return IbexNative.createInAppWithIbc(
                sharedApp, sidArg, primaryArg, rootedArg, initialUrl,
                savedNav, keptBytes, ibcBytes,
                initW, initH, 16f, bootTop, bootRight, bootBottom, bootLeft,
                measurer, waker,
            )
        }
        return IbexNative.createWithKeptAndIbc(
            plan, keptBytes, ibcBytes,
            initW, initH, 16f, bootTop, bootRight, bootBottom, bootLeft,
            measurer,
        )
    }
}

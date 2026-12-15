@file:Suppress("NOTHING_TO_INLINE")

package exact.android

import android.content.Context
import android.widget.FrameLayout

internal const val EXACT_NATIVE_VIEWS_ENABLED: Boolean = false
internal typealias NativeViewHostSlot = Any

/**
 * Zero-class, compile-time-inlined native-view stub compiled into Android APKs that declare no
 * `NativeView` nodes (`LLP 1024`, `P9`). Every entrypoint is `inline`, leaving zero stub classes
 * or references in plain DEX output under both R8 and D8 packaging.
 */
internal inline fun createNativeViewHostSlot(
    @Suppress("UNUSED_PARAMETER") context: Context,
    @Suppress("UNUSED_PARAMETER") packageName: String,
    @Suppress("UNUSED_PARAMETER") rootLayout: FrameLayout,
    @Suppress("UNUSED_PARAMETER") scene: SceneState,
    @Suppress("UNUSED_PARAMETER") canvasView: ExactCanvasView,
    @Suppress("UNUSED_PARAMETER") onNativeEvent: (Long, Int, Int, Int, String) -> Unit,
    @Suppress("UNUSED_PARAMETER") onHardResetSheets: () -> Unit,
): NativeViewHostSlot? = null

internal inline fun NativeViewHostSlot.createSheetNativeViewHostSlot(
    @Suppress("UNUSED_PARAMETER") sheetCard: FrameLayout,
    @Suppress("UNUSED_PARAMETER") sheetCanvas: ExactCanvasView,
): NativeViewHostSlot? = null

internal inline fun NativeViewHostSlot.syncNativeViewHost(@Suppress("UNUSED_PARAMETER") failClosed: Boolean = false) {}

internal inline fun NativeViewHostSlot.resetAllNativeViews() {}

internal inline fun NativeViewHostSlot.onPauseNativeViewHost() {}

internal inline fun NativeViewHostSlot.onResumeNativeViewHost() {}

internal inline fun NativeViewHostSlot.onDestroyNativeViewHost() {}

internal inline fun NativeViewHostSlot.flushPendingNativeViewEvents() {}

internal inline fun NativeViewHostSlot.runNativeViewDecodeFailureReset(reset: () -> Unit) {
    reset()
}

internal inline fun NativeViewHostSlot.publishNativeViewScene(
    @Suppress("UNUSED_PARAMETER") rev: Long,
    @Suppress("UNUSED_PARAMETER") whole: Boolean,
    @Suppress("UNUSED_PARAMETER") onCanvasUpdated: () -> Unit,
    @Suppress("UNUSED_PARAMETER") onSyncDialogs: () -> Unit,
): Throwable? = null

internal inline fun computeUnderlayStackZ(
    @Suppress("UNUSED_PARAMETER") scene: SceneState,
    @Suppress("UNUSED_PARAMETER") rootOverride: Int = 0,
): Map<Int, Float> = emptyMap()

internal inline fun sceneOverflowClear(@Suppress("UNUSED_PARAMETER") scene: SceneState) {}

internal inline fun sceneOverflowOnRemove(
    @Suppress("UNUSED_PARAMETER") scene: SceneState,
    @Suppress("UNUSED_PARAMETER") id: Int,
) {}

internal inline fun sceneOverflowMarkDirtyOnTopology(
    @Suppress("UNUSED_PARAMETER") scene: SceneState,
    @Suppress("UNUSED_PARAMETER") id: Int,
    @Suppress("UNUSED_PARAMETER") parentChanged: Boolean,
    @Suppress("UNUSED_PARAMETER") clipOrScrollChanged: Boolean,
) {}

internal inline fun sceneOverflowBeginDelta(@Suppress("UNUSED_PARAMETER") scene: SceneState) {}

internal inline fun sceneOverflowFinishDelta(
    @Suppress("UNUSED_PARAMETER") scene: SceneState,
    @Suppress("UNUSED_PARAMETER") childTouched: ArrayList<Int>?,
    @Suppress("UNUSED_PARAMETER") parentTouched: ArrayList<Int>?,
    @Suppress("UNUSED_PARAMETER") oldEntries: ArrayList<SceneEntry>?,
) {}

internal inline fun sceneOverflowIsAncestor(
    @Suppress("UNUSED_PARAMETER") scene: SceneState,
    @Suppress("UNUSED_PARAMETER") id: Int,
): Boolean = false

internal inline fun hitVirtualAtNativeViews(
    @Suppress("UNUSED_PARAMETER") scene: SceneState,
    @Suppress("UNUSED_PARAMETER") xDp: Float,
    @Suppress("UNUSED_PARAMETER") yDp: Float,
    @Suppress("UNUSED_PARAMETER") viewW: Float,
    @Suppress("UNUSED_PARAMETER") viewH: Float,
    @Suppress("UNUSED_PARAMETER") transformFor: (Int) -> GestureController.TransformState?,
    @Suppress("UNUSED_PARAMETER") hiddenReorderRowId: Int,
    @Suppress("UNUSED_PARAMETER") renderRootOverride: Int,
    @Suppress("UNUSED_PARAMETER") nativeViewsEnabled: Boolean,
    @Suppress("UNUSED_PARAMETER") includeSentinels: Boolean,
): Int = -1

internal typealias CommandTargets = Map<Pair<String, String>, Pair<Any, (String, Map<String, Any?>) -> Unit>>
internal inline fun NativeViewHostSlot.captureCommandTargets(): CommandTargets? = null

internal inline fun NativeViewHostSlot.observeNativeUpdates(
    @Suppress("UNUSED_PARAMETER") retry: (CommandTargets) -> Unit,
    @Suppress("UNUSED_PARAMETER") measure: ((Long) -> Boolean) -> Unit,
) {}

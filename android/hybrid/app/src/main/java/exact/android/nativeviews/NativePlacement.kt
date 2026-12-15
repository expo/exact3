package exact.android

import android.content.Context
import android.graphics.Rect
import android.view.Gravity
import android.view.View
import android.view.ViewTreeObserver
import android.view.accessibility.AccessibilityNodeInfo
import android.widget.Button
import android.widget.FrameLayout
import java.util.IdentityHashMap

// ViewRootImpl draws the focus outline of a real view using its ancestors' layout
// bounds. A canvas clip or a smaller AccessibilityNodeInfo alone leaves the outline
// at full size. Keep the same parent while scrolling so a SurfaceView stays mounted.
internal class NativeViewport(val container: ExactNativeContainer) : FrameLayout(container.context) {
    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        addView(container, LayoutParams(1, 1))
    }

    fun place(x: Int, y: Int, width: Int, height: Int, clip: Rect?) {
        val dx = clip?.left ?: 0
        val dy = clip?.top ?: 0
        placeInParent(x + dx, y + dy, clip?.width() ?: width, clip?.height() ?: height)
        container.placeInParent(-dx, -dy, width, height)
    }

    private fun View.placeInParent(x: Int, y: Int, width: Int, height: Int) {
        val params = layoutParams as LayoutParams
        val origin = Gravity.LEFT or Gravity.TOP
        if (params.gravity == origin && params.leftMargin == x && params.topMargin == y &&
            params.width == width && params.height == height
        ) return
        params.gravity = origin
        params.leftMargin = x
        params.topMargin = y
        params.width = width
        params.height = height
        layoutParams = params
    }
}

internal class NativeBinding(
    val nodeId: Int,
    val container: ExactNativeContainer,
    var generation: Int,
) {
    val viewport = NativeViewport(container)
    var commandId: String? = null
        private set
    var commandToken: Any? = null
    var tag: String = ""
    var lastPropsJson: String = ""
    var instance: ExactNativeInstance? = null
    var mountedView: View? = null
    var nonce: Long = 0L
    var leftPx: Int = Int.MIN_VALUE
    var topPx: Int = Int.MIN_VALUE
    var widthPx: Int = -1
    var heightPx: Int = -1
    var rTLPx: Float = -1f
    var rTRPx: Float = -1f
    var rBRPx: Float = -1f
    var rBLPx: Float = -1f
    var alpha: Float = 1f
    var scale: Float = 1f
    var rotation: Float = 0f
    var clipRect: Rect? = null
    var clipQuadPx: FloatArray? = null
    var contentDesc: String = ""
    var testId: String = ""
    var isInert: Boolean = false
    var isDisabled: Boolean = false
    var isPointerNone: Boolean = false
    var isAxHidden: Boolean = false
    var isHidden: Boolean = false
    var prevChildDelegate: View.AccessibilityDelegate? = null
    var installedChildDelegate: View.AccessibilityDelegate? = null
    var installedProxyDelegate: View.AccessibilityDelegate? = null
    var disabledDescendantDelegates: IdentityHashMap<View, Pair<View.AccessibilityDelegate?, View.AccessibilityDelegate>>? = null
    var disabledBypassEnabled: IdentityHashMap<View, Boolean>? = null
    var hasBypassedProvider: Boolean = false
    var disabledProxyActive: Boolean = false
    var savedChildImportantForAx: Int? = null
    var disabledLayoutListener: ViewTreeObserver.OnGlobalLayoutListener? = null
    var canvasPunchExclusions: List<NativeViewProjection.BackdropLayer> = emptyList()

    fun bindCommand(id: String?, fresh: Boolean = false) {
        if (fresh || id != commandId) {
            commandId = id
            commandToken = id?.let { Any() }
        }
    }

    // The platform reports the child's entire box even when a scrolling parent clips it.
    fun clipAccessibility(info: AccessibilityNodeInfo) {
        val clip = clipRect ?: return
        if (scale != 1f || rotation != 0f) return
        val origin = IntArray(2)
        container.getLocationOnScreen(origin)
        val bounds = Rect()
        info.getBoundsInScreen(bounds)
        bounds.set(
            maxOf(bounds.left, origin[0] + clip.left),
            maxOf(bounds.top, origin[1] + clip.top),
            minOf(bounds.right, origin[0] + clip.right),
            minOf(bounds.bottom, origin[1] + clip.bottom),
        )
        if (bounds.isEmpty) {
            bounds.set(0, 0, 0, 0)
            info.isVisibleToUser = false
        }
        info.setBoundsInScreen(bounds)
    }
}

/** A separate opaque Android surface can translate and receive rectangular clipping. */
internal fun NativeViewProjection.supportsSeparateSurface() =
    alpha == 1f && scale == 1f && rotationDeg == 0f && localClipQuadDp == null

internal class FailedPresentation(
    context: Context,
    events: ExactNativeEvents,
    retry: () -> Unit,
) : ExactNativeInstance(events) {
    override val view = Button(context).apply {
        text = "View unavailable. Retry"
        setOnClickListener { retry() }
    }

    init {
        events.message("""{"exact:event":"presentationFailed","args":["unsupportedPlacement"]}""")
    }

    override fun setProps(props: Map<String, String>) {}
    override fun destroy() {
        view.setOnClickListener(null)
    }
}

internal object NativeMeasurement {
    @JvmStatic external fun report(
        handle: Long, revision: Long, node: Int, generation: Int, width: Float, height: Float,
    ): Boolean
}

internal fun NativeViewHostSlot.observeNativeUpdates(
    retry: (CommandTargets) -> Unit,
    measure: ((Long) -> Boolean) -> Unit,
) {
    shared.onRetry = retry
    shared.onIntrinsicSize = { rev, node, gen, width, height ->
        measure { handle -> NativeMeasurement.report(handle, rev, node, gen, width, height) }
    }
}

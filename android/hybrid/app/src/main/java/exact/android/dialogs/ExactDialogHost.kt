package exact.android

import android.app.Activity
import android.app.AlertDialog
import android.app.Dialog
import android.content.DialogInterface
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.view.Gravity
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.Window
import android.view.WindowInsets
import android.view.WindowManager
import android.widget.ArrayAdapter
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.TextView
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import exact.android.images.ImageStore
import java.nio.ByteBuffer
import java.nio.charset.StandardCharsets
import kotlin.math.ceil
import kotlin.math.roundToInt

/**
 * Opt-in JNI bridge for native dialog actions and dismissals. Linked only into APKs with
 * `--has-dialogs == 1` (`--cfg exact_dialogs`) so dialog-free APKs carry zero dialog JNI symbols
 * in DEX (`P9`).
 */
internal object DialogNative {
    @JvmStatic external fun activateDialogAction(
        handle: Long,
        revision: Long,
        actionNode: Int,
        generation: Int,
        nowMs: Long,
    ): Boolean

    @JvmStatic external fun dismissDialog(
        handle: Long,
        dialogNode: Int,
        generation: Int,
        lightDismiss: Boolean,
        nowMs: Long,
    ): Boolean
}

/**
 * Session-owned native Android modal `<dialog>` / `role="alertdialog"` presenter (`P9`, `P12`).
 *
 * Linked only into APKs whose plan declares `<dialog>`, `alertdialog`, `commandfor`, `popover`,
 * or imperative `showModal`/`close` (`--has-dialogs == 1`). Presents:
 * - `kind == 0` (alert) and `kind == 2` (action sheet): native Android [AlertDialog] using button
 *   slots when actions fit cleanly (`<= 2` regular + optional cancel), or a custom message +
 *   enabled-aware `ListView` body whenever actions exceed button slots so message text and every
 *   action render together. Prompt alerts containing an `<input>` attach a scoped [ExactFieldHost].
 * - `kind == 1` (custom `<dialog>` sheet) and `kind == 3` (popover): native Android [Dialog]
 *   hosting a dedicated [ExactCanvasView] (`renderRootOverride = dialog.node`) and scoped
 *   [ExactFieldHost] so editable inputs, scrolling, gestures, images, and accessibility work
 *   inside the modal window while the underlying page stays hidden behind the modal backdrop.
 */
internal class ExactDialogHost(
    private val activity: Activity,
    private val scene: SceneState,
    private val measurer: TextMeasurer,
    private val images: ImageStore,
    private val owner: OwnerGate,
    private val handleProvider: () -> Long,
    private val nowMsProvider: () -> Long,
    private val onDrainOwner: () -> Unit,
    private val onPress: (Long, Int, Int) -> Unit,
    private val onScrollReport: (ExactCanvasView, Int, Float) -> Unit,
    private val onGestureCommit: (ExactCanvasView, Long, Int, Int, Int, String) -> Unit,
    private val onCreateSheetFieldHost: (FrameLayout, ExactCanvasView?) -> ExactFieldHost,
    private val onCreateSheetNativeViewHost: ((FrameLayout, ExactCanvasView) -> ExactNativeViewHost)? = null,
    private val onSheetLocalScroll: () -> Unit,
) {
    internal data class AlertActionSpec(
        val node: Int,
        val generation: Int,
        val style: Int,
        val enabled: Boolean,
        val title: String,
        val testId: String,
    )

    internal data class DialogSpec(
        val node: Int,
        val generation: Int,
        val kind: Int,
        val commanded: Boolean,
        val closedby: Int,
        val open: Boolean,
        val title: String,
        val message: String,
        val actions: List<AlertActionSpec>,
    )

    private class PresentedDialog(
        val dialog: Dialog,
        val isAlert: Boolean,
        var spec: DialogSpec,
        val hasPromptField: Boolean = false,
        val sheetCanvas: ExactCanvasView? = null,
        val sheetCard: FrameLayout? = null,
        val sheetBackdrop: FrameLayout? = null,
        val sheetFieldHost: ExactFieldHost? = null,
        val sheetNativeViewHost: ExactNativeViewHost? = null,
        val promptFieldFrame: FrameLayout? = null,
        val alertMessageView: TextView? = null,
        val alertAdapter: AlertActionAdapter? = null,
        var backCallback: OnBackInvokedCallback? = null,
        var programmaticDismiss: Boolean = false,
        var lastCardW: Int = -1,
        var lastCardH: Int = -1,
        var lastCardGravity: Int = 0,
        var lastSurfaceBg: Int = Int.MIN_VALUE,
        var lastTopRadius: Float = -1f,
        var lastBottomRadius: Float = -1f,
    )

    private class AlertActionAdapter(
        activity: Activity,
        private val packageName: String,
        private val onChoose: (AlertActionSpec) -> Unit,
    ) : ArrayAdapter<AlertActionSpec>(activity, android.R.layout.simple_list_item_1, ArrayList()) {
        private var current: List<AlertActionSpec> = emptyList()
        private var defaultTextColors: ColorStateList? = null

        fun replaceAll(actions: List<AlertActionSpec>) {
            current = actions
            clear()
            addAll(actions)
            notifyDataSetChanged()
        }

        override fun areAllItemsEnabled(): Boolean = false

        override fun isEnabled(position: Int): Boolean = current.getOrNull(position)?.enabled == true

        override fun getView(position: Int, convertView: View?, parent: ViewGroup): View {
            val view = super.getView(position, convertView, parent) as TextView
            if (defaultTextColors == null) {
                defaultTextColors = view.textColors
            }
            val act = current.getOrNull(position)
            if (act != null) {
                view.text = act.title
                view.isEnabled = act.enabled
                view.alpha = if (act.enabled) 1f else 0.38f
                if (act.style == 2) {
                    view.setTextColor(destructiveButtonColorStateList())
                } else {
                    defaultTextColors?.let { view.setTextColor(it) }
                }
                if (act.testId.isNotEmpty()) {
                    val tid = act.testId
                    view.accessibilityDelegate = object : View.AccessibilityDelegate() {
                        override fun onInitializeAccessibilityNodeInfo(
                            host: View,
                            info: android.view.accessibility.AccessibilityNodeInfo,
                        ) {
                            super.onInitializeAccessibilityNodeInfo(host, info)
                            info.viewIdResourceName = "$packageName:id/$tid"
                        }
                    }
                } else {
                    view.accessibilityDelegate = null
                }
                view.setOnClickListener {
                    if (act.enabled) onChoose(act)
                }
            }
            return view
        }
    }

    private val specs = HashMap<Int, DialogSpec>(4)
    private val openOrder = ArrayList<Int>(4)
    private val presented = HashMap<Int, PresentedDialog>(4)
    private var lastDarkMode: Boolean = false

    fun clear() {
        specs.clear()
        openOrder.clear()
    }

    /** Dismiss presented sheets and destroy their native views on publication refusal so recovery starts clean. */
    fun resetNativeViews() {
        for (id in presented.keys.toList()) {
            dismissProgrammatically(id)
        }
    }

    fun isDialogOpen(nodeId: Int): Boolean = specs[nodeId]?.open == true

    fun invalidateCanvases() {
        for (held in presented.values) {
            held.sheetCanvas?.invalidate()
        }
    }

    fun onDarkModeChanged(darkMode: Boolean) {
        for (held in presented.values) {
            held.sheetCanvas?.let { cv ->
                cv.isDarkMode = darkMode
                cv.invalidate()
            }
        }
    }

    private fun dispatchActivateAlertAction(rev: Long, node: Int, gen: Int) {
        owner.execute {
            val h = handleProvider()
            if (h != 0L) {
                DialogNative.activateDialogAction(h, rev, node, gen, nowMsProvider())
                onDrainOwner()
            }
        }
    }

    private fun dispatchDismissDialog(dialogNode: Int, gen: Int, light: Boolean) {
        owner.execute {
            val h = handleProvider()
            if (h != 0L) {
                DialogNative.dismissDialog(h, dialogNode, gen, light, nowMsProvider())
                onDrainOwner()
            }
        }
    }

    /** Parse optional trailing `EXDG` dialog block emitted by `android/hybrid/src/dialogs.rs`. */
    fun applyTail(buf: ByteBuffer) {
        val decoded = decodeTail(buf) ?: return
        specs.clear()
        openOrder.clear()
        for (row in decoded.first) {
            specs[row.node] = row
        }
        openOrder.addAll(decoded.second)
    }

    fun sync(darkMode: Boolean) {
        val themeChanged = darkMode != lastDarkMode
        lastDarkMode = darkMode
        if (activity.isFinishing || activity.isDestroyed) {
            dismissAll()
            return
        }
        val desiredOrder = ArrayList<Int>(openOrder.size)
        for (id in openOrder) {
            if (specs[id]?.open == true) desiredOrder.add(id)
        }
        val desiredSet = desiredOrder.toHashSet()

        for (id in ArrayList(presented.keys)) {
            if (!desiredSet.contains(id)) {
                dismissProgrammatically(id)
            }
        }

        // Preserve modal stack z-order: if any dialog at index `k` needs recreation (generation,
        // kind, theme, prompt-field presence, or alert shape changed), dismiss `k` and every dialog
        // above `k` so re-showing in `desiredOrder` restores exact bottom-to-top stacking.
        var rebuildFrom = desiredOrder.size
        for (i in desiredOrder.indices) {
            val id = desiredOrder[i]
            val spec = specs[id] ?: continue
            val held = presented[id]
            if (held == null) {
                rebuildFrom = minOf(rebuildFrom, i)
                break
            }
            val promptField = isNativeAlert(spec.kind) && hasEditableDescendant(spec.node)
            val keep = held.dialog.isShowing &&
                held.spec.generation == spec.generation &&
                held.isAlert == isNativeAlert(spec.kind) &&
                (!held.isAlert || (!themeChanged && held.hasPromptField == promptField && sameAlertShape(held.spec, spec)))
            if (!keep) {
                rebuildFrom = minOf(rebuildFrom, i)
                break
            }
        }
        if (rebuildFrom < desiredOrder.size) {
            for (i in desiredOrder.size - 1 downTo rebuildFrom) {
                dismissProgrammatically(desiredOrder[i])
            }
        }

        for (id in desiredOrder) {
            val spec = specs[id] ?: continue
            val held = presented[id]
            if (held == null) {
                present(spec, darkMode)
            } else {
                held.spec = spec
                if (held.isAlert) {
                    updateAlert(held, spec, darkMode)
                } else {
                    updateSheet(held, spec, darkMode)
                }
            }
        }
    }

    fun onDestroy() {
        dismissAll()
    }

    private fun isNativeAlert(kind: Int): Boolean = kind == 0 || kind == 2

    private fun hasEditableDescendant(dialogNodeId: Int): Boolean {
        if (scene.editableIds.isEmpty()) return false
        for (eid in scene.editableIds) {
            var cur = eid
            var depth = 0
            while (cur != 0 && depth < MAX_SCENE_DEPTH) {
                if (cur == dialogNodeId) return true
                val node = scene.nodes[cur] ?: break
                if (cur != eid && node.isDialogRoot) break
                cur = node.parentId
                depth++
            }
        }
        return false
    }

    private fun alertUsesList(spec: DialogSpec): Boolean {
        var cancelCount = 0
        var regularCount = 0
        for (act in spec.actions) {
            if (act.style == 1 && cancelCount == 0) cancelCount++ else regularCount++
        }
        return regularCount > 2 || (spec.kind == 2 && spec.actions.size > 3)
    }

    private fun sameAlertShape(a: DialogSpec, b: DialogSpec): Boolean {
        if (a.kind != b.kind || a.closedby != b.closedby) return false
        if (a.title.isNotEmpty() != b.title.isNotEmpty()) return false
        if (a.message.isNotEmpty() != b.message.isNotEmpty()) return false
        val aList = alertUsesList(a)
        val bList = alertUsesList(b)
        if (aList != bList) return false
        if (aList) return true
        if (a.actions.size != b.actions.size) return false
        for (i in a.actions.indices) {
            val x = a.actions[i]
            val y = b.actions[i]
            if (x.node != y.node || x.generation != y.generation || x.style != y.style ||
                x.title != y.title || x.testId != y.testId
            ) {
                return false
            }
        }
        return true
    }

    private fun present(spec: DialogSpec, darkMode: Boolean) {
        if (isNativeAlert(spec.kind)) {
            presentAlert(spec, darkMode)
        } else {
            presentSheet(spec, darkMode)
        }
    }

    private fun attachBackAndShowListeners(dialog: Dialog, record: PresentedDialog) {
        dialog.setOnKeyListener { _, keyCode, event ->
            if (keyCode == KeyEvent.KEYCODE_BACK) {
                if (event.action == KeyEvent.ACTION_UP &&
                    !event.isCanceled &&
                    event.repeatCount == 0 &&
                    presented[record.spec.node] === record
                ) {
                    if (record.spec.closedby != 0) {
                        dispatchDismissDialog(record.spec.node, record.spec.generation, true)
                    }
                }
                true
            } else {
                false
            }
        }
        // Register API 33+ OnBackInvokedCallback inside OnShowListener (after Dialog.onStart) so
        // it sits LIFO-top over Android's default dialog back callback.
        dialog.setOnShowListener {
            if (Build.VERSION.SDK_INT >= 33 && presented[record.spec.node] === record) {
                detachBackHandler(record)
                val cb = OnBackInvokedCallback {
                    if (presented[record.spec.node] === record && record.spec.closedby != 0) {
                        dispatchDismissDialog(record.spec.node, record.spec.generation, true)
                    }
                }
                record.backCallback = cb
                try {
                    dialog.onBackInvokedDispatcher.registerOnBackInvokedCallback(
                        OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                        cb,
                    )
                } catch (_: Throwable) {
                }
            }
        }
    }

    private fun detachBackHandler(record: PresentedDialog) {
        if (Build.VERSION.SDK_INT >= 33) {
            record.backCallback?.let { cb ->
                record.backCallback = null
                try {
                    record.dialog.onBackInvokedDispatcher.unregisterOnBackInvokedCallback(cb)
                } catch (_: Throwable) {
                }
            }
        }
    }

    /**
     * Intercept outside taps on an [AlertDialog] BEFORE Android auto-dismisses it so `closedby`
     * and `cancel` + `preventDefault()` negotiate cleanly without closing and re-opening the window.
     */
    private fun installOutsideTouchInterceptor(dialog: AlertDialog, record: PresentedDialog) {
        val win = dialog.window ?: return
        val baseCallback = win.callback ?: return
        win.callback = object : Window.Callback by baseCallback {
            override fun dispatchTouchEvent(event: MotionEvent?): Boolean {
                if (event != null && event.actionMasked == MotionEvent.ACTION_DOWN &&
                    presented[record.spec.node] === record &&
                    record.spec.closedby == 2
                ) {
                    val decor = win.decorView
                    val x = event.x
                    val y = event.y
                    if (x < 0f || y < 0f || x > decor.width || y > decor.height) {
                        dispatchDismissDialog(record.spec.node, record.spec.generation, true)
                        return true
                    }
                }
                return baseCallback.dispatchTouchEvent(event)
            }
        }
    }

    private fun presentAlert(spec: DialogSpec, darkMode: Boolean) {
        val density = activity.resources.displayMetrics.density
        val theme = if (darkMode) {
            android.R.style.Theme_DeviceDefault_Dialog_Alert
        } else {
            android.R.style.Theme_DeviceDefault_Light_Dialog_Alert
        }
        val builder = AlertDialog.Builder(activity, theme)
        if (spec.title.isNotEmpty()) builder.setTitle(spec.title)
        // We intercept Back and outside-touch ourselves so `cancel` + `preventDefault()` never
        // auto-dismisses the Android dialog before Rust decides.
        builder.setCancelable(false)

        val useList = alertUsesList(spec)
        val hasPromptField = hasEditableDescendant(spec.node)
        var messageView: TextView? = null
        var adapter: AlertActionAdapter? = null
        var promptFieldFrame: FrameLayout? = null
        var promptFields: ExactFieldHost? = null
        lateinit var recordRef: PresentedDialog

        if (useList || hasPromptField) {
            val container = LinearLayout(activity).apply {
                orientation = LinearLayout.VERTICAL
                val padH = (20 * density).roundToInt()
                val padTop = (8 * density).roundToInt()
                setPadding(padH, padTop, padH, padTop)
            }
            if (spec.message.isNotEmpty()) {
                val tv = TextView(activity).apply {
                    text = spec.message
                    textSize = 15f
                    setPadding(0, 0, 0, (12 * density).roundToInt())
                }
                messageView = tv
                container.addView(
                    tv,
                    LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT,
                        ViewGroup.LayoutParams.WRAP_CONTENT,
                    ),
                )
            }
            if (hasPromptField) {
                val fieldFrame = FrameLayout(activity)
                val fh = onCreateSheetFieldHost(fieldFrame, null)
                promptFieldFrame = fieldFrame
                promptFields = fh
                val hPx = ceil(fh.promptStackHeightDp(spec.node) * density)
                    .toInt()
                    .coerceIn((48 * density).roundToInt(), (240 * density).roundToInt())
                container.addView(
                    fieldFrame,
                    LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, hPx),
                )
            }
            if (useList) {
                adapter = AlertActionAdapter(activity, activity.packageName) { act ->
                    if (presented[spec.node] === recordRef) {
                        dispatchActivateAlertAction(scene.revision, act.node, act.generation)
                    }
                }
                adapter.replaceAll(spec.actions)
                val listView = ListView(activity).apply {
                    this.adapter = adapter
                }
                container.addView(
                    listView,
                    LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT,
                        ViewGroup.LayoutParams.WRAP_CONTENT,
                    ),
                )
            }
            builder.setView(container)
        } else if (spec.message.isNotEmpty()) {
            builder.setMessage(spec.message)
        }

        if (!useList) {
            var cancelAction: AlertActionSpec? = null
            val regular = ArrayList<AlertActionSpec>(spec.actions.size)
            for (act in spec.actions) {
                if (act.style == 1 && cancelAction == null) cancelAction = act else regular.add(act)
            }
            // Pass null listeners to AlertDialog.Builder and bind non-dismissing click listeners
            // on `dialog.getButton(which)` after `show()` so Rust controls alert dismissal and a
            // stale/refused activation never closes the dialog or wipes prompt input.
            if (cancelAction != null) {
                builder.setNegativeButton(cancelAction.title, null)
            }
            regular.getOrNull(0)?.let { act ->
                builder.setPositiveButton(act.title, null)
            }
            regular.getOrNull(1)?.let { act ->
                builder.setNeutralButton(act.title, null)
            }
        }

        val dialog = builder.create()
        dialog.setCanceledOnTouchOutside(false)
        recordRef = PresentedDialog(
            dialog = dialog,
            isAlert = true,
            spec = spec,
            hasPromptField = hasPromptField,
            sheetFieldHost = promptFields,
            promptFieldFrame = promptFieldFrame,
            alertMessageView = messageView,
            alertAdapter = adapter,
        )
        installAlertListeners(dialog, recordRef)
        presented[spec.node] = recordRef
        dialog.show()
        installOutsideTouchInterceptor(dialog, recordRef)
        updateAlert(recordRef, spec, darkMode)
    }

    private fun installAlertListeners(dialog: AlertDialog, record: PresentedDialog) {
        attachBackAndShowListeners(dialog, record)
        dialog.setOnCancelListener {
            if (!record.programmaticDismiss && presented[record.spec.node] === record) {
                dispatchDismissDialog(record.spec.node, record.spec.generation, true)
            }
        }
        dialog.setOnDismissListener {
            detachBackHandler(record)
            record.sheetFieldHost?.destroy()
            record.sheetCanvas?.destroyGestures()
            if (presented[record.spec.node] === record) {
                presented.remove(record.spec.node)
            }
        }
    }

    private fun updateAlert(record: PresentedDialog, spec: DialogSpec, darkMode: Boolean) {
        val dialog = record.dialog as AlertDialog
        dialog.setTitle(spec.title)
        if (record.alertMessageView != null) {
            record.alertMessageView.text = spec.message
            record.alertMessageView.visibility = if (spec.message.isNotEmpty()) View.VISIBLE else View.GONE
        } else if (spec.message.isNotEmpty()) {
            dialog.setMessage(spec.message)
        }
        record.sheetFieldHost?.let { fh ->
            fh.syncPromptDialogFields(spec.node, darkMode)
            record.promptFieldFrame?.let { frame ->
                val density = activity.resources.displayMetrics.density
                val hPx = ceil(fh.promptStackHeightDp(spec.node) * density)
                    .toInt()
                    .coerceIn((48 * density).roundToInt(), (240 * density).roundToInt())
                val lp = frame.layoutParams
                if (lp != null && lp.height != hPx) {
                    lp.height = hPx
                    frame.layoutParams = lp
                }
            }
        }
        if (record.alertAdapter != null) {
            record.alertAdapter.replaceAll(spec.actions)
            return
        }
        var cancelAction: AlertActionSpec? = null
        val regular = ArrayList<AlertActionSpec>(spec.actions.size)
        for (act in spec.actions) {
            if (act.style == 1 && cancelAction == null) cancelAction = act else regular.add(act)
        }
        bindAlertButton(dialog, record, DialogInterface.BUTTON_NEGATIVE, cancelAction)
        bindAlertButton(dialog, record, DialogInterface.BUTTON_POSITIVE, regular.getOrNull(0))
        bindAlertButton(dialog, record, DialogInterface.BUTTON_NEUTRAL, regular.getOrNull(1))
    }

    private fun bindAlertButton(
        dialog: AlertDialog,
        record: PresentedDialog,
        which: Int,
        spec: AlertActionSpec?,
    ) {
        val btn = dialog.getButton(which) ?: return
        if (spec == null) return
        btn.isEnabled = spec.enabled
        btn.alpha = if (spec.enabled) 1f else 0.38f
        if (spec.style == 2) {
            btn.setTextColor(destructiveButtonColorStateList())
        }
        btn.setOnClickListener {
            if (spec.enabled && presented[record.spec.node] === record) {
                dispatchActivateAlertAction(scene.revision, spec.node, spec.generation)
            }
        }
        if (spec.testId.isNotEmpty()) {
            val tid = spec.testId
            btn.accessibilityDelegate = object : View.AccessibilityDelegate() {
                override fun onInitializeAccessibilityNodeInfo(
                    host: View,
                    info: android.view.accessibility.AccessibilityNodeInfo,
                ) {
                    super.onInitializeAccessibilityNodeInfo(host, info)
                    info.viewIdResourceName = "${activity.packageName}:id/$tid"
                }
            }
        } else {
            btn.accessibilityDelegate = null
        }
    }

    private fun presentSheet(spec: DialogSpec, darkMode: Boolean) {
        val density = activity.resources.displayMetrics.density
        val dialog = Dialog(activity)
        dialog.requestWindowFeature(Window.FEATURE_NO_TITLE)
        dialog.setCancelable(false)
        dialog.setCanceledOnTouchOutside(false)

        val card = FrameLayout(activity)
        card.clipToOutline = true
        lateinit var sheetCanvas: ExactCanvasView
        lateinit var sheetFields: ExactFieldHost
        var sheetNativeViews: ExactNativeViewHost? = null
        sheetCanvas = ExactCanvasView(
            context = activity,
            scene = scene,
            measurer = measurer,
            images = images,
            onPress = onPress,
            onScrollReport = { nodeId, offsetY -> onScrollReport(sheetCanvas, nodeId, offsetY) },
            onGestureCommit = { rev, node, gen, wireKind, payload ->
                onGestureCommit(sheetCanvas, rev, node, gen, wireKind, payload)
            },
            onLocalScroll = {
                sheetFields.sync(lastDarkMode)
                sheetNativeViews?.sync()
                onSheetLocalScroll()
            },
        ).apply {
            isDarkMode = darkMode
            renderRootOverride = spec.node
        }
        sheetFields = onCreateSheetFieldHost(card, sheetCanvas)
        sheetNativeViews = onCreateSheetNativeViewHost?.invoke(card, sheetCanvas)
        if (sheetNativeViews != null) {
            sheetCanvas.setNativeViewTransformListener { sheetNativeViews.sync() }
        }

        val backdrop = FrameLayout(activity).apply {
            setBackgroundColor(Color.TRANSPARENT)
        }
        val record = PresentedDialog(
            dialog = dialog,
            isAlert = false,
            spec = spec,
            sheetCanvas = sheetCanvas,
            sheetCard = card,
            sheetBackdrop = backdrop,
            sheetFieldHost = sheetFields,
            sheetNativeViewHost = sheetNativeViews,
        )
        backdrop.setOnApplyWindowInsetsListener { v, insets ->
            if (Build.VERSION.SDK_INT >= 30) {
                val sys = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.ime())
                v.setPadding(sys.left, sys.top, sys.right, sys.bottom)
            } else {
                @Suppress("DEPRECATION")
                v.setPadding(
                    insets.systemWindowInsetLeft,
                    insets.systemWindowInsetTop,
                    insets.systemWindowInsetRight,
                    insets.systemWindowInsetBottom,
                )
            }
            if (presented[record.spec.node] === record) {
                updateSheet(record, record.spec, lastDarkMode, density, failClosed = false)
            }
            insets
        }
        card.isClickable = true
        card.addView(
            sheetCanvas,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            ),
        )
        backdrop.addView(card)
        dialog.setContentView(
            backdrop,
            ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            ),
        )
        dialog.window?.let { win ->
            win.setBackgroundDrawable(ColorDrawable(Color.TRANSPARENT))
            win.setLayout(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
            win.addFlags(WindowManager.LayoutParams.FLAG_DIM_BEHIND)
            win.setDimAmount(0.45f)
            if (Build.VERSION.SDK_INT >= 30) {
                @Suppress("DEPRECATION")
                win.setDecorFitsSystemWindows(false)
            } else {
                @Suppress("DEPRECATION")
                win.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
            }
        }
        backdrop.setOnClickListener {
            if (presented[record.spec.node] === record && record.spec.closedby == 2) {
                dispatchDismissDialog(record.spec.node, record.spec.generation, true)
            }
        }
        attachBackAndShowListeners(dialog, record)
        dialog.setOnCancelListener {
            if (!record.programmaticDismiss && presented[record.spec.node] === record) {
                dispatchDismissDialog(record.spec.node, record.spec.generation, true)
            }
        }
        dialog.setOnDismissListener {
            detachBackHandler(record)
            sheetNativeViews?.onDestroy()
            sheetFields.destroy()
            sheetCanvas.destroyGestures()
            if (presented[record.spec.node] === record) {
                presented.remove(record.spec.node)
            }
        }
        try {
            updateSheet(record, spec, darkMode, density)
            dialog.show()
            presented[spec.node] = record
        } catch (t: Throwable) {
            presented.remove(spec.node)
            detachBackHandler(record)
            sheetNativeViews?.onDestroy()
            sheetFields.destroy()
            sheetCanvas.destroyGestures()
            try {
                if (dialog.isShowing) dialog.dismiss()
            } catch (_: Throwable) {
            }
            throw t
        }
    }

    private fun updateSheet(
        record: PresentedDialog,
        spec: DialogSpec,
        darkMode: Boolean,
        density: Float = activity.resources.displayMetrics.density,
        failClosed: Boolean = true,
    ) {
        val backdrop = record.sheetBackdrop
        backdrop?.isClickable = spec.closedby == 2
        val node = scene.nodes[spec.node]
        val card = record.sheetCard
        if (card != null && node != null) {
            val dm = activity.resources.displayMetrics
            val availW = if (backdrop != null && backdrop.width > 0) {
                (backdrop.width - backdrop.paddingLeft - backdrop.paddingRight).coerceAtLeast(1)
            } else {
                dm.widthPixels
            }
            val availH = if (backdrop != null && backdrop.height > 0) {
                (backdrop.height - backdrop.paddingTop - backdrop.paddingBottom).coerceAtLeast(1)
            } else {
                dm.heightPixels
            }
            val wPx = if (node.width > 0f) ceil(node.width * density).toInt().coerceIn(1, availW) else availW
            val hPx = if (node.height > 0f) ceil(node.height * density).toInt().coerceIn(1, availH) else (availH * 0.5f).roundToInt().coerceAtLeast(1)
            val gravity = if (spec.kind == 3) Gravity.CENTER else (Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL)
            if (wPx != record.lastCardW || hPx != record.lastCardH || gravity != record.lastCardGravity) {
                val lp = (card.layoutParams as? FrameLayout.LayoutParams) ?: FrameLayout.LayoutParams(wPx, hPx)
                lp.width = wPx
                lp.height = hPx
                lp.gravity = gravity
                card.layoutParams = lp
                record.lastCardW = wPx
                record.lastCardH = hPx
                record.lastCardGravity = gravity
            }

            val hasOwnBg = (node.bgColor ushr 24) != 0
            val surfaceBg = if (hasOwnBg) Color.TRANSPARENT else if (darkMode) 0xFF1C1B1F.toInt() else 0xFFFFFFFF.toInt()
            val topRadiusPx = if (node.radiusTL > 0f || node.radiusTR > 0f) {
                maxOf(node.radiusTL, node.radiusTR) * density
            } else {
                20f * density
            }
            val bottomRadiusPx = if (spec.kind == 3) topRadiusPx else 0f
            if (surfaceBg != record.lastSurfaceBg || topRadiusPx != record.lastTopRadius || bottomRadiusPx != record.lastBottomRadius) {
                card.background = GradientDrawable().apply {
                    setColor(surfaceBg)
                    cornerRadii = floatArrayOf(
                        topRadiusPx, topRadiusPx,
                        topRadiusPx, topRadiusPx,
                        bottomRadiusPx, bottomRadiusPx,
                        bottomRadiusPx, bottomRadiusPx,
                    )
                }
                record.lastSurfaceBg = surfaceBg
                record.lastTopRadius = topRadiusPx
                record.lastBottomRadius = bottomRadiusPx
            }
        }
        record.sheetCanvas?.let { cv ->
            cv.isDarkMode = darkMode
            cv.renderRootOverride = spec.node
            cv.onSceneUpdated()
        }
        record.sheetFieldHost?.sync(darkMode)
        record.sheetNativeViewHost?.sync(failClosed = failClosed)
    }

    private fun dismissProgrammatically(id: Int) {
        val held = presented.remove(id) ?: return
        held.programmaticDismiss = true
        detachBackHandler(held)
        // Synchronously destroy sheet native views before Dialog.dismiss() posts OnDismissListener,
        // ensuring ExactNativeInstance.destroy() precedes ExactModule.destroy() and sheet recreation.
        held.sheetNativeViewHost?.onDestroy()
        if (held.dialog.isShowing) {
            try {
                held.dialog.dismiss()
            } catch (_: Throwable) {
            }
        } else {
            held.sheetFieldHost?.destroy()
            held.sheetCanvas?.destroyGestures()
        }
    }

    private fun dismissAll() {
        for (id in ArrayList(presented.keys)) {
            dismissProgrammatically(id)
        }
    }

    internal companion object {
        const val DIALOG_TAIL_MAGIC: Int = 0x45584447
        const val DESTRUCTIVE_ENABLED_COLOR: Int = 0xFFD32F2F.toInt()
        const val DESTRUCTIVE_DISABLED_COLOR: Int = 0x61D32F2F

        fun destructiveButtonColorStateList(): ColorStateList = ColorStateList(
            arrayOf(intArrayOf(-android.R.attr.state_enabled), IntArray(0)),
            intArrayOf(DESTRUCTIVE_DISABLED_COLOR, DESTRUCTIVE_ENABLED_COLOR),
        )

        /**
         * Decode an `EXDG` dialog tail from [buf], validating every count against remaining bytes
         * rather than arbitrary hard-coded caps (`P3`). Returns `null` if [buf] does not start with
         * `EXDG`.
         */
        fun decodeTail(buf: ByteBuffer): Pair<List<DialogSpec>, List<Int>>? {
            if (buf.remaining() < 4) return null
            val pos = buf.position()
            val magic = buf.int
            if (magic != DIALOG_TAIL_MAGIC) {
                buf.position(pos)
                return null
            }
            check(buf.remaining() >= 4) { "truncated EXDG dialog tail header" }
            val count = buf.int
            check(count >= 0 && count <= buf.remaining() / 12) { "invalid EXDG dialog count $count" }
            val rows = ArrayList<DialogSpec>(count.coerceAtMost(256))
            for (i in 0 until count) {
                check(buf.remaining() >= 12) { "truncated EXDG dialog row header" }
                val node = buf.int
                val generation = buf.int
                val kind = buf.get().toInt() and 0xFF
                val commanded = buf.get().toInt() != 0
                val closedby = buf.get().toInt() and 0xFF
                val open = buf.get().toInt() != 0
                val title = readUtf8(buf)
                val message = readUtf8(buf)
                check(buf.remaining() >= 4) { "truncated EXDG action count" }
                val actCount = buf.int
                check(actCount >= 0 && actCount <= buf.remaining() / 10) { "invalid EXDG action count $actCount" }
                val actions = ArrayList<AlertActionSpec>(actCount.coerceAtMost(64))
                for (j in 0 until actCount) {
                    check(buf.remaining() >= 10) { "truncated EXDG action header" }
                    val actNode = buf.int
                    val actGen = buf.int
                    val style = buf.get().toInt() and 0xFF
                    val enabled = buf.get().toInt() != 0
                    val actTitle = readUtf8(buf)
                    val actTestId = readUtf8(buf)
                    actions.add(AlertActionSpec(actNode, actGen, style, enabled, actTitle, actTestId))
                }
                rows.add(
                    DialogSpec(
                        node = node,
                        generation = generation,
                        kind = kind,
                        commanded = commanded,
                        closedby = closedby,
                        open = open,
                        title = title,
                        message = message,
                        actions = actions,
                    ),
                )
            }
            check(buf.remaining() >= 4) { "truncated EXDG open stack count" }
            val openCount = buf.int
            check(openCount >= 0 && openCount <= buf.remaining() / 4) { "invalid EXDG open stack count $openCount" }
            val openOrder = ArrayList<Int>(openCount.coerceAtMost(64))
            for (i in 0 until openCount) {
                openOrder.add(buf.int)
            }
            return rows to openOrder
        }

        private fun readUtf8(buf: ByteBuffer): String {
            check(buf.remaining() >= 4) { "truncated EXDG string length" }
            val len = buf.int
            check(len >= 0 && len <= buf.remaining()) { "invalid EXDG string length $len" }
            if (len == 0) return ""
            val raw = ByteArray(len)
            buf.get(raw)
            return String(raw, StandardCharsets.UTF_8)
        }
    }
}

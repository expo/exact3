package exact.android

import android.graphics.Matrix
import android.graphics.Rect
import android.graphics.RectF
import android.os.Bundle
import android.os.SystemClock
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityManager
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityNodeProvider
import kotlin.math.roundToInt

/**
 * The canvas's virtual accessibility tree: one node per element on screen now, outside every
 * inert route and every later opaque sibling, at the bounds the canvas draws it (a clip, a
 * split column and a gesture's translation applied). Accessibility focus, clicks and moves
 * reach only such a node, and each sends its event from that virtual node.
 */
internal class CanvasAccessibility(
    private val view: ExactCanvasView,
    private val scene: SceneState,
    private val gestures: GestureController,
    private val onPress: (Long, Int, Int) -> Unit,
) : AccessibilityNodeProvider() {
    private val density = view.resources.displayMetrics.density
    private val axManager = view.context.getSystemService(AccessibilityManager::class.java)
    private val screenLoc = IntArray(2)
    private val visibleIds = ArrayList<Int>(256)
    private val absRects = HashMap<Int, Rect>(256)
    private val childIds = HashMap<Int, ArrayList<Int>>(256)
    private val reorderTargets = HashMap<Int, ArrayList<Pair<Long, String>>>(16)
    private var lastAxRevision = -1L
    private var axFocusedId: Int = HOST_VIEW_ID

    // Set by every draw (a scroll, a fling, a gesture or a new revision moves what is shown):
    // the next accessibility query rebuilds the tree from what is on screen.
    var stale = true

    private val enabled: Boolean get() = axManager?.isEnabled == true

    // A revision or a local scroll tells a service to read the tree again, at most once per
    // interval: the first at once, the rest of a burst in one trailing event.
    private inner class Coalesced(private val send: () -> Unit) : Runnable {
        private var lastMs = -EVENT_INTERVAL_MS
        private var posted = false

        fun request() {
            if (!enabled || posted) return
            val wait = lastMs + EVENT_INTERVAL_MS - SystemClock.uptimeMillis()
            if (wait <= 0L) {
                run()
            } else {
                posted = true
                view.postDelayed(this, wait)
            }
        }

        override fun run() {
            posted = false
            lastMs = SystemClock.uptimeMillis()
            if (enabled) send()
        }
    }

    private val contentChange = Coalesced {
        view.sendAccessibilityEvent(AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED)
    }
    private var scrolledId = 0
    private val scrollChange = Coalesced {
        val node = scene.nodes[scrolledId]
        if (node != null) {
            sendVirtual(node.id, AccessibilityEvent.TYPE_VIEW_SCROLLED) { event ->
                event.scrollY = (node.scrollY * density).roundToInt()
                event.maxScrollY = (node.maxScrollY * density).roundToInt()
            }
        }
        contentChange.request()
    }

    fun contentChanged() = contentChange.request()

    fun scrolled(node: SceneNode) {
        scrolledId = node.id
        scrollChange.request()
    }

    private fun rebuildVisibleIndex() {
        stale = false
        lastAxRevision = scene.revision
        visibleIds.clear()
        absRects.clear()
        childIds.clear()
        view.getLocationOnScreen(screenLoc)
        val identity = Matrix()
        for (rootId in scene.roots) {
            val root = scene.nodes[rootId] ?: continue
            collectAx(root, identity, 1f, 0, 0, view.width, view.height, HOST_VIEW_ID)
        }
        // A handle's move targets are read when its node is; they last while it is exposed.
        reorderTargets.keys.retainAll(absRects.keys)
        if (axFocusedId != HOST_VIEW_ID && !absRects.containsKey(axFocusedId)) {
            val lost = axFocusedId
            axFocusedId = HOST_VIEW_ID
            sendVirtual(lost, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED)
        }
    }

    private fun refresh() {
        if (stale || lastAxRevision != scene.revision) rebuildVisibleIndex()
    }

    private fun collectAx(
        node: SceneNode,
        parentMatrix: Matrix,
        parentAlpha: Float,
        clipL: Int,
        clipT: Int,
        clipR: Int,
        clipB: Int,
        axParent: Int,
    ) {
        if (node.inert || node.isAxHidden || node.id == gestures.hiddenReorderRowId) return
        val gt = gestures.transformFor(node.id)
        val effAlpha = parentAlpha * node.opacity * (gt?.opacity ?: 1f)
        if (effAlpha <= 0f) return
        val column = scene.columnOf(node.id)
        val h = if (gt != null && !gt.heightOverride.isNaN() && gt.heightOverride > 0f) gt.heightOverride else node.height
        val nodeMatrix = Matrix(parentMatrix)
        nodeMatrix.preTranslate(node.x + (column?.colX ?: 0f) + (gt?.tx ?: 0f), node.y + (gt?.ty ?: 0f))
        if (gt != null) {
            if (gt.rotateDeg != 0f) nodeMatrix.preRotate(gt.rotateDeg, node.width * 0.5f, h * 0.5f)
            if (gt.scale != 1f) nodeMatrix.preScale(gt.scale, gt.scale, node.width * 0.5f, h * 0.5f)
        }
        val box = RectF(0f, 0f, node.width, h)
        nodeMatrix.mapRect(box)
        val l = (box.left * density).roundToInt()
        val t = (box.top * density).roundToInt()
        val r = (box.right * density).roundToInt()
        val b = (box.bottom * density).roundToInt()
        // A split column's entry is drawn clipped to its column, as are its descendants.
        var ownL = clipL
        var ownT = clipT
        var ownR = clipR
        var ownB = clipB
        if (column != null) {
            val colBox = RectF(0f, 0f, column.colW, maxOf(h, view.height / density))
            nodeMatrix.mapRect(colBox)
            ownL = maxOf(ownL, (colBox.left * density).roundToInt())
            ownT = maxOf(ownT, (colBox.top * density).roundToInt())
            ownR = minOf(ownR, (colBox.right * density).roundToInt())
            ownB = minOf(ownB, (colBox.bottom * density).roundToInt())
        }
        if (r <= ownL || b <= ownT || l >= ownR || t >= ownB) return
        // What a clip leaves on screen is the node's bounds; a node with nothing on screen,
        // or covered by a later opaque sibling, is not exposed, though its children may be.
        val vl = maxOf(l, ownL)
        val vt = maxOf(t, ownT)
        val vr = minOf(r, ownR)
        val vb = minOf(b, ownB)

        // An editable node's element is its native EditText, never a second virtual one.
        val expose = vr > vl && vb > vt && !node.isEditable && (
            node.testId.isNotEmpty() ||
                node.isPressable ||
                node.isScrollable ||
                node.isReorderHandle ||
                node.kind == KIND_TEXT ||
                isSemanticRole(node.role)
            ) && !scene.coveredByLaterSibling(
                node.id,
                vl / density,
                vt / density,
                vr / density,
                vb / density,
                gestures::transformFor,
                view.height / density,
            )

        val nextAxParent = if (expose) {
            visibleIds.add(node.id)
            absRects[node.id] = Rect(screenLoc[0] + vl, screenLoc[1] + vt, screenLoc[0] + vr, screenLoc[1] + vb)
            childIds.getOrPut(axParent) { ArrayList() }.add(node.id)
            node.id
        } else {
            axParent
        }

        var nextClipL = ownL
        var nextClipT = ownT
        var nextClipR = ownR
        var nextClipB = ownB
        if (node.isScrollable) {
            nextClipL = maxOf(nextClipL, l)
            nextClipT = maxOf(nextClipT, t)
            nextClipR = minOf(nextClipR, r)
            nextClipB = minOf(nextClipB, b)
        } else if (node.clipEnabled) {
            val clipBox = RectF(node.clipX, node.clipY, node.clipX + node.clipW, node.clipY + node.clipH)
            nodeMatrix.mapRect(clipBox)
            nextClipL = maxOf(nextClipL, (clipBox.left * density).roundToInt())
            nextClipT = maxOf(nextClipT, (clipBox.top * density).roundToInt())
            nextClipR = minOf(nextClipR, (clipBox.right * density).roundToInt())
            nextClipB = minOf(nextClipB, (clipBox.bottom * density).roundToInt())
        }
        val childMatrix = if (node.isScrollable && node.scrollY != 0f) {
            Matrix(nodeMatrix).apply { preTranslate(0f, -node.scrollY) }
        } else {
            nodeMatrix
        }
        for (cid in node.children) {
            val child = scene.nodes[cid] ?: continue
            collectAx(child, childMatrix, effAlpha, nextClipL, nextClipT, nextClipR, nextClipB, nextAxParent)
        }
    }

    private fun classNameOf(node: SceneNode): String = Companion.classNameOf(node)

    override fun createAccessibilityNodeInfo(virtualViewId: Int): AccessibilityNodeInfo? {
        if (virtualViewId == HOST_VIEW_ID) {
            rebuildVisibleIndex()
            @Suppress("DEPRECATION")
            val info = AccessibilityNodeInfo.obtain(view)
            view.onInitializeAccessibilityNodeInfo(info)
            info.packageName = view.context.packageName
            info.className = "android.widget.FrameLayout"
            for (cid in childIds[HOST_VIEW_ID].orEmpty()) info.addChild(view, cid)
            return info
        }
        refresh()
        val node = scene.nodes[virtualViewId] ?: return null
        val rect = absRects[virtualViewId] ?: return null
        @Suppress("DEPRECATION")
        val info = AccessibilityNodeInfo.obtain(view, virtualViewId)
        info.packageName = view.context.packageName
        info.setSource(view, virtualViewId)
        info.setBoundsInScreen(rect)
        info.isVisibleToUser = true
        applyNodeSemantics(info, node)
        val focused = axFocusedId == virtualViewId
        info.isAccessibilityFocused = focused
        info.addAction(
            if (focused) {
                AccessibilityNodeInfo.AccessibilityAction.ACTION_CLEAR_ACCESSIBILITY_FOCUS
            } else {
                AccessibilityNodeInfo.AccessibilityAction.ACTION_ACCESSIBILITY_FOCUS
            },
        )
        if (node.testId.isNotEmpty()) {
            info.viewIdResourceName = "${view.context.packageName}:id/${node.testId}"
        }
        if (node.kind == KIND_TEXT) {
            info.text = node.text
        } else if (node.isPressable || isSemanticRole(node.role)) {
            val sb = StringBuilder()
            scene.descendantText(node, sb)
            if (sb.isNotEmpty()) info.text = sb.toString()
        }
        if (node.label.isNotEmpty()) {
            info.contentDescription = node.label
        } else if (node.testId.isNotEmpty() && info.text.isNullOrEmpty()) {
            info.contentDescription = node.testId
        }
        if (info.isClickable) info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_CLICK)
        if (node.isReorderHandle && !node.reorderHandleDisabled) addReorderActions(info, node)
        for (cid in childIds[virtualViewId].orEmpty()) info.addChild(view, cid)
        return info
    }

    private fun addReorderActions(info: AccessibilityNodeInfo, node: SceneNode) {
        val raw = gestures.reorderAvailableActions(node.id)
        if (raw == null || raw.isEmpty()) return
        val bits = raw[0].toIntOrNull() ?: 0
        if ((bits and 1) != 0) info.addAction(AccessibilityNodeInfo.AccessibilityAction(AX_REORDER_UP, "Move up"))
        if ((bits and 2) != 0) info.addAction(AccessibilityNodeInfo.AccessibilityAction(AX_REORDER_DOWN, "Move down"))
        val targets = ArrayList<Pair<Long, String>>()
        var idx = 1
        while (idx + 1 < raw.size) {
            val lid = raw[idx].toLongOrNull()
            val lidName = raw[idx + 1]
            if (lid != null) {
                val action = AX_REORDER_LIST_BASE + targets.size
                info.addAction(AccessibilityNodeInfo.AccessibilityAction(action, "Move to $lidName"))
                targets.add(lid to lidName)
            }
            idx += 2
        }
        if (targets.isNotEmpty()) reorderTargets[node.id] = targets
    }

    // Focus reaches a node exposed now: on screen, outside every inert route, uncovered.
    private fun exposed(virtualViewId: Int): SceneNode? {
        if (virtualViewId == HOST_VIEW_ID) return null
        refresh()
        if (!absRects.containsKey(virtualViewId)) return null
        val node = scene.nodes[virtualViewId] ?: return null
        return if (node.inert) null else node
    }

    // A click or a move also needs a live control (an enabled pressable, an enabled handle).
    private fun actionable(virtualViewId: Int): SceneNode? =
        exposed(virtualViewId)?.takeIf { !it.isDisabled }

    private fun sendVirtual(id: Int, type: Int, fill: (AccessibilityEvent) -> Unit = {}) {
        if (!enabled) return
        val parent = view.parent ?: return
        val node = scene.nodes[id]
        if (node == null && type != AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED) return
        @Suppress("DEPRECATION")
        val event = AccessibilityEvent.obtain(type)
        event.packageName = view.context.packageName
        event.className = if (node != null) classNameOf(node) else "android.view.View"
        event.setSource(view, id)
        fill(event)
        parent.requestSendAccessibilityEvent(view, event)
    }

    override fun performAction(virtualViewId: Int, action: Int, arguments: Bundle?): Boolean {
        when (action) {
            AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS -> {
                exposed(virtualViewId) ?: return false
                if (axFocusedId == virtualViewId) return true
                val previous = axFocusedId
                axFocusedId = virtualViewId
                if (previous != HOST_VIEW_ID) {
                    sendVirtual(previous, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED)
                }
                sendVirtual(virtualViewId, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUSED)
                view.invalidate()
                return true
            }
            AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS -> {
                if (virtualViewId == HOST_VIEW_ID || axFocusedId != virtualViewId) return false
                axFocusedId = HOST_VIEW_ID
                sendVirtual(virtualViewId, AccessibilityEvent.TYPE_VIEW_ACCESSIBILITY_FOCUS_CLEARED)
                view.invalidate()
                return true
            }
        }
        val node = actionable(virtualViewId) ?: return false
        if (action == AccessibilityNodeInfo.ACTION_CLICK) {
            if (!node.isPressable) return false
            onPress(scene.revision, node.id, node.generation)
            sendVirtual(node.id, AccessibilityEvent.TYPE_VIEW_CLICKED)
            return true
        }
        if (!node.isReorderHandle || node.reorderHandleDisabled) return false
        if (action == AX_REORDER_UP && gestures.performReorderAction(virtualViewId, 0, 0L)) {
            view.announceForAccessibility("Moved up")
            return true
        }
        if (action == AX_REORDER_DOWN && gestures.performReorderAction(virtualViewId, 1, 0L)) {
            view.announceForAccessibility("Moved down")
            return true
        }
        if (action >= AX_REORDER_LIST_BASE) {
            val target = reorderTargets[virtualViewId]?.getOrNull(action - AX_REORDER_LIST_BASE)
            if (target != null && gestures.performReorderAction(virtualViewId, 2, target.first)) {
                view.announceForAccessibility("Moved to ${target.second}")
                return true
            }
        }
        return false
    }

    internal companion object {
        const val EVENT_INTERVAL_MS = 100L
        const val AX_REORDER_UP = 0x1001
        const val AX_REORDER_DOWN = 0x1002
        const val AX_REORDER_LIST_BASE = 0x1100

        fun isSemanticRole(role: Int): Boolean = when (role) {
            ROLE_HEADING,
            ROLE_BUTTON,
            ROLE_TEXTBOX,
            ROLE_CHECKBOX,
            ROLE_COMBOBOX,
            ROLE_LINK,
            ROLE_MENUITEM_CHECKBOX,
            ROLE_MENUITEM_RADIO,
            ROLE_OPTION,
            ROLE_PROGRESSBAR,
            ROLE_RADIO,
            ROLE_SEARCHBOX,
            ROLE_SLIDER,
            ROLE_SPINBUTTON,
            ROLE_SWITCH,
            ROLE_TAB,
            -> true
            else -> false
        }

        fun classNameOf(node: SceneNode): String = when (node.role) {
            ROLE_BUTTON, ROLE_LINK -> "android.widget.Button"
            ROLE_TEXTBOX, ROLE_SEARCHBOX -> "android.widget.EditText"
            ROLE_CHECKBOX, ROLE_MENUITEM_CHECKBOX -> "android.widget.CheckBox"
            ROLE_SWITCH -> "android.widget.Switch"
            ROLE_RADIO, ROLE_MENUITEM_RADIO -> "android.widget.RadioButton"
            ROLE_SLIDER -> "android.widget.SeekBar"
            ROLE_PROGRESSBAR -> "android.widget.ProgressBar"
            ROLE_COMBOBOX, ROLE_SPINBUTTON -> "android.widget.Spinner"
            ROLE_TAB -> "android.widget.TabWidget"
            ROLE_LIST, ROLE_LISTBOX -> "android.widget.ListView"
            ROLE_IMAGE -> "android.widget.ImageView"
            ROLE_HEADING, ROLE_TEXT -> "android.widget.TextView"
            else -> when {
                node.isEditable -> "android.widget.EditText"
                node.isPressable -> "android.widget.Button"
                node.isScrollable -> "android.widget.ScrollView"
                node.kind == KIND_TEXT -> "android.widget.TextView"
                node.kind == KIND_IMAGE -> "android.widget.ImageView"
                else -> "android.view.ViewGroup"
            }
        }

        fun isCheckableRole(role: Int): Boolean = when (role) {
            ROLE_CHECKBOX,
            ROLE_SWITCH,
            ROLE_RADIO,
            ROLE_MENUITEM_CHECKBOX,
            ROLE_MENUITEM_RADIO,
            -> true
            else -> false
        }

        fun applyNodeSemantics(info: AccessibilityNodeInfo, node: SceneNode) {
            info.isEnabled = !node.isDisabled
            info.isClickable = node.isPressable && !node.isDisabled
            info.isScrollable = node.isScrollable
            info.className = classNameOf(node)
            info.isHeading = node.role == ROLE_HEADING
            info.isSelected = node.isAxSelected || node.isAxPressed
            val checkable = isCheckableRole(node.role) || node.isAxChecked
            info.isCheckable = checkable
            if (checkable) {
                @Suppress("DEPRECATION")
                info.isChecked = node.isAxChecked
            }
        }
    }
}

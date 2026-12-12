package exact.android

import android.graphics.Matrix
import android.graphics.Rect
import android.graphics.RectF
import android.os.Bundle
import android.os.SystemClock
import android.view.MotionEvent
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
    private val onScrollAction: (SceneNode, Boolean) -> Boolean = { _, _ -> false },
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
    private var hoveredVirtualId: Int = HOST_VIEW_ID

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
                event.scrollX = (node.scrollX * density).roundToInt()
                event.maxScrollX = (node.maxScrollX * density).roundToInt()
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
        val onlyRoot = view.renderRootOverride
        if (onlyRoot != 0) {
            val root = scene.nodes[onlyRoot]
            if (root != null) {
                val colX = scene.columnOf(onlyRoot)?.colX ?: 0f
                val shifted = Matrix().apply { preTranslate(-root.x - colX - scene.transforms.dx(root), -root.y - scene.transforms.dy(root)) }
                collectAx(root, shifted, 1f, 0, 0, view.width, view.height, HOST_VIEW_ID, allowDialogRoot = true)
            }
        } else {
            val identity = Matrix()
            for (rootId in scene.roots) {
                val root = scene.nodes[rootId] ?: continue
                collectAx(root, identity, 1f, 0, 0, view.width, view.height, HOST_VIEW_ID)
            }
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
        allowDialogRoot: Boolean = false,
    ) {
        if (node.inert || node.isCovered || (node.isDialogRoot && !allowDialogRoot) || node.isAxHidden || node.id == gestures.hiddenReorderRowId) return
        val gt = gestures.transformFor(node.id)
        val effAlpha = parentAlpha * node.opacity * (gt?.opacity ?: 1f)
        if (effAlpha <= 0f) return
        val column = scene.columnOf(node.id)
        val h = if (gt != null && !gt.heightOverride.isNaN() && gt.heightOverride > 0f) gt.heightOverride else node.height
        val nodeMatrix = Matrix(parentMatrix)
        nodeMatrix.preTranslate(
            node.x + (column?.colX ?: 0f) + scene.transforms.dx(node) + (gt?.tx ?: 0f),
            node.y + scene.transforms.dy(node) + (gt?.ty ?: 0f),
        )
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
        val inOwnBounds = r > ownL && b > ownT && l < ownR && t < ownB
        if (!inOwnBounds && (node.isScrollable || node.clipEnabled || node.children.isEmpty() || !scene.gestureAncestors.contains(node.id))) return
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
                rootOverride = view.renderRootOverride,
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
        val childMatrix = if (node.isScrollable && (node.scrollX != 0f || node.scrollY != 0f)) {
            Matrix(nodeMatrix).apply { preTranslate(-node.scrollX, -node.scrollY) }
        } else {
            nodeMatrix
        }
        for (cid in node.children) {
            val child = scene.nodes[cid] ?: continue
            collectAx(child, childMatrix, effAlpha, nextClipL, nextClipT, nextClipR, nextClipB, nextAxParent)
        }
    }

    fun getVirtualViewAt(xPx: Float, yPx: Float): Int {
        refresh()
        val hit = hitVirtualAt(
            scene = scene,
            xDp = xPx / density,
            yDp = yPx / density,
            viewW = view.width / density,
            viewH = view.height / density,
            transformFor = gestures::transformFor,
            hiddenReorderRowId = gestures.hiddenReorderRowId,
            renderRootOverride = view.renderRootOverride,
        )
        return if (hit != HOST_VIEW_ID && absRects.containsKey(hit)) hit else HOST_VIEW_ID
    }

    fun dispatchHoverEvent(event: MotionEvent): Boolean {
        if (!enabled || axManager?.isTouchExplorationEnabled != true) return false
        return when (event.actionMasked) {
            MotionEvent.ACTION_HOVER_ENTER, MotionEvent.ACTION_HOVER_MOVE -> {
                val target = getVirtualViewAt(event.x, event.y)
                updateHoveredVirtualView(target)
                target != HOST_VIEW_ID
            }
            MotionEvent.ACTION_HOVER_EXIT -> {
                val hadHover = hoveredVirtualId != HOST_VIEW_ID
                updateHoveredVirtualView(HOST_VIEW_ID)
                hadHover
            }
            else -> false
        }
    }

    private fun updateHoveredVirtualView(nextId: Int) {
        if (hoveredVirtualId == nextId) return
        val prev = hoveredVirtualId
        hoveredVirtualId = nextId
        if (nextId != HOST_VIEW_ID) {
            sendVirtual(nextId, AccessibilityEvent.TYPE_VIEW_HOVER_ENTER)
        }
        if (prev != HOST_VIEW_ID) {
            sendVirtual(prev, AccessibilityEvent.TYPE_VIEW_HOVER_EXIT)
        }
    }

    override fun findFocus(focus: Int): AccessibilityNodeInfo? {
        if (focus == AccessibilityNodeInfo.FOCUS_ACCESSIBILITY && axFocusedId != HOST_VIEW_ID) {
            return createAccessibilityNodeInfo(axFocusedId)
        }
        return null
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
        if (canScrollForward(node)) {
            info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_FORWARD)
        }
        if (canScrollBackward(node)) {
            info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_BACKWARD)
        }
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

    // A click or a move also needs a live control (an enabled, pointer-eligible pressable or handle).
    private fun actionable(virtualViewId: Int): SceneNode? =
        exposed(virtualViewId)?.takeIf { !it.isDisabled && !it.isPointerNone }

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
        val node = exposed(virtualViewId) ?: return false
        if (action == AccessibilityNodeInfo.ACTION_SCROLL_FORWARD) {
            return canScrollForward(node) && onScrollAction(node, true)
        }
        if (action == AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD) {
            return canScrollBackward(node) && onScrollAction(node, false)
        }
        if (action == AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_UP.id ||
            action == AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_LEFT.id
        ) {
            return canScrollBackward(node) && onScrollAction(node, false)
        }
        if (action == AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_DOWN.id ||
            action == AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_RIGHT.id
        ) {
            return canScrollForward(node) && onScrollAction(node, true)
        }
        if (actionable(virtualViewId) == null) return false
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

        fun isScrollableNode(node: SceneNode): Boolean =
            node.isScrollable && (node.maxScrollY > 0.5f || node.maxScrollX > 0.5f)

        fun canScrollForward(node: SceneNode): Boolean =
            node.isScrollable && (
                (node.maxScrollY > 0.5f && node.scrollY < node.maxScrollY - 0.5f) ||
                    (node.maxScrollX > 0.5f && node.scrollX < node.maxScrollX - 0.5f)
                )

        fun canScrollBackward(node: SceneNode): Boolean =
            node.isScrollable && (
                (node.maxScrollY > 0.5f && node.scrollY > 0.5f) ||
                    (node.maxScrollX > 0.5f && node.scrollX > 0.5f)
                )

        fun isExposableNode(node: SceneNode): Boolean = !node.isEditable && (
            node.testId.isNotEmpty() ||
                node.isPressable ||
                node.isScrollable ||
                node.isReorderHandle ||
                node.kind == KIND_TEXT ||
                isSemanticRole(node.role)
            )

        /**
         * Explore-by-Touch hit test matching canvas paint order, scroll offsets (`scrollX`/`scrollY`),
         * clip rects, split columns, and later-sibling / modal occlusion.
         */
        fun hitVirtualAt(
            scene: SceneState,
            xDp: Float,
            yDp: Float,
            viewW: Float,
            viewH: Float,
            transformFor: (Int) -> GestureController.TransformState? = { null },
            hiddenReorderRowId: Int = 0,
            renderRootOverride: Int = 0,
        ): Int {
            if (xDp < 0f || yDp < 0f || xDp > viewW || yDp > viewH) return HOST_VIEW_ID
            if (renderRootOverride != 0) {
                val root = scene.nodes[renderRootOverride] ?: return HOST_VIEW_ID
                val colX = scene.columnOf(renderRootOverride)?.colX ?: 0f
                val hit = hitVirtualNode(
                    scene,
                    root,
                    xDp,
                    yDp,
                    -root.x - colX - scene.transforms.dx(root),
                    -root.y - scene.transforms.dy(root),
                    0f,
                    0f,
                    viewW,
                    viewH,
                    1f,
                    transformFor,
                    hiddenReorderRowId,
                    allowDialogRoot = true,
                )
                return if (hit == OPAQUE_BARRIER_SENTINEL) HOST_VIEW_ID else hit
            }
            for (i in scene.roots.size - 1 downTo 0) {
                val root = scene.nodes[scene.roots[i]] ?: continue
                val hit = hitVirtualNode(
                    scene,
                    root,
                    xDp,
                    yDp,
                    0f,
                    0f,
                    0f,
                    0f,
                    viewW,
                    viewH,
                    1f,
                    transformFor,
                    hiddenReorderRowId,
                )
                if (hit == OPAQUE_BARRIER_SENTINEL) return HOST_VIEW_ID
                if (hit != HOST_VIEW_ID) return hit
            }
            return HOST_VIEW_ID
        }

        private fun hitVirtualNode(
            scene: SceneState,
            node: SceneNode,
            xDp: Float,
            yDp: Float,
            originX: Float,
            originY: Float,
            clipL: Float,
            clipT: Float,
            clipR: Float,
            clipB: Float,
            parentAlpha: Float,
            transformFor: (Int) -> GestureController.TransformState?,
            hiddenReorderRowId: Int,
            allowDialogRoot: Boolean = false,
        ): Int {
            if (node.inert || node.isCovered || (node.isDialogRoot && !allowDialogRoot) || node.isAxHidden || node.id == hiddenReorderRowId) return HOST_VIEW_ID
            val gt = transformFor(node.id)
            val effAlpha = parentAlpha * node.opacity * (gt?.opacity ?: 1f)
            if (effAlpha <= 0f) return HOST_VIEW_ID
            val column = scene.columnOf(node.id)
            val h = if (gt != null && !gt.heightOverride.isNaN() && gt.heightOverride > 0f) gt.heightOverride else node.height
            val l = originX + node.x + (column?.colX ?: 0f) + scene.transforms.dx(node) + (gt?.tx ?: 0f)
            val t = originY + node.y + scene.transforms.dy(node) + (gt?.ty ?: 0f)
            val r = l + node.width
            val b = t + h
            var ownL = clipL
            var ownT = clipT
            var ownR = clipR
            var ownB = clipB
            if (column != null) {
                ownL = maxOf(ownL, l)
                ownT = maxOf(ownT, t)
                ownR = minOf(ownR, l + column.colW)
                ownB = minOf(ownB, t + maxOf(h, clipB - clipT))
            }
            val vl = maxOf(l, ownL)
            val vt = maxOf(t, ownT)
            val vr = minOf(r, ownR)
            val vb = minOf(b, ownB)
            val inOwnBounds = vr > vl && vb > vt && xDp >= vl && xDp <= vr && yDp >= vt && yDp <= vb
            if (!inOwnBounds && (node.isScrollable || node.clipEnabled || node.children.isEmpty() || !scene.gestureAncestors.contains(node.id))) return HOST_VIEW_ID

            var nextL = ownL
            var nextT = ownT
            var nextR = ownR
            var nextB = ownB
            if (node.isScrollable) {
                nextL = maxOf(nextL, l)
                nextT = maxOf(nextT, t)
                nextR = minOf(nextR, r)
                nextB = minOf(nextB, b)
            } else if (node.clipEnabled) {
                nextL = maxOf(nextL, l + node.clipX)
                nextT = maxOf(nextT, t + node.clipY)
                nextR = minOf(nextR, l + node.clipX + node.clipW)
                nextB = minOf(nextB, t + node.clipY + node.clipH)
            }
            val childOriginX = if (node.isScrollable) l - node.scrollX else l
            val childOriginY = if (node.isScrollable) t - node.scrollY else t
            for (i in node.children.size - 1 downTo 0) {
                val child = scene.nodes[node.children[i]] ?: continue
                val childHit = hitVirtualNode(
                    scene,
                    child,
                    xDp,
                    yDp,
                    childOriginX,
                    childOriginY,
                    nextL,
                    nextT,
                    nextR,
                    nextB,
                    effAlpha,
                    transformFor,
                    hiddenReorderRowId,
                )
                if (childHit != HOST_VIEW_ID) {
                    return if (
                        childHit == OPAQUE_BARRIER_SENTINEL &&
                        inOwnBounds &&
                        isExposableNode(node) &&
                        !node.isPointerNone
                    ) {
                        node.id
                    } else {
                        childHit
                    }
                }
            }
            if (!inOwnBounds || node.isPointerNone) return HOST_VIEW_ID
            if (isExposableNode(node)) {
                return node.id
            }
            val opaqueBarrier = ((node.bgColor ushr 24) and 0xFF) >= 0xF0 && effAlpha >= 0.99f
            return if (opaqueBarrier) OPAQUE_BARRIER_SENTINEL else HOST_VIEW_ID
        }

        private const val OPAQUE_BARRIER_SENTINEL = Int.MIN_VALUE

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
                node.isScrollable && node.maxScrollX > 0.5f && node.maxScrollY <= 0.5f ->
                    "android.widget.HorizontalScrollView"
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
            info.isClickable = node.isPressable && !node.isDisabled && !node.isPointerNone
            info.isScrollable = isScrollableNode(node)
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

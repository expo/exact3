package exact.android

import android.content.res.AssetManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.graphics.BitmapShader
import android.graphics.RenderNode
import android.text.StaticLayout
import android.util.LruCache
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.StandardCharsets
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

const val KIND_BOX = 0
const val KIND_TEXT = 1
const val KIND_PRESSABLE = 2
const val KIND_BUTTON = 3
const val KIND_FIELD = 4
const val KIND_SCROLL = 5
const val KIND_IMAGE = 6

const val FLAG_PRESSABLE = 1 shl 0
const val FLAG_EDITABLE = 1 shl 1
const val FLAG_FOCUSABLE = 1 shl 2
const val FLAG_SCROLLS = 1 shl 3
const val FLAG_DISABLED = 1 shl 4

const val FIT_FILL = 0
const val FIT_CONTAIN = 1
const val FIT_COVER = 2
const val FIT_NONE = 3
const val FIT_SCALE_DOWN = 4

const val MASK_GEOM = 1 shl 0
const val MASK_PAINT = 1 shl 1
const val MASK_TEXT_STYLE = 1 shl 2
const val MASK_CLIP = 1 shl 3
const val MASK_SCROLL = 1 shl 4
const val MASK_CHILDREN = 1 shl 5
const val MASK_TEXT_STR = 1 shl 6
const val MASK_META_STR = 1 shl 7

const val ENTRIES_TAIL_MAGIC = 0x454E5452

data class SceneEntry(
    val visit: Long,
    val nodeId: Int,
    val outlet: Int,
    val colX: Float,
    val colW: Float,
    val order: Int,
    val modalGroup: Int,
    val column: Int,
    val presentation: Int,
    val selected: Boolean,
    val backGuarded: Boolean,
    val isPlaceholder: Boolean,
)

class SceneNode(var id: Int) {
    var generation: Int = 0
    var kind: Int = KIND_BOX
    var role: Int = 0
    var flags: Int = 0
    var parentId: Int = 0
    var x: Float = 0f
    var y: Float = 0f
    var width: Float = 0f
    var height: Float = 0f

    var bgColor: Int = 0
    var borderTop: Float = 0f
    var borderRight: Float = 0f
    var borderBottom: Float = 0f
    var borderLeft: Float = 0f
    var borderColorTop: Int = 0
    var borderColorRight: Int = 0
    var borderColorBottom: Int = 0
    var borderColorLeft: Int = 0
    var radiusTL: Float = 0f
    var radiusTR: Float = 0f
    var radiusBR: Float = 0f
    var radiusBL: Float = 0f

    var textColor: Int = 0
    var fontSize: Float = 0f
    var fontWeight: Int = 400
    var lineHeight: Float = 0f
    var textAlign: Int = 0
    var tabularNums: Boolean = false
    var opacity: Float = 1f
    var objectFit: Int = FIT_FILL

    var clipEnabled: Boolean = false
    var clipX: Float = 0f
    var clipY: Float = 0f
    var clipW: Float = 0f
    var clipH: Float = 0f

    var contentWidth: Float = 0f
    var contentHeight: Float = 0f
    var quietLo: Float = Float.POSITIVE_INFINITY
    var quietHi: Float = Float.NEGATIVE_INFINITY
    var inert: Boolean = false

    var children: IntArray = EMPTY_INTS
    var text: String = ""
    var label: String = ""
    var testId: String = ""
    var imageUrl: String = ""
    var placeholder: String = ""
    var gestureSpec: String = ""
    var gestureStyleMask: Int = 0
    var gestureAuthoredTx: Float = 0f
    var gestureAuthoredTy: Float = 0f
    var gestureAuthoredScale: Float = 1f
    var gestureAuthoredRot: Float = 0f
    var gestureAuthoredOpacity: Float = 1f
    var gestureAuthoredHeight: Float = 0f
    var isReorderHandle: Boolean = false
    var reorderHandleDisabled: Boolean = false
    var reorderRowNode: Int = 0
    var reorderListNode: Int = 0

    // Platform-owned scroll state for scrollable containers.
    var scrollY: Float = 0f

    // Cached HWUI display list for list rows and static panels.
    var renderNode: RenderNode? = null
    var renderDirty: Boolean = true

    // Cached StaticLayout & single-line fast-path metrics for text nodes.
    var cachedLayout: StaticLayout? = null
    var cachedLayoutWidthPx: Int = -1
    var singleLineState: Int = 0 // 0=unknown, 1=single-line drawText, 2=needs StaticLayout
    var singleLineWidthPx: Float = 0f

    // Cached BitmapShader for rounded image nodes.
    var cachedShader: BitmapShader? = null
    var cachedShaderBmp: Bitmap? = null
    var cachedShaderW: Float = -1f
    var cachedShaderH: Float = -1f
    var cachedShaderFit: Int = -1

    val isScrollable: Boolean get() = (flags and FLAG_SCROLLS) != 0
    val isPressable: Boolean get() = (flags and FLAG_PRESSABLE) != 0
    val isEditable: Boolean get() = (flags and FLAG_EDITABLE) != 0 || kind == KIND_FIELD
    val isDisabled: Boolean get() = (flags and FLAG_DISABLED) != 0
    val maxScrollY: Float get() = (contentHeight - height).coerceAtLeast(0f)

    fun reset(newId: Int) {
        id = newId
        generation = 0; kind = KIND_BOX; role = 0; flags = 0; parentId = 0
        x = 0f; y = 0f; width = 0f; height = 0f
        bgColor = 0; borderTop = 0f; borderRight = 0f; borderBottom = 0f; borderLeft = 0f
        borderColorTop = 0; borderColorRight = 0; borderColorBottom = 0; borderColorLeft = 0
        radiusTL = 0f; radiusTR = 0f; radiusBR = 0f; radiusBL = 0f
        textColor = 0; fontSize = 0f; fontWeight = 400; lineHeight = 0f
        textAlign = 0; tabularNums = false; opacity = 1f; objectFit = FIT_FILL
        clipEnabled = false; clipX = 0f; clipY = 0f; clipW = 0f; clipH = 0f
        contentWidth = 0f; contentHeight = 0f
        quietLo = Float.POSITIVE_INFINITY; quietHi = Float.NEGATIVE_INFINITY
        inert = false; children = EMPTY_INTS
        text = ""; label = ""; testId = ""; imageUrl = ""; placeholder = ""; gestureSpec = ""
        gestureStyleMask = 0; gestureAuthoredTx = 0f; gestureAuthoredTy = 0f
        gestureAuthoredScale = 1f; gestureAuthoredRot = 0f; gestureAuthoredOpacity = 1f; gestureAuthoredHeight = 0f
        isReorderHandle = false; reorderHandleDisabled = false; reorderRowNode = 0; reorderListNode = 0
        scrollY = 0f; renderDirty = true
        cachedLayout = null; cachedLayoutWidthPx = -1; singleLineState = 0; singleLineWidthPx = 0f
        cachedShader = null; cachedShaderBmp = null; cachedShaderW = -1f; cachedShaderH = -1f; cachedShaderFit = -1
    }

    companion object {
        val EMPTY_INTS = IntArray(0)
    }
}

class ReorderSlotMeta(
    val rowNode: Int,
    val logicalIndex: Int,
    val key: String,
)

class ReorderListMeta(
    val node: Int,
    val listId: String,
    val group: String,
    val totalCount: Int,
    val slots: ArrayList<ReorderSlotMeta> = ArrayList(16),
)

class ReorderHandleMeta(
    val handleNode: Int,
    val rowNode: Int,
    val listNode: Int,
    val disabled: Boolean,
)

class SceneState {
    var revision: Long = 0L
    var generation: Int = 0
    var roots: IntArray = SceneNode.EMPTY_INTS
    val nodes = HashMap<Int, SceneNode>(512)
    val imageNodesByUrl = HashMap<String, MutableSet<Int>>(128)
    val editableIds = HashSet<Int>(8)
    val scrollableIds = HashSet<Int>(8)
    val scrollAncestors = HashSet<Int>(32)
    val gestureNodeIds = HashSet<Int>(8)
    val gestureAncestors = HashSet<Int>(32)
    val reorderLists = ArrayList<ReorderListMeta>(4)
    val reorderHandles = ArrayList<ReorderHandleMeta>(32)
    val entries = ArrayList<SceneEntry>(8)
    val entryByNode = HashMap<Int, SceneEntry>(8)
    internal val tier2 = Tier2Host()
    var editableChanged: Boolean = true
    var gesturesChanged: Boolean = true
    var entriesChanged: Boolean = true

    private val dirtyVisual = ArrayList<Int>(64)
    private val dirtyPos = ArrayList<Int>(64)
    private val nodePool = ArrayList<SceneNode>(256)
    private var utf8Scratch = ByteArray(256)

    private fun obtainNode(id: Int): SceneNode {
        val last = nodePool.size - 1
        return if (last >= 0) nodePool.removeAt(last).also { it.reset(id) } else SceneNode(id)
    }

    private fun recycleNode(node: SceneNode) {
        if (nodePool.size < 512) {
            node.cachedLayout = null
            node.cachedShader = null
            node.cachedShaderBmp = null
            node.children = SceneNode.EMPTY_INTS
            nodePool.add(node)
        }
    }

    fun applyDelta(bytes: ByteArray) {
        val buf = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
        revision = buf.long
        generation = buf.int
        val whole = buf.get().toInt() != 0

        val rootCount = buf.int
        roots = IntArray(rootCount) { buf.int }

        val removedCount = buf.int
        val removedIds = IntArray(removedCount) { buf.int }

        val renewedCount = buf.int
        val renewedIds = IntArray(renewedCount) { buf.int }

        editableChanged = whole
        gesturesChanged = whole
        var scrollableTopologyChanged = whole

        if (whole) {
            for (old in nodes.values) recycleNode(old)
            nodes.clear()
            imageNodesByUrl.clear()
            editableIds.clear()
            scrollableIds.clear()
            scrollAncestors.clear()
            gestureNodeIds.clear()
            gestureAncestors.clear()
            reorderLists.clear()
            reorderHandles.clear()
            tier2.clear()
        } else {
            for (id in removedIds) {
                val old = nodes.remove(id)
                tier2.removeNode(id)
                if (editableIds.remove(id)) editableChanged = true
                if (scrollableIds.remove(id)) scrollableTopologyChanged = true
                if (gestureNodeIds.remove(id)) gesturesChanged = true
                if (old != null) {
                    if (old.imageUrl.isNotEmpty()) {
                        imageNodesByUrl[old.imageUrl]?.remove(id)
                    }
                    recycleNode(old)
                }
            }
        }

        dirtyVisual.clear()
        dirtyPos.clear()

        for (id in renewedIds) {
            val node = nodes[id]
            if (node != null) {
                if (node.isScrollable) node.scrollY = 0f
                node.renderDirty = true
                dirtyVisual.add(id)
            }
        }

        val nodeCount = buf.int
        for (i in 0 until nodeCount) {
            val id = buf.int
            val mask = buf.get().toInt() and 0xFF
            val existing = nodes[id]
            val isNew = existing == null
            val node = existing ?: obtainNode(id).also { nodes[id] = it }

            val oldKind = node.kind
            val oldFlags = node.flags
            val oldParent = node.parentId
            val oldX = node.x
            val oldY = node.y
            val oldW = node.width
            val oldH = node.height
            val oldBg = node.bgColor
            val oldBT = node.borderTop
            val oldBR = node.borderRight
            val oldBB = node.borderBottom
            val oldBL = node.borderLeft
            val oldBCT = node.borderColorTop
            val oldBCR = node.borderColorRight
            val oldBCB = node.borderColorBottom
            val oldBCL = node.borderColorLeft
            val oldRTL = node.radiusTL
            val oldRTR = node.radiusTR
            val oldRBR = node.radiusBR
            val oldRBL = node.radiusBL
            val oldTextColor = node.textColor
            val oldFontSize = node.fontSize
            val oldFontWeight = node.fontWeight
            val oldLineHeight = node.lineHeight
            val oldTextAlign = node.textAlign
            val oldTabular = node.tabularNums
            val oldOpacity = node.opacity
            val oldObjectFit = node.objectFit
            val oldClipEnabled = node.clipEnabled
            val oldClipX = node.clipX
            val oldClipY = node.clipY
            val oldClipW = node.clipW
            val oldClipH = node.clipH
            val oldInert = node.inert
            val oldChildren = node.children
            val oldText = node.text
            val oldUrl = node.imageUrl

            if ((mask and MASK_GEOM) != 0) {
                node.generation = buf.int
                node.kind = buf.get().toInt() and 0xFF
                node.role = buf.get().toInt() and 0xFF
                node.flags = buf.int
                node.parentId = buf.int
                node.x = buf.float
                node.y = buf.float
                node.width = buf.float
                node.height = buf.float
                node.inert = buf.get().toInt() != 0
            }

            if ((mask and MASK_PAINT) != 0) {
                node.bgColor = buf.int
                node.borderTop = buf.float
                node.borderRight = buf.float
                node.borderBottom = buf.float
                node.borderLeft = buf.float
                node.borderColorTop = buf.int
                node.borderColorRight = buf.int
                node.borderColorBottom = buf.int
                node.borderColorLeft = buf.int
                node.radiusTL = buf.float
                node.radiusTR = buf.float
                node.radiusBR = buf.float
                node.radiusBL = buf.float
            }

            if ((mask and MASK_TEXT_STYLE) != 0) {
                node.textColor = buf.int
                node.fontSize = buf.float
                node.fontWeight = buf.short.toInt() and 0xFFFF
                node.lineHeight = buf.float
                node.textAlign = buf.get().toInt() and 0xFF
                node.tabularNums = buf.get().toInt() != 0
                node.opacity = buf.float
                node.objectFit = buf.get().toInt() and 0xFF
            }

            if ((mask and MASK_CLIP) != 0) {
                node.clipEnabled = buf.get().toInt() != 0
                node.clipX = buf.float
                node.clipY = buf.float
                node.clipW = buf.float
                node.clipH = buf.float
            }

            if ((mask and MASK_SCROLL) != 0) {
                node.contentWidth = buf.float
                node.contentHeight = buf.float
                node.quietLo = buf.float
                node.quietHi = buf.float
            }

            var childrenChanged = isNew
            if ((mask and MASK_CHILDREN) != 0) {
                val childCount = buf.int
                val newChildren = if (childCount == 0) {
                    SceneNode.EMPTY_INTS
                } else {
                    IntArray(childCount) { buf.int }
                }
                childrenChanged = isNew || !oldChildren.contentEquals(newChildren)
                if (childrenChanged) {
                    node.children = newChildren
                }
            }

            if ((mask and MASK_TEXT_STR) != 0) {
                node.text = readUtf8(buf)
            }
            if ((mask and MASK_META_STR) != 0) {
                node.label = readUtf8(buf)
                node.testId = readUtf8(buf)
                node.imageUrl = readUtf8(buf)
                node.placeholder = readUtf8(buf)
            }

            if (node.isEditable) {
                editableIds.add(id)
                editableChanged = true
            } else if (editableIds.remove(id)) {
                editableChanged = true
            }
            if (node.isScrollable) {
                if (scrollableIds.add(id) || oldParent != node.parentId) scrollableTopologyChanged = true
                node.scrollY = node.scrollY.coerceIn(0f, node.maxScrollY)
            } else if (scrollableIds.remove(id)) {
                scrollableTopologyChanged = true
            } else if (oldParent != node.parentId && scrollAncestors.contains(id)) {
                scrollableTopologyChanged = true
            }

            if (isNew ||
                oldText != node.text ||
                oldFontSize != node.fontSize ||
                oldFontWeight != node.fontWeight ||
                oldLineHeight != node.lineHeight ||
                oldTextAlign != node.textAlign ||
                oldTabular != node.tabularNums ||
                oldTextColor != node.textColor ||
                oldW != node.width
            ) {
                node.cachedLayout = null
                node.singleLineState = 0
            }

            if (oldUrl != node.imageUrl || oldW != node.width || oldH != node.height || oldObjectFit != node.objectFit) {
                node.cachedShader = null
                node.cachedShaderBmp = null
            }

            if (oldUrl != node.imageUrl) {
                if (oldUrl.isNotEmpty()) imageNodesByUrl[oldUrl]?.remove(id)
                if (node.imageUrl.isNotEmpty()) {
                    imageNodesByUrl.getOrPut(node.imageUrl) { HashSet() }.add(id)
                }
            }

            val visualChanged = isNew ||
                oldKind != node.kind ||
                oldFlags != node.flags ||
                oldW != node.width ||
                oldH != node.height ||
                oldBg != node.bgColor ||
                oldBT != node.borderTop ||
                oldBR != node.borderRight ||
                oldBB != node.borderBottom ||
                oldBL != node.borderLeft ||
                oldBCT != node.borderColorTop ||
                oldBCR != node.borderColorRight ||
                oldBCB != node.borderColorBottom ||
                oldBCL != node.borderColorLeft ||
                oldRTL != node.radiusTL ||
                oldRTR != node.radiusTR ||
                oldRBR != node.radiusBR ||
                oldRBL != node.radiusBL ||
                oldTextColor != node.textColor ||
                oldFontSize != node.fontSize ||
                oldFontWeight != node.fontWeight ||
                oldLineHeight != node.lineHeight ||
                oldTextAlign != node.textAlign ||
                oldTabular != node.tabularNums ||
                oldOpacity != node.opacity ||
                oldObjectFit != node.objectFit ||
                oldClipEnabled != node.clipEnabled ||
                oldClipX != node.clipX ||
                oldClipY != node.clipY ||
                oldClipW != node.clipW ||
                oldClipH != node.clipH ||
                oldInert != node.inert ||
                (childrenChanged && !node.isScrollable) ||
                oldText != node.text ||
                oldUrl != node.imageUrl

            if (visualChanged) {
                node.renderDirty = true
                dirtyVisual.add(id)
            } else if (oldX != node.x || oldY != node.y) {
                dirtyPos.add(id)
            }
        }

        // Maintain the tiny set of ancestors above any scrollable node only when scroll topology changes.
        if (scrollableTopologyChanged) {
            scrollAncestors.clear()
            for (sid in scrollableIds) {
                var cur = nodes[sid]?.parentId ?: 0
                var steps = 0
                while (cur != 0 && steps < 64) {
                    if (!scrollAncestors.add(cur)) break
                    cur = nodes[cur]?.parentId ?: 0
                    steps++
                }
            }
        }

        for (i in 0 until dirtyVisual.size) {
            markEnclosingRowDirty(dirtyVisual[i])
        }
        for (i in 0 until dirtyPos.size) {
            val node = nodes[dirtyPos[i]] ?: continue
            val pid = node.parentId
            if (pid != 0) {
                val parent = nodes[pid]
                if (parent != null && !parent.isScrollable) {
                    markEnclosingRowDirty(pid)
                }
            }
        }

        if (buf.remaining() >= 4) {
            val gestureCount = buf.int
            for (i in 0 until gestureCount) {
                val gid = buf.int
                val spec = readUtf8(buf)
                val node = nodes[gid]
                if (node != null) {
                    if (node.gestureSpec != spec) {
                        node.gestureSpec = spec
                        gesturesChanged = true
                    }
                    if (spec.isNotEmpty()) {
                        if (gestureNodeIds.add(gid)) gesturesChanged = true
                    } else if (gestureNodeIds.remove(gid)) {
                        gesturesChanged = true
                    }
                }
            }
        }
        if (buf.remaining() >= 4) {
            val removedGestureCount = buf.int
            for (i in 0 until removedGestureCount) {
                val gid = buf.int
                nodes[gid]?.gestureSpec = ""
                if (gestureNodeIds.remove(gid)) gesturesChanged = true
            }
        }
        if (buf.remaining() >= 4) {
            val styleCount = buf.int
            for (i in 0 until styleCount) {
                val gid = buf.int
                val smask = buf.get().toInt() and 0xFF
                val tx = buf.float
                val ty = buf.float
                val sc = buf.float
                val rot = buf.float
                val op = buf.float
                val h = buf.float
                val node = nodes[gid]
                if (node != null) {
                    node.gestureStyleMask = smask
                    node.gestureAuthoredTx = tx
                    node.gestureAuthoredTy = ty
                    node.gestureAuthoredScale = sc
                    node.gestureAuthoredRot = rot
                    node.gestureAuthoredOpacity = op
                    node.gestureAuthoredHeight = h
                    gesturesChanged = true
                }
            }
        }
        if (buf.remaining() >= 4) {
            val hadReorder = reorderLists.isNotEmpty() || reorderHandles.isNotEmpty()
            for (h in reorderHandles) {
                nodes[h.handleNode]?.let {
                    it.isReorderHandle = false
                    it.reorderHandleDisabled = false
                    it.reorderRowNode = 0
                    it.reorderListNode = 0
                }
            }
            reorderLists.clear()
            reorderHandles.clear()
            val reorderCount = buf.int
            val listsByNode = HashMap<Int, ReorderListMeta>(4)
            val pendingSlots = ArrayList<Pair<Int, ReorderSlotMeta>>(32)
            for (i in 0 until reorderCount) {
                val nodeId = buf.int
                val role = buf.get().toInt() and 0xFF
                val flags = buf.get().toInt() and 0xFF
                val parentList = buf.int
                val rowNode = buf.int
                val index = buf.int
                val idLen = buf.int
                val text = readUtf8(buf)
                when (role) {
                    0 -> {
                        val rawBytes = text.toByteArray(StandardCharsets.UTF_8)
                        val split = idLen.coerceIn(0, rawBytes.size)
                        val lid = String(rawBytes, 0, split, StandardCharsets.UTF_8)
                        val grp = String(rawBytes, split, rawBytes.size - split, StandardCharsets.UTF_8)
                        val meta = ReorderListMeta(nodeId, lid, grp, index)
                        reorderLists.add(meta)
                        listsByNode[nodeId] = meta
                    }
                    1 -> {
                        pendingSlots.add(parentList to ReorderSlotMeta(rowNode, index, text))
                    }
                    2 -> {
                        val disabled = flags != 0
                        reorderHandles.add(ReorderHandleMeta(nodeId, rowNode, parentList, disabled))
                        nodes[nodeId]?.let {
                            it.isReorderHandle = true
                            it.reorderHandleDisabled = disabled
                            it.reorderRowNode = rowNode
                            it.reorderListNode = parentList
                        }
                    }
                }
            }
            for ((parentList, slot) in pendingSlots) {
                listsByNode[parentList]?.slots?.add(slot)
            }
            for (list in reorderLists) {
                list.slots.sortBy { it.logicalIndex }
            }
            if (hadReorder || reorderLists.isNotEmpty() || reorderHandles.isNotEmpty()) {
                gesturesChanged = true
            }
        }
        rebuildGestureAncestors()
        entries.clear()
        entryByNode.clear()
        if (buf.remaining() >= 8) {
            val pos = buf.position()
            val magic = buf.int
            if (magic == ENTRIES_TAIL_MAGIC) {
                val count = buf.int
                for (i in 0 until count) {
                    if (buf.remaining() < 36) break
                    val visit = buf.long
                    val nodeId = buf.int
                    val outlet = buf.int
                    val colX = buf.float
                    val colW = buf.float
                    val order = buf.int
                    val modalGroup = buf.int
                    val column = buf.get().toInt() and 0xFF
                    val presentation = buf.get().toInt() and 0xFF
                    val flags = buf.get().toInt() and 0xFF
                    buf.get() // pad
                    val entry = SceneEntry(
                        visit = visit,
                        nodeId = nodeId,
                        outlet = outlet,
                        colX = colX,
                        colW = colW,
                        order = order,
                        modalGroup = modalGroup,
                        column = column,
                        presentation = presentation,
                        selected = (flags and 1) != 0,
                        backGuarded = (flags and 2) != 0,
                        isPlaceholder = (flags and 4) != 0,
                    )
                    entries.add(entry)
                    if (nodeId != 0) entryByNode[nodeId] = entry
                }
            } else {
                buf.position(pos)
            }
        }
        entriesChanged = true
        tier2.applyTail(buf, this) { nid -> markEnclosingRowDirty(nid) }
    }

    private fun rebuildGestureAncestors() {
        gestureAncestors.clear()
        fun markAncestors(startId: Int) {
            var cur = nodes[startId]?.parentId ?: 0
            var steps = 0
            while (cur != 0 && steps < 64) {
                if (!gestureAncestors.add(cur)) break
                cur = nodes[cur]?.parentId ?: 0
                steps++
            }
        }
        for (gid in gestureNodeIds) markAncestors(gid)
        for (list in reorderLists) {
            markAncestors(list.node)
            for (slot in list.slots) markAncestors(slot.rowNode)
        }
        for (h in reorderHandles) markAncestors(h.handleNode)
    }

    /**
     * Selected-tab root-aware API 33+ Predictive Back predicate (`LLP 1212.003` D3):
     * enables interception only when the selected tab has depth > 1 real visits or an active
     * modal, excluding inactive tabs (`!selected`) and `empty=` placeholder sentinels.
     */
    fun predictiveBackEnabled(): Boolean {
        var selectedReal = 0
        for (i in 0 until entries.size) {
            val e = entries[i]
            if (!e.selected || e.isPlaceholder) continue
            if (e.modalGroup != 0) return true
            selectedReal++
            if (selectedReal > 1) return true
        }
        return false
    }

    fun markEnclosingRowDirty(startId: Int) {
        var cur = nodes[startId] ?: return
        var steps = 0
        while (steps < 64) {
            cur.renderDirty = true
            val pid = cur.parentId
            if (pid == 0) break
            val parent = nodes[pid] ?: break
            if (parent.isScrollable) break
            cur = parent
            steps++
        }
    }

    fun descendantText(node: SceneNode, sb: StringBuilder) {
        if (node.text.isNotEmpty()) {
            if (sb.isNotEmpty()) sb.append(' ')
            sb.append(node.text)
        }
        for (cid in node.children) {
            val child = nodes[cid] ?: continue
            if (!child.inert) descendantText(child, sb)
        }
    }

    /** The split column `id`'s entry is drawn in (its offset and width), or null. */
    fun columnOf(id: Int): SceneEntry? = entryByNode[id]?.takeIf { it.colW > 0f && it.modalGroup == 0 }

    /**
     * Whether a later opaque sibling of `id` or of one of its ancestors (or an opaque node
     * within four levels of one) covers the rectangle `[l, t, r, b]` in view dp: a pushed
     * route or a modal drawn over it. Split columns of one outlet never cover each other.
     * Native fields and the accessibility tree share this rule.
     */
    fun coveredByLaterSibling(
        id: Int,
        l: Float,
        t: Float,
        r: Float,
        b: Float,
        transformFor: (Int) -> GestureController.TransformState? = { null },
        viewHeightDp: Float = 0f,
    ): Boolean {
        val chain = IntArray(64)
        var depth = 0
        var at = id
        while (at != 0 && depth < 64) {
            chain[depth++] = at
            at = nodes[at]?.parentId ?: return false
        }
        val parentMatrix = Matrix()
        var parentAlpha = 1f
        for (i in depth - 1 downTo 0) {
            val childId = chain[i]
            val siblings = if (i == depth - 1) roots else (nodes[chain[i + 1]]?.children ?: return false)
            val myEntry = entryByNode[childId]
            var seen = false
            for (sib in siblings) {
                if (sib == childId) {
                    seen = true
                    continue
                }
                if (!seen) continue
                val sibEntry = entryByNode[sib]
                if (myEntry != null && sibEntry != null &&
                    myEntry.modalGroup == 0 && sibEntry.modalGroup == 0 &&
                    myEntry.outlet != 0 && myEntry.outlet == sibEntry.outlet &&
                    myEntry.column != sibEntry.column
                ) {
                    continue
                }
                if (subtreeCovers(sib, parentMatrix, parentAlpha, l, t, r, b, 0, transformFor, viewHeightDp)) return true
            }
            val cur = nodes[childId] ?: return false
            val gt = transformFor(childId)
            val curH = if (gt != null && !gt.heightOverride.isNaN() && gt.heightOverride > 0f) gt.heightOverride else cur.height
            parentAlpha *= cur.opacity * (gt?.opacity ?: 1f)
            if (parentAlpha <= 0f) return false
            parentMatrix.preTranslate(cur.x + (columnOf(childId)?.colX ?: 0f) + (gt?.tx ?: 0f), cur.y + (gt?.ty ?: 0f))
            if (gt != null) {
                if (gt.rotateDeg != 0f) parentMatrix.preRotate(gt.rotateDeg, cur.width * 0.5f, curH * 0.5f)
                if (gt.scale != 1f) parentMatrix.preScale(gt.scale, gt.scale, cur.width * 0.5f, curH * 0.5f)
            }
            if (cur.isScrollable && cur.scrollY != 0f) parentMatrix.preTranslate(0f, -cur.scrollY)
        }
        return false
    }

    private fun rectInsideLocalBox(
        matrix: Matrix,
        minX: Float,
        minY: Float,
        maxX: Float,
        maxY: Float,
        l: Float,
        t: Float,
        r: Float,
        b: Float,
        tol: Float,
    ): Boolean {
        val inv = Matrix()
        if (!matrix.invert(inv)) return false
        val pts = floatArrayOf(l, t, r, t, l, b, r, b)
        inv.mapPoints(pts)
        for (idx in 0 until 8 step 2) {
            val lx = pts[idx]
            val ly = pts[idx + 1]
            if (lx < minX - tol || ly < minY - tol || lx > maxX + tol || ly > maxY + tol) return false
        }
        return true
    }

    private fun subtreeCovers(
        id: Int,
        parentMatrix: Matrix,
        parentAlpha: Float,
        l: Float,
        t: Float,
        r: Float,
        b: Float,
        depth: Int,
        transformFor: (Int) -> GestureController.TransformState?,
        viewHeightDp: Float,
    ): Boolean {
        val n = nodes[id] ?: return false
        val gt = transformFor(id)
        val effAlpha = parentAlpha * n.opacity * (gt?.opacity ?: 1f)
        val effH = if (gt != null && !gt.heightOverride.isNaN() && gt.heightOverride > 0f) gt.heightOverride else n.height
        if (n.inert || effAlpha <= 0f || n.width <= 0f || effH <= 0f) return false
        val column = columnOf(id)
        val nodeMatrix = Matrix(parentMatrix)
        nodeMatrix.preTranslate(n.x + (column?.colX ?: 0f) + (gt?.tx ?: 0f), n.y + (gt?.ty ?: 0f))
        if (gt != null) {
            if (gt.rotateDeg != 0f) nodeMatrix.preRotate(gt.rotateDeg, n.width * 0.5f, effH * 0.5f)
            if (gt.scale != 1f) nodeMatrix.preScale(gt.scale, gt.scale, n.width * 0.5f, effH * 0.5f)
        }
        if (column != null &&
            !rectInsideLocalBox(nodeMatrix, 0f, 0f, column.colW, maxOf(effH, viewHeightDp), l, t, r, b, 0f)
        ) {
            return false
        }
        val opaque = ((n.bgColor ushr 24) and 0xFF) >= 0xF0 && effAlpha >= 0.99f
        if (opaque && rectInsideLocalBox(nodeMatrix, 0f, 0f, n.width, effH, l, t, r, b, 1f)) return true
        if (depth >= 4) return false
        if (n.isScrollable && !rectInsideLocalBox(nodeMatrix, 0f, 0f, n.width, effH, l, t, r, b, 0f)) {
            return false
        }
        if (!n.isScrollable && n.clipEnabled &&
            !rectInsideLocalBox(nodeMatrix, n.clipX, n.clipY, n.clipX + n.clipW, n.clipY + n.clipH, l, t, r, b, 0f)
        ) {
            return false
        }
        val childMatrix = if (n.isScrollable && n.scrollY != 0f) {
            Matrix(nodeMatrix).apply { preTranslate(0f, -n.scrollY) }
        } else {
            nodeMatrix
        }
        for (c in n.children) {
            if (subtreeCovers(c, childMatrix, effAlpha, l, t, r, b, depth + 1, transformFor, viewHeightDp)) return true
        }
        return false
    }

    private fun readUtf8(buf: ByteBuffer): String {
        val len = buf.int
        if (len <= 0) return ""
        if (len > utf8Scratch.size) {
            utf8Scratch = ByteArray(len.coerceAtLeast(utf8Scratch.size * 2))
        }
        buf.get(utf8Scratch, 0, len)
        return String(utf8Scratch, 0, len, StandardCharsets.UTF_8)
    }
}

/**
 * Bounded async image loader with target-size downsampling, RGB_565 opaque decode,
 * background prepareToDraw(), and per-frame coalesced UI notifications.
 */
class ImageStore(
    private val assets: AssetManager,
    // The address an image URL is fetched from: the URL itself, or a local-dev build's
    // `--origin` rewrite of it. Images are cached under the URL the plan names.
    private val address: (String) -> String,
    private val onBatchReady: () -> Unit,
) {
    private val cache = object : LruCache<String, Bitmap>(12 * 1024 * 1024) {
        override fun sizeOf(key: String, value: Bitmap): Int = value.allocationByteCount
    }
    private val inFlight = ConcurrentHashMap.newKeySet<String>()
    private val failedAssets = ConcurrentHashMap.newKeySet<String>()
    private val pendingUrls = ConcurrentLinkedQueue<String>()
    private val notifyScheduled = AtomicBoolean(false)
    private val pool = Executors.newFixedThreadPool(4)

    fun drainReadyUrls(out: MutableList<String>) {
        notifyScheduled.set(false)
        while (true) {
            val url = pendingUrls.poll() ?: break
            out.add(url)
        }
    }

    private fun bundledAssetPath(url: String): String? {
        var path = url
        while (path.startsWith("./")) {
            path = path.removePrefix("./")
        }
        val stripped = path.removePrefix("assets/")
        if (stripped == path || stripped.isEmpty() || stripped.startsWith("/") || stripped.contains('\\')) {
            return null
        }
        val parts = stripped.split('/')
        if (parts.any { it.isEmpty() || it == "." || it == ".." || it.startsWith('.') }) return null
        return "app_assets/$stripped"
    }

    private fun decodeAssetBitmap(assetPath: String, targetW: Int, targetH: Int): Bitmap? {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        assets.open(assetPath).use { input ->
            BitmapFactory.decodeStream(input, null, bounds)
        }
        var sample = 1
        if (bounds.outWidth > 0 && bounds.outHeight > 0) {
            while ((bounds.outWidth / (sample * 2)) >= targetW &&
                (bounds.outHeight / (sample * 2)) >= targetH
            ) {
                sample *= 2
            }
        }
        val isOpaqueJpeg = bounds.outMimeType == "image/jpeg"
        val opts = BitmapFactory.Options().apply {
            inSampleSize = sample
            inPreferredConfig = if (isOpaqueJpeg) Bitmap.Config.RGB_565 else Bitmap.Config.ARGB_8888
        }
        return assets.open(assetPath).use { input ->
            BitmapFactory.decodeStream(input, null, opts)
        }
    }

    fun getOrFetch(url: String, reqWidthPx: Int, reqHeightPx: Int): Bitmap? {
        val isHttp = url.startsWith("http://") || url.startsWith("https://")
        val assetPath = if (isHttp) null else bundledAssetPath(url)
        if (!isHttp && assetPath == null) return null
        cache.get(url)?.let { return it }
        if (assetPath != null && failedAssets.contains(url)) return null
        if (!inFlight.add(url)) return null
        val targetW = reqWidthPx.coerceIn(32, 1080)
        val targetH = reqHeightPx.coerceIn(32, 1080)
        pool.execute {
            try {
                val bmp = if (assetPath != null) {
                    decodeAssetBitmap(assetPath, targetW, targetH)
                } else {
                    val conn = URL(address(url)).openConnection() as HttpURLConnection
                    conn.connectTimeout = 4000
                    conn.readTimeout = 4000
                    conn.useCaches = true
                    val bytes = try {
                        conn.inputStream.use { input ->
                            val out = ByteArrayOutputStream(16 * 1024)
                            val tmp = ByteArray(8192)
                            while (true) {
                                val n = input.read(tmp)
                                if (n <= 0) break
                                out.write(tmp, 0, n)
                            }
                            out.toByteArray()
                        }
                    } finally {
                        conn.disconnect()
                    }
                    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
                    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
                    var sample = 1
                    if (bounds.outWidth > 0 && bounds.outHeight > 0) {
                        while ((bounds.outWidth / (sample * 2)) >= targetW &&
                            (bounds.outHeight / (sample * 2)) >= targetH
                        ) {
                            sample *= 2
                        }
                    }
                    val isOpaqueJpeg = bounds.outMimeType == "image/jpeg"
                    val opts = BitmapFactory.Options().apply {
                        inSampleSize = sample
                        inPreferredConfig = if (isOpaqueJpeg) Bitmap.Config.RGB_565 else Bitmap.Config.ARGB_8888
                    }
                    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)
                }
                if (bmp != null) {
                    bmp.prepareToDraw()
                    cache.put(url, bmp)
                    pendingUrls.add(url)
                    if (notifyScheduled.compareAndSet(false, true)) {
                        onBatchReady()
                    }
                } else if (assetPath != null && failedAssets.size < 1024) {
                    failedAssets.add(url)
                }
            } catch (_: Throwable) {
                if (assetPath != null && failedAssets.size < 1024) {
                    failedAssets.add(url)
                }
            } finally {
                inFlight.remove(url)
            }
        }
        return null
    }

    fun shutdown() {
        pool.shutdownNow()
        cache.evictAll()
        failedAssets.clear()
    }
}

package exact.android

import android.graphics.Bitmap
import android.graphics.Matrix
import android.graphics.BitmapShader
import android.graphics.RenderNode
import android.text.StaticLayout
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.StandardCharsets

const val KIND_BOX = 0
const val KIND_TEXT = 1
const val KIND_PRESSABLE = 2
const val KIND_BUTTON = 3
const val KIND_FIELD = 4
const val KIND_SCROLL = 5
const val KIND_IMAGE = 6
const val KIND_VIDEO = 7

const val FLAG_PRESSABLE = 1 shl 0
const val FLAG_EDITABLE = 1 shl 1
const val FLAG_FOCUSABLE = 1 shl 2
const val FLAG_SCROLLS = 1 shl 3
const val FLAG_DISABLED = 1 shl 4
const val FLAG_FIELD_POLICY = 1 shl 5
const val FLAG_FIELD_READONLY = 1 shl 9
const val FLAG_FIELD_INPUT = 1 shl 10
const val FLAG_FIELD_CHANGE = 1 shl 11
const val FLAG_FIELD_FOCUS = 1 shl 12
const val FLAG_FIELD_BLUR = 1 shl 13
const val FLAG_FIELD_SUBMIT = 1 shl 16
const val FLAG_FIELD_MULTILINE = 1 shl 19
const val FLAG_AX_SELECTED = 1 shl 20
const val FLAG_AX_CHECKED = 1 shl 21
const val FLAG_AX_PRESSED = 1 shl 22
const val FLAG_AX_EXPANDED = 1 shl 23
const val FLAG_AX_HIDDEN = 1 shl 24
const val FLAG_COVERED = 1 shl 25
const val FLAG_DIALOG_ROOT = 1 shl 26
const val FLAG_POINTER_NONE = 1 shl 27

// Maximum scene depth supported across Android traversals and ancestor walks,
// matching the Contract parser's 256-level nesting ceiling.
const val MAX_SCENE_DEPTH = 256

// Canonical `exact_scene::Role` wire ordinals (`scene/tables/scene.json`).
const val ROLE_NONE = 0
const val ROLE_TEXT = 1
const val ROLE_HEADING = 2
const val ROLE_BUTTON = 3
const val ROLE_TEXTBOX = 4
const val ROLE_LIST = 5
const val ROLE_IMAGE = 6
const val ROLE_CHECKBOX = 15
const val ROLE_COMBOBOX = 18
const val ROLE_LINK = 39
const val ROLE_LISTBOX = 40
const val ROLE_MENUITEM_CHECKBOX = 50
const val ROLE_MENUITEM_RADIO = 51
const val ROLE_OPTION = 55
const val ROLE_PROGRESSBAR = 57
const val ROLE_RADIO = 58
const val ROLE_SEARCHBOX = 66
const val ROLE_SLIDER = 70
const val ROLE_SPINBUTTON = 71
const val ROLE_SWITCH = 77
const val ROLE_TAB = 78
const val ROLE_TABLIST = 80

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
    var fontFamily: Int = 0
    var italic: Boolean = false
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
    var hasFieldHints: Boolean = false
    var fieldHints: Int = 0
    var placeholderColor: Int = 0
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
    var scrollX: Float = 0f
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
    val isFieldReadonly: Boolean get() = (flags and FLAG_FIELD_READONLY) != 0
    val isReadonlyField: Boolean get() = isFieldReadonly
    val hasFieldPolicy: Boolean get() = (flags and FLAG_FIELD_POLICY) != 0
    val listensFieldFocus: Boolean get() = (flags and FLAG_FIELD_FOCUS) != 0
    val listensFieldBlur: Boolean get() = (flags and FLAG_FIELD_BLUR) != 0
    val acceptsSubmit: Boolean get() = (flags and FLAG_FIELD_SUBMIT) != 0
    val isFieldMultiline: Boolean get() = (flags and FLAG_FIELD_MULTILINE) != 0
    val isAxSelected: Boolean get() = (flags and FLAG_AX_SELECTED) != 0
    val isAxChecked: Boolean get() = (flags and FLAG_AX_CHECKED) != 0
    val isAxPressed: Boolean get() = (flags and FLAG_AX_PRESSED) != 0
    val isAxExpanded: Boolean get() = (flags and FLAG_AX_EXPANDED) != 0
    val isAxHidden: Boolean get() = (flags and FLAG_AX_HIDDEN) != 0
    val isCovered: Boolean get() = (flags and FLAG_COVERED) != 0
    val isDialogRoot: Boolean get() = (flags and FLAG_DIALOG_ROOT) != 0
    val isPointerNone: Boolean get() = (flags and FLAG_POINTER_NONE) != 0
    val maxScrollX: Float get() = (contentWidth - width).coerceAtLeast(0f)
    val maxScrollY: Float get() = (contentHeight - height).coerceAtLeast(0f)
    val canScrollX: Boolean get() = isScrollable && maxScrollX > 0.5f
    val canScrollY: Boolean get() = isScrollable && maxScrollY > 0.5f

    fun reset(newId: Int) {
        id = newId
        generation = 0; kind = KIND_BOX; role = 0; flags = 0; parentId = 0
        x = 0f; y = 0f; width = 0f; height = 0f
        bgColor = 0; borderTop = 0f; borderRight = 0f; borderBottom = 0f; borderLeft = 0f
        borderColorTop = 0; borderColorRight = 0; borderColorBottom = 0; borderColorLeft = 0
        radiusTL = 0f; radiusTR = 0f; radiusBR = 0f; radiusBL = 0f
        textColor = 0; fontSize = 0f; fontWeight = 400; fontFamily = 0; italic = false; lineHeight = 0f
        textAlign = 0; tabularNums = false; opacity = 1f; objectFit = FIT_FILL
        clipEnabled = false; clipX = 0f; clipY = 0f; clipW = 0f; clipH = 0f
        contentWidth = 0f; contentHeight = 0f
        quietLo = Float.POSITIVE_INFINITY; quietHi = Float.NEGATIVE_INFINITY
        inert = false; children = EMPTY_INTS
        text = ""; label = ""; testId = ""; imageUrl = ""; placeholder = ""
        hasFieldHints = false; fieldHints = 0; placeholderColor = 0
        gestureSpec = ""
        gestureStyleMask = 0; gestureAuthoredTx = 0f; gestureAuthoredTy = 0f
        gestureAuthoredScale = 1f; gestureAuthoredRot = 0f; gestureAuthoredOpacity = 1f; gestureAuthoredHeight = 0f
        isReorderHandle = false; reorderHandleDisabled = false; reorderRowNode = 0; reorderListNode = 0
        scrollX = 0f; scrollY = 0f; renderDirty = true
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
    internal val transforms = ExactTransforms()
    val gestureAncestors = HashSet<Int>(32)
    val reorderLists = ArrayList<ReorderListMeta>(4)
    val reorderHandles = ArrayList<ReorderHandleMeta>(32)
    val entries = ArrayList<SceneEntry>(8)
    val entryByNode = HashMap<Int, SceneEntry>(8)
    internal val tier2 = Tier2Host()
    var editableChanged: Boolean = true
    var gesturesChanged: Boolean = true
    var gesturesVersion: Int = 0
    var entriesChanged: Boolean = true
    var videoTailHook: ((ByteBuffer) -> Unit)? = null
    var videoClearHook: ((Boolean) -> Unit)? = null
    var dialogTailHook: ((ByteBuffer) -> Unit)? = null
    var dialogClearHook: (() -> Unit)? = null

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

    /** Clear a partially mutated scene after a decode failure before requesting a whole snapshot (`LLP 1247.000` D2). */
    fun resetOnDecodeFailure() {
        revision = 0L
        generation = 0
        roots = SceneNode.EMPTY_INTS
        for (old in nodes.values) recycleNode(old)
        nodes.clear()
        imageNodesByUrl.clear()
        editableIds.clear()
        scrollableIds.clear()
        scrollAncestors.clear()
        gestureNodeIds.clear()
        transforms.clear()
        gestureAncestors.clear()
        reorderLists.clear()
        reorderHandles.clear()
        dirtyVisual.clear()
        dirtyPos.clear()
        tier2.clear()
        videoClearHook?.invoke(true)
        dialogClearHook?.invoke()
        editableChanged = true
        gesturesChanged = true
        gesturesVersion++
        entriesChanged = true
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
            transforms.clear()
            gestureAncestors.clear()
            reorderLists.clear()
            reorderHandles.clear()
            tier2.clear()
            videoClearHook?.invoke(false)
            dialogClearHook?.invoke()
        } else {
            for (id in removedIds) {
                val old = nodes.remove(id)
                tier2.removeNode(id)
                if (editableIds.remove(id)) editableChanged = true
                if (scrollableIds.remove(id)) scrollableTopologyChanged = true
                if (transforms.removeNode(id)) gesturesChanged = true
                if (gestureNodeIds.remove(id)) gesturesChanged = true
                if (old != null) {
                    if (old.imageUrl.isNotEmpty()) {
                        val set = imageNodesByUrl[old.imageUrl]
                        if (set != null) {
                            set.remove(id)
                            if (set.isEmpty()) imageNodesByUrl.remove(old.imageUrl)
                        }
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
                if (node.isScrollable) {
                    node.scrollX = 0f
                    node.scrollY = 0f
                }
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
            check(!isNew || (mask and MASK_GEOM) != 0) {
                "unknown partial node $id arrived without MASK_GEOM (mask=$mask)"
            }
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
            val oldFontFamily = node.fontFamily
            val oldItalic = node.italic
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
                node.flags = (buf.int and FLAG_POINTER_NONE.inv()) or (node.flags and FLAG_POINTER_NONE)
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
                val textFlags = buf.get().toInt() and 0xFF
                node.tabularNums = (textFlags and 1) != 0
                node.italic = (textFlags and 2) != 0
                node.flags = if ((textFlags and 4) != 0) {
                    node.flags or FLAG_POINTER_NONE
                } else {
                    node.flags and FLAG_POINTER_NONE.inv()
                }
                node.opacity = buf.float
                node.objectFit = buf.get().toInt() and 0xFF
                node.fontFamily = buf.short.toInt() and 0xFFFF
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
                val hasHints = buf.get().toInt() and 0xFF
                if (hasHints == 1) {
                    node.hasFieldHints = true
                    node.fieldHints = buf.int
                    node.placeholderColor = buf.int
                } else {
                    check(hasHints == 0) { "unexpected field_hints tag $hasHints" }
                    node.hasFieldHints = false
                    node.fieldHints = 0
                    node.placeholderColor = 0
                }
            }

            if (node.isEditable) {
                editableIds.add(id)
                editableChanged = true
            } else if (editableIds.remove(id)) {
                editableChanged = true
            }
            if (node.isScrollable) {
                if (scrollableIds.add(id) || oldParent != node.parentId) scrollableTopologyChanged = true
                node.scrollX = node.scrollX.coerceIn(0f, node.maxScrollX)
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
                oldFontFamily != node.fontFamily ||
                oldItalic != node.italic ||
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
                if (oldUrl.isNotEmpty()) {
                    val set = imageNodesByUrl[oldUrl]
                    if (set != null) {
                        set.remove(id)
                        if (set.isEmpty()) imageNodesByUrl.remove(oldUrl)
                    }
                }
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
                oldFontFamily != node.fontFamily ||
                oldItalic != node.italic ||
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
                while (cur != 0 && steps < MAX_SCENE_DEPTH) {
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
        if (gesturesChanged) {
            gesturesVersion++
        }
        rebuildGestureAncestors()
        entries.clear()
        entryByNode.clear()
        if (buf.remaining() >= 4) {
            val pos = buf.position()
            val magic = buf.int
            if (magic == ENTRIES_TAIL_MAGIC) {
                check(buf.remaining() >= 4) { "truncated ENTR entries tail count" }
                val count = buf.int
                check(count >= 0 && count <= buf.remaining() / 36) {
                    "truncated ENTR entries tail: count=$count remaining=${buf.remaining()}"
                }
                for (i in 0 until count) {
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
        videoTailHook?.invoke(buf)
        if (transforms.applyTail(buf, this)) rebuildGestureAncestors()
        dialogTailHook?.invoke(buf)
        check(!buf.hasRemaining()) { "unconsumed scene delta tail bytes: ${buf.remaining()}" }
    }

    private fun rebuildGestureAncestors() {
        gestureAncestors.clear()
        fun markAncestors(startId: Int) {
            var cur = nodes[startId]?.parentId ?: 0
            var steps = 0
            while (cur != 0 && steps < MAX_SCENE_DEPTH) {
                if (!gestureAncestors.add(cur)) break
                cur = nodes[cur]?.parentId ?: 0
                steps++
            }
        }
        for (gid in gestureNodeIds) markAncestors(gid)
        transforms.forEachNodeId { tid -> markAncestors(tid) }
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
        while (steps < MAX_SCENE_DEPTH) {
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
        if (node.kind == KIND_FIELD || node.isEditable) return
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
        rootOverride: Int = 0,
    ): Boolean {
        val chain = IntArray(MAX_SCENE_DEPTH)
        var depth = 0
        var at = id
        while (at != 0 && depth < MAX_SCENE_DEPTH) {
            chain[depth++] = at
            if (rootOverride != 0 && at == rootOverride) break
            at = nodes[at]?.parentId ?: return false
        }
        val parentMatrix = Matrix()
        var parentAlpha = 1f
        val topIdx = depth - 1
        if (rootOverride != 0) {
            val rootNode = nodes[rootOverride] ?: return false
            if (chain[topIdx] != rootOverride) return false
            val rootColX = columnOf(rootOverride)?.colX ?: 0f
            parentMatrix.preTranslate(
                -rootNode.x - rootColX - transforms.dx(rootNode),
                -rootNode.y - transforms.dy(rootNode),
            )
        }
        for (i in topIdx downTo 0) {
            val childId = chain[i]
            val siblings = if (i == topIdx) {
                if (rootOverride != 0) intArrayOf(rootOverride) else roots
            } else {
                nodes[chain[i + 1]]?.children ?: return false
            }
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
            parentMatrix.preTranslate(
                cur.x + (columnOf(childId)?.colX ?: 0f) + transforms.dx(cur) + (gt?.tx ?: 0f),
                cur.y + transforms.dy(cur) + (gt?.ty ?: 0f),
            )
            if (gt != null) {
                if (gt.rotateDeg != 0f) parentMatrix.preRotate(gt.rotateDeg, cur.width * 0.5f, curH * 0.5f)
                if (gt.scale != 1f) parentMatrix.preScale(gt.scale, gt.scale, cur.width * 0.5f, curH * 0.5f)
            }
            if (cur.isScrollable && (cur.scrollX != 0f || cur.scrollY != 0f)) {
                parentMatrix.preTranslate(-cur.scrollX, -cur.scrollY)
            }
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
        if (n.isCovered || n.isDialogRoot || effAlpha <= 0f || n.width <= 0f || effH <= 0f) return false
        val column = columnOf(id)
        val nodeMatrix = Matrix(parentMatrix)
        nodeMatrix.preTranslate(
            n.x + (column?.colX ?: 0f) + transforms.dx(n) + (gt?.tx ?: 0f),
            n.y + transforms.dy(n) + (gt?.ty ?: 0f),
        )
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
        val childMatrix = if (n.isScrollable && (n.scrollX != 0f || n.scrollY != 0f)) {
            Matrix(nodeMatrix).apply { preTranslate(-n.scrollX, -n.scrollY) }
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

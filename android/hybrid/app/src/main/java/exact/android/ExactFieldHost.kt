package exact.android

import android.content.Context
import android.graphics.drawable.GradientDrawable
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.text.method.KeyListener
import android.util.TypedValue
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.accessibility.AccessibilityNodeInfo
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputConnectionWrapper
import android.widget.EditText
import android.widget.FrameLayout
import kotlin.math.roundToInt

/**
 * Session-owned native Android `EditText` host (`LLP 1172.015` E8–E9, `LLP 1246.000` D4).
 *
 * Projects `FieldHints` traits (keyboard, capitalization, return key, secure entry, autofill,
 * placeholder colour), enforces E9 queued-edit + `InputConnection` composition-end fencing,
 * captures password privacy on the UI thread, and gates `Event::Submit` behind preceding edits.
 */
internal class ExactFieldHost(
    private val context: Context,
    private val packageName: String,
    private val rootLayout: FrameLayout,
    private val scene: SceneState,
    private val canvasView: ExactCanvasView?,
    private val fonts: ExactFontRegistry? = null,
    private val onDispatchText: (
        nodeId: Int,
        rev: Long,
        gen: Int,
        value: String,
        secure: Boolean,
        onSettled: (generation: Int, accepted: Boolean, engineQueued: Boolean) -> Unit,
    ) -> Unit,
    private val onDispatchSubmit: (
        nodeId: Int,
        rev: Long,
        gen: Int,
        flushText: String?,
        secure: Boolean,
        onSettled: (generation: Int, accepted: Boolean, engineQueued: Boolean) -> Unit,
    ) -> Unit,
    private val onDispatchFocus: (
        nodeId: Int,
        rev: Long,
        gen: Int,
        hasFocus: Boolean,
    ) -> Unit,
) {
    private val bindings = HashMap<Int, FieldBinding>(4)

    internal class ExactEditText(context: Context) : EditText(context) {
        var onCompositionChanged: (() -> Unit)? = null

        override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection? {
            val base = super.onCreateInputConnection(outAttrs) ?: return null
            return object : InputConnectionWrapper(base, true) {
                override fun finishComposingText(): Boolean {
                    val ok = super.finishComposingText()
                    onCompositionChanged?.invoke()
                    return ok
                }

                override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
                    val ok = super.commitText(text, newCursorPosition)
                    onCompositionChanged?.invoke()
                    return ok
                }

                override fun setComposingText(text: CharSequence?, newCursorPosition: Int): Boolean {
                    val ok = super.setComposingText(text, newCursorPosition)
                    onCompositionChanged?.invoke()
                    return ok
                }
            }
        }

        override fun onSelectionChanged(selStart: Int, selEnd: Int) {
            super.onSelectionChanged(selStart, selEnd)
            onCompositionChanged?.invoke()
        }
    }

    private class FieldBinding(val view: ExactEditText, val defaultKeyListener: KeyListener?) {
        var generation: Int = Int.MIN_VALUE
        var leftPx: Int = Int.MIN_VALUE
        var topPx: Int = Int.MIN_VALUE
        var widthPx: Int = -1
        var heightPx: Int = -1
        var bgColor: Int = 0
        var radiusPx: Float = -1f
        var borderPx: Int = -1
        var borderColor: Int = 0
        var fontSize: Float = -1f
        var fontFamily: Int = -1
        var fontWeight: Int = -1
        var italic: Boolean = false
        var textColor: Int = 0
        var hintColor: Int = 0
        var hint: String = ""
        var contentDesc: String = ""
        var testId: String = ""
        var hasHints: Boolean = false
        var fieldHints: Int = Int.MIN_VALUE
        var placeholderColor: Int = 0
        var acceptsSubmit: Boolean = false
        var isDisabled: Boolean = false
        var isReadonly: Boolean = false
        var isMultiline: Boolean = false
        var changeOnlyMode: Boolean = false
        var isSecure: Boolean = false
        var suppressWatch: Boolean = false
        var pendingTextPosts: Int = 0
        var engineEditQueued: Boolean = false
        var lastDispatchedText: String = ""
        var lastAppliedEngineText: String = ""
        var pendingEngineText: String? = null
        var hasPendingEngineText: Boolean = false
        var changeDraftDirty: Boolean = false
        var changeDraftOriginal: String = ""
        var deferredInputTypeHints: Int? = null
    }

    fun sync(darkMode: Boolean) {
        if (scene.editableIds.isEmpty() && bindings.isEmpty()) return
        val density = context.resources.displayMetrics.density
        val rootOverride = canvasView?.renderRootOverride ?: 0
        syncEditableIds(darkMode, density, rootOverride, promptOnly = false)
    }

    /**
     * Synchronize editable `<input>` descendants inside a native prompt `AlertDialog` directly
     * into [rootLayout] without painting the surrounding alert subtree (`ExactCanvasView`),
     * matching Apple's `alert.addTextField` adoption.
     */
    fun syncPromptDialogFields(dialogNodeId: Int, darkMode: Boolean) {
        if (scene.editableIds.isEmpty() && bindings.isEmpty()) return
        val density = context.resources.displayMetrics.density
        syncEditableIds(darkMode, density, dialogNodeId, promptOnly = true)
    }

    private fun syncEditableIds(
        darkMode: Boolean,
        density: Float,
        rootOverride: Int,
        promptOnly: Boolean,
    ) {
        val live = HashSet<Int>(scene.editableIds.size)
        var promptStackY = 0f

        val orderedIds = if (promptOnly) {
            val found = ArrayList<Int>(4)
            collectPromptFieldsInOrder(rootOverride, found, 0)
            found
        } else {
            scene.editableIds
        }

        for (id in orderedIds) {
            val node = scene.nodes[id] ?: continue
            if (node.inert || node.isCovered || (node.isDialogRoot && rootOverride != id) || node.opacity <= 0f || node.width <= 0f || node.height <= 0f) continue

            var absX = if (rootOverride != 0 && id == rootOverride) 0f else node.x + (scene.columnOf(id)?.colX ?: 0f) + scene.transforms.dx(node)
            var absY = if (rootOverride != 0 && id == rootOverride) 0f else node.y + scene.transforms.dy(node)
            var hidden = false
            var matchedOverride = rootOverride == 0 || id == rootOverride
            var pid = if (rootOverride != 0 && id == rootOverride) 0 else node.parentId
            var depth = 1
            while (pid != 0 && depth < MAX_SCENE_DEPTH) {
                val p = scene.nodes[pid]
                if (p == null || p.inert || p.isCovered || p.opacity <= 0f) {
                    hidden = true
                    break
                }
                if (rootOverride != 0 && pid == rootOverride) {
                    if (p.isScrollable) {
                        absX -= p.scrollX
                        absY -= p.scrollY
                    }
                    matchedOverride = true
                    break
                }
                if (p.isDialogRoot) {
                    hidden = true
                    break
                }
                absX += p.x + (scene.columnOf(pid)?.colX ?: 0f) + scene.transforms.dx(p) - if (p.isScrollable) p.scrollX else 0f
                absY += p.y + scene.transforms.dy(p) - if (p.isScrollable) p.scrollY else 0f
                pid = p.parentId
                depth++
            }
            if (hidden || !matchedOverride) continue
            val cv = canvasView
            if (!promptOnly && cv != null && scene.coveredByLaterSibling(
                    id,
                    absX,
                    absY,
                    absX + node.width,
                    absY + node.height,
                    cv::gestureTransform,
                    cv.height / density,
                    rootOverride = rootOverride,
                )
            ) continue

            live.add(id)
            val isNewBinding = !bindings.containsKey(id)
            val binding = bindings.getOrPut(id) { createBinding(id, node, density) }

            if (binding.generation != node.generation) {
                binding.generation = node.generation
                binding.pendingTextPosts = 0
                binding.engineEditQueued = false
                binding.pendingEngineText = null
                binding.hasPendingEngineText = false
                binding.changeDraftDirty = false
                binding.changeDraftOriginal = node.text
                binding.lastAppliedEngineText = node.text
                binding.lastDispatchedText = node.text
                setEditTextSafely(binding, node.text, preserveCursor = false)
            }

            if (promptOnly) {
                val fieldH = node.height.coerceAtLeast(44f)
                syncPromptGeometry(binding, promptStackY, fieldH, density)
                promptStackY += fieldH + 8f
            } else {
                syncGeometry(binding, absX, absY, node.width, node.height, density)
            }
            syncVisualStyle(binding, node, darkMode, density)
            syncTraitsAndPolicy(binding, node, forceApply = isNewBinding)
            reconcileEngineText(binding, node.text)

            if (isNewBinding) {
                installListeners(id, binding)
            }
        }

        val it = bindings.entries.iterator()
        while (it.hasNext()) {
            val entry = it.next()
            if (!live.contains(entry.key)) {
                retireBinding(entry.value)
                it.remove()
            }
        }
    }

    private fun collectPromptFieldsInOrder(nodeId: Int, out: MutableList<Int>, depth: Int) {
        if (depth >= MAX_SCENE_DEPTH) return
        val node = scene.nodes[nodeId] ?: return
        if (depth > 0 && node.isDialogRoot) return
        if (node.isEditable) {
            out.add(nodeId)
            return
        }
        for (cid in node.children) {
            collectPromptFieldsInOrder(cid, out, depth + 1)
        }
    }

    private fun syncPromptGeometry(
        binding: FieldBinding,
        topDp: Float,
        heightDp: Float,
        density: Float,
    ) {
        val hPx = (heightDp * density).roundToInt().coerceAtLeast(1)
        val tPx = (topDp * density).roundToInt()
        if (binding.leftPx != 0 || binding.topPx != tPx || binding.widthPx != FrameLayout.LayoutParams.MATCH_PARENT || binding.heightPx != hPx) {
            binding.leftPx = 0
            binding.topPx = tPx
            binding.widthPx = FrameLayout.LayoutParams.MATCH_PARENT
            binding.heightPx = hPx
            val lp = (binding.view.layoutParams as? FrameLayout.LayoutParams)
                ?: FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, hPx)
            lp.width = FrameLayout.LayoutParams.MATCH_PARENT
            lp.height = hPx
            lp.leftMargin = 0
            lp.topMargin = tPx
            binding.view.layoutParams = lp
        }
    }

    /** Compute total container height (in dp) needed for stacked prompt fields inside [dialogNodeId]. */
    fun promptStackHeightDp(dialogNodeId: Int): Float {
        val found = ArrayList<Int>(4)
        collectPromptFieldsInOrder(dialogNodeId, found, 0)
        var total = 0f
        var count = 0
        for (id in found) {
            val node = scene.nodes[id] ?: continue
            if (node.inert || node.isCovered || node.opacity <= 0f || node.width <= 0f || node.height <= 0f) continue
            if (count > 0) total += 8f
            total += node.height.coerceAtLeast(44f)
            count++
        }
        return total.coerceAtLeast(48f)
    }

    private fun createBinding(id: Int, node: SceneNode, density: Float): FieldBinding {
        val edit = ExactEditText(context).apply {
            accessibilityDelegate = object : View.AccessibilityDelegate() {
                override fun onInitializeAccessibilityNodeInfo(
                    host: View,
                    info: AccessibilityNodeInfo,
                ) {
                    super.onInitializeAccessibilityNodeInfo(host, info)
                    val testId = bindings[id]?.testId.orEmpty()
                    if (testId.isNotEmpty()) info.viewIdResourceName = "$packageName:id/$testId"
                }
            }
            // Apply single/multiline geometry BEFORE password/inputType configuration (`LLP 1246.000` D4, `LLP 1245.000` S2).
            val multiline = node.isFieldMultiline
            isSingleLine = !multiline
            gravity = if (multiline) Gravity.TOP or Gravity.START else Gravity.CENTER_VERTICAL
            val padH = (10 * density).roundToInt()
            val padV = if (multiline) (8 * density).roundToInt() else 0
            setPadding(padH, padV, padH, padV)
        }
        val binding = FieldBinding(edit, edit.keyListener)
        binding.isMultiline = node.isFieldMultiline
        binding.generation = node.generation
        binding.lastAppliedEngineText = node.text
        binding.lastDispatchedText = node.text
        binding.changeDraftOriginal = node.text
        setEditTextSafely(binding, node.text, preserveCursor = false)
        rootLayout.addView(edit)
        return binding
    }

    private fun installListeners(id: Int, binding: FieldBinding) {
        val edit = binding.view
        edit.onCompositionChanged = {
            if (!isComposing(edit)) {
                binding.deferredInputTypeHints?.let { deferred ->
                    binding.deferredInputTypeHints = null
                    applyInputType(binding, deferred)
                }
                if (!binding.changeOnlyMode) {
                    val value = edit.text?.toString() ?: ""
                    val target = scene.nodes[id]
                    if (target != null && !target.inert && !target.isDisabled && !target.isReadonlyField &&
                        value != binding.lastDispatchedText
                    ) {
                        dispatchLiveTextEdit(id, binding, target, value)
                    }
                }
                maybeReleaseHeldEngineText(binding)
            }
        }
        edit.setOnFocusChangeListener { _, hasFocus ->
            val target = scene.nodes[id]
            if (!hasFocus) {
                if (binding.changeOnlyMode && binding.changeDraftDirty) {
                    flushChangeDraft(id, binding)
                } else if (target != null && !target.inert && !target.isDisabled && !target.isReadonlyField) {
                    val live = edit.text?.toString() ?: ""
                    if (live != binding.lastDispatchedText) {
                        dispatchLiveTextEdit(id, binding, target, live)
                    }
                }
                maybeReleaseHeldEngineText(binding)
            } else {
                binding.changeDraftOriginal = edit.text?.toString() ?: ""
            }
            if (target != null && !target.inert && !target.isDisabled) {
                val shouldSend = !target.hasFieldPolicy ||
                    (if (hasFocus) target.listensFieldFocus else target.listensFieldBlur)
                if (shouldSend) {
                    onDispatchFocus(id, scene.revision, target.generation, hasFocus)
                }
            }
        }
        edit.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}
            override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {}
            override fun afterTextChanged(s: Editable?) {
                if (binding.suppressWatch) return
                val value = s?.toString() ?: ""
                if (binding.changeOnlyMode) {
                    binding.changeDraftDirty = (value != binding.changeDraftOriginal)
                    return
                }
                val composing = s != null && BaseInputConnection.getComposingSpanStart(s) >= 0
                if (!ExactActivity.shouldDispatchFieldEdit(composing, value, binding.lastDispatchedText)) {
                    if (!composing) maybeReleaseHeldEngineText(binding)
                    return
                }
                val target = scene.nodes[id] ?: return
                if (target.inert || target.isDisabled || target.isReadonlyField) return
                dispatchLiveTextEdit(id, binding, target, value)
            }
        })
        edit.setOnEditorActionListener { v, actionId, event ->
            val target = scene.nodes[id] ?: return@setOnEditorActionListener false
            if (!binding.acceptsSubmit || target.isDisabled || target.isReadonlyField) {
                return@setOnEditorActionListener false
            }
            if (event != null) {
                val key = event.keyCode
                if (key != KeyEvent.KEYCODE_ENTER && key != KeyEvent.KEYCODE_NUMPAD_ENTER) {
                    return@setOnEditorActionListener false
                }
                if (event.action == KeyEvent.ACTION_DOWN) {
                    return@setOnEditorActionListener true
                }
                if (event.action != KeyEvent.ACTION_UP || event.repeatCount > 0) {
                    return@setOnEditorActionListener true
                }
            } else {
                val action = if (actionId == EditorInfo.IME_NULL) {
                    v.imeOptions and EditorInfo.IME_MASK_ACTION
                } else {
                    actionId
                }
                val isSubmitAction = action == EditorInfo.IME_ACTION_DONE ||
                    action == EditorInfo.IME_ACTION_GO ||
                    action == EditorInfo.IME_ACTION_SEARCH ||
                    action == EditorInfo.IME_ACTION_SEND ||
                    action == EditorInfo.IME_ACTION_NEXT ||
                    action == EditorInfo.IME_ACTION_UNSPECIFIED
                if (!isSubmitAction) {
                    return@setOnEditorActionListener false
                }
            }
            commitAndSubmit(id, binding, target)
            true
        }
    }

    private fun dispatchLiveTextEdit(
        id: Int,
        binding: FieldBinding,
        target: SceneNode,
        value: String,
    ) {
        val rev = scene.revision
        val gen = target.generation
        val secureAtCapture = binding.isSecure
        binding.lastDispatchedText = value
        binding.pendingTextPosts += 1
        onDispatchText(id, rev, gen, value, secureAtCapture) { settledGen, _, queued ->
            if (binding.generation == settledGen) {
                binding.pendingTextPosts = (binding.pendingTextPosts - 1).coerceAtLeast(0)
                binding.engineEditQueued = queued
                maybeReleaseHeldEngineText(binding)
            }
        }
    }

    private fun flushChangeDraft(id: Int, binding: FieldBinding) {
        val target = scene.nodes[id] ?: return
        val value = binding.view.text?.toString() ?: ""
        binding.changeDraftDirty = false
        if (value == binding.changeDraftOriginal || target.isDisabled || target.isReadonlyField) {
            return
        }
        val rev = scene.revision
        val gen = target.generation
        val secureAtCapture = binding.isSecure
        binding.changeDraftOriginal = value
        binding.lastDispatchedText = value
        binding.pendingTextPosts += 1
        onDispatchText(id, rev, gen, value, secureAtCapture) { settledGen, _, queued ->
            if (binding.generation == settledGen) {
                binding.pendingTextPosts = (binding.pendingTextPosts - 1).coerceAtLeast(0)
                binding.engineEditQueued = queued
                maybeReleaseHeldEngineText(binding)
            }
        }
    }

    private fun commitAndSubmit(id: Int, binding: FieldBinding, target: SceneNode) {
        val edit = binding.view
        edit.clearComposingText()
        val live = edit.text?.toString() ?: ""
        val needsFlush = if (binding.changeOnlyMode) {
            binding.changeDraftDirty && live != binding.changeDraftOriginal
        } else {
            live != binding.lastDispatchedText
        }
        val flushText = if (needsFlush) live else null
        val rev = scene.revision
        val gen = target.generation
        val secureAtCapture = binding.isSecure
        if (flushText != null) {
            binding.lastDispatchedText = flushText
            binding.changeDraftOriginal = flushText
            binding.changeDraftDirty = false
            binding.pendingTextPosts += 1
        }
        onDispatchSubmit(id, rev, gen, flushText, secureAtCapture) { settledGen, _, queued ->
            if (binding.generation == settledGen) {
                if (flushText != null) {
                    binding.pendingTextPosts = (binding.pendingTextPosts - 1).coerceAtLeast(0)
                }
                binding.engineEditQueued = queued
                maybeReleaseHeldEngineText(binding)
            }
        }
    }

    private fun syncGeometry(
        binding: FieldBinding,
        absX: Float,
        absY: Float,
        width: Float,
        height: Float,
        density: Float,
    ) {
        val wPx = (width * density).roundToInt().coerceAtLeast(1)
        val hPx = (height * density).roundToInt().coerceAtLeast(1)
        val lPx = (absX * density).roundToInt()
        val tPx = (absY * density).roundToInt()
        if (binding.leftPx != lPx || binding.topPx != tPx || binding.widthPx != wPx || binding.heightPx != hPx) {
            binding.leftPx = lPx
            binding.topPx = tPx
            binding.widthPx = wPx
            binding.heightPx = hPx
            val lp = (binding.view.layoutParams as? FrameLayout.LayoutParams)
                ?: FrameLayout.LayoutParams(wPx, hPx)
            lp.width = wPx
            lp.height = hPx
            lp.leftMargin = lPx
            lp.topMargin = tPx
            binding.view.layoutParams = lp
        }
    }

    private fun syncVisualStyle(binding: FieldBinding, node: SceneNode, darkMode: Boolean, density: Float) {
        val edit = binding.view
        if (binding.hint != node.placeholder) {
            binding.hint = node.placeholder
            edit.hint = node.placeholder
        }
        binding.testId = node.testId
        val desc = node.label.ifEmpty { node.testId }
        if (binding.contentDesc != desc) {
            binding.contentDesc = desc
            edit.contentDescription = desc
        }
        val fSize = if (node.fontSize > 0f) node.fontSize else 14f
        if (binding.fontSize != fSize) {
            binding.fontSize = fSize
            edit.setTextSize(TypedValue.COMPLEX_UNIT_DIP, fSize)
        }
        val fWeight = if (node.fontWeight > 0) node.fontWeight else 400
        if (binding.fontFamily != node.fontFamily || binding.fontWeight != fWeight || binding.italic != node.italic) {
            binding.fontFamily = node.fontFamily
            binding.fontWeight = fWeight
            binding.italic = node.italic
            if (fonts != null && (node.fontFamily != 0 || node.italic || fWeight != 400)) {
                edit.typeface = fonts.resolveTypeface(node.fontFamily, fWeight, node.italic)
            }
        }
        val tColor = if (node.textColor != 0) node.textColor else if (darkMode) 0xFFF8FAFC.toInt() else 0xFF0F172A.toInt()
        if (binding.textColor != tColor) {
            binding.textColor = tColor
            edit.setTextColor(tColor)
        }
        val hasPlaceholderCol = node.hasFieldHints && (node.fieldHints and PLACEHOLDER_COLOURED_BIT) != 0
        val hColor = if (hasPlaceholderCol || (node.hasFieldHints && node.placeholderColor != 0)) {
            node.placeholderColor
        } else if (darkMode) {
            0xFF94A3B8.toInt()
        } else {
            0xFF64748B.toInt()
        }
        if (binding.hintColor != hColor) {
            binding.hintColor = hColor
            edit.setHintTextColor(hColor)
        }
        val bg = if (node.bgColor != 0) node.bgColor else if (darkMode) 0xFF1E293B.toInt() else 0xFFF1F5F9.toInt()
        val rad = node.radiusTL * density
        val bPx = if (node.borderTop > 0f && node.borderColorTop != 0) {
            (node.borderTop * density).roundToInt().coerceAtLeast(1)
        } else {
            0
        }
        val bColor = if (bPx > 0) node.borderColorTop else 0
        if (binding.bgColor != bg || binding.radiusPx != rad || binding.borderPx != bPx || binding.borderColor != bColor) {
            binding.bgColor = bg
            binding.radiusPx = rad
            binding.borderPx = bPx
            binding.borderColor = bColor
            edit.background = GradientDrawable().apply {
                setColor(bg)
                cornerRadius = rad
                if (bPx > 0) setStroke(bPx, bColor)
            }
        }
    }

    private fun syncTraitsAndPolicy(binding: FieldBinding, node: SceneNode, forceApply: Boolean) {
        val edit = binding.view
        val disabled = node.isDisabled
        val readonly = node.isReadonlyField
        val multiline = node.isFieldMultiline
        val acceptsSubmit = node.acceptsSubmit && !multiline
        val policy = (node.flags and FLAG_FIELD_POLICY) != 0
        val hasInput = (node.flags and FLAG_FIELD_INPUT) != 0
        val hasChange = (node.flags and FLAG_FIELD_CHANGE) != 0
        binding.changeOnlyMode = policy && !hasInput && hasChange
        binding.acceptsSubmit = acceptsSubmit

        val multilineChanged = binding.isMultiline != multiline
        if (forceApply || multilineChanged) {
            binding.isMultiline = multiline
            edit.isSingleLine = !multiline
            edit.gravity = if (multiline) Gravity.TOP or Gravity.START else Gravity.CENTER_VERTICAL
            val density = context.resources.displayMetrics.density
            val padH = (10 * density).roundToInt()
            val padV = if (multiline) (8 * density).roundToInt() else 0
            edit.setPadding(padH, padV, padH, padV)
        }

        if (forceApply || binding.isDisabled != disabled) {
            binding.isDisabled = disabled
            edit.isEnabled = !disabled
        }
        if (forceApply || binding.isReadonly != readonly) {
            binding.isReadonly = readonly
            if (readonly) {
                edit.keyListener = null
                edit.isCursorVisible = false
                edit.showSoftInputOnFocus = false
            } else {
                edit.keyListener = binding.defaultKeyListener
                edit.isCursorVisible = true
                val hintsNow = if (node.hasFieldHints) node.fieldHints else 0
                edit.showSoftInputOnFocus = ((hintsNow ushr 3) and 0x7) != 1
            }
        }

        val hints = if (node.hasFieldHints) node.fieldHints else 0
        val nextSecure = node.hasFieldHints && (hints and SECURE_BIT) != 0
        val hintsChanged = forceApply || multilineChanged || binding.hasHints != node.hasFieldHints || binding.fieldHints != hints
        if (hintsChanged) {
            val secureChanged = binding.isSecure != nextSecure
            binding.hasHints = node.hasFieldHints
            binding.fieldHints = hints
            binding.isSecure = nextSecure
            if (!forceApply && !secureChanged && isComposing(edit)) {
                binding.deferredInputTypeHints = hints
            } else {
                binding.deferredInputTypeHints = null
                applyInputType(binding, hints)
            }
            applyImeAndAutofill(binding, hints)
        }
    }

    private fun applyInputType(binding: FieldBinding, hints: Int) {
        val edit = binding.view
        val cap = hints and 0x7
        val keyboard = (hints ushr 3) and 0x7
        val corrOff = (hints and CORRECTION_OFF_BIT) != 0
        val spellOff = (hints and SPELLING_OFF_BIT) != 0
        val secure = (hints and SECURE_BIT) != 0

        edit.showSoftInputOnFocus = !binding.isReadonly && keyboard != 1

        var inputType: Int = if (secure) {
            if (keyboard == 2) {
                InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_VARIATION_PASSWORD
            } else {
                InputType.TYPE_CLASS_TEXT or
                    InputType.TYPE_TEXT_VARIATION_PASSWORD or
                    InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            }
        } else {
            when (keyboard) {
                2 -> InputType.TYPE_CLASS_NUMBER
                3 -> InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_DECIMAL
                4 -> InputType.TYPE_CLASS_PHONE
                5 -> InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS
                6 -> InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
                else -> InputType.TYPE_CLASS_TEXT
            }
        }
        val isTextClass = (inputType and InputType.TYPE_MASK_CLASS) == InputType.TYPE_CLASS_TEXT
        if (isTextClass && !secure) {
            if (keyboard != 5 && keyboard != 6) {
                inputType = inputType or when (cap) {
                    1 -> InputType.TYPE_TEXT_FLAG_CAP_SENTENCES
                    2 -> InputType.TYPE_TEXT_FLAG_CAP_WORDS
                    3 -> InputType.TYPE_TEXT_FLAG_CAP_CHARACTERS
                    else -> 0
                }
            }
            if (corrOff || spellOff) {
                inputType = inputType or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            }
            if (binding.isMultiline) {
                inputType = inputType or InputType.TYPE_TEXT_FLAG_MULTI_LINE
            }
        }

        if (edit.inputType != inputType) {
            val savedTypeface = edit.typeface
            val selStart = edit.selectionStart
            val selEnd = edit.selectionEnd
            binding.suppressWatch = true
            try {
                edit.inputType = inputType
                if (savedTypeface != null) edit.typeface = savedTypeface
                val len = edit.text?.length ?: 0
                if (selStart >= 0 && selEnd >= 0) {
                    edit.setSelection(selStart.coerceIn(0, len), selEnd.coerceIn(0, len))
                }
            } finally {
                binding.suppressWatch = false
            }
        }
    }

    private fun applyImeAndAutofill(binding: FieldBinding, hints: Int) {
        val edit = binding.view
        val returnKey = (hints ushr 6) and 0x7
        val content = (hints ushr 9) and 0x3F
        val corrOff = (hints and CORRECTION_OFF_BIT) != 0
        val spellOff = (hints and SPELLING_OFF_BIT) != 0
        val secure = (hints and SECURE_BIT) != 0

        val action = when (returnKey) {
            1 -> EditorInfo.IME_ACTION_DONE
            2 -> EditorInfo.IME_ACTION_GO
            3 -> EditorInfo.IME_ACTION_NEXT
            4 -> EditorInfo.IME_ACTION_SEARCH
            5 -> EditorInfo.IME_ACTION_SEND
            else -> EditorInfo.IME_ACTION_UNSPECIFIED
        }
        var ime = action or EditorInfo.IME_FLAG_NO_EXTRACT_UI
        if (secure) ime = ime or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        if (edit.imeOptions != ime) {
            edit.imeOptions = ime
        }

        val autofillHint = when (content) {
            1 -> View.AUTOFILL_HINT_NAME
            10 -> View.AUTOFILL_HINT_USERNAME
            11, 12 -> View.AUTOFILL_HINT_PASSWORD
            13 -> "smsOTPCode"
            14 -> View.AUTOFILL_HINT_POSTAL_ADDRESS
            21 -> View.AUTOFILL_HINT_POSTAL_CODE
            36 -> View.AUTOFILL_HINT_PHONE
            37 -> View.AUTOFILL_HINT_EMAIL_ADDRESS
            else -> null
        }
        if (autofillHint != null) {
            edit.importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_YES
            edit.setAutofillHints(autofillHint)
        } else if (content == 0 && corrOff && spellOff) {
            edit.importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO
            edit.setAutofillHints()
        } else {
            edit.importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_AUTO
            edit.setAutofillHints()
        }
    }

    private fun reconcileEngineText(binding: FieldBinding, engineText: String) {
        if (engineText == binding.lastAppliedEngineText) {
            binding.hasPendingEngineText = false
            binding.pendingEngineText = null
            return
        }
        if (binding.pendingTextPosts == 0 && !isComposing(binding.view) && !binding.engineEditQueued) {
            applyEngineText(binding, engineText)
        } else {
            binding.pendingEngineText = engineText
            binding.hasPendingEngineText = true
        }
    }

    private fun maybeReleaseHeldEngineText(binding: FieldBinding) {
        if (!binding.hasPendingEngineText) return
        if (binding.pendingTextPosts > 0 || binding.engineEditQueued || isComposing(binding.view)) {
            return
        }
        val held = binding.pendingEngineText ?: return
        binding.hasPendingEngineText = false
        binding.pendingEngineText = null
        if (held != binding.lastAppliedEngineText) {
            applyEngineText(binding, held)
        }
    }

    private fun applyEngineText(binding: FieldBinding, value: String) {
        binding.lastAppliedEngineText = value
        binding.lastDispatchedText = value
        binding.changeDraftOriginal = value
        binding.changeDraftDirty = false
        binding.hasPendingEngineText = false
        binding.pendingEngineText = null
        if ((binding.view.text?.toString() ?: "") != value) {
            setEditTextSafely(binding, value, preserveCursor = binding.view.hasFocus())
        }
    }

    private fun setEditTextSafely(binding: FieldBinding, value: String, preserveCursor: Boolean) {
        val edit = binding.view
        binding.suppressWatch = true
        try {
            edit.setText(value)
            if (preserveCursor) {
                edit.setSelection(value.length)
            }
        } finally {
            binding.suppressWatch = false
        }
    }

    fun destroy() {
        for (binding in bindings.values) {
            retireBinding(binding)
        }
        bindings.clear()
    }

    private fun retireBinding(binding: FieldBinding) {
        if (binding.isSecure) {
            setEditTextSafely(binding, "", preserveCursor = false)
        }
        binding.view.onCompositionChanged = null
        rootLayout.removeView(binding.view)
    }

    private fun isComposing(edit: EditText): Boolean {
        val editable = edit.text ?: return false
        return BaseInputConnection.getComposingSpanStart(editable) >= 0
    }

    companion object {
        private const val CORRECTION_OFF_BIT = 1 shl 15
        private const val SPELLING_OFF_BIT = 1 shl 16
        private const val SECURE_BIT = 1 shl 17
        private const val PLACEHOLDER_COLOURED_BIT = 1 shl 18
    }
}

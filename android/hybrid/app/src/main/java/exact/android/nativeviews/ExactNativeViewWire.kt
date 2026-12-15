package exact.android

import android.content.Context
import android.graphics.Canvas
import android.graphics.Matrix
import android.graphics.Outline
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PorterDuff
import android.graphics.PorterDuffXfermode
import android.graphics.Rect
import android.graphics.RectF
import android.os.Bundle
import android.os.SystemClock
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.view.ViewOutlineProvider
import android.view.ViewTreeObserver
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityNodeProvider
import android.widget.FrameLayout
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
import java.util.IdentityHashMap
import kotlin.math.roundToInt

internal fun loadAppExactModule(context: ExactModuleContext): ExactModule {
    val entryClass = Class.forName("exact.android.app.GeneratedExactModuleEntry")
    val entry = entryClass.getDeclaredConstructor().newInstance() as ExactModuleEntry
    return entry.create(context)
}

/** Decoded `Table::NativeViewData` row received over the `EXNV` delta tail. */
internal data class NativeViewSpec(
    val tag: String,
    val propsJson: String,
)

/** Parsed `EXNV` tail block (`android/hybrid/src/native_views.rs`). */
internal data class ParsedNativeViewTail(
    val whole: Boolean,
    val removals: IntArray,
    val upserts: Map<Int, NativeViewSpec>,
)

internal const val NATIVE_VIEW_TAIL_MAGIC: Int = 0x45584E56 // "EXNV"

private fun decodeStrictUtf8(bytes: ByteArray, label: String): String {
    if (bytes.isEmpty()) return ""
    val decoder = StandardCharsets.UTF_8.newDecoder()
        .onMalformedInput(CodingErrorAction.REPORT)
        .onUnmappableCharacter(CodingErrorAction.REPORT)
    return try {
        decoder.decode(ByteBuffer.wrap(bytes)).toString()
    } catch (e: CharacterCodingException) {
        throw IllegalStateException("invalid UTF-8 in EXNV $label", e)
    }
}

/** Decode an `EXNV` tail block if present at [buf]'s current position; leaves position unchanged otherwise. */
internal fun parseNativeViewTail(buf: ByteBuffer): ParsedNativeViewTail? {
    if (buf.remaining() < 4) return null
    val pos = buf.position()
    val magic = buf.int
    if (magic != NATIVE_VIEW_TAIL_MAGIC) {
        buf.position(pos)
        return null
    }
    check(buf.remaining() >= 9) { "truncated EXNV native-view tail header" }
    val wholeByte = buf.get().toInt() and 0xFF
    check(wholeByte == 0 || wholeByte == 1) { "invalid EXNV whole flag $wholeByte" }
    val whole = wholeByte == 1
    val remCount = buf.int
    check(remCount >= 0 && remCount.toLong() * 4L <= buf.remaining().toLong()) {
        "invalid EXNV removal count $remCount"
    }
    val removals = IntArray(remCount)
    val seenRemovals = HashSet<Int>(remCount.coerceAtMost(64))
    for (i in 0 until remCount) {
        val remId = buf.int
        check(seenRemovals.add(remId)) { "duplicate EXNV removal nodeId $remId" }
        removals[i] = remId
    }
    check(buf.remaining() >= 4) { "truncated EXNV upsert count" }
    val upsertCount = buf.int
    check(upsertCount >= 0) { "invalid EXNV upsert count $upsertCount" }
    val upserts = LinkedHashMap<Int, NativeViewSpec>(upsertCount.coerceAtMost(64))
    for (i in 0 until upsertCount) {
        check(buf.remaining() >= 12) { "truncated EXNV upsert row $i" }
        val nodeId = buf.int
        check(!seenRemovals.contains(nodeId)) { "EXNV nodeId $nodeId appears in both removals and upserts" }
        val tagLen = buf.int
        check(tagLen >= 0 && tagLen.toLong() <= buf.remaining().toLong()) {
            "invalid EXNV tag length $tagLen"
        }
        val tagBytes = ByteArray(tagLen)
        buf.get(tagBytes)
        check(buf.remaining() >= 4) { "truncated EXNV props length at row $i" }
        val propsLen = buf.int
        check(propsLen >= 0 && propsLen.toLong() <= buf.remaining().toLong()) {
            "invalid EXNV props length $propsLen"
        }
        val propsBytes = ByteArray(propsLen)
        buf.get(propsBytes)
        check(!upserts.containsKey(nodeId)) { "duplicate EXNV nodeId $nodeId" }
        upserts[nodeId] = NativeViewSpec(
            tag = decodeStrictUtf8(tagBytes, "tag"),
            propsJson = decodeStrictUtf8(propsBytes, "props"),
        )
    }
    return ParsedNativeViewTail(whole = whole, removals = removals, upserts = upserts)
}

/**
 * Strict RFC 8259 flat JSON object decoder producing string props (matching Apple & Web).
 * Returns `null` on any malformed JSON input (including raw controls, signed unicode escapes,
 * lone surrogates, invalid numbers, trailing commas, malformed nested values, or trailing tokens).
 */
internal fun decodeNativeViewPropsStrict(propsJson: String): Map<String, String>? {
    val n = propsJson.length
    var i = 0
    fun skipWs() {
        while (i < n && (propsJson[i] == ' ' || propsJson[i] == '\t' || propsJson[i] == '\r' || propsJson[i] == '\n')) {
            i++
        }
    }
    fun parseHex4(): Int {
        if (i + 4 > n) return -1
        var acc = 0
        for (k in 0 until 4) {
            val c = propsJson[i + k]
            val d = when (c) {
                in '0'..'9' -> c - '0'
                in 'a'..'f' -> c - 'a' + 10
                in 'A'..'F' -> c - 'A' + 10
                else -> return -1
            }
            acc = (acc shl 4) or d
        }
        i += 4
        return acc
    }
    fun parseString(): String? {
        if (i >= n || propsJson[i] != '"') return null
        i++
        val sb = StringBuilder()
        while (i < n) {
            val ch = propsJson[i++]
            if (ch == '"') return sb.toString()
            if (ch.code < 0x20) return null
            if (ch == '\\') {
                if (i >= n) return null
                when (val esc = propsJson[i++]) {
                    '"', '\\', '/' -> sb.append(esc)
                    'b' -> sb.append('\b')
                    'f' -> sb.append('\u000C')
                    'n' -> sb.append('\n')
                    'r' -> sb.append('\r')
                    't' -> sb.append('\t')
                    'u' -> {
                        val code = parseHex4()
                        if (code < 0) return null
                        if (code in 0xDC00..0xDFFF) return null
                        if (code in 0xD800..0xDBFF) {
                            if (i + 2 > n || propsJson[i] != '\\' || propsJson[i + 1] != 'u') return null
                            i += 2
                            val low = parseHex4()
                            if (low !in 0xDC00..0xDFFF) return null
                            sb.append(code.toChar())
                            sb.append(low.toChar())
                        } else {
                            sb.append(code.toChar())
                        }
                    }
                    else -> return null
                }
            } else {
                sb.append(ch)
            }
        }
        return null
    }
    fun parseNumber(): String? {
        val start = i
        if (i < n && propsJson[i] == '-') i++
        if (i >= n) return null
        if (propsJson[i] == '0') {
            i++
            if (i < n && propsJson[i] in '0'..'9') return null
        } else if (propsJson[i] in '1'..'9') {
            while (i < n && propsJson[i] in '0'..'9') i++
        } else {
            return null
        }
        if (i < n && propsJson[i] == '.') {
            i++
            if (i >= n || propsJson[i] !in '0'..'9') return null
            while (i < n && propsJson[i] in '0'..'9') i++
        }
        if (i < n && (propsJson[i] == 'e' || propsJson[i] == 'E')) {
            i++
            if (i < n && (propsJson[i] == '+' || propsJson[i] == '-')) i++
            if (i >= n || propsJson[i] !in '0'..'9') return null
            while (i < n && propsJson[i] in '0'..'9') i++
        }
        return propsJson.substring(start, i)
    }
    fun skipValue(depth: Int): Boolean {
        if (depth > 128) return false
        skipWs()
        if (i >= n) return false
        when (propsJson[i]) {
            '"' -> return parseString() != null
            't' -> {
                if (!propsJson.startsWith("true", i)) return false
                i += 4
                return true
            }
            'f' -> {
                if (!propsJson.startsWith("false", i)) return false
                i += 5
                return true
            }
            'n' -> {
                if (!propsJson.startsWith("null", i)) return false
                i += 4
                return true
            }
            '{' -> {
                i++
                skipWs()
                if (i < n && propsJson[i] == '}') {
                    i++
                    return true
                }
                while (true) {
                    skipWs()
                    if (parseString() == null) return false
                    skipWs()
                    if (i >= n || propsJson[i] != ':') return false
                    i++
                    if (!skipValue(depth + 1)) return false
                    skipWs()
                    if (i < n && propsJson[i] == ',') {
                        i++
                        continue
                    }
                    if (i < n && propsJson[i] == '}') {
                        i++
                        return true
                    }
                    return false
                }
            }
            '[' -> {
                i++
                skipWs()
                if (i < n && propsJson[i] == ']') {
                    i++
                    return true
                }
                while (true) {
                    if (!skipValue(depth + 1)) return false
                    skipWs()
                    if (i < n && propsJson[i] == ',') {
                        i++
                        continue
                    }
                    if (i < n && propsJson[i] == ']') {
                        i++
                        return true
                    }
                    return false
                }
            }
            else -> return parseNumber() != null
        }
    }

    skipWs()
    if (i >= n || propsJson[i] != '{') return null
    i++
    skipWs()
    if (i < n && propsJson[i] == '}') {
        i++
        skipWs()
        return if (i == n) emptyMap() else null
    }

    val out = LinkedHashMap<String, String>()
    while (true) {
        skipWs()
        val key = parseString() ?: return null
        skipWs()
        if (i >= n || propsJson[i] != ':') return null
        i++
        skipWs()
        if (i >= n) return null
        when (propsJson[i]) {
            '"' -> out[key] = parseString() ?: return null
            't' -> {
                if (!propsJson.startsWith("true", i)) return null
                i += 4
                out[key] = "true"
            }
            'f' -> {
                if (!propsJson.startsWith("false", i)) return null
                i += 5
                out[key] = "false"
            }
            'n' -> {
                if (!propsJson.startsWith("null", i)) return null
                i += 4
                out.remove(key)
            }
            '{', '[' -> {
                if (!skipValue(1)) return null
                out.remove(key)
            }
            else -> out[key] = parseNumber() ?: return null
        }
        skipWs()
        if (i < n && propsJson[i] == ',') {
            i++
            continue
        }
        if (i < n && propsJson[i] == '}') {
            i++
            break
        }
        return null
    }
    skipWs()
    return if (i == n) out else null
}

/** Session-owned module and spec store shared between the main host and open modal sheets (`P12`). */
internal class SharedNativeModuleState(
    val moduleFactory: (ExactModuleContext) -> ExactModule,
    val moduleContext: ExactModuleContext,
) {
    var onRetry: ((CommandTargets) -> Unit)? = null
    var onIntrinsicSize: ((Long, Int, Int, Float, Float) -> Unit)? = null
    val specs = LinkedHashMap<Int, NativeViewSpec>(4)
    val validatedSpecs = HashMap<Int, Pair<String, String>>(4)
    val mountedViews = IdentityHashMap<View, Any>(4)
    val mountedInstances = IdentityHashMap<ExactNativeInstance, Any>(4)
    var specsVersion: Long = 0L
    var module: ExactModule? = null
    var factories: Map<String, ExactNativeFactory>? = null
    val warnedMissingTags = HashSet<String>(4)
    val pendingEvents = ArrayList<() -> Unit>(4)
    val deferredSyncCallbacks = LinkedHashMap<Any, () -> Unit>(2)
    var deferringEvents: Boolean = false
    private var replayingDeferredSync: Boolean = false
    var destroyed: Boolean = false

    fun enqueueEvent(deliver: () -> Unit) {
        // Confine destroyed, deferringEvents, and pendingEvents strictly to the main UI thread.
        moduleContext.postMain {
            if (destroyed) return@postMain
            if (deferringEvents || replayingDeferredSync) {
                pendingEvents.add(deliver)
            } else {
                deliver()
            }
        }
    }

    fun markDeferredSync(owner: Any, replay: () -> Unit) {
        if (!destroyed) deferredSyncCallbacks[owner] = replay
    }

    fun clearDeferredSync(owner: Any) {
        deferredSyncCallbacks.remove(owner)
    }

    fun flushPendingEvents() {
        deferringEvents = false
        if (replayingDeferredSync) return
        val batch = if (pendingEvents.isNotEmpty()) {
            ArrayList(pendingEvents).also { pendingEvents.clear() }
        } else {
            null
        }
        var replayEvents: ArrayList<() -> Unit>? = null
        if (deferredSyncCallbacks.isNotEmpty()) {
            replayingDeferredSync = true
            try {
                var passes = 0
                while (!destroyed && deferredSyncCallbacks.isNotEmpty() && passes < 8) {
                    passes++
                    val replays = ArrayList(deferredSyncCallbacks.values)
                    deferredSyncCallbacks.clear()
                    for (replay in replays) {
                        if (destroyed) break
                        replay()
                        if (pendingEvents.isNotEmpty()) {
                            val dest = replayEvents ?: ArrayList<() -> Unit>(pendingEvents.size).also { replayEvents = it }
                            dest.addAll(pendingEvents)
                            pendingEvents.clear()
                        }
                    }
                }
            } finally {
                replayingDeferredSync = false
            }
        }
        if (batch != null) {
            for (deliver in batch) {
                if (!destroyed) deliver()
            }
        }
        if (replayEvents != null) {
            for (deliver in replayEvents) {
                if (!destroyed) deliver()
            }
        }
    }

    fun discardPendingEvents() {
        deferringEvents = false
        deferredSyncCallbacks.clear()
        pendingEvents.clear()
    }

    fun ensureModule(): ExactModule {
        module?.let { return it }
        return moduleContext.captureTicketsOnFailure {
            val created = moduleFactory(moduleContext)
            // Read `views` before publishing `module` so a throwing getter tears down the candidate
            // and never leaves `module != null` with `factories == null` across recovery retries.
            val resolved = try {
                created.views
            } catch (t: Throwable) {
                try {
                    created.destroy()
                } catch (dt: Throwable) {
                    android.util.Log.w("Exact", ExactNativeViewHost.formatNativeViewErrorLog("module", "destroy", dt))
                }
                throw t
            }
            module = created
            factories = resolved
            created
        }
    }

    fun factoryFor(tag: String): ExactNativeFactory? {
        ensureModule()
        return factories?.get(tag)
    }

    fun rollbackInitialModule() {
        val m = module
        module = null
        factories = null
        mountedViews.clear()
        mountedInstances.clear()
        if (m != null) {
            try {
                m.destroy()
            } catch (dt: Throwable) {
                android.util.Log.w("Exact", ExactNativeViewHost.formatNativeViewErrorLog("module", "destroy", dt))
            }
        }
    }

    fun close() {
        if (destroyed) return
        destroyed = true
        discardPendingEvents()
        specs.clear()
        validatedSpecs.clear()
        mountedViews.clear()
        mountedInstances.clear()
        try {
            module?.destroy()
        } catch (t: Throwable) {
            android.util.Log.w("Exact", ExactNativeViewHost.formatNativeViewErrorLog("module", "destroy", t))
        }
        module = null
        factories = null
        moduleContext.close()
    }

    /**
     * Full-forwarding `View.AccessibilityDelegate` installed on mounted native child views.
     * Preserves all callbacks (including `AccessibilityNodeProvider`) of any prior delegate,
     * applies Contract `testId`/`aria-label`/disabled semantics and WCAG 1.3.2 / 2.4.3 traversal
     * hints without mutating `childView.contentDescription`, and blocks all non-focus actions when
     * disabled.
     */
    internal class ChildAccessibilityDelegate(
        private val prev: View.AccessibilityDelegate?,
        private val packageName: String,
        private val canvasView: View,
        private val getTestId: () -> String,
        private val getLabel: () -> String,
        private val isDisabled: () -> Boolean,
        private val getAnchor: () -> NativeViewProjection.TraversalAnchor,
        private val getAfterNativeView: (Int) -> View?,
        private val disabledOnly: Boolean = false,
        private val clipBounds: ((AccessibilityNodeInfo) -> Unit)? = null,
    ) : View.AccessibilityDelegate() {
        override fun sendAccessibilityEvent(host: View, eventType: Int) {
            if (prev != null) prev.sendAccessibilityEvent(host, eventType) else super.sendAccessibilityEvent(host, eventType)
        }

        override fun sendAccessibilityEventUnchecked(host: View, event: AccessibilityEvent) {
            if (prev != null) prev.sendAccessibilityEventUnchecked(host, event) else super.sendAccessibilityEventUnchecked(host, event)
        }

        override fun dispatchPopulateAccessibilityEvent(host: View, event: AccessibilityEvent): Boolean =
            prev?.dispatchPopulateAccessibilityEvent(host, event) ?: super.dispatchPopulateAccessibilityEvent(host, event)

        override fun onPopulateAccessibilityEvent(host: View, event: AccessibilityEvent) {
            if (prev != null) prev.onPopulateAccessibilityEvent(host, event) else super.onPopulateAccessibilityEvent(host, event)
        }

        override fun onInitializeAccessibilityEvent(host: View, event: AccessibilityEvent) {
            if (prev != null) prev.onInitializeAccessibilityEvent(host, event) else super.onInitializeAccessibilityEvent(host, event)
        }

        override fun onRequestSendAccessibilityEvent(host: ViewGroup, child: View, event: AccessibilityEvent): Boolean =
            prev?.onRequestSendAccessibilityEvent(host, child, event) ?: super.onRequestSendAccessibilityEvent(host, child, event)

        private fun isFocusOnlyAction(action: Int): Boolean =
            action == AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS ||
                action == AccessibilityNodeInfo.ACTION_CLEAR_ACCESSIBILITY_FOCUS

        private fun applyNodeMetadataAndDisabled(info: AccessibilityNodeInfo, isHost: Boolean) {
            clipBounds?.invoke(info)
            if (isHost && !disabledOnly) {
                val testId = getTestId()
                if (testId.isNotEmpty()) info.viewIdResourceName = "$packageName:id/$testId"
                val label = getLabel()
                if (label.isNotEmpty()) info.contentDescription = label
            }
            if (isDisabled()) {
                info.isEnabled = false
                info.isClickable = false
                info.isLongClickable = false
                info.isScrollable = false
                info.isFocusable = false
                val actions = info.actionList.toList()
                for (act in actions) {
                    if (!isFocusOnlyAction(act.id)) {
                        info.removeAction(act)
                    }
                }
            }
            if (isHost && !disabledOnly) {
                val anchor = getAnchor()
                val prevNative = if (anchor.afterNativeId > 0) getAfterNativeView(anchor.afterNativeId) else null
                if (prevNative != null) {
                    info.setTraversalAfter(prevNative)
                } else if (anchor.afterVirtualId > 0) {
                    info.setTraversalAfter(canvasView, anchor.afterVirtualId)
                }
                if (anchor.beforeVirtualId > 0) {
                    info.setTraversalBefore(canvasView, anchor.beforeVirtualId)
                }
            }
        }

        private var cachedInnerProvider: AccessibilityNodeProvider? = null
        private var cachedWrappedProvider: AccessibilityNodeProvider? = null

        internal inner class WrappingNodeProvider(
            private val inner: AccessibilityNodeProvider,
        ) : AccessibilityNodeProvider() {
            override fun createAccessibilityNodeInfo(virtualViewId: Int): AccessibilityNodeInfo? {
                val info = inner.createAccessibilityNodeInfo(virtualViewId) ?: return null
                applyNodeMetadataAndDisabled(info, isHost = virtualViewId == HOST_VIEW_ID)
                return info
            }

            override fun addExtraDataToAccessibilityNodeInfo(
                virtualViewId: Int,
                info: AccessibilityNodeInfo,
                extraDataKey: String,
                arguments: Bundle?,
            ) {
                inner.addExtraDataToAccessibilityNodeInfo(virtualViewId, info, extraDataKey, arguments)
            }

            override fun performAction(virtualViewId: Int, action: Int, arguments: Bundle?): Boolean {
                if (isDisabled() && !isFocusOnlyAction(action)) return false
                return inner.performAction(virtualViewId, action, arguments)
            }

            override fun findAccessibilityNodeInfosByText(
                text: String?,
                virtualViewId: Int,
            ): MutableList<AccessibilityNodeInfo>? {
                val list = inner.findAccessibilityNodeInfosByText(text, virtualViewId) ?: return null
                if (isDisabled()) {
                    for (item in list) {
                        applyNodeMetadataAndDisabled(item, isHost = false)
                    }
                }
                return list
            }

            override fun findFocus(focus: Int): AccessibilityNodeInfo? {
                val info = inner.findFocus(focus) ?: return null
                if (isDisabled()) {
                    applyNodeMetadataAndDisabled(info, isHost = false)
                }
                return info
            }
        }

        override fun getAccessibilityNodeProvider(host: View): AccessibilityNodeProvider? {
            val base = prev?.getAccessibilityNodeProvider(host) ?: super.getAccessibilityNodeProvider(host)
                ?: return null
            if (base === cachedInnerProvider) {
                cachedWrappedProvider?.let { return it }
            }
            val wrapped = WrappingNodeProvider(base)
            cachedInnerProvider = base
            cachedWrappedProvider = wrapped
            return wrapped
        }

        override fun addExtraDataToAccessibilityNodeInfo(
            host: View,
            info: AccessibilityNodeInfo,
            extraDataKey: String,
            arguments: Bundle?,
        ) {
            if (prev != null) {
                prev.addExtraDataToAccessibilityNodeInfo(host, info, extraDataKey, arguments)
            } else {
                super.addExtraDataToAccessibilityNodeInfo(host, info, extraDataKey, arguments)
            }
        }

        override fun onInitializeAccessibilityNodeInfo(host: View, info: AccessibilityNodeInfo) {
            if (prev != null) {
                prev.onInitializeAccessibilityNodeInfo(host, info)
            } else {
                super.onInitializeAccessibilityNodeInfo(host, info)
            }
            applyNodeMetadataAndDisabled(info, isHost = true)
        }

        override fun performAccessibilityAction(host: View, action: Int, args: Bundle?): Boolean {
            if (isDisabled() && !isFocusOnlyAction(action)) return false
            return prev?.performAccessibilityAction(host, action, args)
                ?: super.performAccessibilityAction(host, action, args)
        }
    }

    companion object {
        private val EMPTY_ANCHOR = NativeViewProjection.TraversalAnchor()

        fun installDisabledDescendantDelegates(
            root: View,
            packageName: String,
            canvasView: View,
            isDisabled: () -> Boolean,
            saved: MutableMap<View, Pair<View.AccessibilityDelegate?, View.AccessibilityDelegate>>,
        ) {
            val live = IdentityHashMap<View, Boolean>()
            if (root is ViewGroup) {
                val stack = ArrayList<ViewGroup>(4)
                stack.add(root)
                while (stack.isNotEmpty()) {
                    val vg = stack.removeAt(stack.size - 1)
                    for (i in 0 until vg.childCount) {
                        val child = vg.getChildAt(i) ?: continue
                        live[child] = true
                        val existing = saved[child]
                        val curDelegate = child.accessibilityDelegate
                        if ((existing == null || curDelegate !== existing.second) &&
                            curDelegate !is ChildAccessibilityDelegate
                        ) {
                            val wrapper = ChildAccessibilityDelegate(
                                prev = curDelegate,
                                packageName = packageName,
                                canvasView = canvasView,
                                getTestId = { "" },
                                getLabel = { "" },
                                isDisabled = isDisabled,
                                getAnchor = { EMPTY_ANCHOR },
                                getAfterNativeView = { null },
                                disabledOnly = true,
                            )
                            saved[child] = curDelegate to wrapper
                            child.accessibilityDelegate = wrapper
                        }
                        if (child is ViewGroup) stack.add(child)
                    }
                }
            }
            if (saved.isNotEmpty()) {
                val it = saved.entries.iterator()
                while (it.hasNext()) {
                    val (view, pair) = it.next()
                    if (!live.containsKey(view)) {
                        try {
                            if (view.accessibilityDelegate === pair.second) {
                                view.accessibilityDelegate = pair.first
                            }
                        } catch (_: Throwable) {
                        }
                        it.remove()
                    }
                }
            }
        }

        fun restoreDisabledDescendantDelegates(
            saved: MutableMap<View, Pair<View.AccessibilityDelegate?, View.AccessibilityDelegate>>,
        ) {
            if (saved.isEmpty()) return
            val entries = ArrayList(saved.entries)
            saved.clear()
            for ((view, pair) in entries) {
                val (prev, installed) = pair
                try {
                    if (view.accessibilityDelegate === installed) {
                        view.accessibilityDelegate = prev
                    }
                } catch (_: Throwable) {
                }
            }
        }

        /**
         * Detect any view in [root]'s subtree whose `getAccessibilityNodeProvider()` bypasses
         * `AccessibilityDelegate` (e.g., `NumberPicker`), disable it while saving its original
         * `isEnabled` flag so direct provider calls also refuse mutations, and return `true` when
         * at least one view bypasses the host's wrapper so the container exposes a disabled proxy.
         */
        fun syncDisabledBypassProviders(
            root: View,
            savedEnabled: MutableMap<View, Boolean>,
        ): Boolean {
            val bypassed = IdentityHashMap<View, Boolean>()
            val stack = ArrayList<View>(4)
            stack.add(root)
            while (stack.isNotEmpty()) {
                val v = stack.removeAt(stack.size - 1)
                val provider = try {
                    v.accessibilityNodeProvider
                } catch (_: Throwable) {
                    null
                }
                if (provider != null && provider !is ChildAccessibilityDelegate.WrappingNodeProvider) {
                    bypassed[v] = true
                    if (!savedEnabled.containsKey(v)) {
                        savedEnabled[v] = v.isEnabled
                    }
                    if (v.isEnabled) {
                        try {
                            v.isEnabled = false
                        } catch (_: Throwable) {
                        }
                    }
                }
                if (v is ViewGroup) {
                    for (i in 0 until v.childCount) {
                        v.getChildAt(i)?.let { stack.add(it) }
                    }
                }
            }
            if (savedEnabled.isNotEmpty()) {
                val it = savedEnabled.entries.iterator()
                while (it.hasNext()) {
                    val (view, wasEnabled) = it.next()
                    if (!bypassed.containsKey(view)) {
                        try {
                            if (view.isEnabled != wasEnabled) view.isEnabled = wasEnabled
                        } catch (_: Throwable) {
                        }
                        it.remove()
                    }
                }
            }
            return bypassed.isNotEmpty()
        }

        fun restoreDisabledBypassProviders(savedEnabled: MutableMap<View, Boolean>) {
            if (savedEnabled.isEmpty()) return
            val entries = ArrayList(savedEnabled.entries)
            savedEnabled.clear()
            for ((view, wasEnabled) in entries) {
                try {
                    if (view.isEnabled != wasEnabled) view.isEnabled = wasEnabled
                } catch (_: Throwable) {
                }
            }
        }

        fun attachDisabledLayoutListener(
            container: View,
            current: ViewTreeObserver.OnGlobalLayoutListener?,
            onReconcile: () -> Unit,
        ): ViewTreeObserver.OnGlobalLayoutListener? {
            if (current != null) return current
            return try {
                val vto = container.viewTreeObserver
                if (vto == null || !vto.isAlive) return null
                val listener = ViewTreeObserver.OnGlobalLayoutListener { onReconcile() }
                vto.addOnGlobalLayoutListener(listener)
                listener
            } catch (_: Throwable) {
                null
            }
        }

        fun detachDisabledLayoutListener(
            container: View,
            current: ViewTreeObserver.OnGlobalLayoutListener?,
        ) {
            if (current == null) return
            try {
                val vto = container.viewTreeObserver
                if (vto != null && vto.isAlive) vto.removeOnGlobalLayoutListener(current)
            } catch (_: Throwable) {
            }
        }
    }
}

internal class ExactNativeContainer(context: Context) : FrameLayout(context) {
    var logTag: String = ""
    var blockInteraction: Boolean = false
    var blockPointer: Boolean = false
    var allowExploreHoverWhenDisabled: Boolean = false
    var interceptHoverForDisabledProxy: Boolean = false
    var hideAccessibilityHover: Boolean = false
    var touchClipRect: Rect? = null
    internal var syncedWidthPx: Int = 0
    internal var syncedHeightPx: Int = 0
    var ancestorScrollAxes: (() -> Int)? = null
    var forwardTouchToCanvas: ((MotionEvent) -> Boolean)? = null
    var onAccessibilityReconcile: (() -> Unit)? = null
    private var clipQuadPx: FloatArray? = null
    private val clipPath = Path()
    private var cornerRadiiPx: FloatArray? = null
    private var clipCornerViaPath: Boolean = false
    private val cornerClipPath = Path()
    private val bgPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val borderStrokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.STROKE }
    private val cutoutPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = 0xFF000000.toInt()
        xfermode = PorterDuffXfermode(PorterDuff.Mode.CLEAR)
    }
    private val bgRect = RectF()
    private val bgPath = Path()
    private val layerMatrix = Matrix()
    private val childInvMatrix = Matrix()
    private val clearClipScratch = BackdropClipOutScratch()
    private val layerMatrixVals = FloatArray(9)
    private val layerRadiiPx = FloatArray(8)
    private var borderTopPx: Float = 0f
    private var borderRightPx: Float = 0f
    private var borderBottomPx: Float = 0f
    private var borderLeftPx: Float = 0f
    private var borderColorTop: Int = 0
    private var borderColorRight: Int = 0
    private var borderColorBottom: Int = 0
    private var borderColorLeft: Int = 0
    private var borderUniformRadiusPx: Float = -1f
    var bgColor: Int = 0
        set(value) {
            if (field != value) {
                field = value
                invalidate()
            }
        }
    private var backdropLayers: List<NativeViewProjection.BackdropLayer> = emptyList()
    private var backdropFinalCutouts: List<NativeViewProjection.BackdropLayer> = emptyList()
    private var backdropDensity: Float = 1f
    private var backdropNeedsRootSaveLayer: Boolean = false
    private var layerSaves: IntArray = IntArray(4)

    fun setBorder(
        btPx: Float,
        brPx: Float,
        bbPx: Float,
        blPx: Float,
        cTop: Int,
        cRight: Int,
        cBottom: Int,
        cLeft: Int,
        uniformRadiusPx: Float,
    ) {
        if (borderTopPx != btPx || borderRightPx != brPx || borderBottomPx != bbPx || borderLeftPx != blPx ||
            borderColorTop != cTop || borderColorRight != cRight || borderColorBottom != cBottom ||
            borderColorLeft != cLeft || borderUniformRadiusPx != uniformRadiusPx
        ) {
            borderTopPx = btPx
            borderRightPx = brPx
            borderBottomPx = bbPx
            borderLeftPx = blPx
            borderColorTop = cTop
            borderColorRight = cRight
            borderColorBottom = cBottom
            borderColorLeft = cLeft
            borderUniformRadiusPx = uniformRadiusPx
            invalidate()
        }
    }

    fun setBackdropLayers(
        layers: List<NativeViewProjection.BackdropLayer>,
        density: Float,
        needsRootSaveLayer: Boolean = false,
        finalCutouts: List<NativeViewProjection.BackdropLayer> = emptyList(),
    ) {
        val same = backdropDensity == density &&
            backdropNeedsRootSaveLayer == needsRootSaveLayer &&
            backdropLayers.size == layers.size &&
            backdropFinalCutouts.size == finalCutouts.size &&
            layers.indices.all { backdropLayers[it].sameAs(layers[it]) } &&
            finalCutouts.indices.all { backdropFinalCutouts[it].sameAs(finalCutouts[it]) }
        if (!same) {
            backdropLayers = layers
            backdropFinalCutouts = finalCutouts
            backdropDensity = density
            backdropNeedsRootSaveLayer = needsRootSaveLayer
            invalidate()
        }
    }

    var contentAlpha: Float = 1f
        set(value) {
            if (field != value) {
                field = value
                invalidate()
            }
        }
    private var touchInProgress: Boolean = false
    private var childDisallowedIntercept: Boolean = false
    private var handedOffToCanvas: Boolean = false
    private var downRawX: Float = 0f
    private var downRawY: Float = 0f
    private var downTimeMs: Long = 0L
    private val touchSlopPx: Float = ViewConfiguration.get(context).scaledTouchSlop.toFloat()

    fun applyCornerRadiiPx(rTL: Float, rTR: Float, rBR: Float, rBL: Float) {
        val maxPx = maxOf(rTL, rTR, rBR, rBL)
        if (maxPx > 0.5f) {
            val uniform = (rTL == rTR && rTR == rBR && rBR == rBL)
            if (uniform) {
                outlineProvider = object : ViewOutlineProvider() {
                    override fun getOutline(view: View, outline: Outline) {
                        outline.setRoundRect(0, 0, view.width, view.height, maxPx)
                    }
                }
                clipToOutline = true
                setCornerRadiiPx(rTL, rTR, rBR, rBL, drawViaPath = false)
            } else {
                // Android Outline.setPath does not clip under clipToOutline (canClip() == false);
                // clip asymmetric corner radii via Path in dispatchDraw on all APIs.
                clipToOutline = false
                outlineProvider = ViewOutlineProvider.BACKGROUND
                setCornerRadiiPx(rTL, rTR, rBR, rBL, drawViaPath = true)
            }
        } else {
            clipToOutline = false
            outlineProvider = ViewOutlineProvider.BACKGROUND
            setCornerRadiiPx(0f, 0f, 0f, 0f, drawViaPath = false)
        }
    }

    fun setCornerRadiiPx(rTL: Float, rTR: Float, rBR: Float, rBL: Float, drawViaPath: Boolean) {
        val maxPx = maxOf(rTL, rTR, rBR, rBL)
        if (maxPx > 0.5f) {
            cornerRadiiPx = floatArrayOf(rTL, rTL, rTR, rTR, rBR, rBR, rBL, rBL)
            clipCornerViaPath = drawViaPath
        } else {
            cornerRadiiPx = null
            clipCornerViaPath = false
        }
        rebuildCornerClipPath(width, height)
        invalidate()
    }

    private fun rebuildCornerClipPath(w: Int, h: Int) {
        cornerClipPath.reset()
        val radii = cornerRadiiPx
        if (clipCornerViaPath && radii != null && w > 0 && h > 0) {
            cornerClipPath.addRoundRect(0f, 0f, w.toFloat(), h.toFloat(), radii, Path.Direction.CW)
        }
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        if (clipCornerViaPath) rebuildCornerClipPath(w, h)
    }

    fun setClipQuadPx(quad: FloatArray?) {
        clipQuadPx = quad
        clipPath.reset()
        if (quad != null && quad.size >= 6 && quad.size % 2 == 0) {
            clipPath.moveTo(quad[0], quad[1])
            var idx = 2
            while (idx < quad.size) {
                clipPath.lineTo(quad[idx], quad[idx + 1])
                idx += 2
            }
            clipPath.close()
        }
        invalidate()
    }

    override fun requestDisallowInterceptTouchEvent(disallowIntercept: Boolean) {
        childDisallowedIntercept = disallowIntercept
        super.requestDisallowInterceptTouchEvent(disallowIntercept)
    }

    private fun dispatchToMountedChild(
        ev: MotionEvent,
        op: String,
        requireVisible: Boolean = false,
    ): Boolean {
        val child = getChildAt(0) ?: return false
        if (requireVisible && child.visibility != VISIBLE) return false
        val left = child.left
        val top = child.top
        val mat = child.matrix
        val needsTransform = left != 0 || top != 0 || !mat.isIdentity
        val targetEv = if (needsTransform) {
            MotionEvent.obtain(ev).also { mapped ->
                if (left != 0 || top != 0) mapped.offsetLocation(-left.toFloat(), -top.toFloat())
                if (!mat.isIdentity) {
                    childInvMatrix.reset()
                    if (mat.invert(childInvMatrix)) mapped.transform(childInvMatrix)
                }
            }
        } else {
            ev
        }
        return try {
            child.dispatchTouchEvent(targetEv)
        } catch (t: Throwable) {
            touchInProgress = false
            childDisallowedIntercept = false
            android.util.Log.w(
                "Exact",
                ExactNativeViewHost.formatNativeViewErrorLog(logTag.ifEmpty { "native-view" }, op, t),
            )
            false
        } finally {
            if (targetEv !== ev) targetEv.recycle()
        }
    }

    fun cancelActiveTouch() {
        if (!touchInProgress) return
        touchInProgress = false
        childDisallowedIntercept = false
        val now = SystemClock.uptimeMillis()
        val cancel = MotionEvent.obtain(now, now, MotionEvent.ACTION_CANCEL, 0f, 0f, 0)
        try {
            dispatchToMountedChild(cancel, "cancelTouch")
        } finally {
            cancel.recycle()
        }
    }

    fun cancelHandedOffTouch() {
        if (!handedOffToCanvas) return
        handedOffToCanvas = false
        childDisallowedIntercept = false
        val forward = forwardTouchToCanvas ?: return
        val now = SystemClock.uptimeMillis()
        val cancel = MotionEvent.obtain(downTimeMs, now, MotionEvent.ACTION_CANCEL, downRawX, downRawY, 0)
        try {
            forward(cancel)
        } finally {
            cancel.recycle()
        }
    }

    override fun onDetachedFromWindow() {
        cancelHandedOffTouch()
        super.onDetachedFromWindow()
    }

    override fun onRequestSendAccessibilityEvent(child: View, event: AccessibilityEvent): Boolean {
        onAccessibilityReconcile?.invoke()
        return super.onRequestSendAccessibilityEvent(child, event)
    }

    override fun addChildrenForAccessibility(outChildren: ArrayList<View>) {
        onAccessibilityReconcile?.invoke()
        super.addChildrenForAccessibility(outChildren)
    }

    internal fun pointOutsideClip(x: Float, y: Float): Boolean {
        val radii = cornerRadiiPx
        val w = if (width > 0) width.toFloat() else syncedWidthPx.toFloat()
        val h = if (height > 0) height.toFloat() else syncedHeightPx.toFloat()
        if (radii != null && w > 0f && h > 0f &&
            pointOutsideRoundedRect(x, y, w, h, radii[0], radii[2], radii[4], radii[6])
        ) {
            return true
        }
        val quad = clipQuadPx
        if (quad != null) return !pointInClipQuad(x, y, quad)
        val clip = touchClipRect ?: return false
        return x < clip.left || x >= clip.right || y < clip.top || y >= clip.bottom
    }

    private fun fillContainerShape(canvas: Canvas, color: Int) {
        bgPaint.color = color
        bgRect.set(0f, 0f, width.toFloat(), height.toFloat())
        val radii = cornerRadiiPx
        if (radii != null) {
            bgPath.reset()
            bgPath.addRoundRect(bgRect, radii, Path.Direction.CW)
            canvas.drawPath(bgPath, bgPaint)
        } else {
            canvas.drawRect(bgRect, bgPaint)
        }
    }

    private fun drawLayerShape(
        canvas: Canvas,
        layer: NativeViewProjection.BackdropLayer,
        paint: Paint,
        applyColor: Boolean = true,
    ) {
        val clipOutSave = if (layer.clipOut.isNotEmpty()) {
            clearClipScratch.clipOutAll(canvas, layer.clipOut, backdropDensity, width.toFloat(), height.toFloat())
        } else {
            -1
        }
        try {
            if (layer.fullCoverage) {
                if (applyColor) paint.color = layer.color
                bgRect.set(0f, 0f, width.toFloat(), height.toFloat())
                val radii = cornerRadiiPx
                if (radii != null) {
                    bgPath.reset()
                    bgPath.addRoundRect(bgRect, radii, Path.Direction.CW)
                    canvas.drawPath(bgPath, paint)
                } else {
                    canvas.drawRect(bgRect, paint)
                }
                return
            }
            val d = backdropDensity
            val containerRadii = cornerRadiiPx
            val clipRect = layer.clipRectDp
            val hasClipRect = clipRect != null && clipRect.size >= 4
            val outerSave = if ((containerRadii != null && !clipCornerViaPath) || hasClipRect || layer.relMatrix != null) {
                canvas.save()
            } else {
                -1
            }
            if (containerRadii != null && !clipCornerViaPath) {
                bgRect.set(0f, 0f, width.toFloat(), height.toFloat())
                bgPath.reset()
                bgPath.addRoundRect(bgRect, containerRadii, Path.Direction.CW)
                canvas.clipPath(bgPath)
            }
            if (clipRect != null && clipRect.size >= 4) {
                canvas.clipRect(clipRect[0] * d, clipRect[1] * d, clipRect[2] * d, clipRect[3] * d)
            }
            val rm = layer.relMatrix
            if (rm != null && rm.size >= 9) {
                for (k in 0 until 9) layerMatrixVals[k] = rm[k]
                layerMatrixVals[Matrix.MTRANS_X] *= d
                layerMatrixVals[Matrix.MTRANS_Y] *= d
                layerMatrix.setValues(layerMatrixVals)
                canvas.concat(layerMatrix)
            }
            if (applyColor) paint.color = layer.color
            bgRect.set(layer.leftDp * d, layer.topDp * d, layer.rightDp * d, layer.bottomDp * d)
            val lRadii = layer.radiiDp
            if (lRadii != null && lRadii.size == 8) {
                for (k in 0 until 8) layerRadiiPx[k] = lRadii[k] * d
                bgPath.reset()
                bgPath.addRoundRect(bgRect, layerRadiiPx, Path.Direction.CW)
                canvas.drawPath(bgPath, paint)
            } else {
                canvas.drawRect(bgRect, paint)
            }
            if (outerSave >= 0) canvas.restoreToCount(outerSave)
        } finally {
            if (clipOutSave >= 0) canvas.restoreToCount(clipOutSave)
        }
    }

    private fun drawContainerBorders(canvas: Canvas) {
        drawBoxBorders(
            canvas = canvas,
            wPx = width.toFloat(),
            hPx = height.toFloat(),
            bt = borderTopPx,
            br = borderRightPx,
            bb = borderBottomPx,
            bl = borderLeftPx,
            cTop = borderColorTop,
            cRight = borderColorRight,
            cBottom = borderColorBottom,
            cLeft = borderColorLeft,
            uniformRadiusPx = borderUniformRadiusPx,
            strokePaint = borderStrokePaint,
            fillPaint = bgPaint,
        )
    }

    private fun drawBackdropGroupChildren(
        canvas: Canvas,
        children: List<NativeViewProjection.BackdropLayer>,
    ) {
        for (child in children) {
            if (child.groupChildren.isNotEmpty()) {
                @Suppress("DEPRECATION")
                val gs = canvas.saveLayerAlpha(
                    0f, 0f, width.toFloat(), height.toFloat(),
                    (child.alpha * 255f).roundToInt().coerceIn(0, 255),
                )
                drawBackdropGroupChildren(canvas, child.groupChildren)
                canvas.restoreToCount(gs)
            } else if (child.isClear) {
                drawLayerShape(canvas, child, cutoutPaint, applyColor = false)
            } else if ((child.color ushr 24) != 0) {
                drawLayerShape(canvas, child, bgPaint)
            }
        }
    }

    override fun dispatchDraw(canvas: Canvas) {
        val hasQuad = clipQuadPx != null
        val hasCorner = clipCornerViaPath && cornerRadiiPx != null
        val layers = backdropLayers
        val layerCount = layers.size
        val hasSize = width > 0 && height > 0
        val drawBg = (bgColor ushr 24) != 0 && hasSize
        val save = if (hasQuad || hasCorner) canvas.save() else -1
        if (hasQuad) canvas.clipPath(clipPath)
        if (hasCorner) canvas.clipPath(cornerClipPath)
        val rootSave = if (hasSize && (backdropNeedsRootSaveLayer || backdropFinalCutouts.isNotEmpty())) {
            canvas.saveLayer(0f, 0f, width.toFloat(), height.toFloat(), null)
        } else {
            -1
        }
        var openedLayers = 0
        if (hasSize && layerCount > 0) {
            if (layerSaves.size < layerCount) {
                layerSaves = IntArray(layerCount)
            }
            for (i in 0 until layerCount) {
                val layer = layers[i]
                if (layer.groupChildren.isNotEmpty()) {
                    @Suppress("DEPRECATION")
                    val gs = canvas.saveLayerAlpha(
                        0f, 0f, width.toFloat(), height.toFloat(),
                        (layer.alpha * 255f).roundToInt().coerceIn(0, 255),
                    )
                    drawBackdropGroupChildren(canvas, layer.groupChildren)
                    canvas.restoreToCount(gs)
                } else if (layer.isClear) {
                    drawLayerShape(canvas, layer, cutoutPaint, applyColor = false)
                } else {
                    if (layer.alpha < 0.999f) {
                        @Suppress("DEPRECATION")
                        layerSaves[openedLayers] = canvas.saveLayerAlpha(
                            0f, 0f, width.toFloat(), height.toFloat(),
                            (layer.alpha * 255f).roundToInt().coerceIn(0, 255),
                        )
                        openedLayers++
                    }
                    if ((layer.color ushr 24) != 0) drawLayerShape(canvas, layer, bgPaint)
                }
            }
        }
        val alphaSave = if (hasSize && layerCount > 0 && contentAlpha < 0.999f) {
            @Suppress("DEPRECATION")
            canvas.saveLayerAlpha(
                0f, 0f, width.toFloat(), height.toFloat(),
                (contentAlpha * 255f).roundToInt().coerceIn(0, 255),
            )
        } else {
            -1
        }
        if (drawBg) fillContainerShape(canvas, bgColor)
        super.dispatchDraw(canvas)
        if (hasSize) drawContainerBorders(canvas)
        if (alphaSave >= 0) canvas.restoreToCount(alphaSave)
        for (k in openedLayers - 1 downTo 0) {
            canvas.restoreToCount(layerSaves[k])
        }
        if (hasSize && backdropFinalCutouts.isNotEmpty()) {
            for (c in backdropFinalCutouts) {
                drawLayerShape(canvas, c, cutoutPaint, applyColor = false)
            }
        }
        if (rootSave >= 0) canvas.restoreToCount(rootSave)
        if (save >= 0) canvas.restoreToCount(save)
    }

    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        if (!onFilterTouchEventForSecurity(ev)) return false
        val action = ev.actionMasked
        if (action == MotionEvent.ACTION_CANCEL) {
            val wasActive = touchInProgress
            touchInProgress = false
            childDisallowedIntercept = false
            if (handedOffToCanvas) {
                handedOffToCanvas = false
                return forwardTouchToCanvas?.invoke(ev) ?: false
            }
            return if (wasActive) dispatchToMountedChild(ev, "cancelTouch") else false
        }
        if (action == MotionEvent.ACTION_DOWN && handedOffToCanvas) {
            cancelHandedOffTouch()
        }
        // Finish an already-handed-off ancestor scroll stream even if the native child scrolled
        // offscreen and hideBinding() set blockInteraction = true mid-drag.
        if (handedOffToCanvas) {
            val res = forwardTouchToCanvas?.invoke(ev) ?: false
            if (action == MotionEvent.ACTION_UP) {
                handedOffToCanvas = false
                childDisallowedIntercept = false
            }
            return res
        }
        if (blockInteraction || blockPointer) {
            cancelActiveTouch()
            return false
        }
        if (action == MotionEvent.ACTION_DOWN) {
            if (pointOutsideClip(ev.x, ev.y)) return false
            if (touchInProgress) cancelActiveTouch()
            childDisallowedIntercept = false
            handedOffToCanvas = false
            downRawX = ev.rawX
            downRawY = ev.rawY
            downTimeMs = ev.downTime
            val handled = dispatchToMountedChild(ev, "touch", requireVisible = true)
            if (handled) {
                touchInProgress = true
                return true
            }
            touchInProgress = false
            val forward = forwardTouchToCanvas
            if (forward != null) {
                handedOffToCanvas = true
                val accepted = forward(ev)
                if (!accepted) handedOffToCanvas = false
                return accepted
            }
            return false
        }
        if (!touchInProgress) return false
        if (action == MotionEvent.ACTION_MOVE && !childDisallowedIntercept) {
            val axes = ancestorScrollAxes?.invoke() ?: 0
            val forward = forwardTouchToCanvas
            if (forward != null && shouldHandoffToAncestorScroll(
                    axes = axes,
                    dxPx = ev.rawX - downRawX,
                    dyPx = ev.rawY - downRawY,
                    touchSlopPx = touchSlopPx,
                    childDisallowedIntercept = false,
                )
            ) {
                val down = MotionEvent.obtain(downTimeMs, downTimeMs, MotionEvent.ACTION_DOWN, downRawX, downRawY, 0)
                val accepted = try {
                    forward(down)
                } finally {
                    down.recycle()
                }
                if (accepted) {
                    handedOffToCanvas = true
                    cancelActiveTouch()
                    return forward(ev)
                }
            }
        }
        if (action == MotionEvent.ACTION_UP) {
            touchInProgress = false
            childDisallowedIntercept = false
        }
        return dispatchToMountedChild(ev, "touch")
    }

    private fun allowTouchExploreHover(ev: MotionEvent): Boolean {
        val action = ev.actionMasked
        if (action == MotionEvent.ACTION_HOVER_EXIT) return true
        if (action != MotionEvent.ACTION_HOVER_ENTER && action != MotionEvent.ACTION_HOVER_MOVE) {
            return false
        }
        return allowExploreHoverWhenDisabled && ev.isFromSource(InputDevice.SOURCE_TOUCHSCREEN)
    }

    override fun onInterceptHoverEvent(event: MotionEvent): Boolean {
        if (interceptHoverForDisabledProxy && allowTouchExploreHover(event)) return true
        if (blockInteraction && !allowTouchExploreHover(event)) return true
        return super.onInterceptHoverEvent(event)
    }

    override fun dispatchHoverEvent(ev: MotionEvent): Boolean {
        val action = ev.actionMasked
        if (action == MotionEvent.ACTION_HOVER_EXIT) {
            return super.dispatchHoverEvent(ev)
        }
        val isTouchExplore = (action == MotionEvent.ACTION_HOVER_ENTER || action == MotionEvent.ACTION_HOVER_MOVE) &&
            ev.isFromSource(InputDevice.SOURCE_TOUCHSCREEN)
        if (isTouchExplore && hideAccessibilityHover) return false
        if (blockPointer) return false
        if (blockInteraction && !allowTouchExploreHover(ev)) return false
        if (pointOutsideClip(ev.x, ev.y)) return false
        if (isTouchExplore && allowExploreHoverWhenDisabled) {
            onAccessibilityReconcile?.invoke()
        }
        val handled = super.dispatchHoverEvent(ev)
        if (isTouchExplore) {
            // Consume accepted in-clip Explore-by-Touch enter/move so rootLayout does not leak
            // hover to lower-Z siblings behind this native view.
            return true
        }
        return handled
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (blockInteraction) return false
        return super.dispatchKeyEvent(event)
    }

    override fun dispatchGenericMotionEvent(ev: MotionEvent): Boolean {
        val action = ev.actionMasked
        if (action == MotionEvent.ACTION_HOVER_EXIT) {
            return super.dispatchGenericMotionEvent(ev)
        }
        val isTouchExplore = (action == MotionEvent.ACTION_HOVER_ENTER || action == MotionEvent.ACTION_HOVER_MOVE) &&
            ev.isFromSource(InputDevice.SOURCE_TOUCHSCREEN)
        if (isTouchExplore && hideAccessibilityHover) return false
        if (blockPointer) return false
        if (blockInteraction && !allowTouchExploreHover(ev)) return false
        if (ev.isFromSource(InputDevice.SOURCE_CLASS_POINTER) && pointOutsideClip(ev.x, ev.y)) return false
        val handled = super.dispatchGenericMotionEvent(ev)
        if (isTouchExplore) return true
        return handled
    }
}

/** An immutable lookup for the owner, with callbacks that run and recheck identity on main. */
internal typealias CommandTargets = Map<Pair<String, String>, Pair<Any, (String, Map<String, Any?>) -> Unit>>

internal fun NativeViewHostSlot.captureCommandTargets(): CommandTargets {
    val targets = mutableMapOf<Pair<String, String>, Pair<Any, (String, Map<String, Any?>) -> Unit>>()
    val ambiguous = mutableSetOf<Pair<String, String>>()
    for ((instance, raw) in shared.mountedInstances) {
        val binding = raw as NativeBinding
        if (binding.isHidden || binding.isInert || binding.isDisabled) continue
        val token = binding.commandToken ?: continue
        val id = binding.commandId ?: continue
        val key = binding.tag to id
        val dispatch: (String, Map<String, Any?>) -> Unit = { operation, args ->
            check(!shared.destroyed && !shared.deferringEvents && binding.instance === instance)
            check(binding.commandToken === token && !binding.isInert && !binding.isDisabled && !binding.isHidden)
            check(binding.commandId == id)
            instance.command(operation, args)
        }
        if (targets.put(key, token to dispatch) != null) ambiguous.add(key)
    }
    for (key in ambiguous) targets.remove(key)
    return targets
}

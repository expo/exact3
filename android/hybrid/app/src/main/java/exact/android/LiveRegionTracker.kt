package exact.android

import android.view.View

internal data class LiveText(val text: String, val trailingNewline: Boolean)

/**
 * Live-region announcement state machine shared by [CanvasAccessibility] and JVM tests.
 *
 * Seeds initial live content silently unless immediate announcements are enabled (for example, a
 * newly presented modal sheet), tracks logical live-region text independently of partial viewport
 * clipping, retains baselines across temporary scroll/modal occlusion, and commits announcement
 * state only when the host accepts the event.
 */
internal class LiveRegionTracker(
    baselineInitialized: Boolean = false,
) {
    private class Entry(
        var generation: Int,
        var lastObservedText: String,
        var lastAnnouncedText: String,
        var lastAnnouncedMs: Long,
        var pendingText: String?,
        var pendingTrailingNewline: Boolean,
        var mode: Int,
        var exposed: Boolean,
        var retryAtMs: Long = 0L,
    )

    private val entries = HashMap<Int, Entry>(4)
    private val pendingIds = HashSet<Int>(4)
    internal var lastInspectedCount: Int = 0
        private set
    var baselineInitialized: Boolean = baselineInitialized
        private set

    fun hasPending(): Boolean = pendingIds.isNotEmpty()

    private fun setPending(id: Int, entry: Entry, text: String, trailingNewline: Boolean) {
        entry.pendingText = text
        entry.pendingTrailingNewline = trailingNewline
        pendingIds.add(id)
    }

    private fun clearPending(id: Int, entry: Entry) {
        entry.pendingText = null
        entry.pendingTrailingNewline = false
        entry.retryAtMs = 0L
        pendingIds.remove(id)
    }

    fun enableImmediateAnnouncements() {
        baselineInitialized = true
    }

    /**
     * Prune explicitly removed, hidden (`aria-hidden`/`opacity <= 0`/`inert`), or `aria-live="off"`
     * entries while announcement delivery is suspended (for example, behind a modal dialog) without
     * altering baselines for temporarily occluded regions.
     */
    fun pruneInactiveLiveRegions(scene: SceneState) {
        if (!baselineInitialized || entries.isEmpty()) return
        val it = entries.entries.iterator()
        while (it.hasNext()) {
            val (id, entry) = it.next()
            val node = scene.nodes[id]
            val mode = if (node != null) liveRegionModeOf(node) else View.ACCESSIBILITY_LIVE_REGION_NONE
            if (node == null || node.generation != entry.generation ||
                mode == View.ACCESSIBILITY_LIVE_REGION_NONE ||
                isExplicitlyHiddenFromAx(scene, node)
            ) {
                pendingIds.remove(id)
                it.remove()
            } else {
                entry.exposed = false
                clearPending(id, entry)
                entry.mode = mode
            }
        }
    }

    fun reconcile(
        scene: SceneState,
        exposedOrder: List<Int>,
        exposedSet: Set<Int>,
        nowMs: Long,
        renderRootOverride: Int = 0,
        affectedIds: Set<Int>? = null,
        readingRank: Map<Int, Int>? = null,
        transformFor: ((Int) -> GestureController.TransformState?)? = null,
        emit: (id: Int, text: String) -> Boolean,
    ): Long {
        if (!baselineInitialized) {
            entries.clear()
            pendingIds.clear()
            for (id in scene.liveRegionIds) {
                val node = scene.nodes[id] ?: continue
                val mode = liveRegionModeOf(node)
                if (mode == View.ACCESSIBILITY_LIVE_REGION_NONE) continue
                if (!belongsToSurface(scene, node, renderRootOverride)) continue
                if (isExplicitlyHiddenFromAx(scene, node)) continue
                val exposed = exposedSet.contains(id)
                val liveText = collectLiveRegionTextWithBoundary(scene, node, transformFor)
                entries[id] = Entry(
                    node.generation,
                    liveText.text,
                    liveText.text,
                    nowMs,
                    null,
                    false,
                    mode,
                    exposed = exposed,
                )
            }
            baselineInitialized = true
            return Long.MAX_VALUE
        }

        if (affectedIds == null && entries.isNotEmpty()) {
            val it = entries.entries.iterator()
            while (it.hasNext()) {
                val (id, entry) = it.next()
                val node = scene.nodes[id]
                val mode = if (node != null) liveRegionModeOf(node) else View.ACCESSIBILITY_LIVE_REGION_NONE
                if (node == null || node.generation != entry.generation ||
                    mode == View.ACCESSIBILITY_LIVE_REGION_NONE ||
                    isExplicitlyHiddenFromAx(scene, node)
                ) {
                    pendingIds.remove(id)
                    it.remove()
                } else if (!exposedSet.contains(id)) {
                    entry.exposed = false
                    clearPending(id, entry)
                    entry.mode = mode
                }
            }
        }

        var earliestDueMs = Long.MAX_VALUE
        var inspected = 0
        val candidates: Iterable<Int> = when {
            affectedIds == null -> exposedOrder
            affectedIds.size <= 1 -> affectedIds
            readingRank != null -> affectedIds.sortedBy { readingRank[it] ?: Int.MAX_VALUE }
            else -> exposedOrder.filter { affectedIds.contains(it) }
        }
        for (id in candidates) {
            inspected++
            if (affectedIds != null && !exposedSet.contains(id)) continue
            if (!scene.liveRegionIds.contains(id)) continue
            val node = scene.nodes[id] ?: continue
            val mode = liveRegionModeOf(node)
            if (mode == View.ACCESSIBILITY_LIVE_REGION_NONE) continue
            // Diff against logical live-region text so partial viewport clipping during scrolling
            // never invents text changes across multi-child containers.
            val liveText = collectLiveRegionTextWithBoundary(scene, node, transformFor)
            val text = liveText.text
            val prev = entries[id]
            val isNew = prev == null || prev.generation != node.generation
            val wasOccluded = prev != null && !prev.exposed
            if (text.isEmpty()) {
                if (isNew) {
                    pendingIds.remove(id)
                    entries[id] = Entry(node.generation, "", "", nowMs, null, false, mode, exposed = true)
                } else {
                    prev.lastObservedText = ""
                    prev.lastAnnouncedText = ""
                    clearPending(id, prev)
                    prev.mode = mode
                    prev.exposed = true
                }
                continue
            }
            val entry = if (isNew) {
                pendingIds.remove(id)
                Entry(node.generation, text, "", nowMs, null, false, mode, exposed = true).also {
                    entries[id] = it
                }
            } else {
                prev.also {
                    it.exposed = true
                    it.mode = mode
                }
            }
            val textChanged = isNew || entry.lastObservedText != text
            entry.lastObservedText = text
            if (!isNew && entry.lastAnnouncedText == text) {
                clearPending(id, entry)
            } else if (textChanged || wasOccluded || entry.pendingText != null) {
                if (textChanged && mode == View.ACCESSIBILITY_LIVE_REGION_ASSERTIVE && entry.retryAtMs > 0L) {
                    entry.retryAtMs = 0L
                }
                if (entry.retryAtMs > 0L && nowMs < entry.retryAtMs) {
                    setPending(id, entry, text, liveText.trailingNewline)
                    if (entry.retryAtMs < earliestDueMs) earliestDueMs = entry.retryAtMs
                } else if (shouldAnnounceLiveUpdate(
                        mode = mode,
                        prevAnnouncedText = entry.lastAnnouncedText.ifEmpty { null },
                        prevAnnouncedMs = entry.lastAnnouncedMs,
                        nextText = text,
                        nowMs = nowMs,
                        revealed = isNew,
                        settled = false,
                        trailingNewline = liveText.trailingNewline,
                    )
                ) {
                    if (emit(id, text)) {
                        entry.lastAnnouncedText = text
                        entry.lastAnnouncedMs = nowMs
                        clearPending(id, entry)
                    } else {
                        setPending(id, entry, text, liveText.trailingNewline)
                        val retryDue = nowMs + LIVE_CADENCE_MS
                        entry.retryAtMs = retryDue
                        if (retryDue < earliestDueMs) earliestDueMs = retryDue
                    }
                } else {
                    setPending(id, entry, text, liveText.trailingNewline)
                    val due = entry.lastAnnouncedMs + LIVE_CADENCE_MS
                    if (due < earliestDueMs) earliestDueMs = due
                }
            }
        }
        if (affectedIds != null && pendingIds.isNotEmpty()) {
            for (pid in pendingIds) {
                inspected++
                val entry = entries[pid] ?: continue
                if (entry.pendingText != null) {
                    val due = if (entry.retryAtMs > 0L) entry.retryAtMs else entry.lastAnnouncedMs + LIVE_CADENCE_MS
                    if (due < earliestDueMs) earliestDueMs = due
                }
            }
        }
        lastInspectedCount = inspected
        return earliestDueMs
    }

    fun flush(
        scene: SceneState,
        exposedOrder: List<Int>,
        exposedSet: Set<Int>,
        nowMs: Long,
        readingRank: Map<Int, Int>? = null,
        transformFor: ((Int) -> GestureController.TransformState?)? = null,
        emit: (id: Int, text: String) -> Boolean,
    ): Long {
        lastInspectedCount = 0
        if (!baselineInitialized || pendingIds.isEmpty()) return Long.MAX_VALUE
        val candidates: List<Int> = when {
            pendingIds.size == 1 -> listOf(pendingIds.first())
            readingRank != null -> pendingIds.sortedBy { readingRank[it] ?: Int.MAX_VALUE }
            else -> {
                val ordered = ArrayList<Int>(pendingIds.size)
                for (id in exposedOrder) {
                    if (pendingIds.contains(id)) ordered.add(id)
                }
                for (id in pendingIds) {
                    if (!exposedSet.contains(id)) ordered.add(id)
                }
                ordered
            }
        }
        var earliestDueMs = Long.MAX_VALUE
        var inspected = 0
        for (id in candidates) {
            inspected++
            val entry = entries[id]
            if (entry == null) {
                pendingIds.remove(id)
                continue
            }
            val node = scene.nodes[id]
            val mode = if (node != null) liveRegionModeOf(node) else View.ACCESSIBILITY_LIVE_REGION_NONE
            if (node == null || node.generation != entry.generation ||
                mode == View.ACCESSIBILITY_LIVE_REGION_NONE ||
                isExplicitlyHiddenFromAx(scene, node)
            ) {
                pendingIds.remove(id)
                entries.remove(id)
                continue
            }
            if (!exposedSet.contains(id)) {
                entry.exposed = false
                clearPending(id, entry)
                entry.mode = mode
                continue
            }
            val pending = entry.pendingText
            if (pending == null) {
                pendingIds.remove(id)
                continue
            }
            entry.mode = mode
            val liveText = collectLiveRegionTextWithBoundary(scene, node, transformFor)
            val currentText = liveText.text
            if (currentText.isEmpty()) {
                entry.lastObservedText = ""
                entry.lastAnnouncedText = ""
                clearPending(id, entry)
                continue
            }
            val text = if (currentText != entry.lastObservedText) currentText else pending
            val due = if (entry.retryAtMs > 0L) entry.retryAtMs else entry.lastAnnouncedMs + LIVE_CADENCE_MS
            if ((entry.retryAtMs == 0L && mode == View.ACCESSIBILITY_LIVE_REGION_ASSERTIVE) || nowMs >= due) {
                if (shouldAnnounceLiveUpdate(
                        mode = mode,
                        prevAnnouncedText = entry.lastAnnouncedText.ifEmpty { null },
                        prevAnnouncedMs = entry.lastAnnouncedMs,
                        nextText = text,
                        nowMs = nowMs,
                        revealed = false,
                        settled = true,
                        trailingNewline = liveText.trailingNewline || entry.pendingTrailingNewline,
                    )
                ) {
                    if (emit(id, text)) {
                        entry.lastObservedText = text
                        entry.lastAnnouncedText = text
                        entry.lastAnnouncedMs = nowMs
                        clearPending(id, entry)
                    } else if (entry.retryAtMs == 0L) {
                        // First trailing attempt failed: allow one bounded retry after LIVE_CADENCE_MS.
                        val retryDue = nowMs + LIVE_CADENCE_MS
                        entry.retryAtMs = retryDue
                        setPending(id, entry, text, liveText.trailingNewline || entry.pendingTrailingNewline)
                        if (retryDue < earliestDueMs) earliestDueMs = retryDue
                    } else {
                        // Stop retrying on a timer loop; future deltas touching this region retry.
                        entry.lastObservedText = entry.lastAnnouncedText
                        clearPending(id, entry)
                    }
                } else {
                    entry.lastObservedText = text
                    clearPending(id, entry)
                }
            } else if (due < earliestDueMs) {
                earliestDueMs = due
            }
        }
        lastInspectedCount = inspected
        return earliestDueMs
    }

    companion object {
        // Matches `apple/swift/Accessibility.swift` (`shouldAnnounceLiveText`, 0.35s).
        const val LIVE_CADENCE_MS = 350L

        fun belongsToSurface(scene: SceneState, node: SceneNode, renderRootOverride: Int): Boolean {
            var cur: SceneNode? = node
            var depth = 0
            val maxSteps = scene.nodes.size
            while (cur != null) {
                if (renderRootOverride != 0) {
                    if (cur.id == renderRootOverride) return true
                    if (cur.isDialogRoot) return false
                } else if (cur.isDialogRoot) {
                    return false
                }
                val pid = cur.parentId
                if (pid == 0) {
                    if (renderRootOverride != 0) return false
                    for (r in scene.roots) {
                        if (r == cur.id) return true
                    }
                    return false
                }
                if (pid == cur.id || depth >= maxSteps) return false
                cur = scene.nodes[pid]
                depth++
            }
            return false
        }

        fun hasNestedLiveBoundary(
            scene: SceneState,
            node: SceneNode,
            transformFor: ((Int) -> GestureController.TransformState?)? = null,
        ): Boolean {
            if (node.children.isEmpty()) return false
            val maxSteps = scene.nodes.size.coerceAtLeast(1)
            val stack = ArrayList<SceneNode>(8)
            val rootKids = node.children
            for (i in rootKids.size - 1 downTo 0) {
                val child = scene.nodes[rootKids[i]] ?: continue
                val gOpacity = transformFor?.invoke(child.id)?.opacity ?: 1f
                if (!child.inert && !child.isCovered && !child.isAxHidden && !child.isDialogRoot &&
                    child.opacity * gOpacity > 0f
                ) {
                    stack.add(child)
                }
            }
            var steps = 0
            while (stack.isNotEmpty() && steps < maxSteps) {
                val cur = stack.removeAt(stack.size - 1)
                steps++
                if (cur.isAxLive || cur.isAxLiveOff) return true
                val kids = cur.children
                for (i in kids.size - 1 downTo 0) {
                    val child = scene.nodes[kids[i]] ?: continue
                    val gOpacity = transformFor?.invoke(child.id)?.opacity ?: 1f
                    if (!child.inert && !child.isCovered && !child.isAxHidden && !child.isDialogRoot &&
                        child.opacity * gOpacity > 0f
                    ) {
                        stack.add(child)
                    }
                }
            }
            return false
        }

        /**
         * True when `node` is explicitly hidden from accessibility (`aria-hidden`, `opacity <= 0`,
         * or effective authored `inert`), distinct from temporary route-cover occlusion
         * (`isCovered`). Walks full logical ancestry past `renderRootOverride` so an `aria-hidden`
         * ancestor above a dialog or sheet still suppresses announcements.
         */
        fun isExplicitlyHiddenFromAx(scene: SceneState, node: SceneNode): Boolean {
            if (!node.isCovered && node.inert) return true
            return scene.isEffectivelyAxHidden(node.id)
        }

        fun liveRegionModeOf(node: SceneNode): Int = when {
            node.isAxLiveOff -> View.ACCESSIBILITY_LIVE_REGION_NONE
            node.isAxLiveAssertive -> View.ACCESSIBILITY_LIVE_REGION_ASSERTIVE
            node.isAxLivePolite -> View.ACCESSIBILITY_LIVE_REGION_POLITE
            node.role == ROLE_ALERT -> View.ACCESSIBILITY_LIVE_REGION_ASSERTIVE
            node.role == ROLE_STATUS || node.role == ROLE_LOG -> View.ACCESSIBILITY_LIVE_REGION_POLITE
            else -> View.ACCESSIBILITY_LIVE_REGION_NONE
        }

        fun hasTrailingNewline(raw: String): Boolean {
            for (i in raw.length - 1 downTo 0) {
                val c = raw[i]
                if (c == '\n' || c == '\r') return true
                if (!c.isWhitespace()) return false
            }
            return false
        }

        /**
         * Decides whether a live-region text update announces immediately or waits for the trailing
         * [LIVE_CADENCE_MS] flush (`LiveRegionTracker`). Assertive regions, newly mounted or
         * revealed regions, settled flushes, sentence boundaries (`.`, `!`, `?`, trailing newline),
         * and updates past [LIVE_CADENCE_MS] announce immediately; rapid mid-sentence polite
         * updates wait for [LIVE_CADENCE_MS] (sharing the 350 ms window and sentence-boundary rule
         * with `apple/swift/Accessibility.swift` `shouldAnnounceLiveText`, while Android
         * additionally dispatches assertive updates immediately and flushes trailing updates).
         */
        fun shouldAnnounceLiveUpdate(
            mode: Int,
            prevAnnouncedText: String?,
            prevAnnouncedMs: Long,
            nextText: String,
            nowMs: Long,
            revealed: Boolean,
            settled: Boolean,
            trailingNewline: Boolean = false,
        ): Boolean {
            if (mode == View.ACCESSIBILITY_LIVE_REGION_NONE || nextText.isEmpty()) return false
            if (!revealed && prevAnnouncedText == nextText) return false
            if (mode == View.ACCESSIBILITY_LIVE_REGION_ASSERTIVE || revealed || settled || prevAnnouncedText == null) {
                return true
            }
            val last = nextText[nextText.length - 1]
            val sentenceBoundary = trailingNewline || last == '.' || last == '!' || last == '?' || last == '\n'
            return sentenceBoundary || (nowMs - prevAnnouncedMs) >= LIVE_CADENCE_MS
        }

        fun collectLiveRegionTextWithBoundary(
            scene: SceneState,
            node: SceneNode,
            transformFor: ((Int) -> GestureController.TransformState?)? = null,
        ): LiveText {
            val raw = if (node.kind == KIND_TEXT) {
                node.text.ifEmpty { node.label }
            } else {
                val sb = StringBuilder()
                scene.descendantText(node, sb, skipNestedLive = true, transformFor = transformFor)
                if (sb.isNotEmpty()) sb.toString() else node.label
            }
            val trimmed = raw.trim()
            return LiveText(trimmed, trimmed.isNotEmpty() && hasTrailingNewline(raw))
        }

        fun collectLiveRegionText(
            scene: SceneState,
            node: SceneNode,
            transformFor: ((Int) -> GestureController.TransformState?)? = null,
        ): String = collectLiveRegionTextWithBoundary(scene, node, transformFor).text
    }
}

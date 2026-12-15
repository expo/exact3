package exact.android

import java.nio.ByteBuffer

/**
 * Session-scoped `Table::Transform` (`EXTF`) state and decoder compiled into Android APKs
 * declaring translation or planar rotation (`--has-transforms == 1`, `P9`, `P12`).
 */
internal class ExactTransforms {
    private class Entry(
        val tx: Float,
        val ty: Float,
        val txPct: Float,
        val tyPct: Float,
        val tz: Float,
        val angle: Float,
    ) {
        val rotated = if (angle != 0f) GestureController.TransformState() else null
        val isNonZero: Boolean
            get() = tx != 0f || ty != 0f || txPct != 0f || tyPct != 0f || tz != 0f || angle != 0f

        fun sameAs(other: Entry): Boolean =
            tx == other.tx && ty == other.ty && txPct == other.txPct && tyPct == other.tyPct && tz == other.tz && angle == other.angle
    }

    private val entries = HashMap<Int, Entry>(16)
    internal var version: Int = 0
        private set

    fun clear() {
        if (EXACT_NATIVE_VIEWS_ENABLED && entries.isNotEmpty()) version++
        entries.clear()
    }

    fun removeNode(id: Int): Boolean {
        val removed = entries.remove(id) != null
        if (EXACT_NATIVE_VIEWS_ENABLED && removed) version++
        return removed
    }

    fun hasTransform(id: Int): Boolean = entries.containsKey(id)

    fun dx(node: SceneNode): Float {
        val e = entries[node.id] ?: return 0f
        val v = e.tx + node.shownWidth * e.txPct * 0.01f
        return if (v.isFinite()) v else 0f
    }

    fun dy(node: SceneNode): Float {
        val e = entries[node.id] ?: return 0f
        val v = e.ty + node.shownHeight * e.tyPct * 0.01f
        return if (v.isFinite()) v else 0f
    }

    fun visual(id: Int, base: GestureController.TransformState?): GestureController.TransformState? {
        val entry = entries[id] ?: return base
        val out = entry.rotated ?: return base
        out.tx = base?.tx ?: 0f
        out.ty = base?.ty ?: 0f
        out.scale = base?.scale ?: 1f
        out.rotateDeg = entry.angle + (base?.rotateDeg ?: 0f)
        out.opacity = base?.opacity ?: 1f
        out.heightOverride = base?.heightOverride ?: Float.NaN
        return out
    }

    fun forEachNodeId(fn: (Int) -> Unit) {
        for (id in entries.keys) fn(id)
    }

    fun applyTail(buf: ByteBuffer, scene: SceneState): Boolean {
        if (buf.remaining() < 4) return false
        val startPos = buf.position()
        if (buf.int != TRANSFORM_TAIL_MAGIC) {
            buf.position(startPos)
            return false
        }
        check(buf.remaining() >= 9) { "truncated EXTF transform tail header" }
        val flags = buf.get().toInt()
        check(flags in 0..3) { "unknown EXTF flags" }
        val whole = flags and 1 != 0
        val angles = flags and 2 != 0
        val remCount = buf.int
        check(remCount >= 0 && remCount <= buf.remaining() / 4) {
            "truncated EXTF removals: count=$remCount remaining=${buf.remaining()}"
        }
        val removed = IntArray(remCount) { buf.int }
        check(buf.remaining() >= 4) { "truncated EXTF upsert count" }
        val upsertCount = buf.int
        check(upsertCount >= 0 && upsertCount <= buf.remaining() / (if (angles) 28 else 24)) {
            "truncated EXTF upserts: count=$upsertCount remaining=${buf.remaining()}"
        }
        val upsertIds = IntArray(upsertCount)
        val upsertEntries = arrayOfNulls<Entry>(upsertCount)
        for (i in 0 until upsertCount) {
            upsertIds[i] = buf.int
            val tx = readFinite(buf)
            val ty = readFinite(buf)
            val txPct = readFinite(buf)
            val tyPct = readFinite(buf)
            val tz = readFinite(buf)
            upsertEntries[i] = Entry(tx, ty, txPct, tyPct, tz, if (angles) readFinite(buf) else 0f)
        }
        var topologyChanged = false
        var valueChanged = false
        if (whole && entries.isNotEmpty()) {
            for (id in entries.keys) scene.markEnclosingRowDirty(id)
            entries.clear()
            topologyChanged = true
            valueChanged = true
        }
        for (id in removed) {
            if (entries.remove(id) != null) {
                scene.markEnclosingRowDirty(id)
                topologyChanged = true
                valueChanged = true
            }
        }
        for (i in 0 until upsertCount) {
            val id = upsertIds[i]
            val entry = upsertEntries[i]!!
            if (entry.isNonZero) {
                val prev = entries.put(id, entry)
                if (prev == null) {
                    topologyChanged = true
                    if (EXACT_NATIVE_VIEWS_ENABLED) valueChanged = true
                } else if (EXACT_NATIVE_VIEWS_ENABLED && !prev.sameAs(entry)) {
                    valueChanged = true
                }
            } else if (entries.remove(id) != null) {
                topologyChanged = true
                if (EXACT_NATIVE_VIEWS_ENABLED) valueChanged = true
            }
            scene.markEnclosingRowDirty(id)
        }
        if (EXACT_NATIVE_VIEWS_ENABLED && valueChanged) version++
        return topologyChanged
    }

    private companion object {
        const val TRANSFORM_TAIL_MAGIC = 0x45585446

        fun readFinite(buf: ByteBuffer): Float {
            val v = buf.float
            check(v.isFinite()) { "non-finite EXTF transform value" }
            return v
        }
    }
}

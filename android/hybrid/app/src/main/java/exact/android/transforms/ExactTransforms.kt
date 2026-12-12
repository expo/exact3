package exact.android

import java.nio.ByteBuffer

/**
 * Session-scoped `Table::Transform` (`EXTF`) state and decoder compiled into Android APKs
 * declaring `translate` bindings (`--has-transforms == 1`, `P9`, `P12`).
 */
internal class ExactTransforms {
    private class Entry(
        val tx: Float,
        val ty: Float,
        val txPct: Float,
        val tyPct: Float,
        val tz: Float,
    ) {
        val isNonZero: Boolean
            get() = tx != 0f || ty != 0f || txPct != 0f || tyPct != 0f || tz != 0f
    }

    private val entries = HashMap<Int, Entry>(16)

    fun clear() {
        entries.clear()
    }

    fun removeNode(id: Int): Boolean = entries.remove(id) != null

    fun hasTransform(id: Int): Boolean = entries.containsKey(id)

    fun dx(node: SceneNode): Float {
        val e = entries[node.id] ?: return 0f
        val v = e.tx + node.width * e.txPct * 0.01f
        return if (v.isFinite()) v else 0f
    }

    fun dy(node: SceneNode): Float {
        val e = entries[node.id] ?: return 0f
        val v = e.ty + node.height * e.tyPct * 0.01f
        return if (v.isFinite()) v else 0f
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
        val whole = buf.get().toInt() != 0
        val remCount = buf.int
        check(remCount >= 0 && remCount <= buf.remaining() / 4) {
            "truncated EXTF removals: count=$remCount remaining=${buf.remaining()}"
        }
        val removed = IntArray(remCount) { buf.int }
        check(buf.remaining() >= 4) { "truncated EXTF upsert count" }
        val upsertCount = buf.int
        check(upsertCount >= 0 && upsertCount <= buf.remaining() / 24) {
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
            upsertEntries[i] = Entry(tx, ty, txPct, tyPct, tz)
        }
        var topologyChanged = false
        if (whole && entries.isNotEmpty()) {
            for (id in entries.keys) scene.markEnclosingRowDirty(id)
            entries.clear()
            topologyChanged = true
        }
        for (id in removed) {
            if (entries.remove(id) != null) {
                scene.markEnclosingRowDirty(id)
                topologyChanged = true
            }
        }
        for (i in 0 until upsertCount) {
            val id = upsertIds[i]
            val entry = upsertEntries[i]!!
            if (entry.isNonZero) {
                if (entries.put(id, entry) == null) topologyChanged = true
            } else if (entries.remove(id) != null) {
                topologyChanged = true
            }
            scene.markEnclosingRowDirty(id)
        }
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

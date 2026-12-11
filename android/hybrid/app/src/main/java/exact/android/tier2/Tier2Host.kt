package exact.android

import android.graphics.Canvas
import java.nio.ByteBuffer
import java.nio.charset.StandardCharsets
import java.util.concurrent.Executor

/**
 * Real Android Tier-2 text host compiled ONLY into Tier-2 APKs (`LLP 1236.000` D4, `P9`).
 *
 * Owns all session-local Tier-2 state (`glyphFaces`, per-node EXGL wires & decoded docs,
 * and `GlyphTextRenderer`), keeping `SceneNode`, `SceneState`, `ExactCanvasView`, and
 * `ExactActivity` free of Tier-2 state or DEX references on Tier-1 builds (`P9`, `P12`).
 */
internal class Tier2Host {
    private val glyphFaces = HashMap<Int, String>(16)
    private val nodeWires = HashMap<Int, String>(64)
    private val nodeDocs = HashMap<Int, ExglWire.DecodedDocument>(64)
    private val renderer = GlyphTextRenderer()
    private var utf8Scratch = ByteArray(256)
    private var lastFontScale = Float.NaN
    private var lastLocaleTags: String? = null

    private var fontRegistry: ExactFontRegistry? = null

    fun attachFonts(registry: ExactFontRegistry?) {
        fontRegistry = registry
        renderer.attachFonts(registry)
    }

    fun createShaper(): Any = Tier2Shaper(fontRegistry)

    fun clear() {
        glyphFaces.clear()
        nodeWires.clear()
        nodeDocs.clear()
    }

    fun removeNode(id: Int) {
        nodeWires.remove(id)
        nodeDocs.remove(id)
    }

    fun applyTail(buf: ByteBuffer, scene: SceneState, markDirty: (Int) -> Unit) {
        if (buf.remaining() < 4) return
        val pos = buf.position()
        val magic = buf.int
        if (magic != ExglWire.TAIL_MAGIC) {
            buf.position(pos)
            return
        }
        check(buf.remaining() >= 4) { "truncated EXGL tail face count" }
        val faceCount = buf.int
        check(faceCount >= 0 && faceCount <= buf.remaining() / 8) {
            "invalid EXGL face count $faceCount"
        }
        val decodedFaces = ArrayList<Pair<Int, String>>(faceCount.coerceAtMost(256))
        for (i in 0 until faceCount) {
            check(buf.remaining() >= 8) { "truncated EXGL face entry" }
            val faceIdx = buf.int
            val key = readUtf8Strict(buf)
            decodedFaces.add(faceIdx to key)
        }
        check(buf.remaining() >= 4) { "truncated EXGL update count" }
        val updateCount = buf.int
        check(updateCount >= 0 && updateCount <= buf.remaining() / 8) {
            "invalid EXGL update count $updateCount"
        }
        val decodedUpdates = ArrayList<Pair<Int, String>>(updateCount.coerceAtMost(256))
        for (i in 0 until updateCount) {
            check(buf.remaining() >= 8) { "truncated EXGL update entry" }
            val nid = buf.int
            val wire = readUtf8Strict(buf)
            decodedUpdates.add(nid to wire)
        }
        check(buf.remaining() >= 4) { "truncated EXGL removed count" }
        val removedCount = buf.int
        check(removedCount >= 0 && removedCount <= buf.remaining() / 4) {
            "invalid EXGL removed count $removedCount"
        }
        val decodedRemoved = IntArray(removedCount) { buf.int }

        for ((faceIdx, key) in decodedFaces) {
            glyphFaces[faceIdx] = key
        }
        for ((nid, wire) in decodedUpdates) {
            val node = scene.nodes[nid]
            if (node != null && nodeWires[nid] != wire) {
                if (wire.isEmpty()) {
                    nodeWires.remove(nid)
                    nodeDocs.remove(nid)
                } else {
                    nodeWires[nid] = wire
                    nodeDocs.remove(nid)
                }
                node.renderDirty = true
                markDirty(nid)
            }
        }
        for (nid in decodedRemoved) {
            val had = nodeWires.remove(nid) != null
            nodeDocs.remove(nid)
            if (had) {
                scene.nodes[nid]?.let {
                    it.renderDirty = true
                    markDirty(nid)
                }
            }
        }
    }

    fun draw(canvas: Canvas, node: SceneNode, density: Float, isDarkMode: Boolean): Boolean {
        val wire = nodeWires[node.id] ?: return false
        if (wire.isEmpty()) return false
        val doc = nodeDocs[node.id] ?: ExglWire.decodeWire(wire)?.also {
            nodeDocs[node.id] = it
        } ?: return false
        return renderer.draw(canvas, node, doc, glyphFaces, density, isDarkMode)
    }

    fun seedConfig(fontScale: Float, localeTags: String) {
        lastFontScale = fontScale
        lastLocaleTags = localeTags
    }

    fun onConfigChanged(
        fontScale: Float,
        localeTags: String,
        owner: Executor,
        getHandle: () -> Long,
        onInvalidated: (Long) -> Unit,
    ) {
        val prevScale = lastFontScale
        val prevLocale = lastLocaleTags
        if (!prevScale.isNaN() && prevScale == fontScale && prevLocale == localeTags) {
            return
        }
        lastFontScale = fontScale
        lastLocaleTags = localeTags
        renderer.clearCaches()
        owner.execute {
            val h = getHandle()
            if (h != 0L && Native.invalidateTier2Env(h) != 0L) {
                onInvalidated(h)
            }
        }
    }

    private fun readUtf8Strict(buf: ByteBuffer): String {
        check(buf.remaining() >= 4) { "truncated EXGL string length" }
        val len = buf.int
        check(len >= 0 && len <= buf.remaining()) { "invalid EXGL string length $len" }
        if (len == 0) return ""
        if (len > utf8Scratch.size) {
            utf8Scratch = ByteArray(len.coerceAtLeast(utf8Scratch.size * 2))
        }
        buf.get(utf8Scratch, 0, len)
        return String(utf8Scratch, 0, len, StandardCharsets.UTF_8)
    }
}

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

    fun attachFonts(registry: ExactFontRegistry?) {
        renderer.attachFonts(registry)
        Tier2Shaper.attachFonts(registry)
    }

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
        if (buf.remaining() < 8) return
        val pos = buf.position()
        val magic = buf.int
        if (magic != ExglWire.TAIL_MAGIC) {
            buf.position(pos)
            return
        }
        val faceCount = buf.int
        if (faceCount < 0) return
        for (i in 0 until faceCount) {
            if (buf.remaining() < 8) return
            val faceIdx = buf.int
            val key = readUtf8(buf) ?: return
            glyphFaces[faceIdx] = key
        }
        if (buf.remaining() < 4) return
        val updateCount = buf.int
        if (updateCount < 0) return
        for (i in 0 until updateCount) {
            if (buf.remaining() < 8) return
            val nid = buf.int
            val wire = readUtf8(buf) ?: return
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
        if (buf.remaining() < 4) return
        val removedCount = buf.int
        if (removedCount < 0) return
        for (i in 0 until removedCount) {
            if (buf.remaining() < 4) return
            val nid = buf.int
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

    private fun readUtf8(buf: ByteBuffer): String? {
        if (buf.remaining() < 4) return null
        val len = buf.int
        if (len < 0 || len > buf.remaining()) return null
        if (len == 0) return ""
        if (len > utf8Scratch.size) {
            utf8Scratch = ByteArray(len.coerceAtLeast(utf8Scratch.size * 2))
        }
        buf.get(utf8Scratch, 0, len)
        return String(utf8Scratch, 0, len, StandardCharsets.UTF_8)
    }
}

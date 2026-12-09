// Generated from scene/tables/exgl.json (LLP 1236.000 D2). Do not edit directly.
package exact.android

import android.util.Base64
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction

object ExglWire {
    const val MAGIC_ASCII: String = "EXGL"
    const val TAIL_MAGIC: Int = 0x4C475845
    const val FLAG_RTL: Int = 1
    const val DECO_UNDERLINE: Int = 1
    const val DECO_LINE_THROUGH: Int = 2
    const val MIN_VERSION: Int = 1
    const val MAX_VERSION: Int = 3

    class GlyphRun(
        val faceIndex: Int,
        val sizeBits: Int,
        val colorRgba: Int,
        val decorations: Int,
        val glyphIds: IntArray,
        val positions: FloatArray,
        val advances: FloatArray,
        val sourceStarts: IntArray,
        val sourceEnds: IntArray,
    )

    class DecodedLine(
        val originX: Float,
        val originY: Float,
        val baseline: Float,
        val used: Float,
        val height: Float,
        val runs: List<GlyphRun>,
    )

    class DecodedDocument(
        val version: Int,
        val lines: List<DecodedLine>,
        val sourceText: String,
        val isRtl: Boolean,
    )

    fun decodeWire(b64: String): DecodedDocument? {
        if (b64.isEmpty()) return null
        val raw = try {
            Base64.decode(b64, Base64.DEFAULT)
        } catch (_: Throwable) {
            return null
        }
        return decodeRaw(raw)
    }

    fun decodeRaw(raw: ByteArray): DecodedDocument? {
        if (raw.size < 12) return null
        if (raw[0] != 69.toByte() || raw[1] != 88.toByte() ||
            raw[2] != 71.toByte() || raw[3] != 76.toByte()
        ) {
            return null
        }
        val buf = ByteBuffer.wrap(raw).order(ByteOrder.LITTLE_ENDIAN)
        buf.position(4)
        val version = buf.short.toInt() and 0xFFFF
        if (version !in MIN_VERSION..MAX_VERSION) return null
        val flags = buf.short.toInt() and 0xFFFF
        val isRtl = (flags and FLAG_RTL) != 0
        val lineCount = buf.int
        if (lineCount < 0) return null
        val hasRichGlyphs = version >= 2
        val hasV3 = version >= 3
        var sourceText = ""
        var textByteLen = 0
        if (hasRichGlyphs) {
            if (buf.remaining() < 4) return null
            val textLen = buf.int
            if (textLen < 0 || textLen > buf.remaining()) return null
            if (textLen > 0) {
                val slice = buf.slice()
                slice.limit(textLen)
                sourceText = try {
                    Charsets.UTF_8
                        .newDecoder()
                        .onMalformedInput(CodingErrorAction.REPORT)
                        .onUnmappableCharacter(CodingErrorAction.REPORT)
                        .decode(slice)
                        .toString()
                } catch (_: CharacterCodingException) {
                    return null
                }
                buf.position(buf.position() + textLen)
            }
            textByteLen = textLen
        }
        val minLineBytes = lineCount.toLong() * 24L
        if (minLineBytes > buf.remaining().toLong()) return null

        val runHeaderBytes = if (hasV3) 17 else 12
        val glyphBytes = if (hasRichGlyphs) 22 else 10
        val lines = ArrayList<DecodedLine>(lineCount)
        for (li in 0 until lineCount) {
            if (buf.remaining() < 24) return null
            val originX = buf.float
            val originY = buf.float
            val baseline = buf.float
            val used = buf.float
            val height = buf.float
            if (!originX.isFinite() || !originY.isFinite() || !baseline.isFinite() ||
                !used.isFinite() || !height.isFinite()
            ) {
                return null
            }
            val runCount = buf.int
            if (runCount < 0) return null
            val minRunBytes = runCount.toLong() * runHeaderBytes.toLong()
            if (minRunBytes > buf.remaining().toLong()) return null
            val runs = ArrayList<GlyphRun>(runCount)
            for (ri in 0 until runCount) {
                if (buf.remaining() < runHeaderBytes) return null
                val faceIndex = buf.int
                val sizeBits = buf.int
                if (!Float.fromBits(sizeBits).isFinite()) return null
                val colorRgba = if (hasV3) buf.int else 0
                val decorations = if (hasV3) (buf.get().toInt() and 0xFF) else 0
                val glyphCount = buf.int
                if (glyphCount < 0) return null
                val neededGlyphBytes = glyphCount.toLong() * glyphBytes.toLong()
                if (neededGlyphBytes > buf.remaining().toLong()) return null
                val gIds = IntArray(glyphCount)
                val pos = FloatArray(glyphCount * 2)
                val adv = if (hasRichGlyphs) FloatArray(glyphCount) else FloatArray(0)
                val s0 = if (hasRichGlyphs) IntArray(glyphCount) else IntArray(0)
                val s1 = if (hasRichGlyphs) IntArray(glyphCount) else IntArray(0)
                for (gi in 0 until glyphCount) {
                    gIds[gi] = buf.short.toInt() and 0xFFFF
                    val gx = buf.float
                    val gy = buf.float
                    if (!gx.isFinite() || !gy.isFinite()) return null
                    pos[gi * 2] = gx
                    pos[gi * 2 + 1] = gy
                    if (hasRichGlyphs) {
                        val ga = buf.float
                        if (!ga.isFinite()) return null
                        val startByte = buf.int
                        val endByte = buf.int
                        if (startByte < 0 || startByte > endByte || endByte > textByteLen) {
                            return null
                        }
                        adv[gi] = ga
                        s0[gi] = startByte
                        s1[gi] = endByte
                    }
                }
                runs.add(GlyphRun(faceIndex, sizeBits, colorRgba, decorations, gIds, pos, adv, s0, s1))
            }
            lines.add(DecodedLine(originX, originY, baseline, used, height, runs))
        }
        if (buf.remaining() != 0) return null
        return DecodedDocument(version, lines, sourceText, isRtl)
    }
}

package exact.android

import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Typeface
import android.graphics.fonts.Font
import android.graphics.fonts.FontStyle
import android.graphics.fonts.SystemFonts
import android.os.Build
import android.util.Base64
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.max
import kotlin.math.min
import kotlin.math.round

/**
 * Android Tier-2 glyph renderer (`LLP 1186` Q6, `LLP 1186.003`).
 *
 * Decodes `EXGL` v1, v2, and v3 wire payloads emitted by `exact-text` +
 * `exact-text-android`, painting positioned glyph IDs natively via Android
 * API 31+ `Canvas.drawGlyphs` (with a clean pre-API-31 `drawText` fallback),
 * per-run colors, underline/line-through decorations, and LTR/RTL/BiDi
 * character hit-testing and selection rectangles.
 */
class GlyphTextRenderer {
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
        val lines: List<DecodedLine>,
        val sourceText: String,
        val isRtl: Boolean,
    )

    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val decoPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
    private val fontCache = HashMap<String, Font?>()
    private val scaledPos = FloatArray(1024)

    fun clearCaches() {
        fontCache.clear()
    }

    fun draw(
        canvas: Canvas,
        node: SceneNode,
        faceKeys: Map<Int, String>,
        density: Float,
        isDarkMode: Boolean,
    ) {
        val doc = node.cachedGlyphDoc ?: decodeWire(node.glyphLinesWire).also {
            node.cachedGlyphDoc = it
        }
        val fallbackColor = if (isDarkMode) 0xFFF8FAFC.toInt() else 0xFF0F172A.toInt()
        val defaultArgb = if (node.textColor != 0) node.textColor else fallbackColor

        for (line in doc.lines) {
            for (run in line.runs) {
                val count = run.glyphIds.size
                if (count == 0) continue
                val fontSizeDp = Float.fromBits(run.sizeBits)
                val fontSizePx = fontSizeDp * density
                val runArgb = if (run.colorRgba != 0) rgbaToArgb(run.colorRgba) else defaultArgb
                val faceKey = faceKeys[run.faceIndex] ?: "sans-serif"
                paint.color = runArgb
                paint.textSize = fontSizePx

                if (Build.VERSION.SDK_INT >= 31) {
                    val font = resolveApi31Font(faceKey)
                    if (font != null) {
                        val pos = if (count * 2 <= scaledPos.size) scaledPos else FloatArray(count * 2)
                        for (i in 0 until count) {
                            pos[i * 2] = run.positions[i * 2] * density
                            pos[i * 2 + 1] = run.positions[i * 2 + 1] * density
                        }
                        canvas.drawGlyphs(run.glyphIds, 0, pos, 0, count, font, paint)
                    } else {
                        drawFallbackSlice(canvas, doc.sourceText, run, faceKey, density)
                    }
                } else {
                    drawFallbackSlice(canvas, doc.sourceText, run, faceKey, density)
                }

                if (run.decorations != 0 && run.advances.size == count) {
                    var minX = Float.POSITIVE_INFINITY
                    var maxX = Float.NEGATIVE_INFINITY
                    for (i in 0 until count) {
                        val x0 = run.positions[i * 2] * density
                        val adv = run.advances[i] * density
                        minX = min(minX, min(x0, x0 + adv))
                        maxX = max(maxX, max(x0, x0 + adv))
                    }
                    if (maxX > minX) {
                        val thickness = max(1f, round(fontSizePx / 16f))
                        val baseY = (line.originY + line.baseline) * density
                        decoPaint.color = runArgb
                        if ((run.decorations and 1) != 0) {
                            val uy = baseY + max(1.8f * density, fontSizePx * 0.12f)
                            canvas.drawRect(minX, uy, maxX, uy + thickness, decoPaint)
                        }
                        if ((run.decorations and 2) != 0) {
                            val sy = baseY - fontSizePx * 0.30f
                            canvas.drawRect(minX, sy, maxX, sy + thickness, decoPaint)
                        }
                    }
                }
            }
        }
    }

    private fun drawFallbackSlice(
        canvas: Canvas,
        sourceText: String,
        run: GlyphRun,
        faceKey: String,
        density: Float,
    ) {
        if (sourceText.isEmpty() || run.sourceStarts.isEmpty()) return
        val bytes = sourceText.toByteArray(Charsets.UTF_8)
        var lo = bytes.size
        var hi = 0
        for (i in run.sourceStarts.indices) {
            lo = min(lo, run.sourceStarts[i])
            hi = max(hi, run.sourceEnds[i])
        }
        lo = lo.coerceIn(0, bytes.size)
        hi = hi.coerceIn(lo, bytes.size)
        if (hi <= lo) return
        val slice = String(bytes, lo, hi - lo, Charsets.UTF_8)
        val isBold = faceKey.contains(":bold")
        val isItalic = faceKey.contains(":italic")
        val family = when {
            faceKey.startsWith("serif") -> Typeface.SERIF
            faceKey.startsWith("monospace") -> Typeface.MONOSPACE
            else -> Typeface.SANS_SERIF
        }
        val style = when {
            isBold && isItalic -> Typeface.BOLD_ITALIC
            isBold -> Typeface.BOLD
            isItalic -> Typeface.ITALIC
            else -> Typeface.NORMAL
        }
        paint.typeface = Typeface.create(family, style)
        canvas.drawText(slice, run.positions[0] * density, run.positions[1] * density, paint)
    }

    private fun resolveApi31Font(faceKey: String): Font? {
        if (Build.VERSION.SDK_INT < 31) return null
        if (fontCache.containsKey(faceKey)) return fontCache[faceKey]
        val resolved = try {
            val hash = faceKey.lastIndexOf('#')
            if (faceKey.startsWith("/")) {
                val path = if (hash > 0) faceKey.substring(0, hash) else faceKey
                val ttc = if (hash > 0) faceKey.substring(hash + 1).toIntOrNull() ?: 0 else 0
                val file = File(path)
                if (file.canRead()) {
                    Font.Builder(file).setTtcIndex(ttc).build()
                } else {
                    null
                }
            } else {
                val wantWeight = if (faceKey.contains(":bold")) FontStyle.FONT_WEIGHT_BOLD else FontStyle.FONT_WEIGHT_NORMAL
                val wantSlant = if (faceKey.contains(":italic")) FontStyle.FONT_SLANT_ITALIC else FontStyle.FONT_SLANT_UPRIGHT
                val wantMono = faceKey.startsWith("monospace")
                val wantSerif = faceKey.startsWith("serif")
                val fonts = SystemFonts.getAvailableFonts()
                var best: Font? = null
                var bestScore = Int.MAX_VALUE
                for (f in fonts) {
                    val name = f.file?.name?.lowercase() ?: continue
                    val familyPenalty = when {
                        wantMono && !name.contains("mono") -> 2000
                        wantSerif && !name.contains("serif") -> 2000
                        !wantMono && !wantSerif && (name.contains("mono") || name.contains("serif")) -> 500
                        else -> 0
                    }
                    val st = f.style
                    val score = familyPenalty +
                        kotlin.math.abs(st.weight - wantWeight) +
                        if (st.slant == wantSlant) 0 else 400
                    if (score < bestScore) {
                        bestScore = score
                        best = f
                    }
                }
                best
            }
        } catch (_: Throwable) {
            null
        }
        fontCache[faceKey] = resolved
        return resolved
    }

    companion object {
        private fun rgbaToArgb(rgba: Int): Int {
            val a = rgba and 0xFF
            val rgb = rgba ushr 8
            return (a shl 24) or rgb
        }

        fun decodeWire(b64: String): DecodedDocument {
            val empty = DecodedDocument(emptyList(), "", false)
            if (b64.isEmpty()) return empty
            val raw = try {
                Base64.decode(b64, Base64.DEFAULT)
            } catch (_: Throwable) {
                return empty
            }
            return decodeRaw(raw)
        }

        fun decodeRaw(raw: ByteArray): DecodedDocument {
            val empty = DecodedDocument(emptyList(), "", false)
            if (raw.size < 12) return empty
            if (raw[0] != 0x45.toByte() || raw[1] != 0x58.toByte() ||
                raw[2] != 0x47.toByte() || raw[3] != 0x4C.toByte()
            ) {
                return empty
            }
            val buf = ByteBuffer.wrap(raw).order(ByteOrder.LITTLE_ENDIAN)
            buf.position(4)
            val version = buf.short.toInt() and 0xFFFF
            if (version !in 1..3) return empty
            val flags = buf.short.toInt() and 0xFFFF
            val isRtl = (flags and 1) != 0
            val lineCount = buf.int
            val hasRichGlyphs = version >= 2
            var sourceText = ""
            if (hasRichGlyphs) {
                if (buf.remaining() < 4) return empty
                val textLen = buf.int
                if (textLen < 0 || textLen > buf.remaining()) return empty
                if (textLen > 0) {
                    val tb = ByteArray(textLen)
                    buf.get(tb)
                    sourceText = String(tb, Charsets.UTF_8)
                }
            }
            val lines = ArrayList<DecodedLine>(lineCount.coerceIn(0, 4096))
            for (li in 0 until lineCount) {
                if (buf.remaining() < 24) break
                val originX = buf.float
                val originY = buf.float
                val baseline = buf.float
                val used = buf.float
                val height = buf.float
                val runCount = buf.int
                val runs = ArrayList<GlyphRun>(runCount.coerceIn(0, 256))
                for (ri in 0 until runCount) {
                    val headerBytes = if (version >= 3) 17 else 12
                    if (buf.remaining() < headerBytes) break
                    val faceIndex = buf.int
                    val sizeBits = buf.int
                    val colorRgba = if (version >= 3) buf.int else 0
                    val decorations = if (version >= 3) (buf.get().toInt() and 0xFF) else 0
                    val glyphCount = buf.int
                    val glyphBytes = if (hasRichGlyphs) 22 else 10
                    if (glyphCount < 0 || glyphCount * glyphBytes > buf.remaining()) break
                    val gIds = IntArray(glyphCount)
                    val pos = FloatArray(glyphCount * 2)
                    val adv = if (hasRichGlyphs) FloatArray(glyphCount) else FloatArray(0)
                    val s0 = if (hasRichGlyphs) IntArray(glyphCount) else IntArray(0)
                    val s1 = if (hasRichGlyphs) IntArray(glyphCount) else IntArray(0)
                    for (gi in 0 until glyphCount) {
                        gIds[gi] = buf.short.toInt() and 0xFFFF
                        pos[gi * 2] = buf.float
                        pos[gi * 2 + 1] = buf.float
                        if (hasRichGlyphs) {
                            adv[gi] = buf.float
                            s0[gi] = buf.int
                            s1[gi] = buf.int
                        }
                    }
                    runs.add(GlyphRun(faceIndex, sizeBits, colorRgba, decorations, gIds, pos, adv, s0, s1))
                }
                lines.add(DecodedLine(originX, originY, baseline, used, height, runs))
            }
            return DecodedDocument(lines, sourceText, isRtl)
        }

        /** Point-to-UTF-8-byte-offset hit-testing across LTR, RTL, and BiDi runs (in dp). */
        fun hitTestCharacter(doc: DecodedDocument, xDp: Float, yDp: Float): Int? {
            if (doc.lines.isEmpty()) return null
            var targetLine = doc.lines.first()
            var bestDist = Float.POSITIVE_INFINITY
            for (line in doc.lines) {
                if (yDp >= line.originY && yDp <= line.originY + line.height) {
                    targetLine = line
                    break
                }
                val d = if (yDp < line.originY) line.originY - yDp else yDp - (line.originY + line.height)
                if (d < bestDist) {
                    bestDist = d
                    targetLine = line
                }
            }
            var bestIdx = -1
            var bestMinX = 0f
            var bestMaxX = 0f
            var bestS0 = 0
            var bestS1 = 0
            var bestXDist = Float.POSITIVE_INFINITY
            for (run in targetLine.runs) {
                val n = min(run.glyphIds.size, min(run.advances.size, run.sourceStarts.size))
                for (i in 0 until n) {
                    val x0 = run.positions[i * 2]
                    val a = run.advances[i]
                    val lo = min(x0, x0 + a)
                    val hi = max(x0, x0 + a)
                    val d = when {
                        xDp < lo -> lo - xDp
                        xDp > hi -> xDp - hi
                        else -> 0f
                    }
                    if (d < bestXDist) {
                        bestXDist = d
                        bestIdx = i
                        bestMinX = lo
                        bestMaxX = hi
                        bestS0 = run.sourceStarts[i]
                        bestS1 = run.sourceEnds[i]
                    }
                }
            }
            if (bestIdx < 0) return 0
            val rightHalf = xDp >= (bestMinX + bestMaxX) * 0.5f
            return if (doc.isRtl) {
                if (rightHalf) bestS0 else bestS1
            } else {
                if (rightHalf) bestS1 else bestS0
            }
        }

        /** Visual selection highlight rectangles (in dp) covering `[startByte, endByte)`. */
        fun selectionRects(doc: DecodedDocument, startByte: Int, endByte: Int): List<RectF> {
            if (startByte >= endByte || doc.lines.isEmpty()) return emptyList()
            val rects = ArrayList<RectF>()
            for (line in doc.lines) {
                val spans = ArrayList<Pair<Float, Float>>()
                for (run in line.runs) {
                    val n = min(run.glyphIds.size, min(run.advances.size, run.sourceStarts.size))
                    for (i in 0 until n) {
                        val s0 = run.sourceStarts[i]
                        val s1 = run.sourceEnds[i]
                        if (s1 > startByte && s0 < endByte) {
                            val x0 = run.positions[i * 2]
                            val a = run.advances[i]
                            val lo = min(x0, x0 + a)
                            val hi = max(x0, x0 + a)
                            if (hi > lo) spans.add(lo to hi)
                        }
                    }
                }
                if (spans.isEmpty()) continue
                spans.sortBy { it.first }
                var curLo = spans[0].first
                var curHi = spans[0].second
                for (idx in 1 until spans.size) {
                    val (lo, hi) = spans[idx]
                    if (lo <= curHi + 1f) {
                        curHi = max(curHi, hi)
                    } else {
                        rects.add(RectF(curLo, line.originY, curHi, line.originY + line.height))
                        curLo = lo
                        curHi = hi
                    }
                }
                rects.add(RectF(curLo, line.originY, curHi, line.originY + line.height))
            }
            return rects
        }
    }
}

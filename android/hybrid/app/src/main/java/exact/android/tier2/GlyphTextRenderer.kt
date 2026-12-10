package exact.android

import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.fonts.Font
import android.graphics.fonts.FontStyle
import android.graphics.fonts.FontVariationAxis
import android.graphics.fonts.SystemFonts
import android.os.Build
import java.io.File
import kotlin.math.max
import kotlin.math.min
import kotlin.math.round

/**
 * Android Tier-2 glyph renderer (`LLP 1186` Q6, `LLP 1186.003`, `LLP 1236.000` D2/D4).
 *
 * Paints decoded `EXGL` v1–v3 glyph documents (`ExglWire.DecodedDocument`) natively via
 * Android API 31+ `Canvas.drawGlyphs` with variable-font axis fidelity (`path#ttcIndex?axes`),
 * pre-validating every run's font before painting so any unresolvable font or invalid payload
 * falls back cleanly to `ExactCanvasView.drawTextFast`.
 */
class GlyphTextRenderer {
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val decoPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
    private val fontCache = HashMap<String, Font?>()
    private val scaledPos = FloatArray(1024)
    private var fontRegistry: ExactFontRegistry? = null

    fun attachFonts(registry: ExactFontRegistry?) {
        fontRegistry = registry
        fontCache.clear()
    }

    fun clearCaches() {
        fontCache.clear()
    }

    /**
     * Paints `doc` onto `canvas`. Returns `false` if the document is empty, API < 31 cannot
     * draw native glyphs, or any run's font cannot be resolved (leaving the canvas clean so
     * the caller falls back to `drawTextFast`).
     */
    fun draw(
        canvas: Canvas,
        node: SceneNode,
        doc: ExglWire.DecodedDocument,
        faceKeys: Map<Int, String>,
        density: Float,
        isDarkMode: Boolean,
    ): Boolean {
        if (Build.VERSION.SDK_INT < 31 || doc.lines.isEmpty()) return false

        // Pre-validate every non-empty run's resolved Font before issuing any draw calls
        // so partial renders never mix glyph-drawn and fallback-drawn runs.
        for (line in doc.lines) {
            for (run in line.runs) {
                if (run.glyphIds.isEmpty()) continue
                val faceKey = faceKeys[run.faceIndex] ?: "sans-serif"
                if (resolveApi31Font(faceKey) == null) return false
            }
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
                val font = resolveApi31Font(faceKey) ?: return false
                paint.color = runArgb
                paint.textSize = fontSizePx

                val pos = if (count * 2 <= scaledPos.size) scaledPos else FloatArray(count * 2)
                for (i in 0 until count) {
                    pos[i * 2] = run.positions[i * 2] * density
                    pos[i * 2 + 1] = run.positions[i * 2 + 1] * density
                }
                canvas.drawGlyphs(run.glyphIds, 0, pos, 0, count, font, paint)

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
                        if ((run.decorations and ExglWire.DECO_UNDERLINE) != 0) {
                            val uy = baseY + max(1.8f * density, fontSizePx * 0.12f)
                            canvas.drawRect(minX, uy, maxX, uy + thickness, decoPaint)
                        }
                        if ((run.decorations and ExglWire.DECO_LINE_THROUGH) != 0) {
                            val sy = baseY - fontSizePx * 0.30f
                            canvas.drawRect(minX, sy, maxX, sy + thickness, decoPaint)
                        }
                    }
                }
            }
        }
        return true
    }

    private fun resolveApi31Font(faceKey: String): Font? {
        if (Build.VERSION.SDK_INT < 31) return null
        if (fontCache.containsKey(faceKey)) return fontCache[faceKey]
        val resolved = try {
            if (faceKey.startsWith("stack:") || faceKey.startsWith("family:") || faceKey.startsWith("asset:")) {
                fontRegistry?.resolveApi31Font(faceKey)
            } else if (faceKey.startsWith("/")) {
                val queryIdx = faceKey.indexOf('?')
                val basePart = if (queryIdx > 0) faceKey.substring(0, queryIdx) else faceKey
                val axesSpec = if (queryIdx > 0) faceKey.substring(queryIdx + 1) else ""
                val hash = basePart.lastIndexOf('#')
                val path = if (hash > 0) basePart.substring(0, hash) else basePart
                val ttc = if (hash > 0) basePart.substring(hash + 1).toIntOrNull() ?: 0 else 0
                val file = File(path)
                if (file.canRead()) {
                    if (axesSpec.isNotEmpty()) {
                        try {
                            val builder = Font.Builder(file).setTtcIndex(ttc)
                            val axes = FontVariationAxis.fromFontVariationSettings(axesSpec)
                            if (axes != null && axes.isNotEmpty()) {
                                builder.setFontVariationSettings(axes)
                            }
                            builder.build()
                        } catch (_: Throwable) {
                            Font.Builder(file).setTtcIndex(ttc).build()
                        }
                    } else {
                        Font.Builder(file).setTtcIndex(ttc).build()
                    }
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

        /** Point-to-UTF-8-byte-offset hit-testing across LTR, RTL, and BiDi runs (in dp). */
        fun hitTestCharacter(doc: ExglWire.DecodedDocument, xDp: Float, yDp: Float): Int? {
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
        fun selectionRects(doc: ExglWire.DecodedDocument, startByte: Int, endByte: Int): List<RectF> {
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

package exact.android

import android.graphics.Paint
import android.graphics.Typeface
import android.graphics.text.TextRunShaper
import android.icu.text.BreakIterator
import android.os.Build
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.Locale

/**
 * Session-owned Android Tier-2 shaping bridge called by `exact-text-android` over JNI
 * (`LLP 1186` §5.4, `LLP 1186.003`, `P12`).
 *
 * Each `ExactActivity` session creates its own [Tier2Shaper] bound to that session's
 * [ExactFontRegistry] (`TextMeasurer.tier2Shaper`), eliminating process-wide mutable font state
 * and preventing destroyed Activities' `AssetManager` references from leaking across sessions.
 *
 * Uses Android API 31+ `TextRunShaper.shapeTextRun` (`PositionedGlyphs`) for native Android
 * platform glyph IDs, advances, offsets, and resolved font faces, with a clean pre-API-31
 * `Paint.getTextRunAdvances` fallback, plus Android ICU `BreakIterator.getLineInstance` for
 * SA-script (Thai/Myanmar/Khmer) word breaks.
 */
class Tier2Shaper(private val fontRegistry: ExactFontRegistry? = null) {
    private fun makePaint(faceKey: String, sizePx: Float, weight: Int, langTag: String): Paint {
        val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        paint.textSize = sizePx
        val isBold = weight >= 600 || faceKey.contains(":bold")
        val isItalic = faceKey.contains(":italic")
        val customTypeface = when {
            faceKey.startsWith("stack:") -> fontRegistry?.resolveStackKeyTypeface(faceKey, weight, isItalic)
            faceKey.startsWith("family:") -> {
                val rawName = faceKey.removePrefix("family:").substringBefore(':')
                fontRegistry?.resolveTypefaceByName(rawName, weight, isItalic)
            }
            else -> null
        }
        if (customTypeface != null) {
            paint.typeface = customTypeface
        } else {
            val baseFamily = when {
                faceKey.startsWith("serif") -> Typeface.SERIF
                faceKey.startsWith("monospace") -> Typeface.MONOSPACE
                else -> Typeface.SANS_SERIF
            }
            paint.typeface = if (Build.VERSION.SDK_INT >= 28) {
                Typeface.create(baseFamily, weight.coerceIn(100, 900), isItalic)
            } else {
                val style = when {
                    isBold && isItalic -> Typeface.BOLD_ITALIC
                    isBold -> Typeface.BOLD
                    isItalic -> Typeface.ITALIC
                    else -> Typeface.NORMAL
                }
                Typeface.create(baseFamily, style)
            }
        }
        if (langTag.isNotEmpty()) {
            paint.textLocale = Locale.forLanguageTag(langTag)
        }
        return paint
    }

    /**
     * Shapes `context[targetStart .. targetStart + targetLen]` in context and
     * packs the result into the little-endian wire format read by
     * `exact_text_android::decode_packed_run`.
     */
    fun shapeRun(
        context: String,
        targetStart: Int,
        targetLen: Int,
        faceKey: String,
        sizePx: Float,
        weight: Int,
        isRtl: Boolean,
        langTag: String,
    ): ByteArray {
        val safeStart = targetStart.coerceIn(0, context.length)
        val safeLen = targetLen.coerceIn(0, context.length - safeStart)
        val paint = makePaint(faceKey, sizePx, weight, langTag)
        val faces = ArrayList<String>()
        val faceIds = HashMap<String, Int>()
        fun internFace(key: String): Int {
            return faceIds.getOrPut(key) {
                val id = faces.size
                faces.add(key)
                id
            }
        }

        if (Build.VERSION.SDK_INT >= 31 && safeLen > 0) {
            val shaped = TextRunShaper.shapeTextRun(
                context,
                safeStart,
                safeLen,
                0,
                context.length,
                0f,
                0f,
                isRtl,
                paint,
            )
            val count = shaped.glyphCount()
            val gIds = IntArray(count)
            val gFaces = IntArray(count)
            val gAdv = FloatArray(count)
            val gXOff = FloatArray(count)
            val gYOff = FloatArray(count)
            val gUtf16 = IntArray(count)
            val totalAdvance = shaped.advance
            var pen = 0f
            for (i in 0 until count) {
                val font = shaped.getFont(i)
                val axesStr = font.axes?.takeIf { it.isNotEmpty() }?.joinToString(",") { axis ->
                    "'${axis.tag}' ${axis.styleValue}"
                } ?: ""
                val key = font.file?.absolutePath?.let { path ->
                    if (axesStr.isNotEmpty()) "$path#${font.ttcIndex}?$axesStr" else "$path#${font.ttcIndex}"
                } ?: run {
                    if (axesStr.isNotEmpty()) "$faceKey#${font.ttcIndex}?$axesStr"
                    else if (font.ttcIndex != 0) "$faceKey#${font.ttcIndex}"
                    else faceKey
                }
                gFaces[i] = internFace(key)
                gIds[i] = shaped.getGlyphId(i)
                val gx = shaped.getGlyphX(i)
                val gy = shaped.getGlyphY(i)
                // For combining marks / diacritics (e.g. Arabic harakat, Devanagari matras,
                // Thai tone marks), TextRunShaper can report gx[i+1] < gx[i] or equal gx.
                // Advance monotonically along the high-water pen so every glyph's visual x
                // (`pen + xOffset`) reproduces `gx` exactly instead of drifting backward.
                val nextX = if (i + 1 < count) shaped.getGlyphX(i + 1) else totalAdvance
                val adv = if (i + 1 == count) {
                    (totalAdvance - pen).coerceAtLeast(0f)
                } else {
                    (nextX - pen).coerceAtLeast(0f)
                }
                gAdv[i] = adv
                gXOff[i] = gx - pen
                gYOff[i] = -gy
                // Approximate UTF-16 cluster linearly when PositionedGlyphs does not
                // expose per-glyph source indices on older API 31 builds.
                val frac = if (count > 0) (i * safeLen) / count else 0
                gUtf16[i] = safeStart + if (isRtl) (safeLen - 1 - frac).coerceAtLeast(0) else frac
                pen += adv
            }
            return packRun(totalAdvance, faces, gIds, gFaces, gAdv, gXOff, gYOff, gUtf16)
        }

        // Pre-API-31 fallback: per-code-unit advances from `Paint.getTextRunAdvances`.
        val fIdx = internFace(faceKey)
        val advances = FloatArray(safeLen)
        val total = if (safeLen > 0) {
            paint.getTextRunAdvances(
                context.toCharArray(),
                safeStart,
                safeLen,
                0,
                context.length,
                isRtl,
                advances,
                0,
            )
        } else {
            0f
        }
        val gIds = IntArray(safeLen)
        val gFaces = IntArray(safeLen) { fIdx }
        val gXOff = FloatArray(safeLen)
        val gYOff = FloatArray(safeLen)
        val gUtf16 = IntArray(safeLen)
        for (i in 0 until safeLen) {
            val u = safeStart + i
            gIds[i] = context[u].code
            gUtf16[i] = u
        }
        return packRun(total, faces, gIds, gFaces, advances, gXOff, gYOff, gUtf16)
    }

    private fun packRun(
        totalAdvance: Float,
        faces: List<String>,
        gIds: IntArray,
        gFaces: IntArray,
        gAdv: FloatArray,
        gXOff: FloatArray,
        gYOff: FloatArray,
        gUtf16: IntArray,
    ): ByteArray {
        val out = ByteArrayOutputStream(32 + gIds.size * 22)
        val scratch = ByteBuffer.allocate(24).order(ByteOrder.LITTLE_ENDIAN)
        scratch.putFloat(totalAdvance)
        scratch.putInt(faces.size)
        out.write(scratch.array(), 0, 8)
        for (f in faces) {
            val utf8 = f.toByteArray(Charsets.UTF_8)
            scratch.clear()
            scratch.putShort(utf8.size.toShort())
            out.write(scratch.array(), 0, 2)
            out.write(utf8)
        }
        scratch.clear()
        scratch.putInt(gIds.size)
        out.write(scratch.array(), 0, 4)
        for (i in gIds.indices) {
            scratch.clear()
            scratch.putInt(gIds[i])
            scratch.putShort(gFaces[i].toShort())
            scratch.putFloat(gAdv[i])
            scratch.putFloat(gXOff[i])
            scratch.putFloat(gYOff[i])
            scratch.putInt(gUtf16[i])
            out.write(scratch.array(), 0, 22)
        }
        return out.toByteArray()
    }

    /** Returns `[ascent, descent, leading, xHeight]` in pixels (positive magnitudes). */
    fun fontMetrics(faceKey: String, sizePx: Float, weight: Int): FloatArray {
        val paint = makePaint(faceKey, sizePx, weight, "")
        val fm = paint.fontMetrics
        val ascent = (-fm.ascent).coerceAtLeast(0f)
        val descent = fm.descent.coerceAtLeast(0f)
        val leading = fm.leading.coerceAtLeast(0f)
        val xHeight = ascent * 0.52f
        return floatArrayOf(ascent, descent, leading, xHeight)
    }

    /** Returns sorted UTF-8 byte boundary offsets from Android ICU `BreakIterator`. */
    fun wordBoundaries(text: String, langTag: String): IntArray {
        val locale = if (langTag.isNotEmpty()) Locale.forLanguageTag(langTag) else Locale.getDefault()
        val iter = BreakIterator.getLineInstance(locale)
        iter.setText(text)
        // Precompute UTF-16 index -> UTF-8 byte offset map.
        val u16ToUtf8 = IntArray(text.length + 1)
        var bytePos = 0
        var i = 0
        while (i < text.length) {
            u16ToUtf8[i] = bytePos
            val cp = text.codePointAt(i)
            val uLen = Character.charCount(cp)
            val bLen = when {
                cp <= 0x7F -> 1
                cp <= 0x7FF -> 2
                cp <= 0xFFFF -> 3
                else -> 4
            }
            if (uLen == 2 && i + 1 < text.length) {
                u16ToUtf8[i + 1] = bytePos
            }
            bytePos += bLen
            i += uLen
        }
        u16ToUtf8[text.length] = bytePos

        val out = ArrayList<Int>()
        var boundary = iter.first()
        while (boundary != BreakIterator.DONE) {
            if (boundary in 0..text.length) {
                out.add(u16ToUtf8[boundary])
            }
            boundary = iter.next()
        }
        return out.toIntArray()
    }
}

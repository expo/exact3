package exact.android

import android.graphics.Bitmap
import android.graphics.BitmapShader
import android.graphics.Canvas
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.Shader
import android.text.Layout
import android.text.StaticLayout
import kotlin.math.ceil

/**
 * Reusable HWUI drawing primitives and scratch buffers owned per [ExactCanvasView] instance:
 * fills, borders, video cutout shapes, rounded hardware `BitmapShader` images, and single-line /
 * `StaticLayout` Tier-1 text.
 */
internal class CanvasPrimitives(
    private val density: Float,
    private val measurer: TextMeasurer,
) {
    private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
    private val rectFillPaint = Paint().apply { style = Paint.Style.FILL }
    private val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.STROKE }
    private val bitmapPaint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
    private val shaderPaint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
    private val shaderMatrix = Matrix()
    private val tmpRectF = RectF()
    private val tmpSrcRect = Rect()
    private val tmpDstRect = RectF()
    private val tmpPath = Path()
    private val tmpRadii = FloatArray(8)

    fun drawBackground(canvas: Canvas, node: SceneNode, wPx: Float, hPx: Float, hasRadius: Boolean) {
        if (hasRadius) {
            fillPaint.color = node.bgColor
            if (uniformRadius(node)) {
                val r = node.radiusTL * density
                canvas.drawRoundRect(0f, 0f, wPx, hPx, r, r, fillPaint)
            } else {
                fillRoundPath(node, wPx, hPx)
                canvas.drawPath(tmpPath, fillPaint)
            }
        } else {
            rectFillPaint.color = node.bgColor
            canvas.drawRect(0f, 0f, wPx, hPx, rectFillPaint)
        }
    }

    fun punchClearShape(canvas: Canvas, clear: Paint, node: SceneNode, wPx: Float, hPx: Float) {
        if (wPx <= 0f || hPx <= 0f) return
        val hasRadius = node.radiusTL > 0f || node.radiusTR > 0f || node.radiusBR > 0f || node.radiusBL > 0f
        if (hasRadius) {
            if (uniformRadius(node)) {
                val r = node.radiusTL * density
                canvas.drawRoundRect(0f, 0f, wPx, hPx, r, r, clear)
            } else {
                fillRoundPath(node, wPx, hPx)
                canvas.drawPath(tmpPath, clear)
            }
        } else {
            canvas.drawRect(0f, 0f, wPx, hPx, clear)
        }
    }

    fun drawBorders(canvas: Canvas, node: SceneNode, wPx: Float, hPx: Float, hasRadius: Boolean) {
        val bt = node.borderTop * density
        val br = node.borderRight * density
        val bb = node.borderBottom * density
        val bl = node.borderLeft * density
        if (bt <= 0f && br <= 0f && bb <= 0f && bl <= 0f) return

        val uniformWidth = bt == br && br == bb && bb == bl && bt > 0f
        val uniformColor = node.borderColorTop == node.borderColorRight &&
            node.borderColorRight == node.borderColorBottom &&
            node.borderColorBottom == node.borderColorLeft
        if (uniformWidth && uniformColor && node.borderColorTop != 0) {
            strokePaint.strokeWidth = bt
            strokePaint.color = node.borderColorTop
            val half = bt * 0.5f
            if (hasRadius && uniformRadius(node)) {
                val r = (node.radiusTL * density - half).coerceAtLeast(0f)
                canvas.drawRoundRect(half, half, wPx - half, hPx - half, r, r, strokePaint)
            } else {
                canvas.drawRect(half, half, wPx - half, hPx - half, strokePaint)
            }
            return
        }
        if (bt > 0f && node.borderColorTop != 0) {
            fillPaint.color = node.borderColorTop
            canvas.drawRect(0f, 0f, wPx, bt, fillPaint)
        }
        if (bb > 0f && node.borderColorBottom != 0) {
            fillPaint.color = node.borderColorBottom
            canvas.drawRect(0f, hPx - bb, wPx, hPx, fillPaint)
        }
        if (bl > 0f && node.borderColorLeft != 0) {
            fillPaint.color = node.borderColorLeft
            canvas.drawRect(0f, 0f, bl, hPx, fillPaint)
        }
        if (br > 0f && node.borderColorRight != 0) {
            fillPaint.color = node.borderColorRight
            canvas.drawRect(wPx - br, 0f, wPx, hPx, fillPaint)
        }
    }

    fun drawFittedBitmap(
        canvas: Canvas,
        bmp: Bitmap,
        node: SceneNode,
        wPx: Float,
        hPx: Float,
        hasRadius: Boolean,
    ) {
        val bw = bmp.width.toFloat()
        val bh = bmp.height.toFloat()
        if (bw <= 0f || bh <= 0f) return

        val scaleX: Float
        val scaleY: Float
        val tx: Float
        val ty: Float
        when (node.objectFit) {
            FIT_COVER -> {
                val s = maxOf(wPx / bw, hPx / bh)
                scaleX = s
                scaleY = s
                tx = (wPx - bw * s) * 0.5f
                ty = (hPx - bh * s) * 0.5f
            }
            FIT_CONTAIN -> {
                val s = minOf(wPx / bw, hPx / bh)
                scaleX = s
                scaleY = s
                tx = (wPx - bw * s) * 0.5f
                ty = (hPx - bh * s) * 0.5f
            }
            FIT_NONE -> {
                scaleX = 1f
                scaleY = 1f
                tx = (wPx - bw) * 0.5f
                ty = (hPx - bh) * 0.5f
            }
            FIT_SCALE_DOWN -> {
                val s = minOf(1f, minOf(wPx / bw, hPx / bh))
                scaleX = s
                scaleY = s
                tx = (wPx - bw * s) * 0.5f
                ty = (hPx - bh * s) * 0.5f
            }
            else -> {
                scaleX = wPx / bw
                scaleY = hPx / bh
                tx = 0f
                ty = 0f
            }
        }

        if (hasRadius) {
            // Single hardware textured rounded-rect draw call via cached BitmapShader (avoids clipPath stalls & per-frame allocation).
            val shader = if (node.cachedShader != null &&
                node.cachedShaderBmp === bmp &&
                node.cachedShaderW == wPx &&
                node.cachedShaderH == hPx &&
                node.cachedShaderFit == node.objectFit
            ) {
                node.cachedShader!!
            } else {
                val created = BitmapShader(bmp, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP)
                shaderMatrix.setScale(scaleX, scaleY)
                shaderMatrix.postTranslate(tx, ty)
                created.setLocalMatrix(shaderMatrix)
                node.cachedShader = created
                node.cachedShaderBmp = bmp
                node.cachedShaderW = wPx
                node.cachedShaderH = hPx
                node.cachedShaderFit = node.objectFit
                created
            }
            shaderPaint.shader = shader
            val drawLeft = if (node.objectFit == FIT_CONTAIN || node.objectFit == FIT_NONE || node.objectFit == FIT_SCALE_DOWN) {
                tx.coerceIn(0f, wPx)
            } else {
                0f
            }
            val drawTop = if (node.objectFit == FIT_CONTAIN || node.objectFit == FIT_NONE || node.objectFit == FIT_SCALE_DOWN) {
                ty.coerceIn(0f, hPx)
            } else {
                0f
            }
            val drawRight = if (node.objectFit == FIT_CONTAIN || node.objectFit == FIT_NONE || node.objectFit == FIT_SCALE_DOWN) {
                (tx + bw * scaleX).coerceIn(drawLeft, wPx)
            } else {
                wPx
            }
            val drawBottom = if (node.objectFit == FIT_CONTAIN || node.objectFit == FIT_NONE || node.objectFit == FIT_SCALE_DOWN) {
                (ty + bh * scaleY).coerceIn(drawTop, hPx)
            } else {
                hPx
            }
            if (uniformRadius(node)) {
                val r = node.radiusTL * density
                canvas.drawRoundRect(drawLeft, drawTop, drawRight, drawBottom, r, r, shaderPaint)
            } else {
                fillRoundPath(node, wPx, hPx)
                canvas.drawPath(tmpPath, shaderPaint)
            }
            shaderPaint.shader = null
            return
        }

        tmpSrcRect.set(0, 0, bmp.width, bmp.height)
        tmpDstRect.set(tx, ty, tx + bw * scaleX, ty + bh * scaleY)
        val needsClip = tmpDstRect.left < 0f || tmpDstRect.top < 0f || tmpDstRect.right > wPx || tmpDstRect.bottom > hPx
        if (needsClip) {
            val s = canvas.save()
            canvas.clipRect(0f, 0f, wPx, hPx)
            canvas.drawBitmap(bmp, tmpSrcRect, tmpDstRect, bitmapPaint)
            canvas.restoreToCount(s)
        } else {
            canvas.drawBitmap(bmp, tmpSrcRect, tmpDstRect, bitmapPaint)
        }
    }

    fun drawTextFast(canvas: Canvas, node: SceneNode, wPx: Float, fallbackInk: Int) {
        val color = if (node.textColor != 0) node.textColor else fallbackInk
        if (node.singleLineState != 2) {
            val drawPaint = measurer.drawPaintFor(
                node.fontSize,
                node.fontWeight,
                node.fontFamily,
                node.italic,
                node.tabularNums,
                color,
            )
            if (node.singleLineState == 0) {
                val text = node.text
                if (text.indexOf('\n') < 0) {
                    val tw = drawPaint.measureText(text)
                    if (tw <= wPx + 1.5f) {
                        node.singleLineState = 1
                        node.singleLineWidthPx = tw
                    } else {
                        node.singleLineState = 2
                    }
                } else {
                    node.singleLineState = 2
                }
            }
            if (node.singleLineState == 1) {
                val tw = node.singleLineWidthPx
                val tx = when (node.textAlign) {
                    1 -> ((wPx - tw) * 0.5f).coerceAtLeast(0f)
                    2 -> (wPx - tw).coerceAtLeast(0f)
                    else -> 0f
                }
                canvas.drawText(node.text, tx, -drawPaint.ascent(), drawPaint)
                return
            }
        }
        val layout = obtainLayout(node, wPx, color)
        layout.draw(canvas)
    }

    private fun obtainLayout(node: SceneNode, wPx: Float, color: Int): StaticLayout {
        val widthInt = ceil(wPx).toInt().coerceAtLeast(1)
        val cached = node.cachedLayout
        if (cached != null && node.cachedLayoutWidthPx == widthInt) {
            return cached
        }
        val drawPaint = measurer.drawPaintFor(
            node.fontSize,
            node.fontWeight,
            node.fontFamily,
            node.italic,
            node.tabularNums,
            color,
        )
        val align = when (node.textAlign) {
            1 -> Layout.Alignment.ALIGN_CENTER
            2 -> Layout.Alignment.ALIGN_OPPOSITE
            else -> Layout.Alignment.ALIGN_NORMAL
        }
        val builder = StaticLayout.Builder.obtain(node.text, 0, node.text.length, drawPaint, widthInt)
            .setAlignment(align)
            .setIncludePad(false)
        if (node.lineHeight > 0f) {
            val fm = drawPaint.fontMetrics
            val nat = fm.descent - fm.ascent
            val target = node.lineHeight * density
            builder.setLineSpacing(target - nat, 1f)
        }
        val layout = builder.build()
        node.cachedLayout = layout
        node.cachedLayoutWidthPx = widthInt
        return layout
    }

    private fun uniformRadius(n: SceneNode): Boolean =
        n.radiusTL == n.radiusTR && n.radiusTR == n.radiusBR && n.radiusBR == n.radiusBL

    private fun fillRoundPath(n: SceneNode, wPx: Float, hPx: Float) {
        tmpPath.rewind()
        tmpRectF.set(0f, 0f, wPx, hPx)
        val tl = n.radiusTL * density
        val tr = n.radiusTR * density
        val br = n.radiusBR * density
        val bl = n.radiusBL * density
        tmpRadii[0] = tl; tmpRadii[1] = tl
        tmpRadii[2] = tr; tmpRadii[3] = tr
        tmpRadii[4] = br; tmpRadii[5] = br
        tmpRadii[6] = bl; tmpRadii[7] = bl
        tmpPath.addRoundRect(tmpRectF, tmpRadii, Path.Direction.CW)
    }
}

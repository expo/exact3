package dev.exact.shell;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.graphics.fonts.Font;
import android.graphics.fonts.FontVariationAxis;
import android.graphics.text.PositionedGlyphs;
import android.graphics.text.TextRunShaper;
import android.os.Build;
import java.io.File;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.Locale;

/**
 * Session-scoped Android OS text shaper and glyph rasterizer for embedded
 * Vulkan worlds (API 31+, P12: zero static mutable state; owned per
 * {@link ExactWorldSurface} instance).
 *
 * Uses {@link TextRunShaper#shapeTextRun} to resolve system fonts (including
 * color emoji fonts such as NotoColorEmoji) and {@link Canvas#drawGlyphs} to
 * rasterize individual glyphs into packed little-endian {@code "EXSL"} /
 * {@code "EXOG"} buffers decoded by {@code exact-game-os-text}.
 */
final class ExactWorldGlyphs {
    static final int MAX_GLYPH_DIM = 254;
    static final int MAX_INTERNED_FACES = 256;
    static final int MAX_LINE_GLYPHS = 4096;
    private static final int FLAG_COLOR_FONT = 1;

    static final class GlyphCanvasPlan {
        final int x0;
        final int y0;
        final int width;
        final int height;
        final float drawX;
        final float drawY;

        GlyphCanvasPlan(int x0, int y0, int width, int height, float drawX, float drawY) {
            this.x0 = x0;
            this.y0 = y0;
            this.width = width;
            this.height = height;
            this.drawX = drawX;
            this.drawY = drawY;
        }
    }

    static int clampLineGlyphCount(int shapedCount) {
        if (shapedCount <= 0) {
            return 0;
        }
        return Math.min(shapedCount, MAX_LINE_GLYPHS);
    }

    /**
     * Validate and plan the rasterization bitmap bounds for a glyph in double precision before
     * narrowing to {@code int}. Fails closed (returns {@code null}) when bounds are non-finite,
     * empty, exceed {@link #MAX_GLYPH_DIM}, or would overflow signed 16-bit bearings.
     */
    static GlyphCanvasPlan planGlyphBounds(double left, double top, double right, double bottom) {
        if (!Double.isFinite(left)
                || !Double.isFinite(top)
                || !Double.isFinite(right)
                || !Double.isFinite(bottom)) {
            return null;
        }
        double fx0 = Math.floor(left) - 1.0;
        double fy0 = Math.floor(top) - 1.0;
        double fx1 = Math.ceil(right) + 1.0;
        double fy1 = Math.ceil(bottom) + 1.0;
        if (!Double.isFinite(fx0)
                || !Double.isFinite(fy0)
                || !Double.isFinite(fx1)
                || !Double.isFinite(fy1)) {
            return null;
        }
        double spanW = fx1 - fx0;
        double spanH = fy1 - fy0;
        if (spanW < 1.0 || spanH < 1.0 || spanW > MAX_GLYPH_DIM || spanH > MAX_GLYPH_DIM) {
            return null;
        }
        if (fx0 < Short.MIN_VALUE
                || fx1 > Short.MAX_VALUE
                || fy0 < Short.MIN_VALUE
                || fy1 > Short.MAX_VALUE) {
            return null;
        }
        int x0 = (int) fx0;
        int y0 = (int) fy0;
        int w = (int) spanW;
        int h = (int) spanH;
        return new GlyphCanvasPlan(x0, y0, w, h, -x0, -y0);
    }

    /**
     * Intern a font key into a bounded {@code [0, MAX_INTERNED_FACES)} face table.
     * Returns {@code -1} (fail closed) once the table is full instead of aliasing onto face {@code 0}.
     */
    static int internKeyIndex(HashMap<String, Integer> table, String key) {
        Integer existing = table.get(key);
        if (existing != null) {
            return existing;
        }
        if (table.size() >= MAX_INTERNED_FACES) {
            return -1;
        }
        int idx = table.size();
        table.put(key, idx);
        return idx;
    }

    private final Object lock = new Object();
    private final ArrayList<Font> faces = new ArrayList<>();
    private final ArrayList<Boolean> faceIsColor = new ArrayList<>();
    private final HashMap<String, Integer> faceIndexByKey = new HashMap<>();

    byte[] shapeLine(String text, float sizePx, boolean bold) {
        if (Build.VERSION.SDK_INT < 31 || text == null || !Float.isFinite(sizePx) || sizePx <= 0.0f) {
            return null;
        }
        try {
            Paint paint = makePaint(sizePx, bold);
            Paint.FontMetrics fm = paint.getFontMetrics();
            float ascent = Math.max(0.0f, Math.abs(fm.ascent));
            float descent = Math.max(0.0f, fm.descent);
            float leading = Math.max(0.0f, fm.leading);

            if (text.isEmpty()) {
                ByteBuffer buf = ByteBuffer.allocate(24).order(ByteOrder.LITTLE_ENDIAN);
                buf.put((byte) 'E').put((byte) 'X').put((byte) 'S').put((byte) 'L');
                buf.putFloat(ascent);
                buf.putFloat(descent);
                buf.putFloat(leading);
                buf.putFloat(0.0f);
                buf.putInt(0);
                return buf.array();
            }

            PositionedGlyphs shaped = TextRunShaper.shapeTextRun(
                    text, 0, text.length(), 0, text.length(), 0.0f, 0.0f, false, paint);
            int count = clampLineGlyphCount(shaped.glyphCount());
            float totalAdvance = Math.max(0.0f, shaped.getAdvance());
            float shapedAscent = Math.abs(shaped.getAscent());
            float shapedDescent = Math.max(0.0f, shaped.getDescent());
            if (Float.isFinite(shapedAscent) && shapedAscent > ascent) {
                ascent = shapedAscent;
            }
            if (Float.isFinite(shapedDescent) && shapedDescent > descent) {
                descent = shapedDescent;
            }

            ByteBuffer buf = ByteBuffer.allocate(24 + count * 20).order(ByteOrder.LITTLE_ENDIAN);
            buf.put((byte) 'E').put((byte) 'X').put((byte) 'S').put((byte) 'L');
            buf.putFloat(ascent);
            buf.putFloat(descent);
            buf.putFloat(leading);
            buf.putFloat(totalAdvance);
            buf.putInt(count);

            synchronized (lock) {
                for (int i = 0; i < count; i++) {
                    Font font = shaped.getFont(i);
                    int faceIdx = internFontLocked(font);
                    if (faceIdx < 0) {
                        return null;
                    }
                    boolean isColor = faceIdx < faceIsColor.size() && faceIsColor.get(faceIdx);
                    int gid = shaped.getGlyphId(i);
                    if (gid < 0 || gid > 0xFFFF) {
                        gid = 0;
                    }
                    float gx = shaped.getGlyphX(i);
                    float gy = shaped.getGlyphY(i);
                    if (!Float.isFinite(gx)) gx = 0.0f;
                    if (!Float.isFinite(gy)) gy = 0.0f;
                    float nextX = (i + 1 < count) ? shaped.getGlyphX(i + 1) : totalAdvance;
                    float adv = Math.max(0.0f, nextX - gx);
                    if (!Float.isFinite(adv)) adv = 0.0f;

                    buf.putInt(faceIdx);
                    buf.putShort((short) (gid & 0xFFFF));
                    buf.putShort((short) (isColor ? FLAG_COLOR_FONT : 0));
                    buf.putFloat(gx);
                    buf.putFloat(gy);
                    buf.putFloat(adv);
                }
            }
            return buf.array();
        } catch (Throwable ignored) {
            return null;
        }
    }

    byte[] rasterizeGlyph(int faceIndex, int gid, float sizePx) {
        if (Build.VERSION.SDK_INT < 31
                || faceIndex < 0
                || gid < 0
                || gid > 0xFFFF
                || !Float.isFinite(sizePx)
                || sizePx <= 0.0f) {
            return null;
        }
        Font font;
        boolean knownColorFont;
        synchronized (lock) {
            if (faceIndex >= faces.size()) {
                return null;
            }
            font = faces.get(faceIndex);
            knownColorFont = faceIsColor.get(faceIndex);
        }
        if (font == null) {
            return null;
        }

        try {
            Paint paint = makePaint(sizePx, false);
            paint.setColor(0xFFFFFFFF);
            RectF rect = new RectF();
            float adv = font.getGlyphBounds(gid, paint, rect);
            Paint.FontMetrics fm = new Paint.FontMetrics();
            font.getMetrics(paint, fm);
            if (!Float.isFinite(fm.ascent) || !Float.isFinite(fm.descent) || fm.ascent == 0.0f) {
                fm = paint.getFontMetrics();
            }

            boolean usedScratchFallback = false;
            GlyphCanvasPlan plan;
            if (!rect.isEmpty()
                    && Float.isFinite(rect.left)
                    && Float.isFinite(rect.top)
                    && Float.isFinite(rect.right)
                    && Float.isFinite(rect.bottom)) {
                plan = planGlyphBounds(rect.left, rect.top, rect.right, rect.bottom);
            } else if (knownColorFont || adv > 0.0f) {
                usedScratchFallback = true;
                double boxRight = Math.max(adv > 0.0f ? (double) adv : (double) sizePx * 1.25, (double) sizePx * 1.25);
                double top = Math.min((double) fm.ascent, -(double) sizePx) - 1.0;
                double bottom = Math.max((double) fm.descent, (double) sizePx * 0.35) + 1.0;
                plan = planGlyphBounds(-1.0, top, boxRight + 1.0, bottom);
            } else {
                return null;
            }
            if (plan == null) {
                return null;
            }

            int x0 = plan.x0;
            int y0 = plan.y0;
            int rawW = plan.width;
            int rawH = plan.height;

            Bitmap bitmap = Bitmap.createBitmap(rawW, rawH, Bitmap.Config.ARGB_8888);
            try {
                Canvas canvas = new Canvas(bitmap);
                int[] glyphIds = new int[] { gid };
                float[] positions = new float[] { plan.drawX, plan.drawY };
                canvas.drawGlyphs(glyphIds, 0, positions, 0, 1, font, paint);

                byte[] rgba = new byte[rawW * rawH * 4];
                ByteBuffer pixelBuf = ByteBuffer.wrap(rgba);
                bitmap.copyPixelsToBuffer(pixelBuf);

                int minX = rawW;
                int minY = rawH;
                int maxX = -1;
                int maxY = -1;
                boolean hasColor = knownColorFont;

                for (int py = 0; py < rawH; py++) {
                    int rowOff = py * rawW * 4;
                    for (int px = 0; px < rawW; px++) {
                        int idx = rowOff + px * 4;
                        int r = rgba[idx] & 0xFF;
                        int g = rgba[idx + 1] & 0xFF;
                        int b = rgba[idx + 2] & 0xFF;
                        int a = rgba[idx + 3] & 0xFF;
                        if (a > 0) {
                            if (px < minX) minX = px;
                            if (px > maxX) maxX = px;
                            if (py < minY) minY = py;
                            if (py > maxY) maxY = py;
                            if (!hasColor
                                    && (Math.abs(r - g) > 2
                                            || Math.abs(g - b) > 2
                                            || Math.abs(r - a) > 2)) {
                                hasColor = true;
                            }
                        }
                    }
                }

                if (maxX < minX || maxY < minY) {
                    return null;
                }

                int cropX0;
                int cropY0;
                int cropW;
                int cropH;
                if (usedScratchFallback || (rawW > 4 && rawH > 4)) {
                    cropX0 = Math.max(0, minX - 1);
                    cropY0 = Math.max(0, minY - 1);
                    int cropX1 = Math.min(rawW, maxX + 2);
                    int cropY1 = Math.min(rawH, maxY + 2);
                    cropW = Math.max(1, Math.min(MAX_GLYPH_DIM, cropX1 - cropX0));
                    cropH = Math.max(1, Math.min(MAX_GLYPH_DIM, cropY1 - cropY0));
                } else {
                    cropX0 = 0;
                    cropY0 = 0;
                    cropW = rawW;
                    cropH = rawH;
                }

                int bearingX = x0 + cropX0;
                // Y-down Canvas baseline is at y = -y0 in the uncropped bitmap, so top of cropped
                // bitmap lies at (y0 + cropY0) relative to baseline; positive bearing_y means upward.
                int bearingY = -(y0 + cropY0);

                int bpp = hasColor ? 4 : 1;
                int payloadBytes = cropW * cropH * bpp;
                ByteBuffer out = ByteBuffer.allocate(20 + payloadBytes).order(ByteOrder.LITTLE_ENDIAN);
                out.put((byte) 'E').put((byte) 'X').put((byte) 'O').put((byte) 'G');
                out.putInt(cropW);
                out.putInt(cropH);
                out.putShort((short) clampI16(bearingX));
                out.putShort((short) clampI16(bearingY));
                out.put((byte) (hasColor ? 1 : 0));
                out.put((byte) 0).put((byte) 0).put((byte) 0);

                if (hasColor) {
                    for (int row = 0; row < cropH; row++) {
                        int srcRow = ((cropY0 + row) * rawW + cropX0) * 4;
                        out.put(rgba, srcRow, cropW * 4);
                    }
                } else {
                    for (int row = 0; row < cropH; row++) {
                        int srcRow = ((cropY0 + row) * rawW + cropX0) * 4;
                        for (int col = 0; col < cropW; col++) {
                            out.put(rgba[srcRow + col * 4 + 3]);
                        }
                    }
                }
                return out.array();
            } finally {
                bitmap.recycle();
            }
        } catch (Throwable ignored) {
            return null;
        }
    }

    private int internFontLocked(Font font) {
        if (font == null) {
            return -1;
        }
        String key = fontKey(font);
        int idx = internKeyIndex(faceIndexByKey, key);
        if (idx < 0) {
            return -1;
        }
        if (idx == faces.size()) {
            faces.add(font);
            faceIsColor.add(isLikelyColorEmojiFont(font, key));
        }
        return idx;
    }

    private static String fontKey(Font font) {
        File file = font.getFile();
        String base = (file != null) ? file.getAbsolutePath() : ("id:" + font.getSourceIdentifier());
        StringBuilder sb = new StringBuilder(base.length() + 32);
        sb.append(base).append('#').append(font.getTtcIndex());
        FontVariationAxis[] axes = font.getAxes();
        if (axes != null && axes.length > 0) {
            sb.append('?');
            for (int i = 0; i < axes.length; i++) {
                if (i > 0) sb.append(',');
                sb.append(axes[i].getTag()).append('=').append(axes[i].getStyleValue());
            }
        }
        return sb.toString();
    }

    private static boolean isLikelyColorEmojiFont(Font font, String key) {
        String lower = key.toLowerCase(Locale.ROOT);
        if (lower.contains("emoji") || lower.contains("colr") || lower.contains("cbdt")) {
            return true;
        }
        File file = font.getFile();
        return file != null && file.getName().toLowerCase(Locale.ROOT).contains("emoji");
    }

    private static Paint makePaint(float sizePx, boolean bold) {
        Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        paint.setTextSize(sizePx);
        if (Build.VERSION.SDK_INT >= 28) {
            paint.setTypeface(Typeface.create(Typeface.SANS_SERIF, bold ? 700 : 400, false));
        } else {
            paint.setTypeface(Typeface.create(Typeface.SANS_SERIF, bold ? Typeface.BOLD : Typeface.NORMAL));
        }
        return paint;
    }

    private static int clampI16(int v) {
        if (v < Short.MIN_VALUE) return Short.MIN_VALUE;
        if (v > Short.MAX_VALUE) return Short.MAX_VALUE;
        return v;
    }
}

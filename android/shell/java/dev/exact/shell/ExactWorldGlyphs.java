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
    private static final int MAX_GLYPH_DIM = 254;
    private static final int MAX_INTERNED_FACES = 256;
    private static final int FLAG_COLOR_FONT = 1;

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
            int count = shaped.glyphCount();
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
                    boolean isColor = faceIdx >= 0 && faceIdx < faceIsColor.size() && faceIsColor.get(faceIdx);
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
            int x0;
            int y0;
            int x1;
            int y1;
            if (!rect.isEmpty()
                    && Float.isFinite(rect.left)
                    && Float.isFinite(rect.top)
                    && Float.isFinite(rect.right)
                    && Float.isFinite(rect.bottom)) {
                x0 = (int) Math.floor(rect.left) - 1;
                y0 = (int) Math.floor(rect.top) - 1;
                x1 = (int) Math.ceil(rect.right) + 1;
                y1 = (int) Math.ceil(rect.bottom) + 1;
            } else if (knownColorFont || adv > 0.0f) {
                usedScratchFallback = true;
                float boxRight = Math.max(adv > 0.0f ? adv : sizePx * 1.25f, sizePx * 1.25f);
                x0 = -2;
                y0 = (int) Math.floor(Math.min(fm.ascent, -sizePx) - 2.0f);
                x1 = (int) Math.ceil(boxRight + 2.0f);
                y1 = (int) Math.ceil(Math.max(fm.descent, sizePx * 0.35f) + 2.0f);
            } else {
                return null;
            }

            int rawW = Math.max(1, Math.min(MAX_GLYPH_DIM, x1 - x0));
            int rawH = Math.max(1, Math.min(MAX_GLYPH_DIM, y1 - y0));

            Bitmap bitmap = Bitmap.createBitmap(rawW, rawH, Bitmap.Config.ARGB_8888);
            try {
                Canvas canvas = new Canvas(bitmap);
                int[] glyphIds = new int[] { gid };
                float[] positions = new float[] { -x0, -y0 };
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
        String key = fontKey(font);
        Integer existing = faceIndexByKey.get(key);
        if (existing != null) {
            return existing;
        }
        if (faces.size() >= MAX_INTERNED_FACES) {
            return 0;
        }
        int idx = faces.size();
        faces.add(font);
        faceIsColor.add(isLikelyColorEmojiFont(font, key));
        faceIndexByKey.put(key, idx);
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

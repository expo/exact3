package android.graphics;

import java.util.ArrayList;
import java.util.List;

/** Recording Canvas stub for JVM compositing and layer-order verification. */
public class Canvas {
    public static final class DrawOp {
        public final String op;
        public final float l, t, r, b;
        public final int color;
        public final int alpha;
        public final boolean isClear;
        public final boolean isStroke;

        public DrawOp(String op, float l, float t, float r, float b, int color, int alpha, boolean isClear, boolean isStroke) {
            this.op = op;
            this.l = l;
            this.t = t;
            this.r = r;
            this.b = b;
            this.color = color;
            this.alpha = alpha;
            this.isClear = isClear;
            this.isStroke = isStroke;
        }

        @Override
        public String toString() {
            return op + "(" + l + "," + t + "," + r + "," + b + ",color=0x" +
                Integer.toHexString(color) + ",alpha=" + alpha +
                (isClear ? ",CLEAR" : "") + (isStroke ? ",STROKE" : "") + ")";
        }
    }

    public final List<DrawOp> ops = new ArrayList<>();
    private int saveCount = 1;

    private static boolean isClearPaint(Paint p) {
        if (p == null) return false;
        Xfermode x = p.getXfermode();
        return (x instanceof PorterDuffXfermode) && ((PorterDuffXfermode) x).mode == PorterDuff.Mode.CLEAR;
    }

    public int save() {
        int id = saveCount++;
        ops.add(new DrawOp("save", 0, 0, 0, 0, 0, 255, false, false));
        return id;
    }

    public int saveLayer(float l, float t, float r, float b, Paint paint) {
        int id = saveCount++;
        ops.add(new DrawOp("saveLayer", l, t, r, b, 0, 255, false, false));
        return id;
    }

    public int saveLayerAlpha(float l, float t, float r, float b, int alpha) {
        int id = saveCount++;
        ops.add(new DrawOp("saveLayerAlpha", l, t, r, b, 0, alpha, false, false));
        return id;
    }

    public void restoreToCount(int count) {
        saveCount = Math.max(1, count);
        ops.add(new DrawOp("restore", 0, 0, 0, 0, 0, count, false, false));
    }

    public boolean clipRect(float l, float t, float r, float b) {
        ops.add(new DrawOp("clipRect", l, t, r, b, 0, 255, false, false));
        return true;
    }

    public boolean clipPath(Path path) {
        RectF rr = path != null ? path.lastRoundRect : null;
        ops.add(new DrawOp("clipPath", rr != null ? rr.left : 0, rr != null ? rr.top : 0,
            rr != null ? rr.right : 0, rr != null ? rr.bottom : 0, 0, 255, false, false));
        return true;
    }

    public boolean clipOutRect(float l, float t, float r, float b) {
        ops.add(new DrawOp("clipOutRect", l, t, r, b, 0, 255, false, false));
        return true;
    }

    public boolean clipOutPath(Path path) {
        RectF rr = path != null ? path.lastRoundRect : null;
        ops.add(new DrawOp("clipOutPath", rr != null ? rr.left : 0, rr != null ? rr.top : 0,
            rr != null ? rr.right : 0, rr != null ? rr.bottom : 0, 0, 255, false, false));
        return true;
    }

    public void concat(Matrix m) {
        ops.add(new DrawOp("concat", 0, 0, 0, 0, 0, 255, false, false));
    }

    public void translate(float dx, float dy) {
        ops.add(new DrawOp("translate", dx, dy, 0, 0, 0, 255, false, false));
    }

    public void rotate(float degrees, float px, float py) {
        ops.add(new DrawOp("rotate", degrees, px, py, 0, 0, 255, false, false));
    }

    public void scale(float sx, float sy, float px, float py) {
        ops.add(new DrawOp("scale", sx, sy, px, py, 0, 255, false, false));
    }

    public void drawRect(float l, float t, float r, float b, Paint p) {
        ops.add(new DrawOp("drawRect", l, t, r, b, p != null ? p.getColor() : 0, 255,
            isClearPaint(p), p != null && p.getStyle() == Paint.Style.STROKE));
    }

    public void drawRect(RectF rect, Paint p) {
        drawRect(rect.left, rect.top, rect.right, rect.bottom, p);
    }

    public void drawRoundRect(float l, float t, float r, float b, float rx, float ry, Paint p) {
        ops.add(new DrawOp("drawRoundRect", l, t, r, b, p != null ? p.getColor() : 0, 255,
            isClearPaint(p), p != null && p.getStyle() == Paint.Style.STROKE));
    }

    public void drawPath(Path path, Paint p) {
        RectF rr = path != null ? path.lastRoundRect : null;
        ops.add(new DrawOp("drawPath", rr != null ? rr.left : 0, rr != null ? rr.top : 0,
            rr != null ? rr.right : 0, rr != null ? rr.bottom : 0,
            p != null ? p.getColor() : 0, 255,
            isClearPaint(p), p != null && p.getStyle() == Paint.Style.STROKE));
    }
}

package android.graphics;

import java.util.Arrays;

public class Path {
    public enum Direction { CW, CCW }
    public enum Op { DIFFERENCE, INTERSECT, UNION, XOR, REVERSE_DIFFERENCE }

    public RectF lastRoundRect;
    public float[] lastRadii;
    public int moveCount;
    public int lineCount;
    public boolean closed;
    public boolean transformed;
    public boolean opApplied;

    public Path() {}
    public void reset() {
        lastRoundRect = null;
        lastRadii = null;
        moveCount = 0;
        lineCount = 0;
        closed = false;
        transformed = false;
        opApplied = false;
    }
    public void moveTo(float x, float y) { moveCount++; }
    public void lineTo(float x, float y) { lineCount++; }
    public void close() { closed = true; }
    public void addRect(float left, float top, float right, float bottom, Direction dir) {
        lastRoundRect = new RectF(left, top, right, bottom);
        lastRadii = null;
    }
    public void addRect(RectF rect, Direction dir) {
        lastRoundRect = new RectF(rect);
        lastRadii = null;
    }
    public void addRoundRect(RectF rect, float[] radii, Direction dir) {
        lastRoundRect = new RectF(rect);
        lastRadii = radii != null ? Arrays.copyOf(radii, radii.length) : null;
    }
    public void addRoundRect(float left, float top, float right, float bottom, float[] radii, Direction dir) {
        lastRoundRect = new RectF(left, top, right, bottom);
        lastRadii = radii != null ? Arrays.copyOf(radii, radii.length) : null;
    }
    public void transform(Matrix matrix) {
        transformed = true;
        if (lastRoundRect != null && matrix != null) {
            RectF dst = new RectF(lastRoundRect);
            matrix.mapRect(dst);
            lastRoundRect = dst;
        }
    }
    public boolean op(Path path, Op op) {
        opApplied = true;
        if (op == Op.INTERSECT && lastRoundRect != null && path != null && path.lastRoundRect != null) {
            RectF o = path.lastRoundRect;
            lastRoundRect = new RectF(
                Math.max(lastRoundRect.left, o.left),
                Math.max(lastRoundRect.top, o.top),
                Math.min(lastRoundRect.right, o.right),
                Math.min(lastRoundRect.bottom, o.bottom)
            );
        }
        return true;
    }
}

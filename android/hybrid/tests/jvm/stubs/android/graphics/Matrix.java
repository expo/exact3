package android.graphics;

import java.util.Arrays;

/**
 * Minimal real 2D affine Matrix stub for JVM unit tests (replacing android.jar's RuntimeException stub).
 */
public class Matrix {
    public static final int MSCALE_X = 0;
    public static final int MSKEW_X = 1;
    public static final int MTRANS_X = 2;
    public static final int MSKEW_Y = 3;
    public static final int MSCALE_Y = 4;
    public static final int MTRANS_Y = 5;
    public static final int MPERSP_0 = 6;
    public static final int MPERSP_1 = 7;
    public static final int MPERSP_2 = 8;

    // 3x3 row-major: [MSCALE_X, MSKEW_X, MTRANS_X, MSKEW_Y, MSCALE_Y, MTRANS_Y, MPERSP_0, MPERSP_1, MPERSP_2]
    final float[] v = new float[] { 1f, 0f, 0f, 0f, 1f, 0f, 0f, 0f, 1f };

    public void getValues(float[] values) {
        System.arraycopy(v, 0, values, 0, 9);
    }

    public void setValues(float[] values) {
        System.arraycopy(values, 0, v, 0, 9);
    }

    public boolean isIdentity() {
        return v[0] == 1f && v[1] == 0f && v[2] == 0f
            && v[3] == 0f && v[4] == 1f && v[5] == 0f
            && v[6] == 0f && v[7] == 0f && v[8] == 1f;
    }

    public Matrix() {}

    public Matrix(Matrix src) {
        if (src != null) {
            System.arraycopy(src.v, 0, this.v, 0, 9);
        }
    }

    public void set(Matrix src) {
        if (src == null) {
            reset();
        } else {
            System.arraycopy(src.v, 0, this.v, 0, 9);
        }
    }

    public void reset() {
        v[0] = 1f; v[1] = 0f; v[2] = 0f;
        v[3] = 0f; v[4] = 1f; v[5] = 0f;
        v[6] = 0f; v[7] = 0f; v[8] = 1f;
    }

    private void preConcat(float a, float c, float tx, float b, float d, float ty) {
        float n0 = v[0] * a + v[1] * b;
        float n1 = v[0] * c + v[1] * d;
        float n2 = v[0] * tx + v[1] * ty + v[2];
        float n3 = v[3] * a + v[4] * b;
        float n4 = v[3] * c + v[4] * d;
        float n5 = v[3] * tx + v[4] * ty + v[5];
        v[0] = n0; v[1] = n1; v[2] = n2;
        v[3] = n3; v[4] = n4; v[5] = n5;
    }

    public boolean preTranslate(float dx, float dy) {
        preConcat(1f, 0f, dx, 0f, 1f, dy);
        return true;
    }

    public boolean postTranslate(float dx, float dy) {
        v[2] += dx;
        v[5] += dy;
        return true;
    }

    public boolean preScale(float sx, float sy) {
        preConcat(sx, 0f, 0f, 0f, sy, 0f);
        return true;
    }

    public boolean preScale(float sx, float sy, float px, float py) {
        preTranslate(px, py);
        preScale(sx, sy);
        preTranslate(-px, -py);
        return true;
    }

    public void setScale(float sx, float sy) {
        reset();
        v[0] = sx;
        v[4] = sy;
    }

    public void setScale(float sx, float sy, float px, float py) {
        reset();
        preScale(sx, sy, px, py);
    }

    public boolean preRotate(float degrees) {
        double rad = Math.toRadians(degrees);
        float c = (float) Math.cos(rad);
        float s = (float) Math.sin(rad);
        preConcat(c, -s, 0f, s, c, 0f);
        return true;
    }

    public boolean preRotate(float degrees, float px, float py) {
        preTranslate(px, py);
        preRotate(degrees);
        preTranslate(-px, -py);
        return true;
    }

    public boolean invert(Matrix inverse) {
        float det = v[0] * v[4] - v[1] * v[3];
        if (Math.abs(det) < 1e-6f) return false;
        float invDet = 1f / det;
        float n0 = v[4] * invDet;
        float n1 = -v[1] * invDet;
        float n2 = (v[1] * v[5] - v[4] * v[2]) * invDet;
        float n3 = -v[3] * invDet;
        float n4 = v[0] * invDet;
        float n5 = (v[3] * v[2] - v[0] * v[5]) * invDet;
        inverse.v[0] = n0; inverse.v[1] = n1; inverse.v[2] = n2;
        inverse.v[3] = n3; inverse.v[4] = n4; inverse.v[5] = n5;
        inverse.v[6] = 0f; inverse.v[7] = 0f; inverse.v[8] = 1f;
        return true;
    }

    public void mapPoints(float[] pts) {
        for (int i = 0; i + 1 < pts.length; i += 2) {
            float x = pts[i];
            float y = pts[i + 1];
            pts[i] = v[0] * x + v[1] * y + v[2];
            pts[i + 1] = v[3] * x + v[4] * y + v[5];
        }
    }

    public boolean mapRect(RectF rect) {
        float[] pts = new float[] {
            rect.left, rect.top,
            rect.right, rect.top,
            rect.left, rect.bottom,
            rect.right, rect.bottom
        };
        mapPoints(pts);
        float minX = Math.min(Math.min(pts[0], pts[2]), Math.min(pts[4], pts[6]));
        float maxX = Math.max(Math.max(pts[0], pts[2]), Math.max(pts[4], pts[6]));
        float minY = Math.min(Math.min(pts[1], pts[3]), Math.min(pts[5], pts[7]));
        float maxY = Math.max(Math.max(pts[1], pts[3]), Math.max(pts[5], pts[7]));
        rect.left = minX;
        rect.top = minY;
        rect.right = maxX;
        rect.bottom = maxY;
        return true;
    }

    @Override
    public String toString() {
        return "Matrix" + Arrays.toString(v);
    }
}

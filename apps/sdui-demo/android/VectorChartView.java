// Native Android Canvas renderer for validated runtime `VectorRecord` binary wire bytes
// (`LLP 1210.000` D6, S3a) with interactive touch scrub reticle (0 engine wakes on scrub).
package dev.exact.sduidemo;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.LinearGradient;
import android.graphics.Matrix;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;
import android.graphics.Shader;
import android.view.MotionEvent;
import android.view.View;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.ArrayList;
import java.util.List;

public final class VectorChartView extends View {
    public interface ScrubListener {
        void onScrub(float normalizedX);
    }

    private static final class ShapeNode {
        final Path path;
        final int fillArgb;
        final boolean hasFill;
        final float fillOpacity;
        final int strokeArgb;
        final boolean hasStroke;
        final float strokeOpacity;
        final float strokeWidth;
        final Paint.Cap cap;
        final Paint.Join join;
        final float opacity;
        final Matrix transform;

        ShapeNode(
            Path path,
            int fillArgb,
            boolean hasFill,
            float fillOpacity,
            int strokeArgb,
            boolean hasStroke,
            float strokeOpacity,
            float strokeWidth,
            Paint.Cap cap,
            Paint.Join join,
            float opacity,
            Matrix transform
        ) {
            this.path = path;
            this.fillArgb = fillArgb;
            this.hasFill = hasFill;
            this.fillOpacity = fillOpacity;
            this.strokeArgb = strokeArgb;
            this.hasStroke = hasStroke;
            this.strokeOpacity = strokeOpacity;
            this.strokeWidth = strokeWidth;
            this.cap = cap;
            this.join = join;
            this.opacity = opacity;
            this.transform = transform;
        }
    }

    private final List<ShapeNode> shapes = new ArrayList<>();
    private final Paint fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint strokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint reticlePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Matrix viewBoxMatrix = new Matrix();
    private final Path scratchPath = new Path();
    private RectF viewBox = new RectF(0f, 0f, 360f, 200f);
    private float scrubX = -1f;
    private boolean scrubEnabled = true;
    private ScrubListener scrubListener;
    private LinearGradient cachedGradient;
    private int cachedGradTop;
    private int cachedGradBot;
    private int cachedGradHeight;

    public VectorChartView(Context context) {
        super(context);
        fillPaint.setStyle(Paint.Style.FILL);
        strokePaint.setStyle(Paint.Style.STROKE);
        reticlePaint.setStyle(Paint.Style.STROKE);
        reticlePaint.setColor(0xCC2563EB);
        reticlePaint.setStrokeWidth(3f);
        setBackgroundColor(0xFFF1F5F9);
    }

    public void setScrubListener(ScrubListener listener) {
        this.scrubListener = listener;
    }

    public void setScrubEnabled(boolean enabled) {
        this.scrubEnabled = enabled;
        if (!enabled) {
            this.scrubX = -1f;
            setBackgroundColor(Color.TRANSPARENT);
        } else {
            setBackgroundColor(0xFFF1F5F9);
        }
        invalidate();
    }

    public boolean setVectorWire(byte[] wire) {
        shapes.clear();
        if (wire == null || wire.length < 6 || wire.length > 65536) {
            invalidate();
            return false;
        }
        try {
            decodeRuntime(wire);
            invalidate();
            return true;
        } catch (Exception e) {
            shapes.clear();
            invalidate();
            return false;
        }
    }

    private void decodeRuntime(byte[] wire) {
        ByteBuffer buf = ByteBuffer.wrap(wire).order(ByteOrder.LITTLE_ENDIAN);
        int flags = buf.get() & 0xff;
        buf.get(); // align
        int count = buf.getShort() & 0xffff;
        int rowCount = buf.getShort() & 0xffff;
        if (count > 256) throw new IllegalArgumentException("node budget");
        if ((flags & 1) != 0) {
            float vx = readFinite(buf);
            float vy = readFinite(buf);
            float vw = readFinite(buf);
            float vh = readFinite(buf);
            viewBox = new RectF(vx, vy, vx + Math.max(vw, 1f), vy + Math.max(vh, 1f));
        } else {
            viewBox = new RectF(0f, 0f, 360f, 200f);
        }
        if ((flags & 4) != 0) {
            int labelLen = buf.getShort() & 0xffff;
            buf.position(buf.position() + labelLen);
        }

        int totalSegs = 0;
        for (int i = 0; i < count; i++) {
            buf.getShort(); // parent
            int kind = buf.get() & 0xff;
            int bits = buf.get() & 0xff;
            Matrix transform = null;
            if ((bits & 1) != 0) {
                float a = readFinite(buf);
                float b = readFinite(buf);
                float c = readFinite(buf);
                float d = readFinite(buf);
                float tx = readFinite(buf);
                float ty = readFinite(buf);
                transform = new Matrix();
                transform.setValues(new float[] { a, c, tx, b, d, ty, 0f, 0f, 1f });
            }
            float opacity = (bits & 2) != 0 ? readFinite(buf) : 1f;
            if (kind == 0) continue;

            int[] fill = readPaint(buf, rowCount);
            float fillOpacity = (bits & 32) != 0 ? readFinite(buf) : 1f;
            boolean evenOdd = (bits & 4) != 0;
            int[] stroke = new int[] { 0, 0 };
            float strokeWidth = 1f;
            Paint.Cap cap = Paint.Cap.BUTT;
            Paint.Join join = Paint.Join.MITER;
            float strokeOpacity = 1f;
            if ((bits & 8) != 0) {
                stroke = readPaint(buf, rowCount);
                strokeWidth = readFinite(buf);
                int capIdx = buf.get() & 0xff;
                cap = capIdx == 1 ? Paint.Cap.ROUND : (capIdx == 2 ? Paint.Cap.SQUARE : Paint.Cap.BUTT);
                int joinIdx = buf.get() & 0xff;
                join = joinIdx == 1 ? Paint.Join.ROUND : (joinIdx == 2 ? Paint.Join.BEVEL : Paint.Join.MITER);
                readFinite(buf); // miter
                if ((bits & 16) != 0) {
                    int nDash = buf.get() & 0xff;
                    for (int d = 0; d < nDash; d++) readFinite(buf);
                    readFinite(buf); // dashOffset
                }
                if ((bits & 64) != 0) strokeOpacity = readFinite(buf);
            }

            Path path = new Path();
            path.setFillType(evenOdd ? Path.FillType.EVEN_ODD : Path.FillType.WINDING);
            if (kind == 1) {
                int nVerbs = buf.getShort() & 0xffff;
                totalSegs += nVerbs;
                if (totalSegs > 2048) throw new IllegalArgumentException("segment budget");
                byte[] verbs = new byte[nVerbs];
                buf.get(verbs);
                for (byte v : verbs) {
                    switch (v & 0xff) {
                        case 0:
                            path.moveTo(readFinite(buf), readFinite(buf));
                            break;
                        case 1:
                            path.lineTo(readFinite(buf), readFinite(buf));
                            break;
                        case 2:
                            path.cubicTo(
                                readFinite(buf), readFinite(buf),
                                readFinite(buf), readFinite(buf),
                                readFinite(buf), readFinite(buf)
                            );
                            break;
                        case 3:
                            path.close();
                            break;
                        default:
                            throw new IllegalArgumentException("verb");
                    }
                }
            } else if (kind == 2) {
                float cx = readFinite(buf);
                float cy = readFinite(buf);
                float rx = readFinite(buf);
                float ry = readFinite(buf);
                path.addOval(cx - rx, cy - ry, cx + rx, cy + ry, Path.Direction.CW);
            } else if (kind == 3) {
                float x = readFinite(buf);
                float y = readFinite(buf);
                float w = readFinite(buf);
                float h = readFinite(buf);
                float rx = readFinite(buf);
                float ry = readFinite(buf);
                if (rx > 0f && ry > 0f) {
                    path.addRoundRect(x, y, x + w, y + h, rx, ry, Path.Direction.CW);
                } else {
                    path.addRect(x, y, x + w, y + h, Path.Direction.CW);
                }
            } else {
                throw new IllegalArgumentException("kind");
            }

            shapes.add(new ShapeNode(
                path,
                fill[1],
                fill[0] != 0,
                fillOpacity,
                stroke[1],
                stroke[0] != 0,
                strokeOpacity,
                strokeWidth,
                cap,
                join,
                opacity,
                transform
            ));
        }
    }

    private static float readFinite(ByteBuffer buf) {
        float v = buf.getFloat();
        if (!Float.isFinite(v) || Math.abs(v) > 100000f) {
            throw new IllegalArgumentException("non-finite");
        }
        return v;
    }

    private static int rgbaToArgb(int rgba) {
        int r = (rgba >>> 24) & 0xff;
        int g = (rgba >>> 16) & 0xff;
        int b = (rgba >>> 8) & 0xff;
        int a = rgba & 0xff;
        return Color.argb(a, r, g, b);
    }

    private static int[] readPaint(ByteBuffer buf, int rowCount) {
        int tag = buf.get() & 0xff;
        if (tag == 0) return new int[] { 0, 0 };
        if (tag == 1) return new int[] { 1, 0xFF2563EB };
        if (tag == 2) return new int[] { 1, rgbaToArgb(buf.getInt()) };
        if (tag == 3) {
            int light = rgbaToArgb(buf.getInt());
            buf.getInt(); // dark
            return new int[] { 1, light };
        }
        if (tag == 4) {
            int idx = buf.getShort() & 0xffff;
            if (idx >= rowCount) throw new IllegalArgumentException("row");
            return new int[] { 1, 0xFF2563EB };
        }
        throw new IllegalArgumentException("paint");
    }

    @Override
    protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        int w = getWidth();
        int h = getHeight();
        if (w <= 0 || h <= 0 || shapes.isEmpty()) return;

        float sx = w / Math.max(viewBox.width(), 1f);
        float sy = h / Math.max(viewBox.height(), 1f);
        viewBoxMatrix.reset();
        viewBoxMatrix.postTranslate(-viewBox.left, -viewBox.top);
        viewBoxMatrix.postScale(sx, sy);

        for (ShapeNode node : shapes) {
            scratchPath.set(node.path);
            if (node.transform != null) scratchPath.transform(node.transform);
            scratchPath.transform(viewBoxMatrix);

            if (node.hasFill) {
                int alpha = Math.max(0, Math.min(255, Math.round(Color.alpha(node.fillArgb) * node.fillOpacity * node.opacity)));
                if (scrubEnabled) {
                    int topColor = Color.argb(Math.max(alpha, 90), Color.red(node.fillArgb), Color.green(node.fillArgb), Color.blue(node.fillArgb));
                    int botColor = Color.argb(12, Color.red(node.fillArgb), Color.green(node.fillArgb), Color.blue(node.fillArgb));
                    if (cachedGradient == null || cachedGradTop != topColor || cachedGradBot != botColor || cachedGradHeight != h) {
                        cachedGradient = new LinearGradient(0f, 0f, 0f, h, topColor, botColor, Shader.TileMode.CLAMP);
                        cachedGradTop = topColor;
                        cachedGradBot = botColor;
                        cachedGradHeight = h;
                    }
                    fillPaint.setShader(cachedGradient);
                    canvas.drawPath(scratchPath, fillPaint);
                    fillPaint.setShader(null);
                } else {
                    fillPaint.setShader(null);
                    fillPaint.setColor(Color.argb(alpha, Color.red(node.fillArgb), Color.green(node.fillArgb), Color.blue(node.fillArgb)));
                    canvas.drawPath(scratchPath, fillPaint);
                }
            }
            if (node.hasStroke) {
                int alpha = Math.max(0, Math.min(255, Math.round(Color.alpha(node.strokeArgb) * node.strokeOpacity * node.opacity)));
                strokePaint.setColor(Color.argb(alpha, Color.red(node.strokeArgb), Color.green(node.strokeArgb), Color.blue(node.strokeArgb)));
                strokePaint.setStrokeWidth(Math.max(scrubEnabled ? 2f : 1.5f, node.strokeWidth * Math.min(sx, sy)));
                strokePaint.setStrokeCap(node.cap);
                strokePaint.setStrokeJoin(node.join);
                canvas.drawPath(scratchPath, strokePaint);
            }
        }

        if (scrubEnabled && scrubX >= 0f && scrubX <= w) {
            canvas.drawLine(scrubX, 8f, scrubX, h - 8f, reticlePaint);
        }
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        if (!scrubEnabled) return super.onTouchEvent(event);
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_MOVE) {
            scrubX = Math.max(0f, Math.min(getWidth(), event.getX()));
            invalidate();
            if (scrubListener != null && getWidth() > 0) {
                scrubListener.onScrub(scrubX / getWidth());
            }
            return true;
        }
        return super.onTouchEvent(event);
    }
}

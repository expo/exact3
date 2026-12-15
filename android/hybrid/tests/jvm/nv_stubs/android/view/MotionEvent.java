package android.view;

public final class MotionEvent {
    public static final int ACTION_DOWN = 0;
    public static final int ACTION_UP = 1;
    public static final int ACTION_MOVE = 2;
    public static final int ACTION_CANCEL = 3;
    public static final int ACTION_HOVER_MOVE = 7;
    public static final int ACTION_SCROLL = 8;
    public static final int ACTION_HOVER_ENTER = 9;
    public static final int ACTION_HOVER_EXIT = 10;

    private long downTime;
    private long eventTime;
    private int action;
    private float x;
    private float y;
    private float rawX;
    private float rawY;
    private int source = InputDevice.SOURCE_TOUCHSCREEN;
    public boolean recycled = false;

    private MotionEvent(long downTime, long eventTime, int action, float x, float y, float rawX, float rawY, int source) {
        this.downTime = downTime;
        this.eventTime = eventTime;
        this.action = action;
        this.x = x;
        this.y = y;
        this.rawX = rawX;
        this.rawY = rawY;
        this.source = source;
    }

    public static MotionEvent obtain(long downTime, long eventTime, int action, float x, float y, int metaState) {
        return new MotionEvent(downTime, eventTime, action, x, y, x, y, InputDevice.SOURCE_TOUCHSCREEN);
    }

    public static MotionEvent obtain(MotionEvent o) {
        return new MotionEvent(o.downTime, o.eventTime, o.action, o.x, o.y, o.rawX, o.rawY, o.source);
    }

    public void recycle() { recycled = true; }
    public int getAction() { return action; }
    public int getActionMasked() { return action & 0xff; }
    public float getX() { return x; }
    public float getY() { return y; }
    public float getRawX() { return rawX; }
    public float getRawY() { return rawY; }
    public void setLocation(float x, float y) {
        this.x = x;
        this.y = y;
    }

    public void offsetLocation(float dx, float dy) {
        this.x += dx;
        this.y += dy;
    }

    public void transform(android.graphics.Matrix m) {
        if (m == null || m.isIdentity()) return;
        float[] pts = new float[] { this.x, this.y };
        m.mapPoints(pts);
        this.x = pts[0];
        this.y = pts[1];
    }

    public void setRawForTest(float rx, float ry) {
        this.rawX = rx;
        this.rawY = ry;
    }
    public long getDownTime() { return downTime; }
    public long getEventTime() { return eventTime; }
    public int getSource() { return source; }
    public void setSource(int src) { this.source = src; }
    public boolean isFromSource(int sourceClass) { return (source & sourceClass) == sourceClass; }
}

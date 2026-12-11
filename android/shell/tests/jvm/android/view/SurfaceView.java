package android.view;

import android.app.Activity;
import java.util.function.BiFunction;
import java.util.function.BiPredicate;

public final class SurfaceView {
    private BiFunction<SurfaceView, WindowInsets, WindowInsets> insetsListener;
    private BiPredicate<SurfaceView, MotionEvent> touchListener;

    private SurfaceHolder.Callback callback;
    private int nextSurfaceIdentity;
    private final SurfaceHolder holder = newHolder();

    public SurfaceView(Activity activity) {}
    public boolean performHapticFeedback(int kind) { return true; }
    public SurfaceHolder getHolder() { return holder; }
    public SurfaceHolder newHolder() {
        return new SurfaceHolder() {
            private final Surface surface = new Surface(++nextSurfaceIdentity);
            public Surface getSurface() { return surface; }
            public void addCallback(Callback listener) { callback = listener; }
        };
    }
    public void dispatchSurfaceCreated() { dispatchSurfaceCreated(holder); }
    public void dispatchSurfaceCreated(SurfaceHolder source) {
        if (callback != null) callback.surfaceCreated(source);
    }
    public void dispatchSurfaceChanged(int format, int width, int height) {
        dispatchSurfaceChanged(holder, format, width, height);
    }
    public void dispatchSurfaceChanged(SurfaceHolder source, int format, int width, int height) {
        if (callback != null) callback.surfaceChanged(source, format, width, height);
    }
    public void dispatchSurfaceDestroyed(SurfaceHolder source) {
        if (callback != null) callback.surfaceDestroyed(source);
    }
    public void setOnTouchListener(BiPredicate<SurfaceView, MotionEvent> listener) {
        touchListener = listener;
    }
    public boolean dispatchTouchEvent(MotionEvent event) {
        return touchListener != null && touchListener.test(this, event);
    }
    public void setOnApplyWindowInsetsListener(BiFunction<SurfaceView, WindowInsets, WindowInsets> listener) {
        insetsListener = listener;
    }
    public WindowInsets dispatchApplyWindowInsets(WindowInsets insets) {
        return insetsListener == null ? insets : insetsListener.apply(this, insets);
    }
    public void requestApplyInsets() {}
}

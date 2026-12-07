package dev.exact.shell;

import android.app.Activity;
import android.content.res.AssetManager;
import android.graphics.Insets;
import android.os.Build;
import android.os.SystemClock;
import android.util.Log;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.WindowInsets;
import android.widget.FrameLayout;
import java.util.IdentityHashMap;
import java.util.Map;

/**
 * Embedded Vulkan SurfaceView host for a Contract HUD Activity (LLP 1221.000 D4.3).
 * Meets libexact_surface.so strictly across the compiled .so / JNI boundary.
 */
public final class ExactWorldSurface implements SurfaceHolder.Callback {
    public interface Listener {
        void onReady();
        void onFailure(String message);
        void onRecord(String json);
    }

    private static volatile boolean libraryLoaded = false;

    private static void ensureLibrary() {
        if (!libraryLoaded) {
            synchronized (ExactWorldSurface.class) {
                if (!libraryLoaded) {
                    System.loadLibrary("exact_surface");
                    libraryLoaded = true;
                }
            }
        }
    }

    private static native long nativeOpen(
            ExactWorldSurface host, String game, AssetManager assets, String filesDir);
    private static native boolean nativePostMessage(long handle, String text);
    private static native void nativeSurfaceCreated(long handle, long holder, Surface surface);
    private static native void nativeSurfaceChanged(
            long handle, long holder, int format, int width, int height, float density);
    private static native long nativeSurfaceDestroyed(long handle, long holder);
    private static native void nativeInsets(
            long handle, Insets status, Insets navigation, Insets caption, Insets cutout, float density);
    private static native void nativeStart(long handle);
    private static native void nativeStop(long handle);
    private static native void nativePause(long handle);
    private static native void nativeResume(long handle);
    private static native long nativeDestroy(long handle);
    private static native void nativeWindowFocus(long handle, boolean focused);
    private static native void nativeTrimMemory(long handle, int level);
    private static native boolean nativeTouch(long handle, MotionEvent event);
    private static native boolean nativeKey(long handle, KeyEvent event);

    private final Activity activity;
    private final Listener listener;
    private final Map<SurfaceHolder, Long> holders = new IdentityHashMap<>();
    private long nextHolder = 0;
    private long handle = 0;
    private volatile boolean ready = false;
    private volatile long lastSurfaceDestroyMs = -1;
    private SurfaceView view;

    public ExactWorldSurface(Activity activity, String game, Listener listener) {
        this.activity = activity;
        this.listener = listener;
        ensureLibrary();
        this.handle = nativeOpen(
                this, game, activity.getAssets(), activity.getFilesDir().getAbsolutePath());
    }

    public SurfaceView attachTo(FrameLayout parent) {
        view = new SurfaceView(activity);
        view.getHolder().addCallback(this);
        view.setOnTouchListener((surface, event) -> ready && handle != 0 && nativeTouch(handle, event));
        if (Build.VERSION.SDK_INT >= 30) {
            view.setOnApplyWindowInsetsListener((surface, insets) -> {
                if (handle != 0) {
                    try {
                        nativeInsets(
                                handle,
                                insets.getInsetsIgnoringVisibility(WindowInsets.Type.statusBars()),
                                insets.getInsetsIgnoringVisibility(WindowInsets.Type.navigationBars()),
                                insets.getInsetsIgnoringVisibility(WindowInsets.Type.captionBar()),
                                insets.getInsetsIgnoringVisibility(WindowInsets.Type.displayCutout()),
                                density());
                    } catch (IllegalStateException refused) {
                        Log.w("ExactWorldSurface", refused.getMessage());
                    }
                }
                return insets;
            });
        }
        parent.addView(
                view,
                0,
                new FrameLayout.LayoutParams(
                        FrameLayout.LayoutParams.MATCH_PARENT,
                        FrameLayout.LayoutParams.MATCH_PARENT));
        return view;
    }

    public boolean postMessage(String text) {
        return handle != 0 && text != null && nativePostMessage(handle, text);
    }

    public long getLastSurfaceDestroyMs() {
        return lastSurfaceDestroyMs;
    }

    private void onNativeStatus(String failure) {
        activity.getMainExecutor().execute(() -> {
            if (activity.isDestroyed() || activity.isFinishing()) return;
            ready = failure == null;
            if (ready) {
                listener.onReady();
            } else {
                Log.e("ExactWorldSurface", "world refusal: " + failure);
                listener.onFailure(failure);
            }
        });
    }

    private void onNativeRecord(String json) {
        if (json != null) {
            listener.onRecord(json);
        }
    }

    private float density() {
        return activity.getResources().getDisplayMetrics().density;
    }

    @Override public void surfaceCreated(SurfaceHolder holder) {
        if (handle == 0 || holders.containsKey(holder)) return;
        long token = ++nextHolder;
        holders.put(holder, token);
        nativeSurfaceCreated(handle, token, holder.getSurface());
    }

    @Override public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        Long token = holders.get(holder);
        try {
            if (handle != 0 && token != null) {
                nativeSurfaceChanged(handle, token, format, width, height, density());
            }
        } catch (IllegalStateException refused) {
            Log.w("ExactWorldSurface", refused.getMessage());
        }
    }

    @Override public void surfaceDestroyed(SurfaceHolder holder) {
        Long token = holders.remove(holder);
        if (handle != 0 && token != null) {
            long startNs = SystemClock.elapsedRealtimeNanos();
            handle = nativeSurfaceDestroyed(handle, token);
            long elapsedMs = (SystemClock.elapsedRealtimeNanos() - startNs) / 1_000_000L;
            lastSurfaceDestroyMs = elapsedMs;
            Log.i("ExactWorldSurface", "surfaceDestroyed pause_ms=" + elapsedMs);
        }
    }

    public void onStart() {
        if (handle != 0) nativeStart(handle);
    }

    public void onStop() {
        if (handle != 0) nativeStop(handle);
    }

    public void onPause() {
        if (handle != 0) nativePause(handle);
    }

    public void onResume() {
        if (handle != 0) nativeResume(handle);
    }

    public void onDestroy() {
        if (view != null) {
            view.setOnApplyWindowInsetsListener(null);
            view.setOnTouchListener(null);
        }
        if (handle != 0) handle = nativeDestroy(handle);
    }

    public void onWindowFocusChanged(boolean focused) {
        if (handle != 0) nativeWindowFocus(handle, focused);
    }

    public void onTrimMemory(int level) {
        if (handle != 0) nativeTrimMemory(handle, level);
    }

    public boolean dispatchKeyEvent(KeyEvent event) {
        return ready && handle != 0 && nativeKey(handle, event);
    }
}

package org.exact.game;

import android.app.Activity;
import android.content.Intent;
import android.content.res.AssetManager;
import android.graphics.Color;
import android.graphics.Insets;
import android.os.Bundle;
import android.os.PowerManager;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.widget.TextView;

/**
 * Thin Android Activity shell (LLP 1183.014 N2, N3).
 *
 * Makes only fixed platform calls, loads the native library, and forwards
 * surface, lifecycle, inset, focus, and input values straight to Rust.
 */
public final class GameActivity extends Activity implements SurfaceHolder.Callback {
    static final int TABLE_DIGEST = 1599232624;

    private static final int LIFECYCLE_START = 0;
    private static final int LIFECYCLE_RESUME = 1;
    private static final int LIFECYCLE_PAUSE = 2;
    private static final int LIFECYCLE_STOP = 3;
    private static final int LIFECYCLE_DESTROY = 4;

    static {
        System.loadLibrary("exact_game_android");
    }

    private long shellHandle = 0L;
    private long activeWindowId = 0L;
    private int insetLeft = 0;
    private int insetTop = 0;
    private int insetRight = 0;
    private int insetBottom = 0;
    private float density = 1.0f;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        Window window = getWindow();
        window.setDecorFitsSystemWindows(false);
        WindowManager.LayoutParams lp = window.getAttributes();
        lp.layoutInDisplayCutoutMode =
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
        window.setAttributes(lp);

        density = getResources().getDisplayMetrics().density;

        Intent intent = getIntent();
        String gameName = intent != null ? intent.getStringExtra("game") : null;
        PowerManager pm = getSystemService(PowerManager.class);
        int thermal = pm != null ? pm.getCurrentThermalStatus() : 0;
        long wallNs = System.currentTimeMillis() * 1_000_000L;
        long bootNs = SystemClock.elapsedRealtimeNanos();

        shellHandle = nativeCreate(
                gameName,
                getAssets(),
                getFilesDir().getAbsolutePath(),
                thermal,
                wallNs,
                bootNs);

        String startupError = nativeStartupError(shellHandle);
        if (startupError != null) {
            TextView tv = new TextView(this);
            tv.setText(startupError);
            tv.setTextColor(Color.WHITE);
            tv.setBackgroundColor(Color.BLACK);
            tv.setGravity(Gravity.CENTER);
            tv.setPadding(48, 48, 48, 48);
            setContentView(tv);
            return;
        }

        SurfaceView view = new SurfaceView(this);
        view.setFocusable(true);
        view.setFocusableInTouchMode(true);
        view.getHolder().addCallback(this);
        view.setOnApplyWindowInsetsListener(new View.OnApplyWindowInsetsListener() {
            @Override
            public WindowInsets onApplyWindowInsets(View v, WindowInsets insets) {
                Insets bars = insets.getInsetsIgnoringVisibility(WindowInsets.Type.systemBars());
                Insets cutout = insets.getInsetsIgnoringVisibility(WindowInsets.Type.displayCutout());
                insetLeft = Math.max(bars.left, cutout.left);
                insetTop = Math.max(bars.top, cutout.top);
                insetRight = Math.max(bars.right, cutout.right);
                insetBottom = Math.max(bars.bottom, cutout.bottom);
                density = getResources().getDisplayMetrics().density;
                if (shellHandle != 0L) {
                    nativeInsetsChanged(shellHandle, density, insetLeft, insetTop, insetRight, insetBottom);
                }
                return WindowInsets.CONSUMED;
            }
        });
        setContentView(view);
        applyImmersiveMode();
    }

    private void applyImmersiveMode() {
        WindowInsetsController controller = getWindow().getInsetsController();
        if (controller != null) {
            controller.setSystemBarsBehavior(
                    WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            controller.hide(WindowInsets.Type.systemBars());
        }
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {
        if (shellHandle == 0L) {
            return;
        }
        Surface surface = holder.getSurface();
        android.graphics.Rect frame = holder.getSurfaceFrame();
        density = getResources().getDisplayMetrics().density;
        activeWindowId = nativeSurfaceCreated(
                shellHandle,
                surface,
                frame.width(),
                frame.height(),
                density,
                insetLeft,
                insetTop,
                insetRight,
                insetBottom,
                SystemClock.elapsedRealtimeNanos());
    }

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        if (shellHandle == 0L || activeWindowId == 0L) {
            return;
        }
        density = getResources().getDisplayMetrics().density;
        nativeSurfaceChanged(
                shellHandle,
                activeWindowId,
                width,
                height,
                density,
                insetLeft,
                insetTop,
                insetRight,
                insetBottom);
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        if (shellHandle == 0L || activeWindowId == 0L) {
            return;
        }
        long id = activeWindowId;
        activeWindowId = 0L;
        nativeSurfaceDestroyed(shellHandle, id);
    }

    @Override
    protected void onStart() {
        super.onStart();
        if (shellHandle != 0L) {
            nativeLifecycle(shellHandle, LIFECYCLE_START, SystemClock.elapsedRealtimeNanos());
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        applyImmersiveMode();
        if (shellHandle != 0L) {
            nativeLifecycle(shellHandle, LIFECYCLE_RESUME, SystemClock.elapsedRealtimeNanos());
        }
    }

    @Override
    protected void onPause() {
        if (shellHandle != 0L) {
            nativeLifecycle(shellHandle, LIFECYCLE_PAUSE, SystemClock.elapsedRealtimeNanos());
        }
        super.onPause();
    }

    @Override
    protected void onStop() {
        if (shellHandle != 0L) {
            nativeLifecycle(shellHandle, LIFECYCLE_STOP, SystemClock.elapsedRealtimeNanos());
        }
        super.onStop();
    }

    @Override
    protected void onDestroy() {
        if (shellHandle != 0L) {
            long handle = shellHandle;
            shellHandle = 0L;
            nativeLifecycle(handle, LIFECYCLE_DESTROY, SystemClock.elapsedRealtimeNanos());
        }
        super.onDestroy();
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus) {
            applyImmersiveMode();
        }
        if (shellHandle != 0L) {
            nativeWindowFocus(shellHandle, hasFocus, SystemClock.elapsedRealtimeNanos());
        }
    }

    @Override
    public boolean dispatchTouchEvent(MotionEvent event) {
        if (shellHandle != 0L && event != null) {
            nativeMotionEvent(shellHandle, event);
            return true;
        }
        return super.dispatchTouchEvent(event);
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        if (shellHandle != 0L && event != null) {
            nativeKeyEvent(shellHandle, event);
            return true;
        }
        return super.dispatchKeyEvent(event);
    }

    @Override
    public void onTrimMemory(int level) {
        super.onTrimMemory(level);
        if (shellHandle != 0L) {
            nativeTrimMemory(shellHandle, level);
        }
    }

    private static native long nativeCreate(String gameName, AssetManager assetManager, String filesDir, int thermalStatus, long wallTimeNs, long bootTimeNs);
    private static native long nativeSurfaceCreated(long shell, Surface surface, int width, int height, float density, int insetLeft, int insetTop, int insetRight, int insetBottom, long bootTimeNs);
    private static native void nativeSurfaceChanged(long shell, long windowId, int width, int height, float density, int insetLeft, int insetTop, int insetRight, int insetBottom);
    private static native void nativeSurfaceDestroyed(long shell, long windowId);
    private static native void nativeInsetsChanged(long shell, float density, int insetLeft, int insetTop, int insetRight, int insetBottom);
    private static native void nativeLifecycle(long shell, int kind, long bootTimeNs);
    private static native void nativeWindowFocus(long shell, boolean focused, long bootTimeNs);
    private static native void nativeMotionEvent(long shell, MotionEvent motionEvent);
    private static native void nativeKeyEvent(long shell, KeyEvent keyEvent);
    private static native void nativeTrimMemory(long shell, int level);
    private static native String nativeStartupError(long shell);
}

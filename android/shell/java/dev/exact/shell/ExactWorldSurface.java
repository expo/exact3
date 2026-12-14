package dev.exact.shell;

import android.app.Activity;
import android.content.res.AssetManager;
import android.graphics.Insets;
import android.hardware.input.InputManager;
import android.os.Build;
import android.os.SystemClock;
import android.util.Log;
import android.view.HapticFeedbackConstants;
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
 * Embedded Vulkan SurfaceView host for a Contract HUD Activity (LLP 1221.000 D4.3,
 * LLP 1225.004 D1/D4). Meets libexact_surface.so strictly across JNI and serializes
 * native handle access against teardown.
 */
public final class ExactWorldSurface implements SurfaceHolder.Callback, InputManager.InputDeviceListener {
    public static final int POST_ACCEPTED = 0;
    public static final int POST_FULL = 1;
    public static final int POST_OVERSIZED = 2;
    public static final int POST_CLOSED = 3;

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
    private static native int nativePostMessage(long handle, String text);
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
    private static native boolean nativeGenericMotion(long handle, MotionEvent event);
    private static native void nativePadRemoved(long handle, int deviceId);
    private static native int nativeTakeHaptics(
            long handle, byte[] kinds, float[] intensities, float[] sharpnesses);

    private static final int MAX_PENDING_HAPTICS = 32;
    private static final byte HAPTIC_IMPACT_LIGHT = 0;
    private static final byte HAPTIC_IMPACT_MEDIUM = 1;
    private static final byte HAPTIC_IMPACT_HEAVY = 2;
    private static final byte HAPTIC_SELECTION = 3;
    private static final byte HAPTIC_NOTIFY_SUCCESS = 4;
    private static final byte HAPTIC_NOTIFY_WARNING = 5;
    private static final byte HAPTIC_NOTIFY_ERROR = 6;

    private final Activity activity;
    private final Listener listener;
    private final InputManager inputs;
    private final Object handleLock = new Object();
    private final Map<SurfaceHolder, Long> holders = new IdentityHashMap<>();
    private long nextHolder = 0;
    private long handle = 0;
    private volatile boolean ready = false;
    private volatile boolean destroyed = false;
    private boolean terminalFailureReported = false;
    private volatile long lastSurfaceDestroyMs = -1;
    private SurfaceView view;
    private final byte[] hapticKinds = new byte[MAX_PENDING_HAPTICS];
    private final float[] hapticIntensities = new float[MAX_PENDING_HAPTICS];
    private final float[] hapticSharpnesses = new float[MAX_PENDING_HAPTICS];
    private final Object glyphsLock = new Object();
    private volatile ExactWorldGlyphs glyphs;

    public ExactWorldSurface(Activity activity, String game, Listener listener) {
        this.activity = activity;
        this.listener = listener;
        inputs = activity.getSystemService(InputManager.class);
        ensureLibrary();
        synchronized (handleLock) {
            this.handle = nativeOpen(
                    this, game, activity.getAssets(), activity.getFilesDir().getAbsolutePath());
            if (handle != 0) inputs.registerInputDeviceListener(this, null);
        }
    }

    public SurfaceView attachTo(FrameLayout parent) {
        view = new SurfaceView(activity);
        view.getHolder().addCallback(this);
        view.setOnTouchListener((surface, event) -> {
            if (destroyed || activity.isDestroyed() || activity.isFinishing()) {
                return false;
            }
            synchronized (handleLock) {
                return !destroyed && ready && handle != 0 && nativeTouch(handle, event);
            }
        });
        if (Build.VERSION.SDK_INT >= 30) {
            view.setOnApplyWindowInsetsListener((surface, insets) -> {
                synchronized (handleLock) {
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

    public int postMessage(String text) {
        if (text == null) {
            return POST_OVERSIZED;
        }
        synchronized (handleLock) {
            if (handle == 0) {
                return POST_CLOSED;
            }
            return nativePostMessage(handle, text);
        }
    }

    public long getLastSurfaceDestroyMs() {
        return lastSurfaceDestroyMs;
    }

    private void onNativeStatus(String failure) {
        activity.getMainExecutor().execute(() -> {
            if (failure == null) {
                if (destroyed || activity.isDestroyed() || activity.isFinishing()) return;
                synchronized (handleLock) {
                    if (destroyed || handle == 0) return;
                    ready = true;
                }
                listener.onReady();
            } else {
                ready = false;
                if (terminalFailureReported) return;
                terminalFailureReported = true;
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

    private void onNativeHapticsAvailable() {
        activity.getMainExecutor().execute(this::drainHaptics);
    }

    private ExactWorldGlyphs ensureGlyphs() {
        ExactWorldGlyphs g = glyphs;
        if (g == null) {
            synchronized (glyphsLock) {
                g = glyphs;
                if (g == null) {
                    g = new ExactWorldGlyphs();
                    glyphs = g;
                }
            }
        }
        return g;
    }

    private byte[] onNativeShapeLine(String text, float sizePx, boolean bold) {
        return ensureGlyphs().shapeLine(text, sizePx, bold);
    }

    private byte[] onNativeRasterizeGlyph(int faceIndex, int gid, float sizePx) {
        return ensureGlyphs().rasterizeGlyph(faceIndex, gid, sizePx);
    }

    private void drainHaptics() {
        if (destroyed || activity.isDestroyed() || activity.isFinishing()) return;
        int count;
        synchronized (handleLock) {
            if (destroyed || handle == 0 || !ready) return;
            count = nativeTakeHaptics(handle, hapticKinds, hapticIntensities, hapticSharpnesses);
        }
        if (count <= 0 || destroyed || activity.isDestroyed() || activity.isFinishing()) return;
        SurfaceView target = view;
        for (int i = 0; i < count; i++) {
            dispatchHaptic(target, hapticKinds[i], hapticIntensities[i]);
        }
    }

    private void dispatchHaptic(SurfaceView target, byte kind, float intensity) {
        if (target != null) {
            int constant;
            switch (kind) {
                case HAPTIC_SELECTION:
                    constant = HapticFeedbackConstants.CLOCK_TICK;
                    break;
                case HAPTIC_IMPACT_HEAVY:
                    constant = HapticFeedbackConstants.LONG_PRESS;
                    break;
                case HAPTIC_NOTIFY_SUCCESS:
                    constant = Build.VERSION.SDK_INT >= 30
                            ? HapticFeedbackConstants.CONFIRM
                            : HapticFeedbackConstants.VIRTUAL_KEY;
                    break;
                case HAPTIC_NOTIFY_WARNING:
                case HAPTIC_NOTIFY_ERROR:
                    constant = Build.VERSION.SDK_INT >= 30
                            ? HapticFeedbackConstants.REJECT
                            : HapticFeedbackConstants.LONG_PRESS;
                    break;
                case HAPTIC_IMPACT_MEDIUM:
                case HAPTIC_IMPACT_LIGHT:
                default:
                    constant = HapticFeedbackConstants.KEYBOARD_TAP;
                    break;
            }
            target.performHapticFeedback(constant);
        }
    }

    private float density() {
        return activity.getResources().getDisplayMetrics().density;
    }

    @Override public void surfaceCreated(SurfaceHolder holder) {
        synchronized (handleLock) {
            if (handle == 0 || holders.containsKey(holder)) return;
            long token = ++nextHolder;
            holders.put(holder, token);
            nativeSurfaceCreated(handle, token, holder.getSurface());
        }
    }

    @Override public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        synchronized (handleLock) {
            Long token = holders.get(holder);
            try {
                if (handle != 0 && token != null) {
                    nativeSurfaceChanged(handle, token, format, width, height, density());
                }
            } catch (IllegalStateException refused) {
                Log.w("ExactWorldSurface", refused.getMessage());
            }
        }
    }

    @Override public void surfaceDestroyed(SurfaceHolder holder) {
        synchronized (handleLock) {
            Long token = holders.remove(holder);
            if (handle != 0 && token != null) {
                long startNs = SystemClock.elapsedRealtimeNanos();
                handle = nativeSurfaceDestroyed(handle, token);
                long elapsedMs = (SystemClock.elapsedRealtimeNanos() - startNs) / 1_000_000L;
                lastSurfaceDestroyMs = elapsedMs;
                Log.i("ExactWorldSurface", "surfaceDestroyed pause_ms=" + elapsedMs);
            }
        }
    }

    public void onStart() {
        synchronized (handleLock) {
            if (handle != 0) nativeStart(handle);
        }
    }

    public void onStop() {
        synchronized (handleLock) {
            if (handle != 0) nativeStop(handle);
        }
    }

    public void onPause() {
        synchronized (handleLock) {
            if (handle != 0) nativePause(handle);
        }
    }

    public void onResume() {
        synchronized (handleLock) {
            if (handle != 0) nativeResume(handle);
        }
    }

    public void onDestroy() {
        destroyed = true;
        ready = false;
        inputs.unregisterInputDeviceListener(this);
        if (view != null) {
            view.setOnApplyWindowInsetsListener(null);
            view.setOnTouchListener(null);
        }
        synchronized (handleLock) {
            ready = false;
            if (handle != 0) handle = nativeDestroy(handle);
        }
    }

    public void onWindowFocusChanged(boolean focused) {
        synchronized (handleLock) {
            if (handle != 0) nativeWindowFocus(handle, focused);
        }
    }

    public void onTrimMemory(int level) {
        synchronized (handleLock) {
            if (handle != 0) nativeTrimMemory(handle, level);
        }
    }

    // The session joins a controller on its first accepted sample.
    @Override public void onInputDeviceAdded(int deviceId) {}
    @Override public void onInputDeviceChanged(int deviceId) {}

    @Override public void onInputDeviceRemoved(int deviceId) {
        synchronized (handleLock) {
            if (!destroyed && ready && handle != 0) nativePadRemoved(handle, deviceId);
        }
    }

    public boolean dispatchKeyEvent(KeyEvent event) {
        if (destroyed || activity.isDestroyed() || activity.isFinishing()) {
            return false;
        }
        synchronized (handleLock) {
            return !destroyed && ready && handle != 0 && nativeKey(handle, event);
        }
    }

    public boolean dispatchGenericMotionEvent(MotionEvent event) {
        if (destroyed || activity.isDestroyed() || activity.isFinishing()) {
            return false;
        }
        synchronized (handleLock) {
            return !destroyed && ready && handle != 0 && nativeGenericMotion(handle, event);
        }
    }
}

package android.app;

import android.content.Intent;
import android.content.res.AssetManager;
import android.content.res.Configuration;
import android.content.res.Resources;
import android.hardware.input.InputManager;
import android.os.Bundle;
import android.view.KeyEvent;
import android.view.SurfaceView;
import android.view.Window;
import java.io.File;
import java.util.concurrent.ConcurrentLinkedQueue;
import java.util.concurrent.Executor;

public class Activity {
    private final Thread main = Thread.currentThread();
    private final ConcurrentLinkedQueue<Runnable> callbacks = new ConcurrentLinkedQueue<>();
    private final InputManager inputs = new InputManager();
    public <T> T getSystemService(Class<T> type) { return type.cast(inputs); }
    private final Intent intent = new Intent();
    private final Window window = new Window();
    private boolean destroyed;
    public int finishCalls;
    public AlertDialog shownDialog;
    public SurfaceView contentView;

    protected void onCreate(Bundle saved) {}
    protected void onStart() {}
    protected void onStop() {}
    protected void onResume() {}
    protected void onPause() {}
    protected void onDestroy() { destroyed = true; }
    public void onWindowFocusChanged(boolean focused) {}
    public void onTrimMemory(int level) {}
    public void onConfigurationChanged(Configuration configuration) {}
    public boolean dispatchKeyEvent(KeyEvent event) { return false; }

    public boolean isDestroyed() { return destroyed; }
    public boolean isFinishing() { return finishCalls != 0; }
    public void finish() { finishCalls++; }
    public Intent getIntent() { return intent; }
    public AssetManager getAssets() { return new AssetManager(); }
    public File getFilesDir() { return new File("."); }
    public Resources getResources() { return new Resources(); }
    public Window getWindow() { return window; }
    public void setContentView(SurfaceView view) { contentView = view; }
    public Executor getMainExecutor() { return callbacks::add; }

    void requireMainThread() {
        if (Thread.currentThread() != main) throw new AssertionError("UI call off the main thread");
    }

    public void runMainCallbacks() {
        requireMainThread();
        Runnable task;
        while ((task = callbacks.poll()) != null) task.run();
    }
}

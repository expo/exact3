package dev.exact.shell;

import android.app.Activity;
import android.hardware.input.InputManager;

public final class WorldInputTest {
    private static native String calls();

    public static void main(String[] args) {
        Activity activity = new Activity();
        InputManager inputs = activity.getSystemService(InputManager.class);
        ExactWorldSurface world = new ExactWorldSurface(activity, "game", new ExactWorldSurface.Listener() {
            public void onReady() {}
            public void onFailure(String message) { throw new AssertionError(message); }
            public void onRecord(String json) {}
        });
        if (inputs.listener != null) inputs.listener.onInputDeviceRemoved(5);
        activity.runMainCallbacks();
        InputManager.InputDeviceListener listener = inputs.listener;
        if (listener == null) throw new AssertionError("world missed controller removal");
        listener.onInputDeviceAdded(7);
        listener.onInputDeviceChanged(7);
        listener.onInputDeviceRemoved(7);
        world.onDestroy();
        if (inputs.listener != null) throw new AssertionError("world leaked its listener");
        // A callback already queued when the native holder retained the handle.
        listener.onInputDeviceRemoved(8);
        if (!calls().equals("remove:7;destroy:42;")) throw new AssertionError(calls());
    }
}

// This fixture never requests OS text.
final class ExactWorldGlyphs {
    byte[] shapeLine(String text, float size, boolean bold) { throw new AssertionError(); }
    byte[] rasterizeGlyph(int face, int glyph, float size) { throw new AssertionError(); }
}

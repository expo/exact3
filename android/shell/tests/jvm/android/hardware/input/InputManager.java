package android.hardware.input;

public final class InputManager {
    public interface InputDeviceListener {
        void onInputDeviceAdded(int deviceId);
        void onInputDeviceChanged(int deviceId);
        void onInputDeviceRemoved(int deviceId);
    }

    public InputDeviceListener listener;

    public void registerInputDeviceListener(InputDeviceListener value, Object handler) {
        if (listener != null) throw new AssertionError("duplicate registration");
        listener = value;
    }

    public void unregisterInputDeviceListener(InputDeviceListener value) {
        if (listener != value) throw new AssertionError("wrong listener");
        listener = null;
    }
}

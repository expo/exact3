package dev.exact.modules.haptics;

import android.content.Context;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.os.VibratorManager;
import dev.exact.modules.ExactModules;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Real Android VibratorManager / VibrationEffect adapter for {@code @exact/haptics}
 * (LLP 1210.005 D2/D3/D4, P12, P14).
 */
public final class HapticsModule implements ExactModules.ExactModuleAdapter {
    public static final String PACKAGE_ID = "@exact/haptics";
    public static final String SLICE_NAME = "waveforms";
    public static final String LINK_SYMBOL = "exact_pkg_haptics_waveforms";

    private final AtomicBoolean destroyed = new AtomicBoolean(false);
    private volatile Vibrator lastVibrator = null;

    @Override
    public String packageId() {
        return PACKAGE_ID;
    }

    @Override
    public String sliceName() {
        return SLICE_NAME;
    }

    @Override
    public String linkSymbol() {
        return LINK_SYMBOL;
    }

    @Override
    public void invoke(
            ExactModules.CallContext context,
            String operation,
            String argsJson,
            ExactModules.SessionRegistry registry,
            ExactModules.HostActivityBridge host,
            ExactModules.CompletionCallback callback) {
        if (destroyed.get()) {
            callback.onError(ExactModules.ModuleCallException.CANCELLED, "haptics destroyed");
            return;
        }
        if (!"playPattern".equals(operation)) {
            callback.onError(
                    ExactModules.ModuleCallException.INVALID_ARGUMENT,
                    "unknown haptics operation: " + operation);
            return;
        }
        if (!context.foreground) {
            callback.onError("ForegroundRequired", "haptics require a foreground session");
            return;
        }

        Context appContext = host.getApplicationContext();
        VibratorManager manager = appContext.getSystemService(VibratorManager.class);
        if (manager == null) {
            callback.onError(
                    ExactModules.ModuleCallException.DECLARED_REFUSAL,
                    "VibratorManager service unavailable");
            return;
        }
        Vibrator vibrator = manager.getDefaultVibrator();
        if (vibrator == null || !vibrator.hasVibrator()) {
            callback.onError(
                    ExactModules.ModuleCallException.DECLARED_REFUSAL,
                    "device has no haptic actuator");
            return;
        }
        lastVibrator = vibrator;

        long[] timings = new long[] {0L, 18L};
        int[] amplitudes = new int[] {0, 204};
        VibrationEffect effect =
                vibrator.hasAmplitudeControl()
                        ? VibrationEffect.createWaveform(timings, amplitudes, -1)
                        : VibrationEffect.createOneShot(18L, VibrationEffect.DEFAULT_AMPLITUDE);
        vibrator.vibrate(effect);
        callback.onSuccess("null");
    }

    @Override
    public void cancel(long requestId) {
        Vibrator v = lastVibrator;
        if (v != null) {
            v.cancel();
        }
    }

    @Override
    public void destroy(long sessionId) {
        destroyed.set(true);
        Vibrator v = lastVibrator;
        lastVibrator = null;
        if (v != null) {
            v.cancel();
        }
    }
}

package dev.exact.modules.device;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.BatteryManager;
import android.os.Build;
import android.os.PowerManager;
import dev.exact.modules.ExactModules;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Real Android device, battery, and ConnectivityManager adapter for {@code @exact/device}
 * (LLP 1210.005 D2/D3/D4, P12, P14).
 */
public final class DeviceModule implements ExactModules.ExactModuleAdapter {
    public static final String PACKAGE_ID = "@exact/device";
    public static final String SLICE_NAME = "core";
    public static final String LINK_SYMBOL = "exact_device_core";

    private final AtomicBoolean destroyed = new AtomicBoolean(false);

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

    private static String primaryArch() {
        String[] abis = Build.SUPPORTED_ABIS;
        if (abis != null && abis.length > 0 && abis[0] != null) {
            if (abis[0].contains("arm64")) {
                return "arm64";
            }
            if (abis[0].contains("x86_64")) {
                return "x86_64";
            }
            return abis[0];
        }
        return "arm64";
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
            callback.onError(ExactModules.ModuleCallException.CANCELLED, "device adapter destroyed");
            return;
        }
        Context appContext = host.getApplicationContext();
        if ("getInfo".equals(operation)) {
            int cpus = Math.max(1, Runtime.getRuntime().availableProcessors());
            String payload =
                    "{\"os\":\"android\",\"arch\":"
                            + ExactModules.jsonEscape(primaryArch())
                            + ",\"logicalCpus\":"
                            + cpus
                            + "}";
            callback.onSuccess(payload);
            return;
        }
        if ("getNetwork".equals(operation)) {
            ConnectivityManager cm = appContext.getSystemService(ConnectivityManager.class);
            String connection = "none";
            boolean reachable = false;
            boolean saveData = false;
            if (cm != null) {
                try {
                    Network active = cm.getActiveNetwork();
                    NetworkCapabilities caps = active != null ? cm.getNetworkCapabilities(active) : null;
                    if (caps != null) {
                        reachable = caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED);
                        if (caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) {
                            connection = "wifi";
                        } else if (caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) {
                            connection = "cellular";
                        } else if (caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)) {
                            connection = "ethernet";
                        } else {
                            connection = "unknown";
                        }
                        saveData =
                                cm.isActiveNetworkMetered()
                                        || cm.getRestrictBackgroundStatus()
                                                == ConnectivityManager.RESTRICT_BACKGROUND_STATUS_ENABLED;
                    }
                } catch (SecurityException ignored) {
                    connection = "unknown";
                }
            }
            String payload =
                    "{\"connection\":"
                            + ExactModules.jsonEscape(connection)
                            + ",\"isInternetReachable\":"
                            + reachable
                            + ",\"saveData\":"
                            + saveData
                            + "}";
            callback.onSuccess(payload);
            return;
        }
        if ("getBattery".equals(operation)) {
            BatteryManager bm = appContext.getSystemService(BatteryManager.class);
            PowerManager pm = appContext.getSystemService(PowerManager.class);
            double level = 1.0;
            boolean charging = false;
            if (bm != null) {
                int pct = bm.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY);
                if (pct >= 0 && pct <= 100) {
                    level = pct / 100.0;
                }
                int status = bm.getIntProperty(BatteryManager.BATTERY_PROPERTY_STATUS);
                charging =
                        status == BatteryManager.BATTERY_STATUS_CHARGING
                                || status == BatteryManager.BATTERY_STATUS_FULL;
            }
            boolean lowPower = pm != null && pm.isPowerSaveMode();
            String payload =
                    "{\"level\":"
                            + level
                            + ",\"charging\":"
                            + charging
                            + ",\"lowPowerMode\":"
                            + lowPower
                            + "}";
            callback.onSuccess(payload);
            return;
        }
        callback.onError(
                ExactModules.ModuleCallException.INVALID_ARGUMENT,
                "unknown device operation: " + operation);
    }

    @Override
    public void cancel(long requestId) {}

    @Override
    public void destroy(long sessionId) {
        destroyed.set(true);
    }
}

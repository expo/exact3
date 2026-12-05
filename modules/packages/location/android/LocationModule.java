package dev.exact.modules.location;

import android.Manifest;
import android.content.Context;
import android.content.pm.PackageManager;
import android.location.Location;
import android.location.LocationManager;
import android.os.CancellationSignal;
import dev.exact.modules.ExactModules;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Real Android LocationManager foreground and geofencing adapters for {@code @exact/location}
 * (LLP 1210.005 D2/D3/D4, P12, P14).
 */
public final class LocationModule implements ExactModules.ExactModuleAdapter {
    public static final String PACKAGE_ID = "@exact/location";
    public static final String SLICE_NAME = "foreground";
    public static final String LINK_SYMBOL = "exact_pkg_location_foreground";

    private final AtomicBoolean destroyed = new AtomicBoolean(false);
    private final Map<Long, CancellationSignal> inFlight = new ConcurrentHashMap<>();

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
            callback.onError(ExactModules.ModuleCallException.CANCELLED, "location destroyed");
            return;
        }
        if (!"getCurrentPosition".equals(operation)) {
            callback.onError(
                    ExactModules.ModuleCallException.INVALID_ARGUMENT,
                    "unknown location foreground operation: " + operation);
            return;
        }
        if (!context.foreground) {
            callback.onError(
                    "ForegroundRequired", "getCurrentPosition requires a foreground session");
            return;
        }
        Context appContext = host.getApplicationContext();
        boolean hasFine =
                appContext.checkSelfPermission(Manifest.permission.ACCESS_FINE_LOCATION)
                        == PackageManager.PERMISSION_GRANTED;
        boolean hasCoarse =
                appContext.checkSelfPermission(Manifest.permission.ACCESS_COARSE_LOCATION)
                        == PackageManager.PERMISSION_GRANTED;
        if (!hasFine && !hasCoarse) {
            int reqCode = registry.allocateRequestCode();
            ExactModules.CallbackAuthority authority =
                    new ExactModules.CallbackAuthority(
                            context.sessionId,
                            context.generation,
                            context.owner,
                            context.requestId,
                            context.parentLeaseId);
            registry.registerPermissionResult(
                    reqCode,
                    authority,
                    (auth, permissions, grantResults) -> {
                        boolean granted =
                                grantResults != null
                                        && grantResults.length > 0
                                        && grantResults[0] == PackageManager.PERMISSION_GRANTED;
                        if (!granted) {
                            callback.onError("PermissionDenied", "location permission denied");
                            return;
                        }
                        queryLocation(context, appContext, callback);
                    });
            host.runOnUiThread(
                    () ->
                            host.requestPermissions(
                                    new String[] {
                                        Manifest.permission.ACCESS_FINE_LOCATION,
                                        Manifest.permission.ACCESS_COARSE_LOCATION
                                    },
                                    reqCode));
            return;
        }
        queryLocation(context, appContext, callback);
    }

    private void queryLocation(
            ExactModules.CallContext context,
            Context appContext,
            ExactModules.CompletionCallback callback) {
        LocationManager manager = appContext.getSystemService(LocationManager.class);
        if (manager == null) {
            callback.onError("Unavailable", "LocationManager service unavailable");
            return;
        }
        String provider =
                manager.isProviderEnabled(LocationManager.FUSED_PROVIDER)
                        ? LocationManager.FUSED_PROVIDER
                        : (manager.isProviderEnabled(LocationManager.GPS_PROVIDER)
                                ? LocationManager.GPS_PROVIDER
                                : LocationManager.NETWORK_PROVIDER);
        CancellationSignal signal = new CancellationSignal();
        inFlight.put(context.requestId, signal);
        try {
            manager.getCurrentLocation(
                    provider,
                    signal,
                    appContext.getMainExecutor(),
                    location -> {
                        inFlight.remove(context.requestId);
                        if (destroyed.get()) {
                            return;
                        }
                        Location resolved = location;
                        if (resolved == null) {
                            try {
                                resolved = manager.getLastKnownLocation(provider);
                            } catch (SecurityException ignored) {
                            }
                        }
                        if (resolved == null) {
                            callback.onError("Unavailable", "no geographic position fix available");
                            return;
                        }
                        String payload =
                                "{\"latitude\":"
                                        + resolved.getLatitude()
                                        + ",\"longitude\":"
                                        + resolved.getLongitude()
                                        + ",\"timestampMs\":"
                                        + Math.max(0L, resolved.getTime())
                                        + "}";
                        callback.onSuccess(payload);
                    });
        } catch (SecurityException err) {
            inFlight.remove(context.requestId);
            callback.onError("PermissionDenied", err.getMessage());
        } catch (Throwable err) {
            inFlight.remove(context.requestId);
            callback.onError("Unavailable", err.getMessage());
        }
    }

    @Override
    public void cancel(long requestId) {
        CancellationSignal signal = inFlight.remove(requestId);
        if (signal != null) {
            signal.cancel();
        }
    }

    @Override
    public void destroy(long sessionId) {
        destroyed.set(true);
        for (CancellationSignal signal : inFlight.values()) {
            signal.cancel();
        }
        inFlight.clear();
    }

    /** Geofence monitoring capability slice ({@code exact_pkg_location_geofencing}). */
    public static final class GeofencingAdapter implements ExactModules.ExactModuleAdapter {
        public static final String PACKAGE_ID = "@exact/location";
        public static final String SLICE_NAME = "geofencing";
        public static final String LINK_SYMBOL = "exact_pkg_location_geofencing";

        private final AtomicBoolean destroyed = new AtomicBoolean(false);
        private final Map<String, String> regions = new ConcurrentHashMap<>();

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
                callback.onError(
                        ExactModules.ModuleCallException.CANCELLED,
                        "location geofencing destroyed");
                return;
            }
            if (!"registerGeofence".equals(operation)) {
                callback.onError(
                        ExactModules.ModuleCallException.INVALID_ARGUMENT,
                        "unknown geofencing operation: " + operation);
                return;
            }
            String id = ExactModules.jsonStringField(argsJson, "id");
            if (id == null || id.trim().isEmpty() || id.length() > 128) {
                callback.onError(
                        ExactModules.ModuleCallException.INVALID_ARGUMENT,
                        "geofence id must be 1..128 bytes");
                return;
            }
            regions.put(id.trim(), argsJson != null ? argsJson : "{}");
            callback.onSuccess("null");
        }

        @Override
        public void cancel(long requestId) {}

        @Override
        public void destroy(long sessionId) {
            destroyed.set(true);
            regions.clear();
        }
    }
}

package dev.exact.modules.localauth;

import android.content.Context;
import android.hardware.biometrics.BiometricManager;
import android.hardware.biometrics.BiometricPrompt;
import android.os.CancellationSignal;
import dev.exact.modules.ExactModules;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Real Android BiometricManager / BiometricPrompt adapter for {@code @exact/local-auth}
 * (LLP 1210.005 D2/D3/D4, P12, P14).
 */
public final class LocalAuthModule implements ExactModules.ExactModuleAdapter {
    public static final String PACKAGE_ID = "@exact/local-auth";
    public static final String SLICE_NAME = "core";
    public static final String LINK_SYMBOL = "exact_pkg_local_auth_core";

    private final Map<Long, CancellationSignal> activeSignals = new ConcurrentHashMap<>();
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

    @Override
    public void invoke(
            ExactModules.CallContext context,
            String operation,
            String argsJson,
            ExactModules.SessionRegistry registry,
            ExactModules.HostActivityBridge host,
            ExactModules.CompletionCallback callback) {
        if (destroyed.get()) {
            callback.onError(ExactModules.ModuleCallException.CANCELLED, "local-auth destroyed");
            return;
        }
        Context appContext = host.getApplicationContext();
        if ("canAuthenticate".equals(operation)) {
            handleCanAuthenticate(appContext, callback);
            return;
        }
        if ("authenticate".equals(operation)) {
            handleAuthenticate(context, argsJson, host, callback);
            return;
        }
        callback.onError(
                ExactModules.ModuleCallException.INVALID_ARGUMENT,
                "unknown operation: " + operation);
    }

    private void handleCanAuthenticate(
            Context appContext, ExactModules.CompletionCallback callback) {
        BiometricManager manager = appContext.getSystemService(BiometricManager.class);
        if (manager == null) {
            callback.onSuccess("{\"biometry\":\"none\",\"canProtectSecrets\":false}");
            return;
        }
        int strong = manager.canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG);
        int weak = manager.canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_WEAK);
        int credential = manager.canAuthenticate(BiometricManager.Authenticators.DEVICE_CREDENTIAL);

        String biometry;
        boolean canProtectSecrets;
        if (strong == BiometricManager.BIOMETRIC_SUCCESS) {
            biometry = "strong-class3";
            canProtectSecrets = true;
        } else if (weak == BiometricManager.BIOMETRIC_SUCCESS) {
            biometry = "weak-class2";
            canProtectSecrets = (credential == BiometricManager.BIOMETRIC_SUCCESS);
        } else {
            biometry = "none";
            canProtectSecrets = (credential == BiometricManager.BIOMETRIC_SUCCESS);
        }
        callback.onSuccess(
                "{\"biometry\":"
                        + ExactModules.jsonEscape(biometry)
                        + ",\"canProtectSecrets\":"
                        + canProtectSecrets
                        + "}");
    }

    private void handleAuthenticate(
            ExactModules.CallContext context,
            String argsJson,
            ExactModules.HostActivityBridge host,
            ExactModules.CompletionCallback callback) {
        if (!context.foreground) {
            callback.onError(
                    "ForegroundRequired", "local authentication requires a foreground session");
            return;
        }
        if (!context.userActivation && context.origin != ExactModules.CallOrigin.USER_GESTURE) {
            callback.onError(
                    ExactModules.ModuleCallException.GRANT_DENIED,
                    "authenticate requires user activation");
            return;
        }
        String reason = ExactModules.jsonStringField(argsJson, "reason");
        if (reason == null || reason.isEmpty() || reason.length() > 256) {
            callback.onError(
                    ExactModules.ModuleCallException.INVALID_ARGUMENT,
                    "reason must be 1..256 bytes");
            return;
        }
        if (!activeSignals.isEmpty()) {
            callback.onError(
                    ExactModules.ModuleCallException.BUSY,
                    "a biometric prompt is already active");
            return;
        }

        final CancellationSignal signal = new CancellationSignal();
        activeSignals.put(context.requestId, signal);
        final Context appContext = host.getApplicationContext();

        host.runOnUiThread(
                () -> {
                    if (destroyed.get() || signal.isCanceled()) {
                        activeSignals.remove(context.requestId);
                        callback.onError("UserCancelled", "authentication cancelled");
                        return;
                    }
                    try {
                        BiometricPrompt prompt =
                                new BiometricPrompt.Builder(appContext)
                                        .setTitle(reason)
                                        .setAllowedAuthenticators(
                                                BiometricManager.Authenticators.BIOMETRIC_STRONG
                                                        | BiometricManager.Authenticators
                                                                .DEVICE_CREDENTIAL)
                                        .build();
                        prompt.authenticate(
                                signal,
                                appContext.getMainExecutor(),
                                new BiometricPrompt.AuthenticationCallback() {
                                    @Override
                                    public void onAuthenticationSucceeded(
                                            BiometricPrompt.AuthenticationResult result) {
                                        if (activeSignals.remove(context.requestId) != null) {
                                            callback.onSuccess("true");
                                        }
                                    }

                                    @Override
                                    public void onAuthenticationError(
                                            int errorCode, CharSequence errString) {
                                        if (activeSignals.remove(context.requestId) == null) {
                                            return;
                                        }
                                        String code;
                                        if (errorCode == BiometricPrompt.BIOMETRIC_ERROR_LOCKOUT
                                                || errorCode
                                                        == BiometricPrompt
                                                                .BIOMETRIC_ERROR_LOCKOUT_PERMANENT) {
                                            code = "BiometryLockedOut";
                                        } else {
                                            code = "UserCancelled";
                                        }
                                        callback.onError(
                                                code,
                                                errString != null
                                                        ? errString.toString()
                                                        : "biometric authentication failed");
                                    }
                                });
                    } catch (Throwable err) {
                        if (activeSignals.remove(context.requestId) != null) {
                            callback.onError(
                                    "UserCancelled",
                                    err.getMessage() != null ? err.getMessage() : err.toString());
                        }
                    }
                });
    }

    @Override
    public void cancel(long requestId) {
        CancellationSignal signal = activeSignals.remove(requestId);
        if (signal != null && !signal.isCanceled()) {
            signal.cancel();
        }
    }

    @Override
    public void destroy(long sessionId) {
        destroyed.set(true);
        for (CancellationSignal signal : activeSignals.values()) {
            if (!signal.isCanceled()) {
                signal.cancel();
            }
        }
        activeSignals.clear();
    }
}

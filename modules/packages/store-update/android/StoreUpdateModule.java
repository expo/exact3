package dev.exact.modules.storeupdate;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.pm.InstallSourceInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.net.Uri;
import dev.exact.modules.ExactModules;

/**
 * Real Android Play Store install-source environment detection and update launch adapter for
 * {@code @exact/store-update} (LLP 1210.005 D2/D3/D4, P12, P14).
 */
public final class StoreUpdateModule implements ExactModules.ExactModuleAdapter {
    public static final String PACKAGE_ID = "@exact/store-update";
    public static final String SLICE_NAME = "store-update";
    public static final String LINK_SYMBOL = "exact_pkg_store_update_core";

    private static final String PLAY_STORE_PACKAGE = "com.android.vending";

    private final Object lock = new Object();
    private boolean destroyed = false;
    private Long activeRequestId = null;
    private ExactModules.CompletionCallback activeCallback = null;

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
        synchronized (lock) {
            if (destroyed) {
                callback.onError(
                        ExactModules.ModuleCallException.CANCELLED, "store-update destroyed");
                return;
            }
        }
        Context appContext = host.getApplicationContext();
        PackageManager pm = appContext.getPackageManager();
        String pkgName = appContext.getPackageName();

        if ("environment".equals(operation)) {
            String env = "sandbox";
            try {
                InstallSourceInfo info = pm.getInstallSourceInfo(pkgName);
                String installer = info != null ? info.getInstallingPackageName() : null;
                if (PLAY_STORE_PACKAGE.equals(installer)) {
                    env = "production";
                }
            } catch (Throwable ignored) {
            }
            callback.onSuccess(ExactModules.jsonEscape(env));
            return;
        }
        if ("checkUpdate".equals(operation)) {
            long versionCode = 0L;
            try {
                PackageInfo pkgInfo = pm.getPackageInfo(pkgName, 0);
                versionCode = pkgInfo.getLongVersionCode();
            } catch (Throwable ignored) {
            }
            callback.onSuccess(ExactModules.jsonEscape("up-to-date:" + versionCode));
            return;
        }
        if ("startUpdate".equals(operation)) {
            final int requestCode;
            synchronized (lock) {
                if (activeRequestId != null) {
                    callback.onError(
                            ExactModules.ModuleCallException.BUSY,
                            "store update flow already active");
                    return;
                }
                activeRequestId = context.requestId;
                activeCallback = callback;
                requestCode = registry.allocateRequestCode();
            }
            ExactModules.CallbackAuthority authority =
                    new ExactModules.CallbackAuthority(
                            context.sessionId,
                            context.generation,
                            context.owner,
                            context.requestId,
                            context.parentLeaseId);
            registry.registerActivityResult(
                    requestCode,
                    authority,
                    (auth, resultCode, data) -> {
                        ExactModules.CompletionCallback cb = takeActive(auth.requestId);
                        if (cb == null) {
                            return;
                        }
                        if (resultCode == Activity.RESULT_OK) {
                            cb.onSuccess("\"updated\"");
                        } else {
                            cb.onSuccess("\"dismissed\"");
                        }
                    });

            Intent intent = new Intent(Intent.ACTION_VIEW, Uri.parse("market://details?id=" + pkgName));
            intent.setPackage(PLAY_STORE_PACKAGE);
            host.runOnUiThread(
                    () -> {
                        try {
                            host.startActivityForResult(intent, requestCode);
                        } catch (Throwable err) {
                            ExactModules.CompletionCallback failed = takeActive(context.requestId);
                            if (failed != null) {
                                failed.onError(
                                        "StoreUnavailable",
                                        "unable to launch Play Store update: " + err.getMessage());
                            }
                        }
                    });
            return;
        }
        callback.onError(
                ExactModules.ModuleCallException.INVALID_ARGUMENT,
                "unknown store-update operation: " + operation);
    }

    private ExactModules.CompletionCallback takeActive(long requestId) {
        synchronized (lock) {
            if (activeRequestId != null && activeRequestId == requestId) {
                ExactModules.CompletionCallback cb = activeCallback;
                activeRequestId = null;
                activeCallback = null;
                return cb;
            }
            return null;
        }
    }

    @Override
    public void cancel(long requestId) {
        ExactModules.CompletionCallback cb = takeActive(requestId);
        if (cb != null) {
            cb.onError("Cancelled", "store update cancelled");
        }
    }

    @Override
    public void destroy(long sessionId) {
        ExactModules.CompletionCallback cb;
        synchronized (lock) {
            destroyed = true;
            cb = activeCallback;
            activeRequestId = null;
            activeCallback = null;
        }
        if (cb != null) {
            cb.onError("Cancelled", "store-update destroyed");
        }
    }
}

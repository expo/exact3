package dev.exact.modules.inappbrowser;

import android.content.Intent;
import android.graphics.Color;
import android.net.Uri;
import android.os.Bundle;
import dev.exact.modules.ExactModules;

/**
 * Real Android Custom Tabs / system-browser Intent adapter for {@code @exact/in-app-browser}
 * (LLP 1210.005 D2/D3/D4, P12, P14).
 */
public final class InAppBrowserModule implements ExactModules.ExactModuleAdapter {
    public static final String PACKAGE_ID = "@exact/in-app-browser";
    public static final String SLICE_NAME = "core";
    public static final String LINK_SYMBOL = "exact_pkg_in_app_browser_core";

    private static final String EXTRA_CUSTOM_TABS_SESSION =
            "android.support.customtabs.extra.SESSION";
    private static final String EXTRA_TOOLBAR_COLOR =
            "android.support.customtabs.extra.TOOLBAR_COLOR";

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

    public static boolean isSafeHttpUrl(String raw) {
        if (raw == null || raw.isEmpty() || raw.length() > 4096) {
            return false;
        }
        String lc = raw.toLowerCase();
        return lc.startsWith("https://") || lc.startsWith("http://");
    }

    @Override
    public void invoke(
            ExactModules.CallContext context,
            String operation,
            String argsJson,
            ExactModules.SessionRegistry registry,
            ExactModules.HostActivityBridge host,
            ExactModules.CompletionCallback callback) {
        if (!"open".equals(operation)) {
            callback.onError(
                    ExactModules.ModuleCallException.INVALID_ARGUMENT,
                    "unknown in-app-browser operation: " + operation);
            return;
        }
        if (!context.foreground
                || (!context.userActivation
                        && context.origin != ExactModules.CallOrigin.USER_GESTURE)) {
            callback.onError(
                    ExactModules.ModuleCallException.GRANT_DENIED,
                    "open requires foreground user activation");
            return;
        }
        String url = ExactModules.jsonStringField(argsJson, "url");
        if (!isSafeHttpUrl(url)) {
            callback.onError("UnsafeUrl", "in-app-browser accepts only http:// or https:// URLs");
            return;
        }
        String toolbarHex = ExactModules.jsonStringField(argsJson, "toolbarColorHex");

        final int requestCode;
        synchronized (lock) {
            if (destroyed) {
                callback.onError(
                        ExactModules.ModuleCallException.CANCELLED, "in-app-browser destroyed");
                return;
            }
            if (activeRequestId != null) {
                callback.onError(
                        ExactModules.ModuleCallException.BUSY, "browser sheet is already presented");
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
                    if (cb != null) {
                        cb.onSuccess("null");
                    }
                });

        Intent intent = new Intent(Intent.ACTION_VIEW, Uri.parse(url));
        Bundle extras = new Bundle();
        extras.putBinder(EXTRA_CUSTOM_TABS_SESSION, null);
        intent.putExtras(extras);
        if (toolbarHex != null && (toolbarHex.length() == 7 || toolbarHex.length() == 9)) {
            try {
                intent.putExtra(EXTRA_TOOLBAR_COLOR, Color.parseColor(toolbarHex));
            } catch (IllegalArgumentException ignored) {
                // Ignore invalid color string after schema validation.
            }
        }

        host.runOnUiThread(
                () -> {
                    try {
                        host.startActivityForResult(intent, requestCode);
                    } catch (Throwable err) {
                        ExactModules.CompletionCallback failed = takeActive(context.requestId);
                        if (failed != null) {
                            failed.onError(
                                    "PresentationFailed",
                                    "failed to launch Custom Tabs browser: " + err.getMessage());
                        }
                    }
                });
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
            cb.onError("Cancelled", "in-app-browser open cancelled");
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
            cb.onError("Cancelled", "in-app-browser destroyed");
        }
    }
}

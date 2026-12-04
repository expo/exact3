package dev.exact.modules.authsession;

import android.app.Activity;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;
import dev.exact.modules.ExactModules;
import java.util.Locale;

/**
 * Real Android Custom Tabs / browser Intent adapter for {@code @exact/auth-session}
 * (LLP 1210.005 D2/D3/D4, P12, P14).
 */
public final class AuthSessionModule implements ExactModules.ExactModuleAdapter {
    public static final String PACKAGE_ID = "@exact/auth-session";
    public static final String SLICE_NAME = "core";
    public static final String LINK_SYMBOL = "exact_pkg_auth_session_core";

    private static final String EXTRA_CUSTOM_TABS_SESSION =
            "android.support.customtabs.extra.SESSION";
    private static final String EXTRA_EPHEMERAL_BROWSING =
            "androidx.browser.customtabs.extra.ENABLE_EPHEMERAL_BROWSING";

    private static final class ActiveSession {
        final long requestId;
        final String expectedCallback;
        final String expectedState;
        final boolean ephemeral;
        final ExactModules.CompletionCallback callback;

        ActiveSession(
                long requestId,
                String expectedCallback,
                String expectedState,
                boolean ephemeral,
                ExactModules.CompletionCallback callback) {
            this.requestId = requestId;
            this.expectedCallback = expectedCallback;
            this.expectedState = expectedState;
            this.ephemeral = ephemeral;
            this.callback = callback;
        }
    }

    private final Object lock = new Object();
    private boolean destroyed = false;
    private ActiveSession active = null;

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
        if (!"openAuthSession".equals(operation)) {
            callback.onError(
                    ExactModules.ModuleCallException.INVALID_ARGUMENT,
                    "unknown operation: " + operation);
            return;
        }
        if (!context.userActivation && context.origin != ExactModules.CallOrigin.USER_GESTURE) {
            callback.onError(
                    ExactModules.ModuleCallException.GRANT_DENIED,
                    "openAuthSession requires user activation");
            return;
        }
        String url = ExactModules.jsonStringField(argsJson, "url");
        String expectedCallback = ExactModules.jsonStringField(argsJson, "callback");
        String state = ExactModules.jsonStringField(argsJson, "state");
        boolean ephemeral = ExactModules.jsonBoolField(argsJson, "ephemeral", false);

        if (!isAllowedAuthUrl(url)) {
            callback.onError(
                    ExactModules.ModuleCallException.INVALID_ARGUMENT,
                    "auth URL must use https or loopback http");
            return;
        }
        if (expectedCallback == null || expectedCallback.isEmpty()) {
            callback.onError(
                    ExactModules.ModuleCallException.INVALID_ARGUMENT,
                    "callback URL is required");
            return;
        }
        if (state == null || state.trim().isEmpty() || state.length() > 512) {
            callback.onError(
                    ExactModules.ModuleCallException.INVALID_ARGUMENT,
                    "non-empty CSRF state <= 512 bytes is required");
            return;
        }

        final int requestCode;
        synchronized (lock) {
            if (destroyed) {
                callback.onError(
                        ExactModules.ModuleCallException.CANCELLED,
                        "auth-session module destroyed");
                return;
            }
            if (active != null) {
                callback.onError(
                        ExactModules.ModuleCallException.BUSY,
                        "an auth session is already in flight");
                return;
            }
            active =
                    new ActiveSession(
                            context.requestId, expectedCallback, state, ephemeral, callback);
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
                (auth, resultCode, data) -> handleResult(auth.requestId, resultCode, data));

        Intent intent = new Intent(Intent.ACTION_VIEW, Uri.parse(url));
        Bundle extras = new Bundle();
        extras.putBinder(EXTRA_CUSTOM_TABS_SESSION, null);
        if (ephemeral) {
            extras.putBoolean(EXTRA_EPHEMERAL_BROWSING, true);
        }
        intent.putExtras(extras);

        host.runOnUiThread(
                () -> {
                    try {
                        host.startActivityForResult(intent, requestCode);
                    } catch (Throwable err) {
                        ActiveSession failed = takeActive(context.requestId);
                        if (failed != null) {
                            failed.callback.onError(
                                    ExactModules.ModuleCallException.CANCELLED,
                                    "failed to launch Custom Tabs: " + err.getMessage());
                        }
                    }
                });
    }

    @Override
    public boolean onNewIntent(Intent intent) {
        if (intent == null || intent.getData() == null) {
            return false;
        }
        ActiveSession current;
        synchronized (lock) {
            if (active == null) {
                return false;
            }
            current = active;
            active = null;
        }
        completeWithRedirect(current, intent.getData().toString());
        return true;
    }

    private void handleResult(long requestId, int resultCode, Intent data) {
        ActiveSession current = takeActive(requestId);
        if (current == null) {
            return;
        }
        if (resultCode == Activity.RESULT_OK && data != null && data.getData() != null) {
            completeWithRedirect(current, data.getData().toString());
        } else {
            current.callback.onError("Cancelled", "authentication browser dismissed");
        }
    }

    private void completeWithRedirect(ActiveSession session, String redirectUrl) {
        String base = stripQueryAndFragment(redirectUrl);
        if (!base.equals(session.expectedCallback)) {
            session.callback.onError("CallbackMismatch", "unexpected callback URL: " + base);
            return;
        }
        Uri parsed = Uri.parse(redirectUrl);
        String actualState = parsed.getQueryParameter("state");
        if (actualState == null || !actualState.equals(session.expectedState)) {
            session.callback.onError("StateMismatch", "returned OAuth state mismatch");
            return;
        }
        String payload =
                "{\"callbackUrl\":"
                        + ExactModules.jsonEscape(redirectUrl)
                        + ",\"ephemeral\":"
                        + session.ephemeral
                        + "}";
        session.callback.onSuccess(payload);
    }

    private ActiveSession takeActive(long requestId) {
        synchronized (lock) {
            if (active != null && active.requestId == requestId) {
                ActiveSession out = active;
                active = null;
                return out;
            }
            return null;
        }
    }

    @Override
    public void cancel(long requestId) {
        ActiveSession cancelled = takeActive(requestId);
        if (cancelled != null) {
            cancelled.callback.onError("Cancelled", "auth session cancelled");
        }
    }

    @Override
    public void destroy(long sessionId) {
        ActiveSession cancelled;
        synchronized (lock) {
            destroyed = true;
            cancelled = active;
            active = null;
        }
        if (cancelled != null) {
            cancelled.callback.onError("Cancelled", "session destroyed");
        }
    }

    private static boolean isAllowedAuthUrl(String url) {
        if (url == null || url.isEmpty() || url.length() > 4096) {
            return false;
        }
        String lc = url.toLowerCase(Locale.US);
        return lc.startsWith("https://")
                || lc.startsWith("http://127.0.0.1:")
                || lc.startsWith("http://localhost:")
                || lc.startsWith("http://[::1]:");
    }

    private static String stripQueryAndFragment(String url) {
        int q = url.indexOf('?');
        int h = url.indexOf('#');
        int cut = url.length();
        if (q >= 0 && q < cut) cut = q;
        if (h >= 0 && h < cut) cut = h;
        return url.substring(0, cut);
    }
}

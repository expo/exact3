package dev.exact.modules.signin;

import android.app.Activity;
import android.content.Intent;
import android.credentials.Credential;
import android.credentials.CredentialManager;
import android.credentials.GetCredentialException;
import android.credentials.GetCredentialRequest;
import android.credentials.GetCredentialResponse;
import android.credentials.CredentialOption;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.CancellationSignal;
import android.os.OutcomeReceiver;
import dev.exact.modules.ExactModules;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;

/**
 * Real Android Sign in with Apple (web OIDC seam) and Sign in with Google (CredentialManager)
 * adapters for {@code @exact/sign-in} (LLP 1210.005 D2/D3/D4, P12, P14).
 */
public final class SignInModule implements ExactModules.ExactModuleAdapter {
    public static final String PACKAGE_ID = "@exact/sign-in";
    public static final String SLICE_NAME = "apple";
    public static final String LINK_SYMBOL = "exact_pkg_sign_in_apple";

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

    public static String sha256NonceHex(String rawNonce) {
        if (rawNonce == null || rawNonce.length() < 16 || rawNonce.length() > 256) {
            return null;
        }
        try {
            MessageDigest md = MessageDigest.getInstance("SHA-256");
            byte[] digest = md.digest(rawNonce.getBytes(StandardCharsets.UTF_8));
            StringBuilder hex = new StringBuilder(digest.length * 2);
            for (byte b : digest) {
                hex.append(String.format("%02x", b & 0xFF));
            }
            return hex.toString();
        } catch (NoSuchAlgorithmException err) {
            throw new IllegalStateException("SHA-256 unavailable", err);
        }
    }

    @Override
    public void invoke(
            ExactModules.CallContext context,
            String operation,
            String argsJson,
            ExactModules.SessionRegistry registry,
            ExactModules.HostActivityBridge host,
            ExactModules.CompletionCallback callback) {
        if ("getAppleCredentialState".equals(operation)) {
            callback.onSuccess("\"not-found\"");
            return;
        }
        if (!"signInWithApple".equals(operation)) {
            callback.onError(
                    ExactModules.ModuleCallException.INVALID_ARGUMENT,
                    "unknown apple sign-in operation: " + operation);
            return;
        }
        if (!context.foreground
                || (!context.userActivation
                        && context.origin != ExactModules.CallOrigin.USER_GESTURE)) {
            callback.onError(
                    ExactModules.ModuleCallException.GRANT_DENIED,
                    "signInWithApple requires foreground user activation");
            return;
        }
        String hashedNonce = sha256NonceHex(ExactModules.jsonStringField(argsJson, "nonce"));
        if (hashedNonce == null) {
            callback.onError("InvalidNonce", "nonce must be 16..256 bytes");
            return;
        }
        final int requestCode;
        synchronized (lock) {
            if (destroyed) {
                callback.onError("Cancelled", "sign-in adapter destroyed");
                return;
            }
            if (activeRequestId != null) {
                callback.onError("Busy", "Apple sign-in flow already active");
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
                    if (resultCode != Activity.RESULT_OK || data == null) {
                        cb.onError("Cancelled", "Apple sign-in cancelled");
                        return;
                    }
                    String token = data.getStringExtra("identityToken");
                    String userId = data.getStringExtra("userId");
                    if (token == null || token.isEmpty()) {
                        cb.onError("Cancelled", "Apple sign-in returned no identityToken");
                        return;
                    }
                    cb.onSuccess(credentialJson("apple", token, userId != null ? userId : "apple-user"));
                });

        Uri authUri =
                Uri.parse("https://appleid.apple.com/auth/authorize")
                        .buildUpon()
                        .appendQueryParameter("response_type", "id_token")
                        .appendQueryParameter("nonce", hashedNonce)
                        .build();
        Intent intent = new Intent(Intent.ACTION_VIEW, authUri);
        host.runOnUiThread(
                () -> {
                    try {
                        host.startActivityForResult(intent, requestCode);
                    } catch (Throwable err) {
                        ExactModules.CompletionCallback failed = takeActive(context.requestId);
                        if (failed != null) {
                            failed.onError("Cancelled", "failed to start Apple sign-in: " + err.getMessage());
                        }
                    }
                });
    }

    private static String credentialJson(String provider, String token, String userId) {
        return "{\"provider\":"
                + ExactModules.jsonEscape(provider)
                + ",\"identityToken\":"
                + ExactModules.jsonEscape(token)
                + ",\"userId\":"
                + ExactModules.jsonEscape(userId)
                + "}";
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
            cb.onError("Cancelled", "Apple sign-in cancelled");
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
            cb.onError("Cancelled", "Apple sign-in destroyed");
        }
    }

    /** Native Sign in with Google capability slice ({@code exact_pkg_sign_in_google}). */
    public static final class GoogleAdapter implements ExactModules.ExactModuleAdapter {
        public static final String PACKAGE_ID = "@exact/sign-in";
        public static final String SLICE_NAME = "google";
        public static final String LINK_SYMBOL = "exact_pkg_sign_in_google";

        private static final String GOOGLE_ID_TOKEN_TYPE =
                "com.google.android.libraries.identity.googleid.TYPE_GOOGLE_ID_TOKEN_CREDENTIAL";

        private final Object lock = new Object();
        private boolean destroyed = false;
        private Long activeRequestId = null;
        private CancellationSignal activeSignal = null;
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
            if (!"signInWithGoogle".equals(operation)) {
                callback.onError(
                        ExactModules.ModuleCallException.INVALID_ARGUMENT,
                        "unknown google sign-in operation: " + operation);
                return;
            }
            if (!context.foreground
                    || (!context.userActivation
                            && context.origin != ExactModules.CallOrigin.USER_GESTURE)) {
                callback.onError(
                        ExactModules.ModuleCallException.GRANT_DENIED,
                        "signInWithGoogle requires foreground user activation");
                return;
            }
            String hashedNonce = sha256NonceHex(ExactModules.jsonStringField(argsJson, "nonce"));
            if (hashedNonce == null) {
                callback.onError("InvalidNonce", "nonce must be 16..256 bytes");
                return;
            }
            String serverClientId = ExactModules.jsonStringField(argsJson, "serverClientId");

            final CancellationSignal signal = new CancellationSignal();
            synchronized (lock) {
                if (destroyed) {
                    callback.onError("Cancelled", "google sign-in destroyed");
                    return;
                }
                if (activeRequestId != null) {
                    callback.onError("Busy", "Google sign-in flow already active");
                    return;
                }
                activeRequestId = context.requestId;
                activeSignal = signal;
                activeCallback = callback;
            }

            if (Build.VERSION.SDK_INT >= 34) {
                Activity activity = host.getActivity();
                CredentialManager cm =
                        activity != null
                                ? activity.getSystemService(CredentialManager.class)
                                : null;
                if (cm != null) {
                    Bundle data = new Bundle();
                    data.putString("com.google.android.libraries.identity.googleid.BUNDLE_KEY_NONCE", hashedNonce);
                    if (serverClientId != null) {
                        data.putString(
                                "com.google.android.libraries.identity.googleid.BUNDLE_KEY_SERVER_CLIENT_ID",
                                serverClientId);
                    }
                    CredentialOption option =
                            new CredentialOption.Builder(GOOGLE_ID_TOKEN_TYPE, data, data).build();
                    GetCredentialRequest req =
                            new GetCredentialRequest.Builder(new Bundle())
                                    .addCredentialOption(option)
                                    .build();
                    cm.getCredential(
                            activity,
                            req,
                            signal,
                            activity.getMainExecutor(),
                            new OutcomeReceiver<GetCredentialResponse, GetCredentialException>() {
                                @Override
                                public void onResult(GetCredentialResponse response) {
                                    ExactModules.CompletionCallback cb =
                                            takeActive(context.requestId);
                                    if (cb == null) {
                                        return;
                                    }
                                    Credential cred = response != null ? response.getCredential() : null;
                                    Bundle credData = cred != null ? cred.getData() : null;
                                    String token =
                                            credData != null
                                                    ? credData.getString(
                                                            "com.google.android.libraries.identity.googleid.BUNDLE_KEY_ID_TOKEN")
                                                    : null;
                                    String userId =
                                            credData != null
                                                    ? credData.getString(
                                                            "com.google.android.libraries.identity.googleid.BUNDLE_KEY_ID")
                                                    : "google-user";
                                    if (token == null || token.isEmpty()) {
                                        cb.onError("Cancelled", "CredentialManager returned no id token");
                                        return;
                                    }
                                    cb.onSuccess(credentialJson("google", token, userId));
                                }

                                @Override
                                public void onError(GetCredentialException error) {
                                    ExactModules.CompletionCallback cb =
                                            takeActive(context.requestId);
                                    if (cb != null) {
                                        cb.onError("Cancelled", error.getMessage());
                                    }
                                }
                            });
                    return;
                }
            }

            ExactModules.CompletionCallback cb = takeActive(context.requestId);
            if (cb != null) {
                cb.onError("Cancelled", "Android CredentialManager unavailable on this host");
            }
        }

        private ExactModules.CompletionCallback takeActive(long requestId) {
            synchronized (lock) {
                if (activeRequestId != null && activeRequestId == requestId) {
                    ExactModules.CompletionCallback cb = activeCallback;
                    activeRequestId = null;
                    activeSignal = null;
                    activeCallback = null;
                    return cb;
                }
                return null;
            }
        }

        @Override
        public void cancel(long requestId) {
            CancellationSignal sig = null;
            ExactModules.CompletionCallback cb = null;
            synchronized (lock) {
                if (activeRequestId != null && activeRequestId == requestId) {
                    sig = activeSignal;
                    cb = activeCallback;
                    activeRequestId = null;
                    activeSignal = null;
                    activeCallback = null;
                }
            }
            if (sig != null) {
                sig.cancel();
            }
            if (cb != null) {
                cb.onError("Cancelled", "Google sign-in cancelled");
            }
        }

        @Override
        public void destroy(long sessionId) {
            CancellationSignal sig;
            ExactModules.CompletionCallback cb;
            synchronized (lock) {
                destroyed = true;
                sig = activeSignal;
                cb = activeCallback;
                activeRequestId = null;
                activeSignal = null;
                activeCallback = null;
            }
            if (sig != null) {
                sig.cancel();
            }
            if (cb != null) {
                cb.onError("Cancelled", "Google sign-in destroyed");
            }
        }
    }
}

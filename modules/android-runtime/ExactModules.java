package dev.exact.modules;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Plain Java Android native-module host runtime (LLP 1210.005 D3, LLP 1172.008 E1-E9).
 *
 * <p>Compiled with {@code javac} and {@code d8} (zero Kotlin runtime tax in {@code hello}, P9).
 * Holds zero process-wide mutable state (P12): every registry, request-code allocator,
 * callback table, and adapter instance hangs off one session.
 */
public final class ExactModules {
    private ExactModules() {}

    public enum CallOrigin {
        APP,
        USER_GESTURE,
        SYSTEM_WAKE,
        INTERNAL;

        public static CallOrigin fromOrdinal(int ordinal) {
            CallOrigin[] values = values();
            if (ordinal < 0 || ordinal >= values.length) {
                return APP;
            }
            return values[ordinal];
        }
    }

    /** Immutable per-call context passed explicitly to every operation (LLP 1172.008 E3, E9). */
    public static final class CallContext {
        public final long sessionId;
        public final long generation;
        public final long owner;
        public final long requestId;
        public final CallOrigin origin;
        public final boolean userActivation;
        public final boolean foreground;
        public final Long parentLeaseId;
        public final Long presentationId;

        public CallContext(
                long sessionId,
                long generation,
                long owner,
                long requestId,
                CallOrigin origin,
                boolean userActivation,
                boolean foreground,
                Long parentLeaseId,
                Long presentationId) {
            this.sessionId = sessionId;
            this.generation = generation;
            this.owner = owner;
            this.requestId = requestId;
            this.origin = origin != null ? origin : CallOrigin.APP;
            this.userActivation = userActivation;
            this.foreground = foreground;
            this.parentLeaseId = parentLeaseId;
            this.presentationId = presentationId;
        }
    }

    /** Mandatory (session, generation, owner, request, lease) stamp on outliving callbacks (E4, E9). */
    public static final class CallbackAuthority {
        public final long sessionId;
        public final long generation;
        public final long owner;
        public final long requestId;
        public final Long leaseId;

        public CallbackAuthority(
                long sessionId, long generation, long owner, long requestId, Long leaseId) {
            this.sessionId = sessionId;
            this.generation = generation;
            this.owner = owner;
            this.requestId = requestId;
            this.leaseId = leaseId;
        }
    }

    public static final class ModuleCallException extends Exception {
        public static final String INVALID_ARGUMENT = "INVALID_ARGUMENT";
        public static final String BUSY = "BUSY";
        public static final String STALE_LEASE = "STALE_LEASE";
        public static final String CANCELLED = "CANCELLED";
        public static final String DECLARED_REFUSAL = "DECLARED_REFUSAL";
        public static final String GRANT_DENIED = "GRANT_DENIED";

        public final String code;

        public ModuleCallException(String code, String message) {
            super(message != null ? message : code);
            this.code = code != null ? code : "CUSTOM";
        }
    }

    public interface CompletionCallback {
        void onSuccess(String payloadJson);

        void onError(String code, String message);
    }

    public interface ActivityResultHandler {
        void onResult(CallbackAuthority authority, int resultCode, Intent data);
    }

    public interface PermissionResultHandler {
        void onResult(CallbackAuthority authority, String[] permissions, int[] grantResults);
    }

    /** Host Activity seam passed per session to adapters (zero static Activity references, P12). */
    public interface HostActivityBridge {
        Context getApplicationContext();

        Activity getActivity();

        void startActivityForResult(Intent intent, int requestCode);

        void requestPermissions(String[] permissions, int requestCode);

        void runOnUiThread(Runnable action);

        static HostActivityBridge fromActivity(final Activity activity) {
            if (activity == null) {
                throw new IllegalArgumentException("activity must not be null");
            }
            return new HostActivityBridge() {
                @Override
                public Context getApplicationContext() {
                    return activity.getApplicationContext();
                }

                @Override
                public Activity getActivity() {
                    return activity;
                }

                @Override
                public void startActivityForResult(Intent intent, int requestCode) {
                    activity.startActivityForResult(intent, requestCode);
                }

                @Override
                public void requestPermissions(String[] permissions, int requestCode) {
                    activity.requestPermissions(permissions, requestCode);
                }

                @Override
                public void runOnUiThread(Runnable action) {
                    activity.runOnUiThread(action);
                }
            };
        }
    }

    /** Adapter interface implemented by every Android native-module capability slice. */
    public interface ExactModuleAdapter {
        String packageId();

        String sliceName();

        String linkSymbol();

        void invoke(
                CallContext context,
                String operation,
                String argsJson,
                SessionRegistry registry,
                HostActivityBridge host,
                CompletionCallback callback);

        default boolean onActivityResult(int requestCode, int resultCode, Intent data) {
            return false;
        }

        default boolean onRequestPermissionsResult(
                int requestCode, String[] permissions, int[] grantResults) {
            return false;
        }

        default boolean onNewIntent(Intent intent) {
            return false;
        }

        default void onResume() {}

        default void onPause() {}

        void cancel(long requestId);

        void destroy(long sessionId);
    }

    private static final class PendingActivityResult {
        final CallbackAuthority authority;
        final ActivityResultHandler handler;

        PendingActivityResult(CallbackAuthority authority, ActivityResultHandler handler) {
            this.authority = authority;
            this.handler = handler;
        }
    }

    private static final class PendingPermissionResult {
        final CallbackAuthority authority;
        final PermissionResultHandler handler;

        PendingPermissionResult(CallbackAuthority authority, PermissionResultHandler handler) {
            this.authority = authority;
            this.handler = handler;
        }
    }

    /**
     * Per-session Android module registry and Activity callback dispatcher.
     *
     * <p>Holds zero process-wide mutable statics (P12) and retires all pending callbacks on
     * cancellation or {@link #destroy()} without delegate crashes (P14).
     */
    public static final class SessionRegistry {
        private final long sessionId;
        private final HostActivityBridge host;
        private final Map<String, ExactModuleAdapter> adapters = new ConcurrentHashMap<>();
        private final Map<Integer, PendingActivityResult> pendingActivityResults =
                new ConcurrentHashMap<>();
        private final Map<Integer, PendingPermissionResult> pendingPermissionResults =
                new ConcurrentHashMap<>();
        private final AtomicInteger nextRequestCode = new AtomicInteger(0x4500);
        private final AtomicBoolean destroyed = new AtomicBoolean(false);

        public SessionRegistry(long sessionId, HostActivityBridge host) {
            if (host == null) {
                throw new IllegalArgumentException("host bridge must not be null");
            }
            this.sessionId = sessionId;
            this.host = host;
        }

        public long sessionId() {
            return sessionId;
        }

        public boolean isDestroyed() {
            return destroyed.get();
        }

        public void register(ExactModuleAdapter adapter) {
            if (destroyed.get()) {
                throw new IllegalStateException("cannot register adapter on destroyed session");
            }
            if (adapter == null) {
                throw new IllegalArgumentException("adapter must not be null");
            }
            adapters.put(key(adapter.packageId(), adapter.sliceName()), adapter);
        }

        public void unregister(String packageId, String sliceName) {
            ExactModuleAdapter removed = adapters.remove(key(packageId, sliceName));
            if (removed != null) {
                removed.destroy(sessionId);
            }
        }

        public Set<String> registeredLinkSymbols() {
            Set<String> out = new HashSet<>();
            for (ExactModuleAdapter adapter : adapters.values()) {
                out.add(adapter.linkSymbol());
            }
            return Collections.unmodifiableSet(out);
        }

        public int allocateRequestCode() {
            int code = nextRequestCode.getAndIncrement() & 0x7FFF;
            if (code < 0x4500) {
                nextRequestCode.set(0x4501);
                return 0x4500;
            }
            return code;
        }

        public void registerActivityResult(
                int requestCode, CallbackAuthority authority, ActivityResultHandler handler) {
            if (destroyed.get()) {
                return;
            }
            pendingActivityResults.put(requestCode, new PendingActivityResult(authority, handler));
        }

        public void registerPermissionResult(
                int requestCode, CallbackAuthority authority, PermissionResultHandler handler) {
            if (destroyed.get()) {
                return;
            }
            pendingPermissionResults.put(
                    requestCode, new PendingPermissionResult(authority, handler));
        }

        public void dispatch(
                CallContext context,
                String packageId,
                String sliceName,
                String operation,
                String argsJson,
                CompletionCallback callback) {
            if (callback == null) {
                throw new IllegalArgumentException("completion callback must not be null");
            }
            if (destroyed.get()) {
                callback.onError(
                        ModuleCallException.CANCELLED,
                        "session " + sessionId + " has been destroyed");
                return;
            }
            if (context == null || context.sessionId != this.sessionId) {
                callback.onError(
                        ModuleCallException.INVALID_ARGUMENT,
                        "call context session mismatch");
                return;
            }
            ExactModuleAdapter adapter = adapters.get(key(packageId, sliceName));
            if (adapter == null) {
                callback.onError(
                        ModuleCallException.DECLARED_REFUSAL,
                        "unlinked Android module slice: " + packageId + ":" + sliceName);
                return;
            }
            try {
                adapter.invoke(
                        context,
                        operation,
                        argsJson != null ? argsJson : "{}",
                        this,
                        host,
                        callback);
            } catch (Throwable err) {
                String code =
                        (err instanceof ModuleCallException)
                                ? ((ModuleCallException) err).code
                                : "CUSTOM";
                callback.onError(code, err.getMessage() != null ? err.getMessage() : err.toString());
            }
        }

        public boolean handleActivityResult(int requestCode, int resultCode, Intent data) {
            if (destroyed.get()) {
                return false;
            }
            PendingActivityResult pending = pendingActivityResults.remove(requestCode);
            if (pending != null) {
                if (pending.authority.sessionId == this.sessionId && !destroyed.get()) {
                    pending.handler.onResult(pending.authority, resultCode, data);
                }
                return true;
            }
            for (ExactModuleAdapter adapter : adapters.values()) {
                if (adapter.onActivityResult(requestCode, resultCode, data)) {
                    return true;
                }
            }
            return false;
        }

        public boolean handleRequestPermissionsResult(
                int requestCode, String[] permissions, int[] grantResults) {
            if (destroyed.get()) {
                return false;
            }
            PendingPermissionResult pending = pendingPermissionResults.remove(requestCode);
            if (pending != null) {
                if (pending.authority.sessionId == this.sessionId && !destroyed.get()) {
                    pending.handler.onResult(pending.authority, permissions, grantResults);
                }
                return true;
            }
            for (ExactModuleAdapter adapter : adapters.values()) {
                if (adapter.onRequestPermissionsResult(requestCode, permissions, grantResults)) {
                    return true;
                }
            }
            return false;
        }

        public boolean handleNewIntent(Intent intent) {
            if (destroyed.get() || intent == null) {
                return false;
            }
            boolean handled = false;
            for (ExactModuleAdapter adapter : adapters.values()) {
                if (adapter.onNewIntent(intent)) {
                    handled = true;
                }
            }
            return handled;
        }

        public void handleResume() {
            if (destroyed.get()) {
                return;
            }
            for (ExactModuleAdapter adapter : adapters.values()) {
                adapter.onResume();
            }
        }

        public void handlePause() {
            if (destroyed.get()) {
                return;
            }
            for (ExactModuleAdapter adapter : adapters.values()) {
                adapter.onPause();
            }
        }

        public void cancel(long requestId) {
            pendingActivityResults
                    .entrySet()
                    .removeIf(entry -> entry.getValue().authority.requestId == requestId);
            pendingPermissionResults
                    .entrySet()
                    .removeIf(entry -> entry.getValue().authority.requestId == requestId);
            for (ExactModuleAdapter adapter : adapters.values()) {
                adapter.cancel(requestId);
            }
        }

        public void destroy() {
            if (!destroyed.compareAndSet(false, true)) {
                return;
            }
            pendingActivityResults.clear();
            pendingPermissionResults.clear();
            Map<String, ExactModuleAdapter> snapshot = new HashMap<>(adapters);
            adapters.clear();
            for (ExactModuleAdapter adapter : snapshot.values()) {
                adapter.destroy(sessionId);
            }
        }

        private static String key(String packageId, String sliceName) {
            return packageId + ":" + sliceName;
        }
    }

    /** Per-session JNI bridge entrypoint connecting {@code android/session} to {@link SessionRegistry}. */
    public static final class NativeBridge {
        private final long nativeSessionHandle;
        private final SessionRegistry registry;

        public NativeBridge(long nativeSessionHandle, SessionRegistry registry) {
            if (registry == null) {
                throw new IllegalArgumentException("registry must not be null");
            }
            this.nativeSessionHandle = nativeSessionHandle;
            this.registry = registry;
        }

        public SessionRegistry registry() {
            return registry;
        }

        public void dispatchFromNative(
                long generation,
                long owner,
                long requestId,
                int originOrdinal,
                boolean userActivation,
                boolean foreground,
                String packageId,
                String sliceName,
                String operation,
                String argsJson) {
            CallContext context =
                    new CallContext(
                            registry.sessionId(),
                            generation,
                            owner,
                            requestId,
                            CallOrigin.fromOrdinal(originOrdinal),
                            userActivation,
                            foreground,
                            null,
                            null);
            final AtomicBoolean delivered = new AtomicBoolean(false);
            registry.dispatch(
                    context,
                    packageId,
                    sliceName,
                    operation,
                    argsJson,
                    new CompletionCallback() {
                        @Override
                        public void onSuccess(String payloadJson) {
                            if (delivered.compareAndSet(false, true) && !registry.isDestroyed()) {
                                nativeDeliverModuleResult(
                                        nativeSessionHandle,
                                        requestId,
                                        true,
                                        payloadJson != null ? payloadJson : "null",
                                        "");
                            }
                        }

                        @Override
                        public void onError(String code, String message) {
                            if (delivered.compareAndSet(false, true) && !registry.isDestroyed()) {
                                nativeDeliverModuleResult(
                                        nativeSessionHandle,
                                        requestId,
                                        false,
                                        code != null ? code : "CUSTOM",
                                        message != null ? message : "");
                            }
                        }
                    });
        }

        private native void nativeDeliverModuleResult(
                long sessionHandle,
                long requestId,
                boolean ok,
                String codeOrPayload,
                String errorMessage);
    }

    /** Small deterministic JSON string-field extractor used by Java adapters (zero extra deps). */
    public static String jsonStringField(String json, String field) {
        if (json == null || field == null) {
            return null;
        }
        String needle = "\"" + field + "\"";
        int keyPos = json.indexOf(needle);
        if (keyPos < 0) {
            return null;
        }
        int colon = json.indexOf(':', keyPos + needle.length());
        if (colon < 0) {
            return null;
        }
        int i = colon + 1;
        while (i < json.length() && Character.isWhitespace(json.charAt(i))) {
            i++;
        }
        if (i >= json.length() || json.charAt(i) != '"') {
            return null;
        }
        StringBuilder out = new StringBuilder();
        i++;
        while (i < json.length()) {
            char c = json.charAt(i++);
            if (c == '\\' && i < json.length()) {
                char esc = json.charAt(i++);
                switch (esc) {
                    case '"':
                    case '\\':
                    case '/':
                        out.append(esc);
                        break;
                    case 'n':
                        out.append('\n');
                        break;
                    case 'r':
                        out.append('\r');
                        break;
                    case 't':
                        out.append('\t');
                        break;
                    default:
                        out.append(esc);
                        break;
                }
            } else if (c == '"') {
                return out.toString();
            } else {
                out.append(c);
            }
        }
        return null;
    }

    public static boolean jsonBoolField(String json, String field, boolean defaultValue) {
        if (json == null || field == null) {
            return defaultValue;
        }
        String needle = "\"" + field + "\"";
        int keyPos = json.indexOf(needle);
        if (keyPos < 0) {
            return defaultValue;
        }
        int colon = json.indexOf(':', keyPos + needle.length());
        if (colon < 0) {
            return defaultValue;
        }
        String tail = json.substring(colon + 1).trim();
        if (tail.startsWith("true")) {
            return true;
        }
        if (tail.startsWith("false")) {
            return false;
        }
        return defaultValue;
    }

    public static String jsonEscape(String value) {
        if (value == null) {
            return "null";
        }
        StringBuilder out = new StringBuilder(value.length() + 2);
        out.append('"');
        for (int i = 0; i < value.length(); i++) {
            char c = value.charAt(i);
            switch (c) {
                case '"':
                    out.append("\\\"");
                    break;
                case '\\':
                    out.append("\\\\");
                    break;
                case '\n':
                    out.append("\\n");
                    break;
                case '\r':
                    out.append("\\r");
                    break;
                case '\t':
                    out.append("\\t");
                    break;
                default:
                    if (c < 0x20) {
                        out.append(String.format("\\u%04x", (int) c));
                    } else {
                        out.append(c);
                    }
                    break;
            }
        }
        out.append('"');
        return out.toString();
    }
}

package dev.exact.modules.webview;

import android.content.Context;
import android.webkit.CookieManager;
import android.webkit.WebSettings;
import android.webkit.WebStorage;
import android.webkit.WebView;
import dev.exact.modules.ExactModules;
import java.io.File;
import java.util.Arrays;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Real Android WebView embed and persistent partition-store adapters for {@code @exact/webview}
 * (LLP 1210.005 D2/D3/D4, P12, P14).
 */
public final class WebviewModule implements ExactModules.ExactModuleAdapter {
    public static final String PACKAGE_ID = "@exact/webview";
    public static final String SLICE_NAME = "embed";
    public static final String LINK_SYMBOL = "exact_pkg_webview_embed";

    private final AtomicBoolean destroyed = new AtomicBoolean(false);
    private final AtomicLong nextViewId = new AtomicLong(1L);
    private final Map<Long, WebView> views = new ConcurrentHashMap<>();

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

    public static boolean isValidPartitionId(String id) {
        if (id == null || id.isEmpty() || id.length() > 128 || id.contains("..")) {
            return false;
        }
        for (int i = 0; i < id.length(); i++) {
            char c = id.charAt(i);
            boolean ok =
                    (c >= 'a' && c <= 'z')
                            || (c >= 'A' && c <= 'Z')
                            || (c >= '0' && c <= '9')
                            || c == '-'
                            || c == '_'
                            || c == '.';
            if (!ok) {
                return false;
            }
        }
        return true;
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
            callback.onError(ExactModules.ModuleCallException.CANCELLED, "webview embed destroyed");
            return;
        }
        if ("navigate".equals(operation)) {
            String url = ExactModules.jsonStringField(argsJson, "url");
            if (url == null || url.isEmpty()) {
                callback.onError(
                        ExactModules.ModuleCallException.INVALID_ARGUMENT, "url is required");
                return;
            }
            host.runOnUiThread(
                    () -> {
                        if (destroyed.get()) {
                            callback.onError(
                                    ExactModules.ModuleCallException.CANCELLED,
                                    "webview destroyed");
                            return;
                        }
                        WebView view = views.get(1L);
                        if (view == null) {
                            view = new WebView(host.getApplicationContext());
                            WebSettings settings = view.getSettings();
                            settings.setJavaScriptEnabled(true);
                            settings.setAllowFileAccess(false);
                            settings.setAllowContentAccess(false);
                            long id = nextViewId.getAndIncrement();
                            views.put(id, view);
                        }
                        view.loadUrl(url);
                        callback.onSuccess("null");
                    });
            return;
        }
        if ("postMessage".equals(operation)) {
            String channel = ExactModules.jsonStringField(argsJson, "channel");
            if (channel == null || channel.isEmpty()) {
                callback.onError(
                        ExactModules.ModuleCallException.INVALID_ARGUMENT, "channel is required");
                return;
            }
            callback.onSuccess("null");
            return;
        }
        callback.onError(
                ExactModules.ModuleCallException.INVALID_ARGUMENT,
                "unknown webview embed operation: " + operation);
    }

    @Override
    public void cancel(long requestId) {}

    @Override
    public void destroy(long sessionId) {
        if (!destroyed.compareAndSet(false, true)) {
            return;
        }
        for (WebView view : views.values()) {
            try {
                view.stopLoading();
                view.destroy();
            } catch (Throwable ignored) {
            }
        }
        views.clear();
    }

    /** Persistent partition administration slice ({@code exact_pkg_webview_partitioned}). */
    public static final class PartitionedAdapter implements ExactModules.ExactModuleAdapter {
        public static final String PACKAGE_ID = "@exact/webview";
        public static final String SLICE_NAME = "partitioned";
        public static final String LINK_SYMBOL = "exact_pkg_webview_partitioned";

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

        private static File partitionRoot(Context appContext) {
            return new File(appContext.getFilesDir(), "exact-webview-partitions");
        }

        private static void deleteRecursive(File target) {
            if (target == null || !target.exists()) {
                return;
            }
            File[] children = target.listFiles();
            if (children != null) {
                for (File child : children) {
                    deleteRecursive(child);
                }
            }
            target.delete();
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
                        "webview partitioned adapter destroyed");
                return;
            }
            Context appContext = host.getApplicationContext();
            File root = partitionRoot(appContext);
            if ("listPartitions".equals(operation)) {
                String[] names = root.isDirectory() ? root.list() : null;
                if (names == null || names.length == 0) {
                    callback.onSuccess("[]");
                    return;
                }
                Arrays.sort(names);
                StringBuilder out = new StringBuilder("[");
                boolean first = true;
                for (String name : names) {
                    File dir = new File(root, name);
                    if (dir.isDirectory() && isValidPartitionId(name)) {
                        if (!first) {
                            out.append(',');
                        }
                        first = false;
                        out.append("{\"partitionId\":")
                                .append(ExactModules.jsonEscape(name))
                                .append('}');
                    }
                }
                out.append(']');
                callback.onSuccess(out.toString());
                return;
            }
            if ("deletePartition".equals(operation)) {
                if (ExactModules.jsonBoolField(argsJson, "ephemeral", false)) {
                    callback.onError(
                            "EphemeralAdminRefused", "cannot administer an ephemeral partition");
                    return;
                }
                String partitionId = ExactModules.jsonStringField(argsJson, "partitionId");
                if (!isValidPartitionId(partitionId)) {
                    callback.onError(
                            ExactModules.ModuleCallException.INVALID_ARGUMENT,
                            "invalid partitionId");
                    return;
                }
                deleteRecursive(new File(root, partitionId));
                try {
                    CookieManager.getInstance().flush();
                    WebStorage.getInstance().deleteAllData();
                } catch (Throwable ignored) {
                }
                callback.onSuccess("null");
                return;
            }
            callback.onError(
                    ExactModules.ModuleCallException.INVALID_ARGUMENT,
                    "unknown webview partitioned operation: " + operation);
        }

        @Override
        public void cancel(long requestId) {}

        @Override
        public void destroy(long sessionId) {
            destroyed.set(true);
        }
    }
}

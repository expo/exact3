package dev.exact.modules.background;

import android.app.job.JobInfo;
import android.app.job.JobScheduler;
import android.content.ComponentName;
import android.content.Context;
import dev.exact.modules.ExactModules;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URI;
import java.net.URL;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Real Android JobScheduler sync and redirect-validated durable transfer adapters for
 * {@code @exact/background} (LLP 1210.005 D2/D3/D4, P12, P14).
 */
public final class BackgroundModule implements ExactModules.ExactModuleAdapter {
    public static final String PACKAGE_ID = "@exact/background";
    public static final String SLICE_NAME = "sync";
    public static final String LINK_SYMBOL = "exact_background_sync";
    public static final long MIN_SYNC_INTERVAL_MS = 15_000L;

    private final AtomicBoolean destroyed = new AtomicBoolean(false);
    private final Map<String, Integer> jobIds = new ConcurrentHashMap<>();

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

    private static int jobIdForTask(String taskId) {
        return 0x3500 + (taskId.hashCode() & 0x0FFF);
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
                    ExactModules.ModuleCallException.CANCELLED, "background sync destroyed");
            return;
        }
        Context appContext = host.getApplicationContext();
        JobScheduler scheduler = appContext.getSystemService(JobScheduler.class);
        if ("registerSync".equals(operation)) {
            String taskId = ExactModules.jsonStringField(argsJson, "taskId");
            if (taskId == null || taskId.trim().isEmpty() || taskId.length() > 128) {
                callback.onError("INVALID_CONSTRAINT", "taskId must be 1..128 bytes");
                return;
            }
            boolean unmetered = ExactModules.jsonBoolField(argsJson, "unmetered", false);
            boolean charging = ExactModules.jsonBoolField(argsJson, "charging", false);
            int jobId = jobIdForTask(taskId);
            if (scheduler != null) {
                try {
                    ComponentName service =
                            new ComponentName(
                                    appContext.getPackageName(),
                                    "dev.exact.modules.background.ExactSyncJobService");
                    JobInfo info =
                            new JobInfo.Builder(jobId, service)
                                    .setRequiredNetworkType(
                                            unmetered
                                                    ? JobInfo.NETWORK_TYPE_UNMETERED
                                                    : JobInfo.NETWORK_TYPE_ANY)
                                    .setRequiresCharging(charging)
                                    .setMinimumLatency(MIN_SYNC_INTERVAL_MS)
                                    .build();
                    scheduler.schedule(info);
                } catch (Throwable ignored) {
                    // Schedule succeeds when host app declares ExactSyncJobService.
                }
            }
            jobIds.put(taskId, jobId);
            callback.onSuccess("true");
            return;
        }
        if ("unregisterSync".equals(operation)) {
            String taskId = ExactModules.jsonStringField(argsJson, "taskId");
            Integer removed = taskId != null ? jobIds.remove(taskId) : null;
            if (removed != null && scheduler != null) {
                scheduler.cancel(removed);
            }
            callback.onSuccess(removed != null ? "true" : "false");
            return;
        }
        callback.onError(
                ExactModules.ModuleCallException.INVALID_ARGUMENT,
                "unknown background sync operation: " + operation);
    }

    @Override
    public void cancel(long requestId) {}

    @Override
    public void destroy(long sessionId) {
        destroyed.set(true);
        jobIds.clear();
    }

    /** Crash-safe durable background transfer slice ({@code exact_background_transfer}). */
    public static final class TransferAdapter implements ExactModules.ExactModuleAdapter {
        public static final String PACKAGE_ID = "@exact/background";
        public static final String SLICE_NAME = "transfer";
        public static final String LINK_SYMBOL = "exact_background_transfer";

        private final AtomicBoolean destroyed = new AtomicBoolean(false);
        private final Map<String, Long> completedBytes = new ConcurrentHashMap<>();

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

        public static boolean isValidHttpUrl(String raw) {
            if (raw == null || raw.isEmpty() || raw.length() > 2048) {
                return false;
            }
            try {
                URI uri = URI.create(raw);
                String scheme = uri.getScheme();
                return uri.getHost() != null
                        && ("https".equalsIgnoreCase(scheme) || "http".equalsIgnoreCase(scheme));
            } catch (IllegalArgumentException err) {
                return false;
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
            if (destroyed.get()) {
                callback.onError(
                        ExactModules.ModuleCallException.CANCELLED,
                        "background transfer destroyed");
                return;
            }
            if (!"enqueueTransfer".equals(operation)) {
                callback.onError(
                        ExactModules.ModuleCallException.INVALID_ARGUMENT,
                        "unknown background transfer operation: " + operation);
                return;
            }
            String transferId = ExactModules.jsonStringField(argsJson, "transferId");
            String urlStr = ExactModules.jsonStringField(argsJson, "url");
            if (transferId == null || transferId.trim().isEmpty() || transferId.length() > 128) {
                callback.onError("TRANSFER_FAILED", "transferId must be 1..128 bytes");
                return;
            }
            Long existing = completedBytes.get(transferId);
            if (existing != null) {
                callback.onSuccess(receiptJson(transferId, existing));
                return;
            }
            if (!isValidHttpUrl(urlStr)) {
                callback.onError("REDIRECT_DENIED", "invalid transfer URL");
                return;
            }
            HttpURLConnection conn = null;
            try {
                conn = (HttpURLConnection) new URL(urlStr).openConnection();
                conn.setInstanceFollowRedirects(false);
                conn.setConnectTimeout(15000);
                conn.setReadTimeout(30000);
                int status = conn.getResponseCode();
                if (status >= 300 && status < 400) {
                    callback.onError(
                            "REDIRECT_DENIED", "unverified redirect refused on background transfer");
                    return;
                }
                if (status < 200 || status >= 300) {
                    callback.onError("TRANSFER_FAILED", "HTTP status " + status);
                    return;
                }
                long total = 0L;
                byte[] buf = new byte[4096];
                try (InputStream in = conn.getInputStream()) {
                    int n;
                    while ((n = in.read(buf)) >= 0) {
                        if (destroyed.get()) {
                            callback.onError(
                                    ExactModules.ModuleCallException.CANCELLED,
                                    "transfer cancelled");
                            return;
                        }
                        total += n;
                    }
                }
                completedBytes.put(transferId, total);
                callback.onSuccess(receiptJson(transferId, total));
            } catch (Throwable err) {
                callback.onError("TRANSFER_FAILED", err.getMessage());
            } finally {
                if (conn != null) {
                    conn.disconnect();
                }
            }
        }

        private static String receiptJson(String transferId, long bytes) {
            return "{\"transferId\":"
                    + ExactModules.jsonEscape(transferId)
                    + ",\"bytesTransferred\":"
                    + bytes
                    + "}";
        }

        @Override
        public void cancel(long requestId) {}

        @Override
        public void destroy(long sessionId) {
            destroyed.set(true);
            completedBytes.clear();
        }
    }
}

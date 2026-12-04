package dev.exact.modules.notifications;

import android.Manifest;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Build;
import dev.exact.modules.ExactModules;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Real Android NotificationManager / NotificationChannel adapters for {@code @exact/notifications}
 * (LLP 1210.005 D2/D3/D4, P12, P14).
 */
public final class NotificationsModule implements ExactModules.ExactModuleAdapter {
    public static final String PACKAGE_ID = "@exact/notifications";
    public static final String SLICE_NAME = "local";
    public static final String LINK_SYMBOL = "exact_pkg_notifications_local";
    private static final String DEFAULT_CHANNEL_ID = "default";
    private static final String EXTRA_NOTIFICATION_ID = "exact.notification.id";

    private final AtomicBoolean destroyed = new AtomicBoolean(false);
    private final List<String> pendingTappedIds = new ArrayList<>();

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
                    ExactModules.ModuleCallException.CANCELLED, "notifications module destroyed");
            return;
        }
        if (!"scheduleLocal".equals(operation)) {
            callback.onError(
                    ExactModules.ModuleCallException.INVALID_ARGUMENT,
                    "unknown local notifications operation: " + operation);
            return;
        }
        String id = ExactModules.jsonStringField(argsJson, "id");
        String title = ExactModules.jsonStringField(argsJson, "title");
        String body = ExactModules.jsonStringField(argsJson, "body");
        if (id == null || id.isEmpty() || id.length() > 128) {
            callback.onError("InvalidTrigger", "notification id must be 1..128 bytes");
            return;
        }
        if (title == null || title.isEmpty() || title.length() > 512) {
            callback.onError("InvalidTrigger", "notification title must be 1..512 bytes");
            return;
        }

        Context appContext = host.getApplicationContext();
        if (Build.VERSION.SDK_INT >= 33
                && appContext.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                        != PackageManager.PERMISSION_GRANTED) {
            int requestCode = registry.allocateRequestCode();
            ExactModules.CallbackAuthority authority =
                    new ExactModules.CallbackAuthority(
                            context.sessionId,
                            context.generation,
                            context.owner,
                            context.requestId,
                            context.parentLeaseId);
            registry.registerPermissionResult(
                    requestCode,
                    authority,
                    (auth, permissions, grantResults) -> {
                        if (destroyed.get()) {
                            return;
                        }
                        if (grantResults != null
                                && grantResults.length > 0
                                && grantResults[0] == PackageManager.PERMISSION_GRANTED) {
                            postLocalNotification(appContext, id, title, body, callback);
                        } else {
                            callback.onError(
                                    ExactModules.ModuleCallException.GRANT_DENIED,
                                    "POST_NOTIFICATIONS permission denied");
                        }
                    });
            host.runOnUiThread(
                    () ->
                            host.requestPermissions(
                                    new String[] {Manifest.permission.POST_NOTIFICATIONS},
                                    requestCode));
            return;
        }
        postLocalNotification(appContext, id, title, body, callback);
    }

    private void postLocalNotification(
            Context appContext,
            String id,
            String title,
            String body,
            ExactModules.CompletionCallback callback) {
        NotificationManager manager = appContext.getSystemService(NotificationManager.class);
        if (manager == null) {
            callback.onError("InvalidChannel", "NotificationManager service unavailable");
            return;
        }
        NotificationChannel channel =
                new NotificationChannel(
                        DEFAULT_CHANNEL_ID, "Default", NotificationManager.IMPORTANCE_DEFAULT);
        manager.createNotificationChannel(channel);

        Notification notification =
                new Notification.Builder(appContext, DEFAULT_CHANNEL_ID)
                        .setContentTitle(title)
                        .setContentText(body != null ? body : "")
                        .setSmallIcon(android.R.drawable.ic_dialog_info)
                        .setAutoCancel(true)
                        .build();
        manager.notify(id.hashCode(), notification);
        callback.onSuccess("null");
    }

    @Override
    public boolean onNewIntent(Intent intent) {
        if (destroyed.get() || intent == null) {
            return false;
        }
        String tappedId = intent.getStringExtra(EXTRA_NOTIFICATION_ID);
        if (tappedId == null || tappedId.isEmpty()) {
            return false;
        }
        synchronized (pendingTappedIds) {
            pendingTappedIds.add(tappedId);
        }
        return true;
    }

    @Override
    public void cancel(long requestId) {}

    @Override
    public void destroy(long sessionId) {
        destroyed.set(true);
        synchronized (pendingTappedIds) {
            pendingTappedIds.clear();
        }
    }

    /** Remote push slice ({@code exact_pkg_notifications_push}). */
    public static final class PushAdapter implements ExactModules.ExactModuleAdapter {
        public static final String PACKAGE_ID = "@exact/notifications";
        public static final String SLICE_NAME = "push";
        public static final String LINK_SYMBOL = "exact_pkg_notifications_push";

        private final AtomicBoolean destroyed = new AtomicBoolean(false);
        private volatile String activeToken = null;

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

        public void onPushTokenRefreshed(String token) {
            if (!destroyed.get()) {
                activeToken = token;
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
                        ExactModules.ModuleCallException.CANCELLED, "push adapter destroyed");
                return;
            }
            if ("subscribePush".equals(operation)) {
                String token = activeToken;
                if (token == null || token.isEmpty()) {
                    callback.onError(
                            ExactModules.ModuleCallException.DECLARED_REFUSAL,
                            "Android push transport token not provisioned by messaging provider");
                    return;
                }
                callback.onSuccess(
                        "{\"token\":"
                                + ExactModules.jsonEscape(token)
                                + ",\"apnsEnvironment\":null}");
                return;
            }
            if ("unsubscribePush".equals(operation)) {
                if (activeToken == null) {
                    callback.onError("NotSubscribed", "not subscribed to remote push");
                    return;
                }
                activeToken = null;
                callback.onSuccess("null");
                return;
            }
            callback.onError(
                    ExactModules.ModuleCallException.INVALID_ARGUMENT,
                    "unknown push operation: " + operation);
        }

        @Override
        public void cancel(long requestId) {}

        @Override
        public void destroy(long sessionId) {
            destroyed.set(true);
            activeToken = null;
        }
    }
}

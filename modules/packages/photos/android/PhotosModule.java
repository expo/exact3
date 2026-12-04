package dev.exact.modules.photos;

import android.app.Activity;
import android.content.ClipData;
import android.content.ContentResolver;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.provider.MediaStore;
import dev.exact.modules.ExactModules;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Real Android Photo Picker / Camera Capture / MediaStore adapters for {@code @exact/photos}
 * (LLP 1210.005 D2/D3/D4, P12, P14).
 */
public final class PhotosModule implements ExactModules.ExactModuleAdapter {
    public static final String PACKAGE_ID = "@exact/photos";
    public static final String SLICE_NAME = "picker";
    public static final String LINK_SYMBOL = "exact_pkg_photos_picker";
    public static final int MAX_UPLOAD_BYTES = 4 * 1024 * 1024;
    public static final int MAX_PICK_ASSETS = 64;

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

    /** Mirrors {@code validate_android_media_uri} in Rust to block arbitrary content:// reads. */
    public static String validateMediaUri(String uri) {
        if (uri == null
                || uri.contains("..")
                || uri.contains("?")
                || uri.contains("#")
                || uri.contains("\\")) {
            return null;
        }
        if (uri.startsWith("content://media/external/images/media/")) {
            String id = uri.substring("content://media/external/images/media/".length());
            return isAsciiDigits(id) ? "image" : null;
        }
        if (uri.startsWith("content://media/external/video/media/")) {
            String id = uri.substring("content://media/external/video/media/".length());
            return isAsciiDigits(id) ? "video" : null;
        }
        if (uri.startsWith("content://media/picker/")) {
            String rest = uri.substring("content://media/picker/".length());
            String[] segs = rest.split("/");
            if (segs.length >= 3
                    && "com.android.providers.media.photopicker".equals(segs[1])
                    && isAsciiDigits(segs[segs.length - 1])) {
                return "image";
            }
        }
        return null;
    }

    private static boolean isAsciiDigits(String value) {
        if (value == null || value.isEmpty()) {
            return false;
        }
        for (int i = 0; i < value.length(); i++) {
            char c = value.charAt(i);
            if (c < '0' || c > '9') {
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
        if (!"pickMedia".equals(operation)) {
            callback.onError(
                    ExactModules.ModuleCallException.INVALID_ARGUMENT,
                    "unknown picker operation: " + operation);
            return;
        }
        if (!context.foreground
                || (!context.userActivation
                        && context.origin != ExactModules.CallOrigin.USER_GESTURE)) {
            callback.onError(
                    ExactModules.ModuleCallException.GRANT_DENIED,
                    "pickMedia requires foreground user activation");
            return;
        }

        final int requestCode;
        synchronized (lock) {
            if (destroyed) {
                callback.onError(
                        ExactModules.ModuleCallException.CANCELLED, "photos picker destroyed");
                return;
            }
            if (activeRequestId != null) {
                callback.onError(
                        ExactModules.ModuleCallException.BUSY, "photo picker is already active");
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
                (auth, resultCode, data) -> finishPicker(auth.requestId, resultCode, data));

        boolean capture = ExactModules.jsonBoolField(argsJson, "capture", false);
        Intent intent;
        if (capture) {
            intent = new Intent(MediaStore.ACTION_IMAGE_CAPTURE);
        } else if (Build.VERSION.SDK_INT >= 33) {
            intent = new Intent(MediaStore.ACTION_PICK_IMAGES);
            intent.putExtra(MediaStore.EXTRA_PICK_IMAGES_MAX, MAX_PICK_ASSETS);
        } else {
            intent = new Intent(Intent.ACTION_PICK, MediaStore.Images.Media.EXTERNAL_CONTENT_URI);
            intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
        }

        host.runOnUiThread(
                () -> {
                    try {
                        host.startActivityForResult(intent, requestCode);
                    } catch (Throwable err) {
                        ExactModules.CompletionCallback failed = takeActive(context.requestId);
                        if (failed != null) {
                            failed.onError(
                                    "Cancelled",
                                    "failed to launch photo picker: " + err.getMessage());
                        }
                    }
                });
    }

    private void finishPicker(long requestId, int resultCode, Intent data) {
        ExactModules.CompletionCallback cb = takeActive(requestId);
        if (cb == null) {
            return;
        }
        if (resultCode != Activity.RESULT_OK || data == null) {
            cb.onError("Cancelled", "photo picker cancelled");
            return;
        }
        List<String> uris = new ArrayList<>();
        ClipData clip = data.getClipData();
        if (clip != null) {
            int count = Math.min(clip.getItemCount(), MAX_PICK_ASSETS);
            for (int i = 0; i < count; i++) {
                Uri u = clip.getItemAt(i).getUri();
                if (u != null) {
                    uris.add(u.toString());
                }
            }
        } else if (data.getData() != null) {
            uris.add(data.getData().toString());
        }
        if (uris.isEmpty()) {
            cb.onError("Cancelled", "no media returned");
            return;
        }
        StringBuilder out = new StringBuilder("[");
        boolean first = true;
        for (String uri : uris) {
            String kind = validateMediaUri(uri);
            if (kind == null) {
                cb.onError("UnsafeMediaUri", "rejected untrusted URI: " + uri);
                return;
            }
            if (!first) {
                out.append(',');
            }
            first = false;
            out.append("{\"id\":")
                    .append(ExactModules.jsonEscape(uri))
                    .append(",\"kind\":")
                    .append(ExactModules.jsonEscape(kind))
                    .append('}');
        }
        out.append(']');
        cb.onSuccess(out.toString());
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
            cb.onError("Cancelled", "photo pick cancelled");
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
            cb.onError("Cancelled", "photos picker destroyed");
        }
    }

    /** Full photo library query slice ({@code exact_pkg_photos_library}). */
    public static final class LibraryAdapter implements ExactModules.ExactModuleAdapter {
        public static final String PACKAGE_ID = "@exact/photos";
        public static final String SLICE_NAME = "library";
        public static final String LINK_SYMBOL = "exact_pkg_photos_library";
        private static final int MAX_LIBRARY_ASSETS = 500;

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
                callback.onError(
                        ExactModules.ModuleCallException.CANCELLED, "photos library destroyed");
                return;
            }
            if (!"queryLibrary".equals(operation)) {
                callback.onError(
                        ExactModules.ModuleCallException.INVALID_ARGUMENT,
                        "unknown library operation: " + operation);
                return;
            }
            ContentResolver resolver = host.getApplicationContext().getContentResolver();
            StringBuilder out = new StringBuilder("[");
            int count = 0;
            try {
                count =
                        appendMediaRows(
                                resolver,
                                MediaStore.Images.Media.EXTERNAL_CONTENT_URI,
                                "content://media/external/images/media/",
                                "image",
                                out,
                                count);
                appendMediaRows(
                        resolver,
                        MediaStore.Video.Media.EXTERNAL_CONTENT_URI,
                        "content://media/external/video/media/",
                        "video",
                        out,
                        count);
            } catch (SecurityException err) {
                callback.onError("GrantDenied", "MediaStore read permission denied");
                return;
            }
            out.append(']');
            callback.onSuccess(out.toString());
        }

        private int appendMediaRows(
                ContentResolver resolver,
                Uri collection,
                String uriPrefix,
                String kind,
                StringBuilder out,
                int currentCount) {
            if (currentCount >= MAX_LIBRARY_ASSETS) {
                return currentCount;
            }
            String[] projection = new String[] {MediaStore.MediaColumns._ID};
            try (Cursor cursor =
                    resolver.query(
                            collection,
                            projection,
                            null,
                            null,
                            MediaStore.MediaColumns.DATE_ADDED + " DESC")) {
                if (cursor == null) {
                    return currentCount;
                }
                int idCol = cursor.getColumnIndex(MediaStore.MediaColumns._ID);
                while (idCol >= 0 && cursor.moveToNext() && currentCount < MAX_LIBRARY_ASSETS) {
                    long id = cursor.getLong(idCol);
                    String uri = uriPrefix + id;
                    if (currentCount > 0) {
                        out.append(',');
                    }
                    out.append("{\"id\":")
                            .append(ExactModules.jsonEscape(uri))
                            .append(",\"kind\":")
                            .append(ExactModules.jsonEscape(kind))
                            .append('}');
                    currentCount++;
                }
            }
            return currentCount;
        }

        @Override
        public void cancel(long requestId) {}

        @Override
        public void destroy(long sessionId) {
            destroyed.set(true);
        }
    }
}

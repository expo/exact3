package dev.exact.modules.clipboard;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import dev.exact.modules.ExactModules;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.regex.Pattern;

/**
 * Real Android ClipboardManager adapter for {@code @exact/clipboard}
 * (LLP 1210.005 D2/D3/D4, P12, P14).
 */
public final class ClipboardModule implements ExactModules.ExactModuleAdapter {
    public static final String PACKAGE_ID = "@exact/clipboard";
    public static final String SLICE_NAME = "core";
    public static final String LINK_SYMBOL = "exact_clipboard_core";
    public static final int MAX_CLIPBOARD_BYTES = 64 * 1024 * 1024;

    private static final Pattern DROP_BODY =
            Pattern.compile(
                    "<(script|style|iframe|object|embed|svg)\\b[^>]*>[\\s\\S]*?</\\1>",
                    Pattern.CASE_INSENSITIVE);
    private static final Pattern DROP_VOID =
            Pattern.compile(
                    "<(script|style|iframe|object|embed|svg)\\b[^>]*?/?>",
                    Pattern.CASE_INSENSITIVE);
    private static final Pattern EVENT_HANDLER =
            Pattern.compile(
                    "\\son[a-zA-Z]+\\s*=\\s*(\"[^\"]*\"|'[^']*'|[^\\s>]+)",
                    Pattern.CASE_INSENSITIVE);
    private static final Pattern UNSAFE_SCHEME =
            Pattern.compile("(javascript|vbscript|data\\s*:\\s*text/html):", Pattern.CASE_INSENSITIVE);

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

    public static String sanitizeHtml(String input) {
        String step1 = DROP_BODY.matcher(input).replaceAll("");
        String step2 = DROP_VOID.matcher(step1).replaceAll("");
        String step3 = EVENT_HANDLER.matcher(step2).replaceAll("");
        return UNSAFE_SCHEME.matcher(step3).replaceAll("");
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
            callback.onError(ExactModules.ModuleCallException.CANCELLED, "clipboard destroyed");
            return;
        }
        if (!context.foreground) {
            callback.onError("PERMISSION_DENIED", "clipboard requires a foreground session");
            return;
        }
        Context appContext = host.getApplicationContext();
        ClipboardManager manager = appContext.getSystemService(ClipboardManager.class);
        if (manager == null) {
            callback.onError("PERMISSION_DENIED", "ClipboardManager service unavailable");
            return;
        }

        if ("readText".equals(operation)) {
            if (!manager.hasPrimaryClip()) {
                callback.onSuccess("{\"text\":null}");
                return;
            }
            ClipData clip = manager.getPrimaryClip();
            if (clip == null || clip.getItemCount() == 0) {
                callback.onSuccess("{\"text\":null}");
                return;
            }
            CharSequence seq = clip.getItemAt(0).coerceToText(appContext);
            String text = seq != null ? seq.toString() : null;
            callback.onSuccess("{\"text\":" + ExactModules.jsonEscape(text) + "}");
            return;
        }

        if ("writeText".equals(operation)) {
            String text = ExactModules.jsonStringField(argsJson, "text");
            if (text == null) {
                callback.onError(
                        ExactModules.ModuleCallException.INVALID_ARGUMENT, "text is required");
                return;
            }
            if (text.getBytes(StandardCharsets.UTF_8).length > MAX_CLIPBOARD_BYTES) {
                callback.onError("PAYLOAD_TOO_LARGE", "clipboard text exceeds 64 MiB");
                return;
            }
            manager.setPrimaryClip(ClipData.newPlainText("exact", text));
            callback.onSuccess("null");
            return;
        }

        if ("writeHtml".equals(operation)) {
            String rawHtml = ExactModules.jsonStringField(argsJson, "html");
            if (rawHtml == null) {
                callback.onError(
                        ExactModules.ModuleCallException.INVALID_ARGUMENT, "html is required");
                return;
            }
            if (rawHtml.getBytes(StandardCharsets.UTF_8).length > MAX_CLIPBOARD_BYTES) {
                callback.onError("PAYLOAD_TOO_LARGE", "clipboard HTML exceeds 64 MiB");
                return;
            }
            String clean = sanitizeHtml(rawHtml);
            String plain = clean.replaceAll("<[^>]+>", "");
            manager.setPrimaryClip(ClipData.newHtmlText("exact", plain, clean));
            callback.onSuccess(ExactModules.jsonEscape(clean));
            return;
        }

        callback.onError(
                ExactModules.ModuleCallException.INVALID_ARGUMENT,
                "unknown clipboard operation: " + operation);
    }

    @Override
    public void cancel(long requestId) {}

    @Override
    public void destroy(long sessionId) {
        destroyed.set(true);
    }
}

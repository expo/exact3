// Zero-dependency Android SDK JNI bridge matching `Java_dev_exact_sdui_ExactSduiBridge_native*`
// in `libsdui_android.so` for standalone javac/d8/aapt2 showcase builds (`LLP 1210.000`, `LLP 1020`).
package dev.exact.sdui;

import android.app.Dialog;
import android.content.Context;
import android.os.Build;
import android.view.ViewGroup;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import java.io.ByteArrayInputStream;
import java.nio.charset.StandardCharsets;
import java.util.Collections;
import java.util.UUID;

public final class ExactSduiBridge implements AutoCloseable {
    public static final int OK = 0;
    public static final int ERR_INVALID_ARG = -1;
    public static final int ERR_PROFILE_MISMATCH = -2;
    public static final int ERR_BUDGET_EXCEEDED = -3;
    public static final int ERR_INVALID_DATA = -4;
    public static final int ERR_BUFFER_TOO_SMALL = -5;
    public static final int ERR_QUARANTINED = -6;

    private static final String ARTIFACT_CSP =
        "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; "
            + "img-src 'none'; font-src data:; connect-src 'none'; frame-src 'none'; "
            + "object-src 'none'; base-uri 'none'; form-action 'none'";

    private long handle;
    private Dialog activeSheet;

    public ExactSduiBridge(long sessionId, long envelopeDigest, float viewportHeightPx) {
        this.handle = nativeCreateHost(sessionId, envelopeDigest, viewportHeightPx);
    }

    public static void loadLibrary(String name) {
        System.loadLibrary(name);
    }

    public int setQuarantinePath(String path) {
        return nativeSetQuarantinePath(handle, path);
    }

    public int registerComponent(String name) {
        return nativeRegisterComponent(handle, name);
    }

    public int registerAction(String name) {
        return nativeRegisterAction(handle, name);
    }

    public int mountSandboxedWidget(
        int arenaId, long messageId, long widgetHash, byte[] frame, String fallback
    ) {
        return nativeMountX3wdWidget(handle, arenaId, messageId, widgetHash, frame, fallback);
    }

    public int unmountArena(int arenaId) {
        return nativeUnmountArena(handle, arenaId);
    }

    public int setWidgetNumberCell(int arenaId, int cellIdx, double value) {
        return nativeSetNumberCell(handle, arenaId, cellIdx, value);
    }

    public int setWidgetBoolCell(int arenaId, int cellIdx, boolean value) {
        return nativeSetBoolCell(handle, arenaId, cellIdx, value);
    }

    public int setWidgetStringCell(int arenaId, int cellIdx, String value) {
        return nativeSetStringCell(handle, arenaId, cellIdx, value);
    }

    public int pressWidgetNode(int arenaId, int nodeIdx, boolean userGesture) {
        return nativePressNode(handle, arenaId, nodeIdx, userGesture);
    }

    public byte[] takeWidgetEventFramed(int arenaId) {
        return nativeTakeWidgetEvent(handle, arenaId);
    }

    public int deliverRemoteFrame(int arenaId, long streamId, byte[] frame) {
        return nativeDeliverX3rsFrame(handle, arenaId, streamId, frame);
    }

    public int deliverRemoteStream(int arenaId, long streamId, byte[] stream) {
        return nativeDeliverX3rsStream(handle, arenaId, streamId, stream);
    }

    public int remotePushBegin(int arenaId, long streamId, long epoch) {
        return nativeRemotePushBegin(handle, arenaId, streamId, epoch);
    }

    public int remotePushFeed(int arenaId, long streamId, byte[] chunk, int[] outCounts) {
        return nativeRemotePushFeed(handle, arenaId, streamId, chunk, outCounts);
    }

    public int remoteResumeCursor(int arenaId, long[] outCursor) {
        return nativeRemoteResumeCursor(handle, arenaId, outCursor);
    }

    public byte[] invokeServerActionFramed(int arenaId, int nodeIdx) {
        return nativeInvokeServerAction(handle, arenaId, nodeIdx);
    }

    public int setRemoteIslandNumber(
        int arenaId, String component, String slot, String key, double value
    ) {
        return nativeSetRemoteIslandNumber(handle, arenaId, component, slot, key, value);
    }

    public Double getRemoteIslandNumber(int arenaId, String component, String slot, String key) {
        double value = nativeGetRemoteIslandNumber(handle, arenaId, component, slot, key);
        return Double.isNaN(value) ? null : value;
    }

    public byte[] lowerChartVectorWire(int arenaId, int chartIdx, float width, float height) {
        return nativeLowerChart(handle, arenaId, chartIdx, width, height);
    }

    public byte[] copyLastTextsJson() {
        return nativeCopyLastTextsJson(handle);
    }

    public byte[] copyProjectedSceneJson() {
        return nativeCopyProjectedSceneJson(handle);
    }

    public byte[] copyArenaProjectedSceneJson(int arenaId) {
        return nativeCopyArenaProjectedSceneJson(handle, arenaId);
    }

    public byte[] copyArenaProjectedSceneBin(int arenaId, int sinceRevision) {
        return nativeCopyArenaProjectedSceneBin(handle, arenaId, sinceRevision);
    }

    public byte[] copyArenaLeafScene(int arenaId, int nodeIdx, float fontSizePt) {
        return nativeCopyArenaLeafScene(handle, arenaId, nodeIdx, fontSizePt);
    }

    public void openArtifactSheet(Context context, String artifactId, final String htmlDocument) {
        dismissArtifactSheet();
        nativeOpenArtifactSheet(handle, artifactId, false);
        String nonce = UUID.randomUUID().toString().replace("-", "").substring(0, 16);
        final String docUrl = "https://w-" + nonce + ".exact.invalid/index.html";

        final WebView webView = new WebView(context);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            webView.setRendererPriorityPolicy(WebView.RENDERER_PRIORITY_BOUND, true);
        }
        WebSettings settings = webView.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        settings.setDomStorageEnabled(false);
        settings.setDatabaseEnabled(false);
        settings.setGeolocationEnabled(false);
        settings.setSupportMultipleWindows(false);
        webView.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                return true;
            }

            @Override
            public WebResourceResponse shouldInterceptRequest(
                WebView view, WebResourceRequest request
            ) {
                if (docUrl.equals(request.getUrl().toString())) {
                    return new WebResourceResponse(
                        "text/html",
                        "utf-8",
                        200,
                        "OK",
                        Collections.singletonMap("Content-Security-Policy", ARTIFACT_CSP),
                        new ByteArrayInputStream(htmlDocument.getBytes(StandardCharsets.UTF_8))
                    );
                }
                return new WebResourceResponse(
                    "text/plain",
                    "utf-8",
                    403,
                    "Forbidden",
                    Collections.<String, String>emptyMap(),
                    new ByteArrayInputStream(new byte[0])
                );
            }
        });
        webView.loadUrl(docUrl);

        Dialog dialog = new Dialog(context);
        dialog.setTitle("Tier 2b Jailed Artifact");
        dialog.setContentView(
            webView,
            new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                (int) (context.getResources().getDisplayMetrics().heightPixels * 0.6f)
            )
        );
        dialog.setOnDismissListener(d -> {
            webView.destroy();
            nativeDismissArtifactSheet(handle);
            activeSheet = null;
        });
        activeSheet = dialog;
        dialog.show();
    }

    public void dismissArtifactSheet() {
        if (activeSheet != null) {
            activeSheet.dismiss();
            activeSheet = null;
        }
    }

    @Override
    public void close() {
        dismissArtifactSheet();
        if (handle != 0L) {
            nativeDestroyHost(handle);
            handle = 0L;
        }
    }

    public static native long nativeCreateHost(
        long sessionId, long envelopeDigest, float viewportHeightPx
    );
    public static native int nativeSetQuarantinePath(long handle, String path);
    public static native void nativeDestroyHost(long handle);
    public static native int nativeRegisterComponent(long handle, String name);
    public static native int nativeRegisterAction(long handle, String name);
    public static native int nativeMountX3wdWidget(
        long handle, int arenaId, long messageId, long widgetHash, byte[] frame, String fallback
    );
    public static native int nativeUnmountArena(long handle, int arenaId);
    public static native int nativeSetNumberCell(
        long handle, int arenaId, int cellIdx, double value
    );
    public static native int nativeSetBoolCell(
        long handle, int arenaId, int cellIdx, boolean value
    );
    public static native int nativeSetStringCell(
        long handle, int arenaId, int cellIdx, String value
    );
    public static native int nativePressNode(
        long handle, int arenaId, int nodeIdx, boolean userGesture
    );
    public static native byte[] nativeTakeWidgetEvent(long handle, int arenaId);
    public static native int nativeDeliverX3rsFrame(
        long handle, int arenaId, long streamId, byte[] frame
    );
    public static native int nativeDeliverX3rsStream(
        long handle, int arenaId, long streamId, byte[] stream
    );
    public static native int nativeRemotePushBegin(
        long handle, int arenaId, long streamId, long epoch
    );
    public static native int nativeRemotePushFeed(
        long handle, int arenaId, long streamId, byte[] chunk, int[] outCounts
    );
    public static native int nativeRemoteResumeCursor(
        long handle, int arenaId, long[] outCursor
    );
    public static native byte[] nativeInvokeServerAction(long handle, int arenaId, int nodeIdx);
    public static native int nativeSetRemoteIslandNumber(
        long handle, int arenaId, String component, String slot, String key, double value
    );
    public static native double nativeGetRemoteIslandNumber(
        long handle, int arenaId, String component, String slot, String key
    );
    public static native byte[] nativeLowerChart(
        long handle, int arenaId, int chartIdx, float width, float height
    );
    public static native int nativeOpenArtifactSheet(
        long handle, String artifactId, boolean largeDetent
    );
    public static native int nativeDismissArtifactSheet(long handle);
    public static native byte[] nativeCopyLastTextsJson(long handle);
    public static native byte[] nativeCopyProjectedSceneJson(long handle);
    public static native byte[] nativeCopyArenaProjectedSceneJson(long handle, int arenaId);
    public static native byte[] nativeCopyArenaProjectedSceneBin(
        long handle, int arenaId, int sinceRevision
    );
    public static native byte[] nativeCopyArenaLeafScene(
        long handle, int arenaId, int nodeIdx, float fontSizePt
    );
}

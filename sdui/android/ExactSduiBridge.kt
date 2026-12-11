// Opt-in Android JNI & Material BottomSheetDialog host bridge for Exact SDUI
// (`X3RS` + `X3WD` + HWUI runtime VectorScene + Tier 2b jailed artifact sheet, `LLP 1020`, `LLP 1210.000`).
package dev.exact.sdui

import android.content.Context
import android.os.Build
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.webkit.WebViewCompat
import com.google.android.material.bottomsheet.BottomSheetDialog
import java.io.ByteArrayInputStream
import java.util.UUID

class ExactSduiBridge(
    sessionId: Long,
    envelopeDigest: Long,
    viewportHeightPx: Float,
) : AutoCloseable {
    private var handle: Long = nativeCreateHost(sessionId, envelopeDigest, viewportHeightPx)
    private var activeSheet: BottomSheetDialog? = null

    fun setQuarantinePath(path: String): Int = nativeSetQuarantinePath(handle, path)

    fun registerComponent(name: String): Int = nativeRegisterComponent(handle, name)

    fun registerAction(name: String): Int = nativeRegisterAction(handle, name)

    fun mountSandboxedWidget(
        arenaId: Int,
        messageId: Long,
        widgetHash: Long,
        frame: ByteArray,
        fallback: String,
    ): Int = nativeMountX3wdWidget(handle, arenaId, messageId, widgetHash, frame, fallback)

    fun unmountArena(arenaId: Int): Int = nativeUnmountArena(handle, arenaId)

    fun setWidgetNumberCell(arenaId: Int, cellIdx: Int, value: Double): Int =
        nativeSetNumberCell(handle, arenaId, cellIdx, value)

    fun setWidgetBoolCell(arenaId: Int, cellIdx: Int, value: Boolean): Int =
        nativeSetBoolCell(handle, arenaId, cellIdx, value)

    fun setWidgetStringCell(arenaId: Int, cellIdx: Int, value: String): Int =
        nativeSetStringCell(handle, arenaId, cellIdx, value)

    fun pressWidgetNode(arenaId: Int, nodeIdx: Int, userGesture: Boolean): Int =
        nativePressNode(handle, arenaId, nodeIdx, userGesture)

    /** Status-framed `[i32_le status][length-prefixed WidgetEvent if len > 4]`. */
    fun takeWidgetEventFramed(arenaId: Int): ByteArray =
        nativeTakeWidgetEvent(handle, arenaId)

    fun deliverRemoteFrame(arenaId: Int, streamId: Long, frame: ByteArray): Int =
        nativeDeliverX3rsFrame(handle, arenaId, streamId, frame)

    fun deliverRemoteStream(arenaId: Int, streamId: Long, stream: ByteArray): Int =
        nativeDeliverX3rsStream(handle, arenaId, streamId, stream)

    fun remotePushBegin(arenaId: Int, streamId: Long, epoch: Long): Int =
        nativeRemotePushBegin(handle, arenaId, streamId, epoch)

    /** Feed binary push bytes; writes `[applied, keepalives]` into `outCounts` (len >= 2). */
    fun remotePushFeed(
        arenaId: Int,
        streamId: Long,
        chunk: ByteArray,
        outCounts: IntArray,
    ): Int = nativeRemotePushFeed(handle, arenaId, streamId, chunk, outCounts)

    /** Read committed cursor into `outCursor` (len >= 4): `[hasSkeleton, epoch, skeletonId, lastSeq]`. */
    fun remoteResumeCursor(arenaId: Int, outCursor: LongArray): Int =
        nativeRemoteResumeCursor(handle, arenaId, outCursor)

    /** Status-framed `[i32_le status][u64_le digest][u16_le name_len][name_utf8]` on status 0. */
    fun invokeServerActionFramed(arenaId: Int, nodeIdx: Int): ByteArray =
        nativeInvokeServerAction(handle, arenaId, nodeIdx)

    fun setRemoteIslandNumber(
        arenaId: Int,
        component: String,
        slot: String,
        key: String,
        value: Double,
    ): Int = nativeSetRemoteIslandNumber(handle, arenaId, component, slot, key, value)

    fun getRemoteIslandNumber(
        arenaId: Int,
        component: String,
        slot: String,
        key: String,
    ): Double? {
        val value = nativeGetRemoteIslandNumber(handle, arenaId, component, slot, key)
        return if (value.isNaN()) null else value
    }

    fun lowerChartVectorWire(arenaId: Int, chartIdx: Int, width: Float, height: Float): ByteArray? =
        nativeLowerChart(handle, arenaId, chartIdx, width, height)

    fun copyLastTextsJson(): ByteArray? = nativeCopyLastTextsJson(handle)

    fun copyProjectedSceneJson(): ByteArray? = nativeCopyProjectedSceneJson(handle)

    fun copyArenaProjectedSceneJson(arenaId: Int): ByteArray? =
        nativeCopyArenaProjectedSceneJson(handle, arenaId)

    fun copyArenaProjectedSceneBin(arenaId: Int, sinceRevision: Int = 0): ByteArray? =
        nativeCopyArenaProjectedSceneBin(handle, arenaId, sinceRevision)

    fun copyArenaLeafScene(arenaId: Int, nodeIdx: Int, fontSizePt: Float = 17f): ByteArray? =
        nativeCopyArenaLeafScene(handle, arenaId, nodeIdx, fontSizePt)

    /**
     * Present one ephemeral jailed Android WebView in a Material BottomSheetDialog (`LLP 1020` §1-§2).
     * Zero live WebViews are ever mounted inside recycled chat list rows.
     */
    fun openArtifactSheet(
        context: Context,
        artifactId: String,
        htmlDocument: String,
        largeDetent: Boolean = false,
        onWidgetEvent: (String) -> Unit,
    ) {
        dismissArtifactSheet()
        nativeOpenArtifactSheet(handle, artifactId, largeDetent)
        val nonce = UUID.randomUUID().toString().replace("-", "").take(16)
        val syntheticOrigin = "https://w-$nonce.exact.invalid"
        val docUrl = "$syntheticOrigin/index.html"

        val webView = WebView(context).apply {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                setRendererPriorityPolicy(WebView.RENDERER_PRIORITY_BOUND, true)
            }
            settings.apply {
                javaScriptEnabled = true
                allowFileAccess = false
                allowContentAccess = false
                domStorageEnabled = false
                databaseEnabled = false
                setGeolocationEnabled(false)
                setSupportMultipleWindows(false)
            }
            webViewClient = object : WebViewClient() {
                override fun shouldOverrideUrlLoading(
                    view: WebView,
                    request: WebResourceRequest,
                ): Boolean = true

                override fun shouldInterceptRequest(
                    view: WebView,
                    request: WebResourceRequest,
                ): WebResourceResponse {
                    return if (request.url.toString() == docUrl) {
                        WebResourceResponse(
                            "text/html",
                            "utf-8",
                            200,
                            "OK",
                            mapOf("Content-Security-Policy" to ARTIFACT_CSP),
                            ByteArrayInputStream(htmlDocument.toByteArray(Charsets.UTF_8)),
                        )
                    } else {
                        WebResourceResponse(
                            "text/plain",
                            "utf-8",
                            403,
                            "Forbidden",
                            emptyMap(),
                            ByteArrayInputStream(ByteArray(0)),
                        )
                    }
                }
            }
        }
        WebViewCompat.addWebMessageListener(
            webView,
            "exactArtifactBridge",
            setOf(syntheticOrigin),
        ) { _, message, sourceOrigin, isMainFrame, _ ->
            if (isMainFrame && sourceOrigin.toString() == syntheticOrigin) {
                val data = message.data ?: return@addWebMessageListener
                if (data.toByteArray(Charsets.UTF_8).size <= 4096) {
                    onWidgetEvent(data)
                }
            }
        }
        webView.loadUrl(docUrl)

        val dialog = BottomSheetDialog(context).apply {
            setContentView(webView)
            setOnDismissListener {
                webView.destroy()
                nativeDismissArtifactSheet(handle)
                activeSheet = null
            }
        }
        activeSheet = dialog
        dialog.show()
    }

    fun dismissArtifactSheet() {
        activeSheet?.dismiss()
        activeSheet = null
    }

    override fun close() {
        dismissArtifactSheet()
        if (handle != 0L) {
            nativeDestroyHost(handle)
            handle = 0L
        }
    }

    companion object {
        const val OK: Int = 0
        const val ERR_INVALID_ARG: Int = -1
        const val ERR_PROFILE_MISMATCH: Int = -2
        const val ERR_BUDGET_EXCEEDED: Int = -3
        const val ERR_INVALID_DATA: Int = -4
        const val ERR_BUFFER_TOO_SMALL: Int = -5
        const val ERR_QUARANTINED: Int = -6

        private const val ARTIFACT_CSP =
            "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; " +
                "img-src data:image/png data:image/jpeg data:image/webp data:image/gif; " +
                "font-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; " +
                "base-uri 'none'; form-action 'none'"

        fun loadLibrary(name: String = "sdui_android") {
            System.loadLibrary(name)
        }

        @JvmStatic external fun nativeCreateHost(sessionId: Long, envelopeDigest: Long, viewportHeightPx: Float): Long
        @JvmStatic external fun nativeSetQuarantinePath(handle: Long, path: String): Int
        @JvmStatic external fun nativeDestroyHost(handle: Long)
        @JvmStatic external fun nativeRegisterComponent(handle: Long, name: String): Int
        @JvmStatic external fun nativeRegisterAction(handle: Long, name: String): Int
        @JvmStatic external fun nativeMountX3wdWidget(
            handle: Long,
            arenaId: Int,
            messageId: Long,
            widgetHash: Long,
            frame: ByteArray,
            fallback: String,
        ): Int
        @JvmStatic external fun nativeUnmountArena(handle: Long, arenaId: Int): Int
        @JvmStatic external fun nativeSetNumberCell(handle: Long, arenaId: Int, cellIdx: Int, value: Double): Int
        @JvmStatic external fun nativeSetBoolCell(handle: Long, arenaId: Int, cellIdx: Int, value: Boolean): Int
        @JvmStatic external fun nativeSetStringCell(handle: Long, arenaId: Int, cellIdx: Int, value: String): Int
        @JvmStatic external fun nativePressNode(handle: Long, arenaId: Int, nodeIdx: Int, userGesture: Boolean): Int
        @JvmStatic external fun nativeTakeWidgetEvent(handle: Long, arenaId: Int): ByteArray
        @JvmStatic external fun nativeDeliverX3rsFrame(handle: Long, arenaId: Int, streamId: Long, frame: ByteArray): Int
        @JvmStatic external fun nativeDeliverX3rsStream(handle: Long, arenaId: Int, streamId: Long, stream: ByteArray): Int
        @JvmStatic external fun nativeRemotePushBegin(handle: Long, arenaId: Int, streamId: Long, epoch: Long): Int
        @JvmStatic external fun nativeRemotePushFeed(
            handle: Long,
            arenaId: Int,
            streamId: Long,
            chunk: ByteArray,
            outCounts: IntArray,
        ): Int
        @JvmStatic external fun nativeRemoteResumeCursor(handle: Long, arenaId: Int, outCursor: LongArray): Int
        @JvmStatic external fun nativeInvokeServerAction(handle: Long, arenaId: Int, nodeIdx: Int): ByteArray
        @JvmStatic external fun nativeSetRemoteIslandNumber(
            handle: Long,
            arenaId: Int,
            component: String,
            slot: String,
            key: String,
            value: Double,
        ): Int
        @JvmStatic external fun nativeGetRemoteIslandNumber(
            handle: Long,
            arenaId: Int,
            component: String,
            slot: String,
            key: String,
        ): Double
        @JvmStatic external fun nativeLowerChart(
            handle: Long,
            arenaId: Int,
            chartIdx: Int,
            width: Float,
            height: Float,
        ): ByteArray?
        @JvmStatic external fun nativeOpenArtifactSheet(handle: Long, artifactId: String, largeDetent: Boolean): Int
        @JvmStatic external fun nativeDismissArtifactSheet(handle: Long): Int
        @JvmStatic external fun nativeCopyLastTextsJson(handle: Long): ByteArray?
        @JvmStatic external fun nativeCopyProjectedSceneJson(handle: Long): ByteArray?
        @JvmStatic external fun nativeCopyArenaProjectedSceneJson(handle: Long, arenaId: Int): ByteArray?
        @JvmStatic external fun nativeCopyArenaProjectedSceneBin(
            handle: Long,
            arenaId: Int,
            sinceRevision: Int,
        ): ByteArray?
        @JvmStatic external fun nativeCopyArenaLeafScene(
            handle: Long,
            arenaId: Int,
            nodeIdx: Int,
            fontSizePt: Float,
        ): ByteArray?
    }
}

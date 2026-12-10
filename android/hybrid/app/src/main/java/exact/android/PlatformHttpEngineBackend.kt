package exact.android

import android.content.Context
import android.net.http.HttpEngine
import android.net.http.HttpException
import android.net.http.NetworkException
import android.net.http.UploadDataProvider
import android.net.http.UploadDataSink
import android.net.http.UrlRequest
import android.net.http.UrlResponseInfo
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

internal fun classifyNetworkExceptionErrorCode(errorCode: Int): Pair<Int, String> = when (errorCode) {
    NetworkException.ERROR_TIMED_OUT,
    NetworkException.ERROR_CONNECTION_TIMED_OUT,
    -> HTTP_FAIL_TIMEOUT to HTTP_FAIL_CATEGORY_TIMEOUT
    NetworkException.ERROR_QUIC_PROTOCOL_FAILED -> HTTP_FAIL_NETWORK to HTTP_FAIL_CATEGORY_PROTOCOL
    NetworkException.ERROR_HOSTNAME_NOT_RESOLVED,
    NetworkException.ERROR_INTERNET_DISCONNECTED,
    NetworkException.ERROR_NETWORK_CHANGED,
    NetworkException.ERROR_CONNECTION_CLOSED,
    NetworkException.ERROR_CONNECTION_REFUSED,
    NetworkException.ERROR_CONNECTION_RESET,
    NetworkException.ERROR_ADDRESS_UNREACHABLE,
    -> HTTP_FAIL_NETWORK to HTTP_FAIL_CATEGORY_NETWORK
    else -> HTTP_FAIL_NETWORK to HTTP_FAIL_CATEGORY_UNKNOWN
}

internal fun classifyHttpEngineError(error: HttpException): Pair<Int, String> {
    if (error is NetworkException) {
        return classifyNetworkExceptionErrorCode(error.errorCode)
    }
    val category = classifyHttpFailureCategory(error.cause)
    val kind = if (category == HTTP_FAIL_CATEGORY_TIMEOUT) HTTP_FAIL_TIMEOUT else HTTP_FAIL_NETWORK
    return kind to category
}

/**
 * Isolated platform `android.net.http.HttpEngine` backend (HTTP/3 QUIC + HTTP/2 multiplexing +
 * Brotli, zero APK bytes, `LLP 1240.001` D4). Instantiated ONLY behind the runtime SDK check in
 * `HttpTransport.createBackend` so API 29-30 ART verification never resolves `android.net.http.*`.
 */
internal class PlatformHttpEngineBackend(appContext: Context) : HttpBackend {
    private val engine: HttpEngine = HttpEngine.Builder(appContext)
        .setEnableHttp2(true)
        .setEnableQuic(true)
        .setEnableBrotli(true)
        .setEnableHttpCache(HttpEngine.Builder.HTTP_CACHE_DISABLED, 0L)
        .build()

    private val callbackExecutor = Executors.newFixedThreadPool(2) { r ->
        Thread(r, "ExactHttpEngineCb").apply { isDaemon = true }
    }

    override fun execute(
        method: String,
        url: String,
        headers: List<Pair<String, String>>,
        body: ByteArray,
        maxBytes: Int,
        priority: Int,
        onDone: (HttpReply) -> Unit,
    ): HttpCallHandle {
        val finished = AtomicBoolean(false)
        val refusal = java.util.concurrent.atomic.AtomicReference<String?>(null)
        val out = ByteArrayOutputStream(16 * 1024)
        val readBuf = ByteBuffer.allocateDirect(16 * 1024)

        fun deliverOnce(reply: HttpReply) {
            if (finished.compareAndSet(false, true)) {
                onDone(reply)
            }
        }

        val callback = object : UrlRequest.Callback {
            override fun onRedirectReceived(
                request: UrlRequest,
                info: UrlResponseInfo,
                newLocationUrl: String,
            ) {
                refusal.compareAndSet(
                    null,
                    "redirect-admission: the engine must admit the next hop before a redirect; request the destination explicitly",
                )
                request.cancel()
            }

            override fun onResponseStarted(request: UrlRequest, info: UrlResponseInfo) {
                readBuf.clear()
                request.read(readBuf)
            }

            override fun onReadCompleted(
                request: UrlRequest,
                info: UrlResponseInfo,
                byteBuffer: ByteBuffer,
            ) {
                byteBuffer.flip()
                val n = byteBuffer.remaining()
                if (out.size() + n > maxBytes) {
                    refusal.compareAndSet(
                        null,
                        "body-ceiling: ${out.size() + n} bytes exceeds bound $maxBytes",
                    )
                    request.cancel()
                    return
                }
                if (n > 0) {
                    val tmp = ByteArray(n)
                    byteBuffer.get(tmp)
                    out.write(tmp)
                }
                byteBuffer.clear()
                request.read(byteBuffer)
            }

            override fun onSucceeded(request: UrlRequest, info: UrlResponseInfo) {
                val respHeaders = ArrayList<Pair<String, String>>()
                for (entry in info.headers.asList) {
                    respHeaders.add(entry.key to entry.value)
                }
                deliverOnce(HttpReply(info.httpStatusCode, respHeaders, out.toByteArray()))
            }

            override fun onFailed(
                request: UrlRequest,
                info: UrlResponseInfo?,
                error: HttpException,
            ) {
                val msg = refusal.get()
                if (msg != null) {
                    deliverOnce(
                        HttpReply(
                            0,
                            emptyList(),
                            null,
                            HTTP_FAIL_REFUSED,
                            msg,
                            HTTP_FAIL_CATEGORY_REFUSED,
                        ),
                    )
                } else {
                    val (kind, category) = classifyHttpEngineError(error)
                    deliverOnce(
                        HttpReply(
                            0,
                            emptyList(),
                            null,
                            kind,
                            category,
                            category,
                        ),
                    )
                }
            }

            override fun onCanceled(request: UrlRequest, info: UrlResponseInfo?) {
                val msg = refusal.get()
                if (msg != null) {
                    deliverOnce(
                        HttpReply(
                            0,
                            emptyList(),
                            null,
                            HTTP_FAIL_REFUSED,
                            msg,
                            HTTP_FAIL_CATEGORY_REFUSED,
                        ),
                    )
                }
            }
        }

        val builder = engine.newUrlRequestBuilder(url, callbackExecutor, callback)
            .setHttpMethod(method)
            .setPriority(
                when (priority) {
                    HTTP_PRIORITY_HIGH -> UrlRequest.REQUEST_PRIORITY_HIGHEST
                    HTTP_PRIORITY_LOW -> UrlRequest.REQUEST_PRIORITY_LOW
                    else -> UrlRequest.REQUEST_PRIORITY_MEDIUM
                },
            )

        var hasContentType = false
        for ((k, v) in headers) {
            if (k.equals("content-type", ignoreCase = true)) hasContentType = true
            builder.addHeader(k, v)
        }
        if (body.isNotEmpty()) {
            if (!hasContentType) {
                builder.addHeader("Content-Type", "application/octet-stream")
            }
            builder.setUploadDataProvider(ByteArrayUploadProvider(body), callbackExecutor)
        }

        val req = builder.build()
        req.start()
        return object : HttpCallHandle {
            override fun cancel() {
                finished.set(true)
                req.cancel()
            }
        }
    }

    override fun shutdown() {
        callbackExecutor.shutdownNow()
        try {
            engine.shutdown()
        } catch (_: Throwable) {
        }
    }
}

private class ByteArrayUploadProvider(private val bytes: ByteArray) : UploadDataProvider() {
    private var offset = 0

    override fun getLength(): Long = bytes.size.toLong()

    override fun read(uploadDataSink: UploadDataSink, byteBuffer: ByteBuffer) {
        val count = minOf(byteBuffer.remaining(), bytes.size - offset)
        if (count > 0) {
            byteBuffer.put(bytes, offset, count)
            offset += count
        }
        uploadDataSink.onReadSucceeded(false)
    }

    override fun rewind(uploadDataSink: UploadDataSink) {
        offset = 0
        uploadDataSink.onRewindSucceeded()
    }
}

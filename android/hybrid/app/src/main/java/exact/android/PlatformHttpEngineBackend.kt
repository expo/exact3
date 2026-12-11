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
import java.net.URL
import java.nio.ByteBuffer
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

internal const val PLATFORM_HTTP_CONNECT_TIMEOUT_MS = 8_000L
internal const val PLATFORM_HTTP_READ_TIMEOUT_MS = 10_000L
internal const val PLATFORM_HTTP_TOTAL_TIMEOUT_MS = 30_000L

internal fun isValidHttpRequestUrl(url: String): Boolean {
    if (url.isEmpty()) return false
    for (ch in url) {
        val c = ch.code
        if (c < 0x21 || c == 0x7F) return false
    }
    val parsed = try {
        URL(url)
    } catch (_: Throwable) {
        return false
    }
    val scheme = parsed.protocol?.lowercase() ?: return false
    return (scheme == "https" || scheme == "http") && !parsed.host.isNullOrEmpty()
}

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
 * Watchdog state machine driving connect, read-idle, and total timeouts for callback-based HTTP
 * requests (matching `PooledUrlConnectionBackend`'s 8 s connect / 10 s read bounds). Kept pure
 * JVM so deterministic tests exercise every timeout and cancellation race without `HttpEngine`.
 */
internal class RequestTimeoutGuard(
    private val scheduler: ScheduledExecutorService,
    private val connectTimeoutMs: Long = PLATFORM_HTTP_CONNECT_TIMEOUT_MS,
    private val readTimeoutMs: Long = PLATFORM_HTTP_READ_TIMEOUT_MS,
    private val totalTimeoutMs: Long = PLATFORM_HTTP_TOTAL_TIMEOUT_MS,
    private val onTimeout: () -> Unit,
) {
    private val lock = Any()
    private var closed = false
    private var phaseTask: ScheduledFuture<*>? = null
    private var totalTask: ScheduledFuture<*>? = null

    fun startConnect() {
        synchronized(lock) {
            if (closed) return
            totalTask = scheduleSafe(totalTimeoutMs)
            phaseTask = scheduleSafe(connectTimeoutMs)
        }
    }

    fun onActivity() {
        synchronized(lock) {
            if (closed) return
            phaseTask?.cancel(false)
            phaseTask = scheduleSafe(readTimeoutMs)
        }
    }

    fun finish() {
        synchronized(lock) {
            if (closed) return
            closed = true
            phaseTask?.cancel(false)
            totalTask?.cancel(false)
            phaseTask = null
            totalTask = null
        }
    }

    private fun scheduleSafe(delayMs: Long): ScheduledFuture<*>? {
        if (delayMs <= 0L) return null
        return try {
            scheduler.schedule({ fireTimeout() }, delayMs, TimeUnit.MILLISECONDS)
        } catch (_: RejectedExecutionException) {
            null
        }
    }

    private fun fireTimeout() {
        val shouldFire = synchronized(lock) {
            if (closed) {
                false
            } else {
                closed = true
                phaseTask?.cancel(false)
                totalTask?.cancel(false)
                phaseTask = null
                totalTask = null
                true
            }
        }
        if (shouldFire) {
            onTimeout()
        }
    }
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

    private val timeoutScheduler: ScheduledExecutorService = Executors.newSingleThreadScheduledExecutor { r ->
        Thread(r, "ExactHttpTimeout").apply { isDaemon = true }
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
        val refusal = AtomicReference<String?>(null)
        val timedOut = AtomicBoolean(false)
        val reqRef = AtomicReference<UrlRequest?>(null)
        val out = ByteArrayOutputStream(16 * 1024)
        val readBuf = ByteBuffer.allocateDirect(16 * 1024)

        var timeoutGuard: RequestTimeoutGuard? = null

        fun deliverOnce(reply: HttpReply) {
            timeoutGuard?.finish()
            if (finished.compareAndSet(false, true)) {
                onDone(reply)
            }
        }

        fun failRefusedAsync(message: String): HttpCallHandle {
            val reply = HttpReply(
                0,
                emptyList(),
                null,
                HTTP_FAIL_REFUSED,
                message,
                HTTP_FAIL_CATEGORY_REFUSED,
            )
            try {
                callbackExecutor.execute { deliverOnce(reply) }
            } catch (_: RejectedExecutionException) {
                deliverOnce(reply)
            }
            return object : HttpCallHandle {
                override fun cancel() {
                    finished.set(true)
                }
            }
        }

        if (!isValidHttpRequestUrl(url)) {
            return failRefusedAsync("request-url: supply an absolute HTTP URL")
        }

        timeoutGuard = RequestTimeoutGuard(timeoutScheduler) {
            if (timedOut.compareAndSet(false, true)) {
                try {
                    reqRef.get()?.cancel()
                } catch (_: Throwable) {
                }
                deliverOnce(
                    HttpReply(
                        0,
                        emptyList(),
                        null,
                        HTTP_FAIL_TIMEOUT,
                        HTTP_FAIL_CATEGORY_TIMEOUT,
                        HTTP_FAIL_CATEGORY_TIMEOUT,
                    ),
                )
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
                timeoutGuard.onActivity()
                readBuf.clear()
                request.read(readBuf)
            }

            override fun onReadCompleted(
                request: UrlRequest,
                info: UrlResponseInfo,
                byteBuffer: ByteBuffer,
            ) {
                timeoutGuard.onActivity()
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
                } else if (timedOut.get()) {
                    deliverOnce(
                        HttpReply(
                            0,
                            emptyList(),
                            null,
                            HTTP_FAIL_TIMEOUT,
                            HTTP_FAIL_CATEGORY_TIMEOUT,
                            HTTP_FAIL_CATEGORY_TIMEOUT,
                        ),
                    )
                }
            }
        }

        val req = try {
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

            val built = builder.build()
            reqRef.set(built)
            timeoutGuard.startConnect()
            built.start()
            built
        } catch (_: RuntimeException) {
            timeoutGuard.finish()
            return failRefusedAsync("request-refused: invalid HTTP request or closed engine")
        }
        return object : HttpCallHandle {
            override fun cancel() {
                timeoutGuard.finish()
                finished.set(true)
                try {
                    req.cancel()
                } catch (_: Throwable) {
                }
            }
        }
    }

    override fun shutdown() {
        timeoutScheduler.shutdownNow()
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

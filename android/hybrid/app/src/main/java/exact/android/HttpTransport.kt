package exact.android

import android.content.Context
import android.os.Build
import android.os.ext.SdkExtensions
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.ProtocolException
import java.net.SocketTimeoutException
import java.net.URL
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.CodingErrorAction
import java.util.concurrent.CancellationException
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ExecutorService
import java.util.concurrent.Future
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import javax.net.ssl.SSLException

/** Failure kind integers matching Apple `exact_carrier_failure` and Rust `failure_kind_from_wire`. */
const val HTTP_FAIL_NETWORK = 0
const val HTTP_FAIL_REFUSED = 1
const val HTTP_FAIL_TIMEOUT = 2

const val HTTP_FAIL_CATEGORY_TIMEOUT = "timeout"
const val HTTP_FAIL_CATEGORY_NETWORK = "network"
const val HTTP_FAIL_CATEGORY_TLS = "tls"
const val HTTP_FAIL_CATEGORY_PROTOCOL = "protocol"
const val HTTP_FAIL_CATEGORY_CANCELLED = "cancelled"
const val HTTP_FAIL_CATEGORY_REFUSED = "refused"
const val HTTP_FAIL_CATEGORY_IO = "io"
const val HTTP_FAIL_CATEGORY_UNKNOWN = "unknown"

/** Map an arbitrary failure throwable to a bounded, privacy-safe log category. */
internal fun classifyHttpFailureCategory(t: Throwable?): String {
    var cur: Throwable? = t
    var depth = 0
    while (cur != null && depth < 8) {
        when (cur) {
            is SocketTimeoutException, is TimeoutException -> return HTTP_FAIL_CATEGORY_TIMEOUT
            is CancellationException -> return HTTP_FAIL_CATEGORY_CANCELLED
            is SSLException -> return HTTP_FAIL_CATEGORY_TLS
            is ProtocolException -> return HTTP_FAIL_CATEGORY_PROTOCOL
            is java.net.ConnectException,
            is java.net.UnknownHostException,
            is java.net.NoRouteToHostException,
            is java.net.SocketException,
            -> return HTTP_FAIL_CATEGORY_NETWORK
        }
        cur = cur.cause
        depth++
    }
    return if (t is IOException) HTTP_FAIL_CATEGORY_IO else HTTP_FAIL_CATEGORY_UNKNOWN
}

/** Bound a failure category value so routine logs never carry raw exception text or URLs. */
internal fun boundedHttpFailureCategory(failureKind: Int, category: String?): String = when (category) {
    HTTP_FAIL_CATEGORY_TIMEOUT,
    HTTP_FAIL_CATEGORY_NETWORK,
    HTTP_FAIL_CATEGORY_TLS,
    HTTP_FAIL_CATEGORY_PROTOCOL,
    HTTP_FAIL_CATEGORY_CANCELLED,
    HTTP_FAIL_CATEGORY_REFUSED,
    HTTP_FAIL_CATEGORY_IO,
    HTTP_FAIL_CATEGORY_UNKNOWN,
    -> category
    else -> when (failureKind) {
        HTTP_FAIL_TIMEOUT -> HTTP_FAIL_CATEGORY_TIMEOUT
        HTTP_FAIL_REFUSED -> HTTP_FAIL_CATEGORY_REFUSED
        HTTP_FAIL_NETWORK -> HTTP_FAIL_CATEGORY_NETWORK
        else -> HTTP_FAIL_CATEGORY_UNKNOWN
    }
}

/** Format the warning log line for a failed HTTP request without URLs or raw messages. */
internal fun formatHttpFailureLog(id: Long, reply: HttpReply): String {
    val category = boundedHttpFailureCategory(reply.failureKind, reply.failureCategory)
    return "http fail id=$id kind=${reply.failureKind} category=$category"
}

/**
 * Owner-thread tracker for outstanding session HTTP requests.
 *
 * Each dispatched request ID is retired at most once across cancellation and reply delivery so
 * aborting a request before or after its reply is queued never leaks the pending count and keeps
 * stale replies discarded.
 */
internal class PendingHttpTracker {
    private val inFlight = HashMap<Long, CompletableFuture<HttpReply>?>()
    private var sawInitialHttp = false

    fun hasSeenInitialHttp(): Boolean = sawInitialHttp

    fun pendingCount(): Int = inFlight.size

    fun isSettled(hasNewRequests: Boolean): Boolean = inFlight.isEmpty() && (!sawInitialHttp || !hasNewRequests)

    fun noteInitialHttp() {
        sawInitialHttp = true
    }

    fun register(id: Long, preload: CompletableFuture<HttpReply>? = null) {
        if (id != 0L) inFlight[id] = preload
    }

    /** Retire before cancellation, which may synchronously enqueue a reply. */
    fun cancel(id: Long): Boolean {
        if (!inFlight.containsKey(id)) return false
        inFlight.remove(id)?.cancel(false)
        return true
    }

    fun complete(id: Long): Boolean = inFlight.keys.remove(id)

    fun clear() {
        val pending = inFlight.values.filterNotNull()
        inFlight.clear()
        pending.forEach { it.cancel(false) }
    }
}

/**
 * Coordinates one owner-thread HTTP reply delivery or failure log + settlement check without
 * requiring an `Activity` instance in JVM unit tests.
 */
internal class OwnerHttpCoordinator(
    private val transport: HttpTransport,
    private val logWarn: (String) -> Unit,
    private val onComplete: (id: Long, reply: HttpReply) -> Boolean,
    private val onFail: (id: Long, kind: Int, message: String) -> Unit,
) {
    val tracker = PendingHttpTracker()
    var reportedFullyDrawn: Boolean = false
        private set

    fun dispatch(
        id: Long,
        method: String,
        url: String,
        headers: List<Pair<String, String>>,
        body: ByteArray,
        maxBytes: Int = API_BODY_CEILING_BYTES,
        priority: Int = HTTP_PRIORITY_NORMAL,
        scheduleOwner: (() -> Unit) -> Unit,
        onAfterReply: () -> Unit,
    ) {
        tracker.noteInitialHttp()
        tracker.register(id)
        try {
            transport.execute(
                id = id,
                method = method,
                url = url,
                headers = headers,
                body = body,
                maxBytes = maxBytes,
                priority = priority,
            ) { reply ->
                scheduleOwner {
                    if (deliverOnOwner(id, reply)) {
                        onAfterReply()
                    }
                }
            }
        } catch (_: RuntimeException) {
            val refused = refusedHttpRequest()
            scheduleOwner {
                if (deliverOnOwner(id, refused)) {
                    onAfterReply()
                }
            }
        }
    }

    fun dispatchPreloaded(
        id: Long,
        future: CompletableFuture<HttpReply>,
        scheduleOwner: (() -> Unit) -> Unit,
        onAfterReply: () -> Unit,
    ) {
        tracker.noteInitialHttp()
        tracker.register(id, future)
        future.whenComplete { answer, err ->
            val reply = if (err != null || answer == null) {
                val category = classifyHttpFailureCategory(err)
                val kind = if (category == HTTP_FAIL_CATEGORY_TIMEOUT) HTTP_FAIL_TIMEOUT else HTTP_FAIL_NETWORK
                HttpReply(0, emptyList(), null, kind, category, category)
            } else {
                answer
            }
            scheduleOwner {
                if (deliverOnOwner(id, reply)) {
                    onAfterReply()
                }
            }
        }
    }

    fun abortOnOwner(id: Long): Boolean {
        transport.cancel(id)
        return tracker.cancel(id)
    }

    fun deliverOnOwner(id: Long, reply: HttpReply): Boolean {
        if (!tracker.complete(id)) {
            return false
        }
        if (!reply.ok || reply.body == null) {
            val category = boundedHttpFailureCategory(reply.failureKind, reply.failureCategory)
            val msg = reply.failureMessage ?: category
            logWarn(formatHttpFailureLog(id, reply))
            onFail(id, reply.failureKind, msg)
        } else {
            val ok = onComplete(id, reply)
            if (!ok) {
                logWarn("completeHttp rejected id=$id status=${reply.status} bytes=${reply.body.size}")
            }
        }
        return true
    }

    fun tryReportFullyDrawn(
        hasNewRequests: Boolean,
        withheld: Boolean,
        hasRoots: Boolean,
        report: () -> Unit,
    ): Boolean {
        if (reportedFullyDrawn || withheld || !hasRoots || !tracker.isSettled(hasNewRequests)) {
            return false
        }
        reportedFullyDrawn = true
        report()
        return true
    }
}

const val HTTP_PRIORITY_HIGH = 3
const val HTTP_PRIORITY_NORMAL = 2
const val HTTP_PRIORITY_LOW = 1

const val API_BODY_CEILING_BYTES = 1_048_576
const val IMAGE_BODY_CEILING_BYTES = 16 * 1024 * 1024

internal class DecodedHttpRequest(
    val id: Long,
    val method: String,
    val url: String,
    val headers: List<Pair<String, String>>,
    val body: ByteArray,
)

class HttpReply(
    val status: Int,
    val headers: List<Pair<String, String>>,
    val body: ByteArray?,
    val failureKind: Int = HTTP_FAIL_NETWORK,
    val failureMessage: String? = null,
    val failureCategory: String? = null,
) {
    val ok: Boolean get() = body != null && failureMessage == null
}

internal fun refusedHttpRequest() = HttpReply(
    0,
    emptyList(),
    null,
    HTTP_FAIL_REFUSED,
    "request-refused: transport rejected request",
    HTTP_FAIL_CATEGORY_REFUSED,
)

interface HttpCallHandle {
    fun cancel()
}

/**
 * Isolated backend interface keeping `android.net.http.*` types completely out of always-loaded
 * classes so API 29-30 ART verification never trips (`LLP 1240.001` D4).
 */
interface HttpBackend {
    fun execute(
        method: String,
        url: String,
        headers: List<Pair<String, String>>,
        body: ByteArray,
        maxBytes: Int,
        priority: Int,
        onDone: (HttpReply) -> Unit,
    ): HttpCallHandle

    fun shutdown() {}
}

/**
 * Dynamically scaling pooled `HttpURLConnection` backend for API 29-30 (or devices without
 * `HttpEngine` S-extension >= 7). Scales 0 -> 32 concurrent threads, idles back to 0 threads
 * after 30 s (`P1`), queues gracefully beyond 32 (`LinkedBlockingQueue`), refuses redirects
 * (`E18`), enforces streaming `maxBytes` (`E15`), and drains `errorStream` to keep HTTP/1.1
 * sockets reusable.
 */
class PooledUrlConnectionBackend : HttpBackend {
    init {
        // Android's HttpURLConnection keep-alive pool defaults to 5 connections/host unless
        // raised before first use; lift to 32 for API 29-30 fallback parity with HttpEngine.
        try {
            if (System.getProperty("http.maxConnections") == null) {
                System.setProperty("http.maxConnections", "32")
            }
        } catch (_: Throwable) {
        }
    }

    private val pool: ExecutorService = ThreadPoolExecutor(
        32,
        32,
        30L,
        TimeUnit.SECONDS,
        LinkedBlockingQueue(),
    ) { r ->
        Thread(r, "ExactHttp").apply { isDaemon = true }
    }.apply {
        allowCoreThreadTimeOut(true)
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
        val cancelled = AtomicBoolean(false)
        val connRef = AtomicReference<HttpURLConnection?>(null)
        val futureRef = AtomicReference<Future<*>?>(null)
        val task = try {
            pool.submit {
                val reply = runRequest(method, url, headers, body, maxBytes, cancelled, connRef)
                if (!cancelled.get()) {
                    onDone(reply)
                }
            }
        } catch (_: java.util.concurrent.RejectedExecutionException) {
            if (!cancelled.get()) {
                onDone(
                    HttpReply(
                        0,
                        emptyList(),
                        null,
                        HTTP_FAIL_REFUSED,
                        "request-refused: transport shut down",
                        HTTP_FAIL_CATEGORY_REFUSED,
                    ),
                )
            }
            return object : HttpCallHandle {
                override fun cancel() {
                    cancelled.set(true)
                }
            }
        }
        futureRef.set(task)
        return object : HttpCallHandle {
            override fun cancel() {
                if (cancelled.compareAndSet(false, true)) {
                    try {
                        connRef.getAndSet(null)?.disconnect()
                    } catch (_: Throwable) {
                    }
                    futureRef.get()?.cancel(true)
                }
            }
        }
    }

    private fun runRequest(
        method: String,
        url: String,
        headers: List<Pair<String, String>>,
        body: ByteArray,
        maxBytes: Int,
        cancelled: AtomicBoolean,
        connRef: AtomicReference<HttpURLConnection?>,
    ): HttpReply {
        var conn: HttpURLConnection? = null
        return try {
            val parsed = URL(url)
            val scheme = parsed.protocol.lowercase()
            if (scheme != "https" && scheme != "http") {
                return HttpReply(
                    0,
                    emptyList(),
                    null,
                    HTTP_FAIL_REFUSED,
                    "request-url: supply an absolute HTTP URL",
                    HTTP_FAIL_CATEGORY_REFUSED,
                )
            }
            conn = parsed.openConnection() as HttpURLConnection
            connRef.set(conn)
            conn.instanceFollowRedirects = false
            conn.requestMethod = method
            conn.connectTimeout = 8000
            conn.readTimeout = 10000
            conn.useCaches = false
            for ((name, value) in headers) {
                conn.addRequestProperty(name, value)
            }
            if (body.isNotEmpty()) {
                conn.doOutput = true
                conn.setFixedLengthStreamingMode(body.size)
                conn.outputStream.use { it.write(body) }
            }
            if (cancelled.get()) {
                return HttpReply(0, emptyList(), null, HTTP_FAIL_REFUSED, "cancelled", HTTP_FAIL_CATEGORY_CANCELLED)
            }
            val code = conn.responseCode
            if (code in 300..399 && code != 304) {
                drainQuietly(conn)
                return HttpReply(
                    0,
                    emptyList(),
                    null,
                    HTTP_FAIL_REFUSED,
                    "redirect-admission: the engine must admit the next hop before a redirect; request the destination explicitly",
                    HTTP_FAIL_CATEGORY_REFUSED,
                )
            }
            val respHeaders = ArrayList<Pair<String, String>>()
            val headerMap = conn.headerFields
            if (headerMap != null) {
                for ((k, values) in headerMap) {
                    if (k == null || values == null) continue
                    for (v in values) {
                        if (v != null) respHeaders.add(k to v)
                    }
                }
            }
            if (code == 304 || code == 204 || method.equals("HEAD", ignoreCase = true)) {
                drainQuietly(conn)
                return HttpReply(code, respHeaders, ByteArray(0))
            }
            val stream = if (code in 200..399) conn.inputStream else conn.errorStream
            if (stream == null) {
                return HttpReply(code, respHeaders, ByteArray(0))
            }
            val out = ByteArrayOutputStream(16 * 1024)
            val tmp = ByteArray(16 * 1024)
            var total = 0
            stream.use { input ->
                while (true) {
                    if (cancelled.get()) {
                        return HttpReply(
                            0,
                            emptyList(),
                            null,
                            HTTP_FAIL_REFUSED,
                            "cancelled",
                            HTTP_FAIL_CATEGORY_CANCELLED,
                        )
                    }
                    val n = input.read(tmp)
                    if (n <= 0) break
                    total += n
                    if (total > maxBytes) {
                        return HttpReply(
                            0,
                            emptyList(),
                            null,
                            HTTP_FAIL_REFUSED,
                            "body-ceiling: $total bytes exceeds bound $maxBytes",
                            HTTP_FAIL_CATEGORY_REFUSED,
                        )
                    }
                    out.write(tmp, 0, n)
                }
            }
            HttpReply(code, respHeaders, out.toByteArray())
        } catch (t: SocketTimeoutException) {
            HttpReply(0, emptyList(), null, HTTP_FAIL_TIMEOUT, HTTP_FAIL_CATEGORY_TIMEOUT, HTTP_FAIL_CATEGORY_TIMEOUT)
        } catch (t: Throwable) {
            val category = classifyHttpFailureCategory(t)
            val kind = if (category == HTTP_FAIL_CATEGORY_TIMEOUT) HTTP_FAIL_TIMEOUT else HTTP_FAIL_NETWORK
            HttpReply(0, emptyList(), null, kind, category, category)
        } finally {
            connRef.set(null)
            try {
                conn?.disconnect()
            } catch (_: Throwable) {
            }
        }
    }

    private fun drainQuietly(conn: HttpURLConnection) {
        try {
            val s = conn.errorStream ?: conn.inputStream
            s?.use { input ->
                val buf = ByteArray(4096)
                while (input.read(buf) > 0) {
                    // Drain so keep-alive connection returns to pool.
                }
            }
        } catch (_: Throwable) {
        }
    }

    override fun shutdown() {
        pool.shutdownNow()
    }
}

/**
 * Session-owned HTTP transport coordinating async requests, per-ID cancellation, and canonical
 * header-frame encoding for JNI (`LLP 1240.001` D4). Zero process globals (`P12`).
 */
class HttpTransport(
    private val backendFactory: () -> HttpBackend,
    private val ownsBackend: Boolean,
) {
    private class ActiveEntry {
        private var handle: HttpCallHandle? = null
        private var cancelled = false
        private var completed = false

        fun install(newHandle: HttpCallHandle): Boolean {
            val cancelNow = synchronized(this) {
                if (completed) return false
                if (cancelled) {
                    true
                } else {
                    handle = newHandle
                    false
                }
            }
            if (cancelNow) {
                newHandle.cancel()
                return false
            }
            return true
        }

        fun complete(): Boolean = synchronized(this) {
            if (completed || cancelled) return false
            completed = true
            handle = null
            true
        }

        fun cancel(): HttpCallHandle? = synchronized(this) {
            if (cancelled || completed) return null
            cancelled = true
            val current = handle
            handle = null
            current
        }
    }

    private val backendLock = Any()
    @Volatile
    private var backendInstance: HttpBackend? = null
    private val active = ConcurrentHashMap<Long, ActiveEntry>()

    constructor(backend: HttpBackend, ownsBackend: Boolean) : this({ backend }, ownsBackend) {
        backendInstance = backend
    }

    internal fun activeCount(): Int = active.size

    private fun backend(): HttpBackend {
        val existing = backendInstance
        if (existing != null) return existing
        synchronized(backendLock) {
            val again = backendInstance
            if (again != null) return again
            val created = backendFactory()
            backendInstance = created
            return created
        }
    }

    fun execute(
        id: Long,
        method: String,
        url: String,
        headers: List<Pair<String, String>>,
        body: ByteArray,
        maxBytes: Int = API_BODY_CEILING_BYTES,
        priority: Int = HTTP_PRIORITY_NORMAL,
        onDone: (HttpReply) -> Unit,
    ): HttpCallHandle {
        val entry = if (id != 0L) {
            val slot = ActiveEntry()
            active.put(id, slot)?.cancel()?.cancel()
            slot
        } else {
            null
        }
        val handle = try {
            backend().execute(method, url, headers, body, maxBytes, priority) { reply ->
                if (entry != null) {
                    val deliver = entry.complete()
                    active.remove(id, entry)
                    if (!deliver) return@execute
                }
                onDone(reply)
            }
        } catch (t: Throwable) {
            if (entry != null) {
                entry.complete()
                active.remove(id, entry)
            }
            throw t
        }
        if (entry != null && !entry.install(handle)) {
            active.remove(id, entry)
        }
        return handle
    }

    fun cancel(id: Long) {
        active.remove(id)?.cancel()?.cancel()
    }

    fun shutdown() {
        val entries = active.entries.toList()
        for ((id, entry) in entries) {
            active.remove(id, entry)
            entry.cancel()?.cancel()
        }
        if (ownsBackend) {
            backendInstance?.shutdown()
        }
    }

    companion object {
        /** Create the best available platform backend: `HttpEngine` on API 34+ / API 31+ S-ext >= 7, else scaling pool. */
        fun createBackend(context: Context): HttpBackend {
            val hasHttpEngine = Build.VERSION.SDK_INT >= 34 ||
                (Build.VERSION.SDK_INT >= 31 && SdkExtensions.getExtensionVersion(Build.VERSION_CODES.S) >= 7)
            val hasNetworkStatePerm = context.checkSelfPermission(
                android.Manifest.permission.ACCESS_NETWORK_STATE,
            ) == android.content.pm.PackageManager.PERMISSION_GRANTED
            if (hasHttpEngine && hasNetworkStatePerm) {
                try {
                    return PlatformHttpEngineBackend(context.applicationContext)
                } catch (_: Throwable) {
                }
            }
            return PooledUrlConnectionBackend()
        }

        /** Decode the wire frame `encode_http_requests` writes whole before dispatching (P13). */
        internal fun decodeRequestsFrame(frame: ByteArray): List<DecodedHttpRequest> {
            val buf = ByteBuffer.wrap(frame).order(ByteOrder.LITTLE_ENDIAN)
            fun length(): Int {
                check(buf.remaining() >= 4) { "http frame truncated at ${buf.position()}" }
                val n = buf.int
                check(n >= 0 && n <= buf.remaining()) { "http frame length $n past its end at ${buf.position()}" }
                return n
            }
            fun bytes(): ByteArray = ByteArray(length()).also { buf.get(it) }
            fun text(): String = Charsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
                .decode(ByteBuffer.wrap(bytes()))
                .toString()
            val out = ArrayList<DecodedHttpRequest>()
            repeat(length()) {
                check(buf.remaining() >= 8) { "http frame truncated at ${buf.position()}" }
                val id = buf.long
                val method = text()
                val url = text()
                val headers = ArrayList<Pair<String, String>>()
                repeat(length()) { headers.add(text() to text()) }
                out.add(DecodedHttpRequest(id, method, url, headers, bytes()))
            }
            check(buf.remaining() == 0) { "http frame has ${buf.remaining()} bytes past its last request" }
            return out
        }

        /** Encode `(name, value)` pairs into the little-endian wire format `decode_http_headers` reads. */
        fun encodeHeadersFrame(headers: List<Pair<String, String>>): ByteArray {
            if (headers.isEmpty()) return ByteArray(0)
            val encoded = ArrayList<Pair<ByteArray, ByteArray>>(headers.size)
            var total = 4
            for ((k, v) in headers) {
                if (encoded.size >= 256) break
                val kb = k.toByteArray(Charsets.UTF_8)
                val vb = v.toByteArray(Charsets.UTF_8)
                encoded.add(kb to vb)
                total += 8 + kb.size + vb.size
            }
            val buf = ByteBuffer.allocate(total).order(ByteOrder.LITTLE_ENDIAN)
            buf.putInt(encoded.size)
            for ((kb, vb) in encoded) {
                buf.putInt(kb.size)
                buf.put(kb)
                buf.putInt(vb.size)
                buf.put(vb)
            }
            return buf.array()
        }
    }
}

package exact.android

import android.net.http.HttpException
import android.net.http.NetworkException
import java.io.IOException
import java.net.ProtocolException
import java.net.SocketTimeoutException
import java.net.UnknownHostException
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import javax.net.ssl.SSLException

private fun requireTrue(condition: Boolean, message: () -> String) {
    if (!condition) throw AssertionError(message())
}

private fun requireEquals(expected: Any?, actual: Any?, label: String) {
    if (expected != actual) {
        throw AssertionError("$label: expected <$expected>, got <$actual>")
    }
}

private class TestNetworkException(
    private val code: Int,
    message: String,
    cause: Throwable? = null,
) : NetworkException(message, cause) {
    override fun getErrorCode(): Int = code
    override fun isImmediatelyRetryable(): Boolean = false
}

/**
 * JVM regression suite for Android HTTP transport and owner-thread settlement:
 * 1. Cancelling in-flight requests retires pending count once and unblocks `reportFullyDrawn()`
 *    in both orderings (cancel before completion, and completion already queued when abort arrives).
 * 2. Routine HTTP failures log only request ID + bounded failure category with zero URL or raw
 *    exception message leakage.
 * 3. `HttpTransport.execute` registers a per-request entry before starting the backend so inline
 *    completion, cancel-before-handle-install, and completion-during-cancel leave zero leaked
 *    active handles.
 */
object HttpTransportTest {
    @JvmStatic
    fun main(args: Array<String>) {
        testCancelBeforeCompletionUnblocksSettled()
        testQueuedCompletionWhenAbortArrivesStaysDiscardedAndReportsOnce()
        testPreloadedCancelRetiresOnceAndReportsOnce()
        testFailureLogsRedactPrivateQueryAndExceptionMessage()
        testInlineCompletionLeavesZeroActiveHandles()
        testCancelBeforeHandleInstallCancelsHandleAndSuppressesReply()
        testCompletionDuringCancelLeavesZeroActiveHandles()
        testBackendExceptionCleansUpActiveEntry()
        testShutdownCancelsPendingAndClearsActive()
        testPlatformErrorClassification()
        testPooledBackendFailureRedactionWithoutNetworkIo()
        testOwnerCoordinatorCatchesSyncBackendThrowWithoutWedging()
        testPlatformUrlValidationAndRequestTimeoutGuard()
        testAbortAdoptedLaunchRequest()
        testPreloadStartRefusalDoesNotBlockLaunch()
        testLaunchCleanup()
        if (args.isNotEmpty()) testShopPost(args.single())
        println("HttpTransportTest: all cases passed")
    }

    private val requestBody = """{"query":"query Home { products { title } }"}""".toByteArray()
    private val launchUrl = "https://shop.example.test/graphql"
    private val launchHeaders = listOf("Content-Type" to "application/json")

    private fun launchCache(vararg urls: String): ExactPreloadCache {
        val frame = java.nio.ByteBuffer.allocate(2048).order(java.nio.ByteOrder.LITTLE_ENDIAN)
        fun text(s: String) {
            val bytes = s.toByteArray()
            frame.putShort(bytes.size.toShort()).put(bytes)
        }
        frame.put("EXLS".toByteArray()).putShort(1).putShort(0).putLong(0).put(urls.size.toByte())
        for (url in urls) {
            text("POST")
            text(url)
            frame.put(1)
            text("Content-Type")
            text("application/json")
            frame.putInt(requestBody.size).put(requestBody)
        }
        return ExactPreloadCache { path ->
            if (path != "launch.exls") throw IOException()
            frame.array().inputStream(0, frame.position())
        }
    }

    private class LaunchBackend : HttpBackend {
        val calls = mutableListOf<String>()
        val cancelled = mutableListOf<String>()
        val replies = mutableMapOf<String, (HttpReply) -> Unit>()
        var reject: String? = null
        var onStart: () -> Unit = {}

        override fun execute(
            method: String,
            url: String,
            headers: List<Pair<String, String>>,
            body: ByteArray,
            maxBytes: Int,
            priority: Int,
            onDone: (HttpReply) -> Unit,
        ): HttpCallHandle {
            calls.add(url)
            onStart()
            if (url == reject) throw IllegalArgumentException("cannot start $url")
            replies[url] = onDone
            return object : HttpCallHandle {
                override fun cancel() {
                    cancelled.add(url)
                    onDone(HttpReply(200, emptyList(), byteArrayOf(1)))
                }
            }
        }
    }

    private fun testPreloadStartRefusalDoesNotBlockLaunch() {
        val other = "$launchUrl/second"
        val backend = LaunchBackend().apply { reject = launchUrl }
        val transport = HttpTransport(backend, ownsBackend = false)
        val cache = launchCache(launchUrl, other)
        val ready = cache.startExlsPreload(transport) { it(); true }
        requireTrue(ready.isDone) { "owner stuck before session creation" }
        requireEquals(2, ready.get()?.preUrlRows?.size, "both launch rows decoded")
        requireEquals(listOf(launchUrl, other), backend.calls, "second row still starts")
        val first = cache.take("POST", launchUrl, launchHeaders, requestBody)!!
        val refused = first.get(2, TimeUnit.SECONDS)
        requireEquals(HTTP_FAIL_REFUSED, refused.failureKind, "startup refusal reaches loader")
        requireTrue(!refused.failureMessage.orEmpty().contains(launchUrl)) { "launch URL leaked" }
        backend.replies.getValue(other)(HttpReply(200, emptyList(), byteArrayOf(2)))
        val second = cache.take("POST", other, launchHeaders, requestBody)!!
        requireEquals(200, second.get(2, TimeUnit.SECONDS).status, "other row answered")
    }

    private fun testAbortAdoptedLaunchRequest() {
        val backend = LaunchBackend()
        val transport = HttpTransport(backend, ownsBackend = false)
        val cache = launchCache(launchUrl, launchUrl)
        cache.startExlsPreload(transport) { it(); true }.get(2, TimeUnit.SECONDS)
        requireEquals(listOf(launchUrl), backend.calls, "duplicate launch row coalesced")
        requireEquals(null, cache.take("POST", launchUrl, launchHeaders, byteArrayOf(0)), "distinct query")
        val adopted = cache.take("POST", launchUrl, launchHeaders, requestBody)!!
        requireEquals(null, cache.take("POST", launchUrl, launchHeaders, requestBody), "single adoption")
        val coordinator = OwnerHttpCoordinator(
            transport, { error("unexpected log") }, { _, _ -> error("late completion") },
            { _, _, _ -> error("late failure") },
        )
        val tasks = ArrayDeque<() -> Unit>()
        coordinator.dispatchPreloaded(41L, adopted, { tasks.addLast(it) }, { error("late drain") })
        requireTrue(coordinator.abortOnOwner(41L)) { "abort did not retire adopted loading state" }
        requireTrue(!coordinator.abortOnOwner(41L)) { "repeated abort retired twice" }
        requireEquals(listOf(launchUrl), backend.cancelled, "abort reached actual launch request")
        while (tasks.isNotEmpty()) tasks.removeFirst().invoke()
        requireTrue(coordinator.tracker.isSettled(false)) { "launch still waiting for cancelled POST" }
    }

    private fun testLaunchCleanup() {
        val unclaimed = "$launchUrl/other"
        val backend = LaunchBackend()
        val transport = HttpTransport(backend, ownsBackend = false)
        val cache = launchCache(launchUrl, unclaimed)
        cache.startExlsPreload(transport) { it(); true }.get(2, TimeUnit.SECONDS)
        val adopted = cache.take("POST", launchUrl, launchHeaders, requestBody)!!
        cache.finishLaunch()
        requireEquals(listOf(unclaimed), backend.cancelled, "only unclaimed work cancelled")
        requireEquals(null, cache.take("POST", unclaimed, launchHeaders, requestBody), "no stale reuse")
        val tracker = PendingHttpTracker()
        tracker.register(12L, adopted)
        tracker.clear()
        requireEquals(listOf(unclaimed, launchUrl), backend.cancelled, "owner teardown cancels adoption")

        val closing = launchCache(launchUrl, unclaimed)
        val late = LaunchBackend().apply { onStart = closing::finishLaunch }
        closing.startExlsPreload(HttpTransport(late, false)) { it(); true }.get(2, TimeUnit.SECONDS)
        requireEquals(listOf(launchUrl), late.calls, "no dispatch after teardown")
        requireEquals(late.calls, late.cancelled, "teardown during dispatch cancels late handle")
    }

    /** Pass the output of gen-launch-exls for apps/shop to replay its real launch request. */
    private fun testShopPost(path: String) {
        val bytes = java.io.File(path).readBytes()
        val home = ExlsReader.decode(bytes, allowCleartextHttp = false)!!.preUrlRows.single()
        requireEquals("https://shop.example/api", home.url, "Shop origin before loopback rewrite")
        val server = com.sun.net.httpserver.HttpServer.create(java.net.InetSocketAddress("127.0.0.1", 0), 0)
        val transport = HttpTransport(PooledUrlConnectionBackend(), ownsBackend = true)
        val requests = AtomicInteger()
        val received = CompletableFuture<ByteArray>()
        val data = """{"data":{"collections":{"nodes":[]},"products":{"nodes":[]}}}""".toByteArray()
        server.createContext("/api") { exchange ->
            exchange.use {
                requests.incrementAndGet()
                if (it.requestMethod == "POST" && it.requestHeaders.getFirst("Content-Type") == "application/json") {
                    received.complete(it.requestBody.readBytes())
                }
                it.sendResponseHeaders(200, data.size.toLong())
                it.responseBody.write(data)
            }
        }
        server.start()
        try {
            val cache = ExactPreloadCache { name ->
                when (name) {
                    "launch.exls" -> bytes.inputStream()
                    "exact-origin.txt" -> "https://shop.example\nhttp://127.0.0.1:${server.address.port}".byteInputStream()
                    else -> throw IOException()
                }
            }
            val launch = cache.startExlsPreload(transport) { it(); true }.get(2, TimeUnit.SECONDS)!!
            val row = launch.preUrlRows.single()
            val future = cache.take(row.method, row.url, row.headers, row.body)!!
            cache.finishLaunch()
            val delivered = CompletableFuture<HttpReply>()
            val coordinator = OwnerHttpCoordinator(
                transport, { error(it) }, { _, reply -> delivered.complete(reply) },
                { _, _, _ -> error("Shop launch failed") },
            )
            val queue = java.util.concurrent.LinkedBlockingQueue<() -> Unit>()
            coordinator.dispatchPreloaded(1L, future, { queue.add(it) }, {})
            queue.poll(5, TimeUnit.SECONDS)?.invoke() ?: error("missing Shop reply")
            requireTrue(received.get(2, TimeUnit.SECONDS).contentEquals(row.body)) { "changed POST body" }
            val reply = delivered.get(2, TimeUnit.SECONDS)
            requireEquals(200, reply.status, "Shop status")
            requireTrue(data.contentEquals(reply.body)) { "wrong Shop response" }
            requireEquals(1, requests.get(), "single Shop POST")
            requireTrue(coordinator.tracker.isSettled(false)) { "Shop still pending" }
        } finally {
            transport.shutdown()
            server.stop(0)
        }
    }

    private fun testCancelBeforeCompletionUnblocksSettled() {
        val cancelledIds = ArrayList<Long>()
        val callbacks = HashMap<Long, (HttpReply) -> Unit>()
        val backend = object : HttpBackend {
            override fun execute(
                method: String,
                url: String,
                headers: List<Pair<String, String>>,
                body: ByteArray,
                maxBytes: Int,
                priority: Int,
                onDone: (HttpReply) -> Unit,
            ): HttpCallHandle {
                val reqNum = url.substringAfterLast('/').toLong()
                var cancelled = false
                callbacks[reqNum] = { reply ->
                    if (!cancelled) onDone(reply)
                }
                return object : HttpCallHandle {
                    override fun cancel() {
                        cancelled = true
                        cancelledIds.add(reqNum)
                    }
                }
            }
        }
        val transport = HttpTransport(backend, ownsBackend = true)
        val completed = ArrayList<Long>()
        val failed = ArrayList<Long>()
        val ownerQueue = ArrayDeque<() -> Unit>()
        val reports = AtomicInteger(0)
        val coordinator = OwnerHttpCoordinator(
            transport = transport,
            logWarn = {},
            onComplete = { id, _ ->
                completed.add(id)
                true
            },
            onFail = { id, _, _ -> failed.add(id) },
        )

        // Dispatch initial unpreloaded request 1; startup is not yet settled.
        coordinator.dispatch(
            id = 1L,
            method = "GET",
            url = "https://example.test/req/1",
            headers = emptyList(),
            body = ByteArray(0),
            scheduleOwner = { ownerQueue.addLast(it) },
            onAfterReply = {},
        )
        requireEquals(1, coordinator.tracker.pendingCount(), "pending after req 1")
        requireTrue(!coordinator.tracker.isSettled(hasNewRequests = false)) {
            "must not be settled while req 1 is in flight"
        }

        // Navigation aborts request 1 before completion (backend suppresses reply) and dispatches req 2.
        requireTrue(coordinator.abortOnOwner(1L)) { "first abort of req 1 must retire it" }
        requireTrue(!coordinator.abortOnOwner(1L)) { "duplicate abort of req 1 must be a no-op" }
        requireEquals(listOf(1L), cancelledIds, "backend handle cancelled for req 1")
        requireEquals(0, coordinator.tracker.pendingCount(), "pending after aborting req 1")
        requireEquals(0, transport.activeCount(), "active handles after aborting req 1")

        // Replacement request 2 starts and completes.
        coordinator.dispatch(
            id = 2L,
            method = "GET",
            url = "https://example.test/req/2",
            headers = emptyList(),
            body = ByteArray(0),
            scheduleOwner = { ownerQueue.addLast(it) },
            onAfterReply = {},
        )
        requireEquals(1, coordinator.tracker.pendingCount(), "pending with req 2 in flight")
        requireTrue(!coordinator.tryReportFullyDrawn(false, false, true) { reports.incrementAndGet() }) {
            "must not reportFullyDrawn while req 2 is in flight"
        }

        // Stale suppressed callback for req 1 does nothing; req 2 completes.
        callbacks.getValue(1L)(HttpReply(200, emptyList(), byteArrayOf(1)))
        callbacks.getValue(2L)(HttpReply(200, emptyList(), byteArrayOf(2)))
        while (ownerQueue.isNotEmpty()) {
            ownerQueue.removeFirst().invoke()
        }

        requireEquals(listOf(2L), completed, "only replacement req 2 delivered")
        requireEquals(emptyList<Long>(), failed, "no failures expected")
        requireEquals(0, coordinator.tracker.pendingCount(), "pending count reaches zero")
        requireEquals(0, transport.activeCount(), "zero active handles remain")

        // Final settled frame reports exactly once across repeated drains.
        requireTrue(coordinator.tryReportFullyDrawn(false, false, true) { reports.incrementAndGet() }) {
            "settled frame must reportFullyDrawn once"
        }
        requireTrue(!coordinator.tryReportFullyDrawn(false, false, true) { reports.incrementAndGet() }) {
            "reportFullyDrawn must not fire twice"
        }
        requireEquals(1, reports.get(), "reportFullyDrawn invocation count")
    }

    private fun testQueuedCompletionWhenAbortArrivesStaysDiscardedAndReportsOnce() {
        val callbacks = HashMap<Long, (HttpReply) -> Unit>()
        val backend = object : HttpBackend {
            override fun execute(
                method: String,
                url: String,
                headers: List<Pair<String, String>>,
                body: ByteArray,
                maxBytes: Int,
                priority: Int,
                onDone: (HttpReply) -> Unit,
            ): HttpCallHandle {
                val reqNum = url.substringAfterLast('/').toLong()
                callbacks[reqNum] = onDone
                return object : HttpCallHandle {
                    override fun cancel() {}
                }
            }
        }
        val transport = HttpTransport(backend, ownsBackend = true)
        val completed = ArrayList<Long>()
        val afterReplies = AtomicInteger(0)
        val ownerQueue = ArrayDeque<() -> Unit>()
        val reports = AtomicInteger(0)
        val coordinator = OwnerHttpCoordinator(
            transport = transport,
            logWarn = {},
            onComplete = { id, _ ->
                completed.add(id)
                true
            },
            onFail = { _, _, _ -> throw AssertionError("unexpected failure") },
        )

        coordinator.dispatch(
            id = 10L,
            method = "GET",
            url = "https://example.test/req/10",
            headers = emptyList(),
            body = ByteArray(0),
            scheduleOwner = { ownerQueue.addLast(it) },
            onAfterReply = { afterReplies.incrementAndGet() },
        )

        // Worker completes request 10 and queues its owner callback BEFORE abort arrives.
        callbacks.getValue(10L)(HttpReply(200, emptyList(), byteArrayOf(10)))
        requireEquals(1, ownerQueue.size, "stale reply callback queued on owner")

        // Before the queued callback runs, owner drains abort for 10 and starts replacement 11.
        requireTrue(coordinator.abortOnOwner(10L)) { "abort retires req 10" }
        requireEquals(0, coordinator.tracker.pendingCount(), "counter zero immediately after abort")

        coordinator.dispatch(
            id = 11L,
            method = "GET",
            url = "https://example.test/req/11",
            headers = emptyList(),
            body = ByteArray(0),
            scheduleOwner = { ownerQueue.addLast(it) },
            onAfterReply = { afterReplies.incrementAndGet() },
        )
        requireEquals(1, coordinator.tracker.pendingCount(), "counter reflects only req 11")

        // Now drain the stale queued callback for req 10: must be discarded and must not decrement req 11.
        ownerQueue.removeFirst().invoke()
        requireEquals(emptyList<Long>(), completed, "stale req 10 reply must stay discarded")
        requireEquals(0, afterReplies.get(), "stale req 10 must not trigger post-reply drain")
        requireEquals(1, coordinator.tracker.pendingCount(), "req 11 must still be pending")
        requireTrue(!coordinator.tryReportFullyDrawn(false, false, true) { reports.incrementAndGet() }) {
            "must remain unsettled while req 11 is in flight"
        }

        // Complete req 11 and drain its owner callback.
        callbacks.getValue(11L)(HttpReply(200, emptyList(), byteArrayOf(11)))
        while (ownerQueue.isNotEmpty()) {
            ownerQueue.removeFirst().invoke()
        }
        requireEquals(listOf(11L), completed, "only req 11 delivered")
        requireEquals(1, afterReplies.get(), "only req 11 triggered post-reply drain")
        requireEquals(0, coordinator.tracker.pendingCount(), "counter reaches zero after req 11")
        requireTrue(coordinator.tryReportFullyDrawn(false, false, true) { reports.incrementAndGet() }) {
            "final settled frame reports once"
        }
        requireTrue(!coordinator.tryReportFullyDrawn(false, false, true) { reports.incrementAndGet() }) {
            "reportFullyDrawn stays single-shot"
        }
        requireEquals(1, reports.get(), "reportFullyDrawn count")
    }

    private fun testPreloadedCancelRetiresOnceAndReportsOnce() {
        val transport = HttpTransport(
            object : HttpBackend {
                override fun execute(
                    method: String,
                    url: String,
                    headers: List<Pair<String, String>>,
                    body: ByteArray,
                    maxBytes: Int,
                    priority: Int,
                    onDone: (HttpReply) -> Unit,
                ): HttpCallHandle = object : HttpCallHandle {
                    override fun cancel() {}
                }
            },
            ownsBackend = true,
        )
        val completed = ArrayList<Long>()
        val ownerQueue = ArrayDeque<() -> Unit>()
        val reports = AtomicInteger(0)
        val coordinator = OwnerHttpCoordinator(
            transport = transport,
            logWarn = {},
            onComplete = { id, _ ->
                completed.add(id)
                true
            },
            onFail = { _, _, _ -> throw AssertionError("unexpected fail") },
        )

        val preload = CompletableFuture<HttpReply>()
        coordinator.dispatchPreloaded(
            id = 20L,
            future = preload,
            scheduleOwner = { ownerQueue.addLast(it) },
            onAfterReply = {},
        )
        requireEquals(1, coordinator.tracker.pendingCount(), "preloaded req tracked")
        requireTrue(coordinator.abortOnOwner(20L)) { "abort retires preloaded req" }
        preload.complete(HttpReply(200, emptyList(), byteArrayOf(7)))
        while (ownerQueue.isNotEmpty()) {
            ownerQueue.removeFirst().invoke()
        }
        requireEquals(emptyList<Long>(), completed, "cancelled preloaded reply stays discarded")
        requireEquals(0, coordinator.tracker.pendingCount(), "pending count stays zero")
        requireTrue(coordinator.tryReportFullyDrawn(false, false, true) { reports.incrementAndGet() }) {
            "settled after preloaded cancel"
        }
        requireEquals(1, reports.get(), "reportFullyDrawn once")
    }

    private fun testFailureLogsRedactPrivateQueryAndExceptionMessage() {
        val secret = "sig_top_secret_9f8e7d6c5b4a"
        val privateUrl = "https://downloads.example.test/users/alice/doc?token=$secret&exp=999999"
        val rawExceptionMessage = "failed to connect to $privateUrl (token=$secret)"
        val logs = ArrayList<String>()
        val deliveredFailMessages = ArrayList<String>()

        val backend = object : HttpBackend {
            override fun execute(
                method: String,
                url: String,
                headers: List<Pair<String, String>>,
                body: ByteArray,
                maxBytes: Int,
                priority: Int,
                onDone: (HttpReply) -> Unit,
            ): HttpCallHandle {
                // Even if a custom/future backend stuffs raw exception text containing the URL
                // into failureMessage or failureCategory, the log formatter must stay bounded.
                onDone(
                    HttpReply(
                        status = 0,
                        headers = emptyList(),
                        body = null,
                        failureKind = HTTP_FAIL_TIMEOUT,
                        failureMessage = rawExceptionMessage,
                        failureCategory = "leaked:$secret",
                    ),
                )
                return object : HttpCallHandle {
                    override fun cancel() {}
                }
            }
        }
        val transport = HttpTransport(backend, ownsBackend = true)
        val coordinator = OwnerHttpCoordinator(
            transport = transport,
            logWarn = { logs.add(it) },
            onComplete = { _, _ -> throw AssertionError("expected failure") },
            onFail = { _, _, msg -> deliveredFailMessages.add(msg) },
        )

        coordinator.dispatch(
            id = 42L,
            method = "GET",
            url = privateUrl,
            headers = emptyList(),
            body = ByteArray(0),
            scheduleOwner = { it() },
            onAfterReply = {},
        )

        requireEquals(1, logs.size, "one warning log emitted")
        val logged = logs[0]
        requireEquals("http fail id=42 kind=$HTTP_FAIL_TIMEOUT category=timeout", logged, "bounded failure log")
        requireTrue(!logged.contains(secret)) { "log must not contain private query token: $logged" }
        requireTrue(!logged.contains("downloads.example.test")) { "log must not contain host/URL: $logged" }
        requireTrue(!logged.contains("/users/alice")) { "log must not contain user path: $logged" }
        requireTrue(!logged.contains(rawExceptionMessage)) { "log must not contain raw exception text: $logged" }
        requireEquals(1, deliveredFailMessages.size, "native fail callback invoked")

        // Also check PooledUrlConnectionBackend-style throwable classification + preload failure path.
        val preloadLogs = ArrayList<String>()
        val preloadFails = ArrayList<Pair<Int, String>>()
        val preloadCoordinator = OwnerHttpCoordinator(
            transport = transport,
            logWarn = { preloadLogs.add(it) },
            onComplete = { _, _ -> throw AssertionError("expected preload failure") },
            onFail = { _, kind, msg -> preloadFails.add(kind to msg) },
        )
        val failedFuture = CompletableFuture<HttpReply>()
        failedFuture.completeExceptionally(SocketTimeoutException(rawExceptionMessage))
        preloadCoordinator.dispatchPreloaded(
            id = 43L,
            future = failedFuture,
            scheduleOwner = { it() },
            onAfterReply = {},
        )
        requireEquals(1, preloadLogs.size, "preload failure logged")
        requireEquals("http fail id=43 kind=$HTTP_FAIL_TIMEOUT category=timeout", preloadLogs[0], "preload log bounded")
        requireTrue(!preloadLogs[0].contains(secret)) { "preload log must not contain secret: ${preloadLogs[0]}" }
        requireEquals(listOf(HTTP_FAIL_TIMEOUT to HTTP_FAIL_CATEGORY_TIMEOUT), preloadFails, "preload fail sanitized")

        // Verify classifyHttpFailureCategory maps concrete network/TLS/protocol/IO exceptions
        // without copying their message text.
        val cases = listOf(
            SocketTimeoutException(rawExceptionMessage) to HTTP_FAIL_CATEGORY_TIMEOUT,
            SSLException(rawExceptionMessage) to HTTP_FAIL_CATEGORY_TLS,
            ProtocolException(rawExceptionMessage) to HTTP_FAIL_CATEGORY_PROTOCOL,
            UnknownHostException(rawExceptionMessage) to HTTP_FAIL_CATEGORY_NETWORK,
            IOException(rawExceptionMessage) to HTTP_FAIL_CATEGORY_IO,
            RuntimeException(rawExceptionMessage) to HTTP_FAIL_CATEGORY_UNKNOWN,
        )
        for ((err, expectedCategory) in cases) {
            val got = classifyHttpFailureCategory(err)
            requireEquals(expectedCategory, got, "classify ${err.javaClass.simpleName}")
            requireTrue(!got.contains(secret)) { "category must never contain secret" }
        }
    }

    private fun testInlineCompletionLeavesZeroActiveHandles() {
        val backend = object : HttpBackend {
            override fun execute(
                method: String,
                url: String,
                headers: List<Pair<String, String>>,
                body: ByteArray,
                maxBytes: Int,
                priority: Int,
                onDone: (HttpReply) -> Unit,
            ): HttpCallHandle {
                onDone(HttpReply(200, emptyList(), byteArrayOf(1, 2, 3)))
                return object : HttpCallHandle {
                    override fun cancel() {
                        throw AssertionError("completed inline handle must not be cancelled")
                    }
                }
            }
        }
        val transport = HttpTransport(backend, ownsBackend = true)
        var replies = 0
        for (id in 1L..50L) {
            transport.execute(
                id = id,
                method = "GET",
                url = "https://example.test/$id",
                headers = emptyList(),
                body = ByteArray(0),
            ) { reply ->
                requireTrue(reply.ok) { "inline reply ok" }
                replies++
            }
            requireEquals(0, transport.activeCount(), "active handles after inline request $id")
        }
        requireEquals(50, replies, "all 50 inline replies delivered")
    }

    private fun testCancelBeforeHandleInstallCancelsHandleAndSuppressesReply() {
        val enteredExecute = CountDownLatch(1)
        val allowReturn = CountDownLatch(1)
        val handleCancelled = AtomicInteger(0)
        val capturedCallback = AtomicReference<((HttpReply) -> Unit)?>(null)

        val backend = object : HttpBackend {
            override fun execute(
                method: String,
                url: String,
                headers: List<Pair<String, String>>,
                body: ByteArray,
                maxBytes: Int,
                priority: Int,
                onDone: (HttpReply) -> Unit,
            ): HttpCallHandle {
                capturedCallback.set(onDone)
                enteredExecute.countDown()
                requireTrue(allowReturn.await(5, TimeUnit.SECONDS)) { "timed out waiting for cancel" }
                return object : HttpCallHandle {
                    override fun cancel() {
                        handleCancelled.incrementAndGet()
                    }
                }
            }
        }
        val transport = HttpTransport(backend, ownsBackend = true)
        val replies = AtomicInteger(0)
        val callerError = AtomicReference<Throwable?>(null)

        val caller = Thread {
            try {
                transport.execute(
                    id = 77L,
                    method = "GET",
                    url = "https://example.test/slow-start",
                    headers = emptyList(),
                    body = ByteArray(0),
                ) {
                    replies.incrementAndGet()
                }
            } catch (t: Throwable) {
                callerError.set(t)
            }
        }
        caller.start()
        requireTrue(enteredExecute.await(5, TimeUnit.SECONDS)) { "backend.execute did not start" }

        // Entry is already published before backend.execute returns, so cancel(77L) marks it cancelled.
        transport.cancel(77L)
        requireEquals(0, transport.activeCount(), "entry removed on cancel before handle install")
        requireEquals(0, handleCancelled.get(), "handle not returned yet")

        // Now let backend.execute return its handle: install() must immediately cancel it.
        allowReturn.countDown()
        caller.join(5000)
        requireTrue(!caller.isAlive) { "caller thread did not finish" }
        callerError.get()?.let { throw it }

        requireEquals(1, handleCancelled.get(), "late-arriving handle cancelled immediately on install")
        requireEquals(0, transport.activeCount(), "zero active handles after cancelled install")

        // Even if the backend still invokes onDone after cancel, HttpTransport suppresses it.
        capturedCallback.get()!!.invoke(HttpReply(200, emptyList(), byteArrayOf(9)))
        requireEquals(0, replies.get(), "reply suppressed after cancel-before-install")
    }

    private fun testCompletionDuringCancelLeavesZeroActiveHandles() {
        val enteredExecute = CountDownLatch(1)
        val allowReturn = CountDownLatch(1)
        val handleCancelled = AtomicInteger(0)
        val replies = AtomicInteger(0)
        val capturedCallback = AtomicReference<((HttpReply) -> Unit)?>(null)

        val backend = object : HttpBackend {
            override fun execute(
                method: String,
                url: String,
                headers: List<Pair<String, String>>,
                body: ByteArray,
                maxBytes: Int,
                priority: Int,
                onDone: (HttpReply) -> Unit,
            ): HttpCallHandle {
                capturedCallback.set(onDone)
                enteredExecute.countDown()
                requireTrue(allowReturn.await(5, TimeUnit.SECONDS)) { "timed out waiting for completion" }
                return object : HttpCallHandle {
                    override fun cancel() {
                        handleCancelled.incrementAndGet()
                    }
                }
            }
        }
        val transport = HttpTransport(backend, ownsBackend = true)
        val caller = Thread {
            transport.execute(
                id = 88L,
                method = "GET",
                url = "https://example.test/race",
                headers = emptyList(),
                body = ByteArray(0),
            ) {
                replies.incrementAndGet()
            }
        }
        caller.start()
        requireTrue(enteredExecute.await(5, TimeUnit.SECONDS)) { "backend.execute did not start" }

        // Worker completes before execute() returns, then cancel(88L) arrives before execute() finishes.
        capturedCallback.get()!!.invoke(HttpReply(200, emptyList(), byteArrayOf(4)))
        transport.cancel(88L)
        allowReturn.countDown()
        caller.join(5000)
        requireTrue(!caller.isAlive) { "caller thread did not finish" }

        requireEquals(1, replies.get(), "completion won the race and delivered once")
        requireEquals(0, handleCancelled.get(), "already-completed handle was not cancelled")
        requireEquals(0, transport.activeCount(), "zero active handles remain after completion+cancel race")
    }

    private fun testBackendExceptionCleansUpActiveEntry() {
        val backend = object : HttpBackend {
            override fun execute(
                method: String,
                url: String,
                headers: List<Pair<String, String>>,
                body: ByteArray,
                maxBytes: Int,
                priority: Int,
                onDone: (HttpReply) -> Unit,
            ): HttpCallHandle {
                throw IllegalStateException("boom")
            }
        }
        val transport = HttpTransport(backend, ownsBackend = true)
        var threw = false
        try {
            transport.execute(99L, "GET", "https://example.test/boom", emptyList(), ByteArray(0)) {}
        } catch (_: IllegalStateException) {
            threw = true
        }
        requireTrue(threw) { "expected exception from backend" }
        requireEquals(0, transport.activeCount(), "active entry cleaned up after execute exception")
    }

    private fun testShutdownCancelsPendingAndClearsActive() {
        val cancelled = AtomicInteger(0)
        val shutdownCalled = AtomicInteger(0)
        val backend = object : HttpBackend {
            override fun execute(
                method: String,
                url: String,
                headers: List<Pair<String, String>>,
                body: ByteArray,
                maxBytes: Int,
                priority: Int,
                onDone: (HttpReply) -> Unit,
            ): HttpCallHandle = object : HttpCallHandle {
                override fun cancel() {
                    cancelled.incrementAndGet()
                }
            }

            override fun shutdown() {
                shutdownCalled.incrementAndGet()
            }
        }
        val transport = HttpTransport(backend, ownsBackend = true)
        transport.execute(1L, "GET", "https://example.test/a", emptyList(), ByteArray(0)) {}
        transport.execute(2L, "GET", "https://example.test/b", emptyList(), ByteArray(0)) {}
        requireEquals(2, transport.activeCount(), "two active entries before shutdown")
        transport.shutdown()
        requireEquals(2, cancelled.get(), "shutdown cancelled both handles")
        requireEquals(0, transport.activeCount(), "shutdown cleared active map")
        requireEquals(1, shutdownCalled.get(), "owned backend shut down")
    }

    private fun testPlatformErrorClassification() {
        val secret = "secret_token_xyz"
        val timeoutErr = TestNetworkException(
            NetworkException.ERROR_TIMED_OUT,
            "https://private.example.test/?k=$secret timed out",
        )
        requireEquals(
            HTTP_FAIL_TIMEOUT to HTTP_FAIL_CATEGORY_TIMEOUT,
            classifyHttpEngineError(timeoutErr),
            "ERROR_TIMED_OUT classification",
        )
        val quicErr = TestNetworkException(
            NetworkException.ERROR_QUIC_PROTOCOL_FAILED,
            "https://private.example.test/?k=$secret quic failed",
        )
        requireEquals(
            HTTP_FAIL_NETWORK to HTTP_FAIL_CATEGORY_PROTOCOL,
            classifyHttpEngineError(quicErr),
            "ERROR_QUIC_PROTOCOL_FAILED classification",
        )
        val netErr = TestNetworkException(
            NetworkException.ERROR_HOSTNAME_NOT_RESOLVED,
            "https://private.example.test/?k=$secret dns failed",
        )
        requireEquals(
            HTTP_FAIL_NETWORK to HTTP_FAIL_CATEGORY_NETWORK,
            classifyHttpEngineError(netErr),
            "ERROR_HOSTNAME_NOT_RESOLVED classification",
        )
        val tlsErr = HttpException("https://private.example.test/?k=$secret", SSLException("cert $secret"))
        requireEquals(
            HTTP_FAIL_NETWORK to HTTP_FAIL_CATEGORY_TLS,
            classifyHttpEngineError(tlsErr),
            "SSL cause classification",
        )
    }

    private fun testPooledBackendFailureRedactionWithoutNetworkIo() {
        val secret = "tok_pooled_redaction_7744"
        // Use a malformed URL so URL(url) throws MalformedURLException with the full URL in its
        // message without opening any socket or performing external network I/O.
        val privateUrl = "not-a-scheme://downloads.example.test/users/bob/export?sig=$secret"
        val backend = PooledUrlConnectionBackend()
        val transport = HttpTransport(backend, ownsBackend = true)
        val logs = ArrayList<String>()
        val failMessages = ArrayList<String>()
        val done = CountDownLatch(1)
        val coordinator = OwnerHttpCoordinator(
            transport = transport,
            logWarn = { logs.add(it) },
            onComplete = { _, _ -> throw AssertionError("expected malformed URL failure") },
            onFail = { _, _, msg ->
                failMessages.add(msg)
                done.countDown()
            },
        )
        try {
            coordinator.dispatch(
                id = 55L,
                method = "GET",
                url = privateUrl,
                headers = emptyList(),
                body = ByteArray(0),
                scheduleOwner = { it() },
                onAfterReply = {},
            )
            requireTrue(done.await(5, TimeUnit.SECONDS)) { "pooled request did not fail in time" }
            requireEquals(0, transport.activeCount(), "pooled failure leaves zero active handles")
            requireEquals(0, coordinator.tracker.pendingCount(), "pooled failure retires pending count")
            requireEquals(1, logs.size, "one warning log for pooled failure")
            val logged = logs[0]
            requireTrue(logged.startsWith("http fail id=55 kind=")) { "unexpected log format: $logged" }
            requireTrue(!logged.contains(secret)) { "pooled failure log leaked secret: $logged" }
            requireTrue(!logged.contains("downloads.example.test")) { "pooled failure log leaked host: $logged" }
            requireTrue(!logged.contains("/users/bob")) { "pooled failure log leaked path: $logged" }
            requireEquals(1, failMessages.size, "fail callback received one message")
            requireTrue(!failMessages[0].contains(secret)) { "fail message leaked secret: ${failMessages[0]}" }
            requireTrue(!failMessages[0].contains("downloads.example.test")) {
                "fail message leaked host: ${failMessages[0]}"
            }
        } finally {
            transport.shutdown()
        }
    }

    private fun testOwnerCoordinatorCatchesSyncBackendThrowWithoutWedging() {
        val throwingBackend = object : HttpBackend {
            override fun execute(
                method: String,
                url: String,
                headers: List<Pair<String, String>>,
                body: ByteArray,
                maxBytes: Int,
                priority: Int,
                onDone: (HttpReply) -> Unit,
            ): HttpCallHandle {
                throw IllegalArgumentException("bad header or closed engine")
            }
        }
        val transport = HttpTransport(throwingBackend, ownsBackend = true)
        val ownerQueue = ArrayDeque<() -> Unit>()
        val failed = ArrayList<Pair<Long, Int>>()
        val afterCount = AtomicInteger(0)
        val coordinator = OwnerHttpCoordinator(
            transport = transport,
            logWarn = {},
            onComplete = { _, _ -> throw AssertionError("unexpected completion") },
            onFail = { id, kind, _ -> failed.add(id to kind) },
        )

        // Must NOT throw synchronously on the owner thread.
        coordinator.dispatch(
            id = 77L,
            method = "GET",
            url = "https://example.test/sync-throw",
            headers = listOf("Bad\r\nHeader" to "v"),
            body = ByteArray(0),
            scheduleOwner = { ownerQueue.addLast(it) },
            onAfterReply = { afterCount.incrementAndGet() },
        )
        requireEquals(0, transport.activeCount(), "transport cleaned up active entry")
        requireEquals(1, ownerQueue.size, "owner callback scheduled asynchronously")

        while (ownerQueue.isNotEmpty()) {
            ownerQueue.removeFirst().invoke()
        }
        requireEquals(listOf(77L to HTTP_FAIL_REFUSED), failed, "sync throw reports HTTP_FAIL_REFUSED")
        requireEquals(1, afterCount.get(), "post-reply drain ran once")
        requireEquals(0, coordinator.tracker.pendingCount(), "pending count retired cleanly")
        requireTrue(coordinator.tracker.isSettled(hasNewRequests = false)) {
            "tracker settled after sync backend throw"
        }
    }

    private fun testPlatformUrlValidationAndRequestTimeoutGuard() {
        // URL validator matches PooledUrlConnectionBackend scheme & host rules.
        requireTrue(isValidHttpRequestUrl("https://example.test/api")) { "valid https URL" }
        requireTrue(isValidHttpRequestUrl("http://127.0.0.1:8080/items")) { "valid http URL" }
        requireTrue(!isValidHttpRequestUrl("file:///etc/passwd")) { "rejects file scheme" }
        requireTrue(!isValidHttpRequestUrl("ftp://example.test/x")) { "rejects ftp scheme" }
        requireTrue(!isValidHttpRequestUrl("not-a-url")) { "rejects malformed URL" }
        requireTrue(!isValidHttpRequestUrl("https://example.test/bad\r\npath")) { "rejects control chars" }
        requireTrue(!isValidHttpRequestUrl("")) { "rejects empty URL" }

        // RequestTimeoutGuard fires connect timeout once for a blackholed peer.
        val scheduler = java.util.concurrent.Executors.newSingleThreadScheduledExecutor()
        try {
            val fired = AtomicInteger(0)
            val latch = CountDownLatch(1)
            val guard = RequestTimeoutGuard(
                scheduler = scheduler,
                connectTimeoutMs = 40L,
                readTimeoutMs = 200L,
                totalTimeoutMs = 500L,
            ) {
                fired.incrementAndGet()
                latch.countDown()
            }
            guard.startConnect()
            requireTrue(latch.await(2, TimeUnit.SECONDS)) { "connect timeout did not fire" }
            requireEquals(1, fired.get(), "timeout fires exactly once")

            // Activity resets phase timeout so a slow read completing before readTimeout never times out.
            val fired2 = AtomicInteger(0)
            val guard2 = RequestTimeoutGuard(
                scheduler = scheduler,
                connectTimeoutMs = 40L,
                readTimeoutMs = 300L,
                totalTimeoutMs = 500L,
            ) {
                fired2.incrementAndGet()
            }
            guard2.startConnect()
            guard2.onActivity()
            guard2.finish()
            // Verify scheduler has no pending firing after finish.
            val settled = CountDownLatch(1)
            scheduler.schedule({ settled.countDown() }, 80L, TimeUnit.MILLISECONDS)
            requireTrue(settled.await(2, TimeUnit.SECONDS)) { "barrier wait" }
            requireEquals(0, fired2.get(), "finished request must never fire timeout")
        } finally {
            scheduler.shutdownNow()
        }
    }
}

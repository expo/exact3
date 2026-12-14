package exact.android

import java.io.IOException
import java.io.InputStream
import java.security.MessageDigest
import java.util.concurrent.CompletableFuture

/**
 * Manages pre-boot HTTP preloads (`assets/launch.exls` and `Native.launchRequests`)
 * and local-dev `--origin FROM=TO` URL rewriting (`LLP 1240.002` D3).
 */
internal class ExactPreloadCache(private val openAsset: (String) -> InputStream) {
    private data class PreloadKey(
        val method: String,
        val url: String,
        val headers: List<String>,
        val bodyDigest: String,
    )

    private val preloads = HashMap<PreloadKey, CompletableFuture<HttpReply>>()
    private var finished = false

    // A build given `--origin FROM=TO` carries the asset; other builds read nothing.
    private val originRewrite: Pair<String, String>? by lazy {
        try {
            val lines = openAsset("exact-origin.txt").use { it.readBytes() }.toString(Charsets.UTF_8).lines()
            if (lines.size >= 2 && lines[0].isNotEmpty()) lines[0] to lines[1] else null
        } catch (_: IOException) {
            null
        }
    }

    fun rewriteOrigin(url: String): String {
        val rewrite = originRewrite ?: return url
        return if (url.startsWith(rewrite.first)) rewrite.second + url.substring(rewrite.first.length) else url
    }

    fun startExlsPreload(
        httpTransport: HttpTransport,
        scheduleIo: (() -> Unit) -> Boolean,
    ): CompletableFuture<ExlsReader.Manifest?> {
        val exlsFuture = CompletableFuture<ExlsReader.Manifest?>()
        if (!scheduleIo {
                val manifest = try {
                    openAsset("launch.exls").use { input ->
                        ExlsReader.decode(input.readBytes(), allowCleartextHttp = originRewrite != null)
                    }
                } catch (_: Throwable) {
                    null
                }
                if (manifest != null) {
                    for (r in manifest.preUrlRows) {
                        enqueuePreload(httpTransport, r.method, r.url, r.headers, r.body)
                    }
                }
                exlsFuture.complete(manifest)
            }
        ) {
            exlsFuture.complete(null)
        }
        return exlsFuture
    }

    fun enqueueLaunchRequests(
        plan: ByteArray,
        initialUrl: String,
        exlsManifest: ExlsReader.Manifest?,
        httpTransport: HttpTransport,
    ) {
        if (exlsManifest != null && !exlsManifest.hasRouteDependent) return
        val launchFrame = try {
            Native.launchRequests(plan, initialUrl)
        } catch (_: UnsatisfiedLinkError) {
            null
        } ?: return
        for (r in HttpTransport.decodeRequestsFrame(launchFrame)) {
            enqueuePreload(httpTransport, r.method, r.url, r.headers, r.body)
        }
    }

    fun take(
        method: String,
        url: String,
        headers: List<Pair<String, String>>,
        body: ByteArray,
    ): CompletableFuture<HttpReply>? = synchronized(preloads) {
        if (preloads.isEmpty()) null else preloads.remove(preloadKey(method, url, headers, body))
    }

    /** The first loader drain claims the launch rows. A later visit must fetch fresh data. */
    fun finishLaunch() {
        val unclaimed = synchronized(preloads) {
            finished = true
            preloads.values.toList().also { preloads.clear() }
        }
        unclaimed.forEach { it.cancel(false) }
    }

    private fun enqueuePreload(
        httpTransport: HttpTransport,
        method: String,
        url: String,
        headers: List<Pair<String, String>>,
        body: ByteArray,
    ) {
        val key = preloadKey(method, url, headers, body)
        val future = CompletableFuture<HttpReply>()
        synchronized(preloads) {
            if (finished || preloads.putIfAbsent(key, future) != null) return
        }
        // A launch row has no loader ID yet. Cancellation follows its future across adoption.
        val handle = try {
            httpTransport.execute(
                id = 0L,
                method = method,
                url = rewriteOrigin(url),
                headers = headers,
                body = body,
                maxBytes = API_BODY_CEILING_BYTES,
                priority = HTTP_PRIORITY_NORMAL,
            ) { reply -> future.complete(reply) }
        } catch (_: RuntimeException) {
            // A synchronous rejection must not strand the owner waiting for the manifest.
            future.complete(refusedHttpRequest())
            return
        }
        future.whenComplete { _, _ ->
            if (future.isCancelled) handle.cancel()
        }
    }

    private fun preloadKey(
        method: String,
        url: String,
        headers: List<Pair<String, String>>,
        body: ByteArray,
    ): PreloadKey = PreloadKey(
        method = method.uppercase(),
        url = url,
        headers = headers.mapNotNull { (k, v) ->
            val lower = k.lowercase()
            if (lower == "if-none-match" || lower == "if-modified-since") null else "$lower:${v.trim()}"
        }.sorted(),
        bodyDigest = if (body.isEmpty()) {
            ""
        } else {
            MessageDigest.getInstance("SHA-256")
                .digest(body)
                .joinToString("") { "%02x".format(it) }
        },
    )
}

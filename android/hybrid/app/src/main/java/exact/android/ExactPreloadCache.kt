package exact.android

import android.content.res.AssetManager
import java.io.IOException
import java.security.MessageDigest
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ConcurrentHashMap

/**
 * Manages pre-boot HTTP preloads (`assets/launch.exls` and `Native.launchRequests`)
 * and local-dev `--origin FROM=TO` URL rewriting (`LLP 1240.002` D3).
 */
internal class ExactPreloadCache(private val assets: AssetManager) {
    private data class PreloadKey(
        val method: String,
        val url: String,
        val headers: List<String>,
        val bodyDigest: String,
    )

    private val preloads = ConcurrentHashMap<PreloadKey, CompletableFuture<HttpReply>>()

    // A build given `--origin FROM=TO` carries the asset; other builds read nothing.
    private val originRewrite: Pair<String, String>? by lazy {
        try {
            val lines = assets.open("exact-origin.txt").use { it.readBytes() }.toString(Charsets.UTF_8).lines()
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
                    assets.open("launch.exls").use { input ->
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
    ): CompletableFuture<HttpReply>? = preloads.remove(preloadKey(method, url, headers, body))

    private fun enqueuePreload(
        httpTransport: HttpTransport,
        method: String,
        url: String,
        headers: List<Pair<String, String>>,
        body: ByteArray,
    ) {
        val key = preloadKey(method, url, headers, body)
        preloads.computeIfAbsent(key) {
            val future = CompletableFuture<HttpReply>()
            httpTransport.execute(
                id = 0L,
                method = method,
                url = rewriteOrigin(url),
                headers = headers,
                body = body,
                maxBytes = API_BODY_CEILING_BYTES,
                priority = HTTP_PRIORITY_NORMAL,
            ) { reply -> future.complete(reply) }
            future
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

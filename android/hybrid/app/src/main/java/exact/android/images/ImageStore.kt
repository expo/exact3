package exact.android.images

import android.content.ComponentCallbacks2
import android.content.Context
import android.content.res.AssetManager
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.os.Build
import android.os.SystemClock
import android.util.LruCache
import exact.android.FIT_NONE
import exact.android.HTTP_PRIORITY_HIGH
import exact.android.HTTP_PRIORITY_LOW
import exact.android.HTTP_PRIORITY_NORMAL
import exact.android.HttpCallHandle
import exact.android.HttpTransport
import exact.android.IMAGE_BODY_CEILING_BYTES
import java.nio.ByteBuffer
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.PriorityBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.ceil

data class ImageCacheKey(
    val url: String,
    val bucketW: Int,
    val bucketH: Int,
    val fit: Int,
)

data class ImageDemandSpec(
    val url: String,
    val widthPx: Int,
    val heightPx: Int,
    val fit: Int,
    val priority: Int,
)

/**
 * Prioritized, decoupled Android image pipeline with size-bucketed RAM LRU, `onTrimMemory`
 * eviction, scene-commit prefetch, per-URL cancellation, persistent `ImageDiskCache`, and
 * safe `ImageDecoder` (`ALLOCATOR_SOFTWARE` + `MEMORY_SIZE_POLICY_LOW_RAM`) (`LLP 1240.003` D3).
 */
class ImageStore(
    context: Context,
    private val assets: AssetManager,
    private val transport: HttpTransport,
    private val address: (String) -> String,
    private val onBatchReady: () -> Unit,
) {
    private val maxRamBytes = (Runtime.getRuntime().maxMemory() / 8L)
        .coerceIn(12L * 1024L * 1024L, 32L * 1024L * 1024L)
        .toInt()
    private val cache = object : LruCache<ImageCacheKey, Bitmap>(maxRamBytes) {
        override fun sizeOf(key: ImageCacheKey, value: Bitmap): Int = value.allocationByteCount
    }
    private val diskCache = ImageDiskCache(context.cacheDir)
    private val deliveredInSession = ConcurrentHashMap.newKeySet<String>()
    private val failedAssets = ConcurrentHashMap.newKeySet<String>()
    private val failedHttp = ConcurrentHashMap<String, HttpFailureBackoff>()
    private val pendingUrls = ConcurrentLinkedQueue<String>()
    private val notifyScheduled = AtomicBoolean(false)
    private val seqGen = AtomicLong(0L)

    private class Flight(
        val url: String,
        val demands: ConcurrentHashMap<ImageCacheKey, Int> = ConcurrentHashMap(),
        @Volatile var handle: HttpCallHandle? = null,
        @Volatile var cancelled: Boolean = false,
    )

    private val flights = ConcurrentHashMap<String, Flight>()

    private class DecodeTask(
        val priority: Int,
        val seq: Long,
        val block: () -> Unit,
    ) : Runnable, Comparable<DecodeTask> {
        override fun run() = block()
        override fun compareTo(other: DecodeTask): Int {
            val p = other.priority.compareTo(priority)
            return if (p != 0) p else other.seq.compareTo(seq) // LIFO within equal priority
        }
    }

    private val decodeWorkers = (Runtime.getRuntime().availableProcessors() / 2).coerceIn(2, 4)
    private val decodePool = ThreadPoolExecutor(
        decodeWorkers,
        decodeWorkers,
        30L,
        TimeUnit.SECONDS,
        PriorityBlockingQueue(),
    ) { r ->
        Thread(r, "ExactImageDecode").apply { isDaemon = true }
    }.apply {
        allowCoreThreadTimeOut(true)
    }
    private val lookupPool = ThreadPoolExecutor(
        4,
        4,
        15L,
        TimeUnit.SECONDS,
        PriorityBlockingQueue(),
    ) { r ->
        Thread(r, "ExactImgLookup").apply { isDaemon = true }
    }.apply {
        allowCoreThreadTimeOut(true)
    }

    private val acceptHeader: String = if (Build.VERSION.SDK_INT >= 31) {
        "image/avif,image/webp,image/png,image/jpeg,*/*;q=0.8"
    } else {
        "image/webp,image/png,image/jpeg,*/*;q=0.8"
    }

    fun drainReadyUrls(out: MutableList<String>) {
        notifyScheduled.set(false)
        while (true) {
            val url = pendingUrls.poll() ?: break
            out.add(url)
        }
    }

    fun onTrimMemory(level: Int) {
        when {
            level >= ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN ||
                level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL -> cache.evictAll()
            level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW -> cache.trimToSize(maxRamBytes / 2)
        }
    }

    /** Trigger prefetch/fetches directly from committed scene delta nodes and cancel retired URLs. */
    fun syncSceneNodes(liveSpecs: List<ImageDemandSpec>) {
        val liveUrls = HashSet<String>(liveSpecs.size)
        for (spec in liveSpecs) {
            if (spec.url.isEmpty() || spec.url.startsWith("exact-vec:")) continue
            liveUrls.add(spec.url)
            requestIfNeeded(spec.url, spec.widthPx, spec.heightPx, spec.fit, spec.priority)
        }
        val it = flights.entries.iterator()
        while (it.hasNext()) {
            val (url, flight) = it.next()
            if (!liveUrls.contains(url)) {
                flight.cancelled = true
                flight.handle?.cancel()
                it.remove()
            }
        }
    }

    /** Non-blocking draw-time lookup (falls back to triggering a load only on dynamic size changes). */
    fun getOrFetch(url: String, reqWidthPx: Int, reqHeightPx: Int, fit: Int = 0): Bitmap? {
        val key = cacheKey(url, reqWidthPx, reqHeightPx, fit)
        cache.get(key)?.let { return it }
        requestIfNeeded(url, reqWidthPx, reqHeightPx, fit, HTTP_PRIORITY_HIGH)
        return null
    }

    private fun requestIfNeeded(url: String, reqWidthPx: Int, reqHeightPx: Int, fit: Int, priority: Int) {
        val isHttp = url.startsWith("http://") || url.startsWith("https://")
        val assetPath = if (isHttp) null else bundledAssetPath(url)
        if (!isHttp && assetPath == null) return
        val key = cacheKey(url, reqWidthPx, reqHeightPx, fit)
        if (cache.get(key) != null) return
        if (assetPath != null && failedAssets.contains(url)) return
        if (assetPath == null) {
            val backoff = failedHttp[url]
            if (backoff != null && isHttpRetrySuppressed(backoff, SystemClock.uptimeMillis())) return
        }

        val existing = flights[url]
        if (existing != null && !existing.cancelled) {
            existing.demands.merge(key, priority) { a, b -> maxOf(a, b) }
            return
        }
        val flight = Flight(url)
        flight.demands[key] = priority
        if (flights.putIfAbsent(url, flight) != null) {
            flights[url]?.demands?.merge(key, priority) { a, b -> maxOf(a, b) }
            return
        }

        if (assetPath != null) {
            enqueueDecode(priority) {
                try {
                    if (flight.cancelled) return@enqueueDecode
                    decodeAndDeliverAll(flight, null, assetPath, null, null)
                } finally {
                    flights.remove(url, flight)
                }
            }
            return
        }

        // Check persistent encoded disk cache on a dedicated lookup pool so CPU image decodes
        // never head-of-line block dispatching network fetches for cache misses!
        lookupPool.execute(
            DecodeTask(priority, seqGen.incrementAndGet()) {
                if (flight.cancelled) {
                    flights.remove(url, flight)
                    return@DecodeTask
                }
                val diskEntry = diskCache.get(url)
                if (diskEntry != null) {
                    val now = System.currentTimeMillis()
                    val state = diskCache.freshness(diskEntry.meta, now, deliveredInSession.contains(url))
                    when (state) {
                        ImageDiskCache.Freshness.FRESH -> {
                            enqueueDecode(priority) {
                                try {
                                    if (!flight.cancelled) decodeAndDeliverAll(flight, diskEntry.bytes, null, null, null)
                                } finally {
                                    flights.remove(url, flight)
                                }
                            }
                            return@DecodeTask
                        }
                        ImageDiskCache.Freshness.STALE_WHILE_REVALIDATE -> {
                            enqueueDecode(priority) {
                                try {
                                    if (!flight.cancelled) decodeAndDeliverAll(flight, diskEntry.bytes, null, null, null)
                                } finally {
                                    flights.remove(url, flight)
                                }
                            }
                            revalidateBackground(url, diskEntry)
                            return@DecodeTask
                        }
                        ImageDiskCache.Freshness.REVALIDATE -> {
                            startNetworkFetch(flight, priority, diskEntry)
                            return@DecodeTask
                        }
                        ImageDiskCache.Freshness.EXPIRED -> {}
                    }
                }
                startNetworkFetch(flight, priority, null)
            },
        )
    }

    private fun startNetworkFetch(flight: Flight, priority: Int, revalidating: ImageDiskCache.CachedEntry?) {
        val headers = ArrayList<Pair<String, String>>(3)
        headers.add("Accept" to acceptHeader)
        if (revalidating != null) {
            revalidating.meta.etag?.let { headers.add("If-None-Match" to it) }
            revalidating.meta.lastModified?.let { headers.add("If-Modified-Since" to it) }
        }
        val targetUrl = address(flight.url)
        flight.handle = transport.execute(
            id = 0L,
            method = "GET",
            url = targetUrl,
            headers = headers,
            body = ByteArray(0),
            maxBytes = IMAGE_BODY_CEILING_BYTES,
            priority = priority,
        ) { reply ->
            if (flight.cancelled) {
                flights.remove(flight.url, flight)
                return@execute
            }
            if (reply.status == 304 && revalidating != null) {
                diskCache.refreshMetadataAsync(flight.url, revalidating, reply.headers)
                enqueueDecode(priority) {
                    try {
                        if (!flight.cancelled) {
                            decodeAndDeliverAll(flight, revalidating.bytes, null, null, null)
                        }
                    } finally {
                        flights.remove(flight.url, flight)
                    }
                }
                return@execute
            }
            val bytes = reply.body
            if (!reply.ok || bytes == null || bytes.isEmpty() || reply.status !in 200..299) {
                recordHttpFailure(flight.url, reply.status, SystemClock.uptimeMillis())
                flights.remove(flight.url, flight)
                return@execute
            }
            enqueueDecode(priority) {
                try {
                    if (!flight.cancelled) {
                        decodeAndDeliverAll(flight, bytes, null, reply.headers, flight.url)
                    }
                } finally {
                    flights.remove(flight.url, flight)
                }
            }
        }
    }

    private fun revalidateBackground(url: String, existing: ImageDiskCache.CachedEntry) {
        val headers = ArrayList<Pair<String, String>>(3)
        headers.add("Accept" to acceptHeader)
        existing.meta.etag?.let { headers.add("If-None-Match" to it) }
        existing.meta.lastModified?.let { headers.add("If-Modified-Since" to it) }
        transport.execute(
            id = 0L,
            method = "GET",
            url = address(url),
            headers = headers,
            body = ByteArray(0),
            maxBytes = IMAGE_BODY_CEILING_BYTES,
            priority = HTTP_PRIORITY_LOW,
        ) { reply ->
            if (reply.status == 304) {
                diskCache.refreshMetadataAsync(url, existing, reply.headers)
            } else if (reply.ok && reply.status in 200..299 && reply.body != null && reply.body.isNotEmpty()) {
                enqueueDecode(HTTP_PRIORITY_LOW) {
                    val probe = decodeBitmap(reply.body, null, 64, 64, 0)
                    if (probe != null) {
                        diskCache.storeAsync(url, reply.headers, reply.body)
                    }
                }
            }
        }
    }

    private fun decodeAndDeliverAll(
        flight: Flight,
        bytes: ByteArray?,
        assetPath: String?,
        storeHeaders: List<Pair<String, String>>?,
        storeUrl: String?,
    ) {
        var anyDecoded = false
        for ((key, _) in flight.demands) {
            if (flight.cancelled) return
            if (cache.get(key) != null) {
                anyDecoded = true
                continue
            }
            val bmp = decodeBitmap(bytes, assetPath, key.bucketW, key.bucketH, key.fit)
            if (bmp != null) {
                bmp.prepareToDraw()
                cache.put(key, bmp)
                anyDecoded = true
            }
        }
        if (anyDecoded) {
            failedHttp.remove(flight.url)
            if (deliveredInSession.size < 1024) {
                deliveredInSession.add(flight.url)
            }
            if (bytes != null && storeHeaders != null && storeUrl != null) {
                diskCache.storeAsync(storeUrl, storeHeaders, bytes)
            }
            pendingUrls.add(flight.url)
            if (notifyScheduled.compareAndSet(false, true)) {
                onBatchReady()
            }
        } else if (assetPath != null && failedAssets.size < 1024) {
            failedAssets.add(flight.url)
        } else if (assetPath == null) {
            recordHttpFailure(flight.url, 422, SystemClock.uptimeMillis())
        }
    }

    private fun decodeBitmap(
        bytes: ByteArray?,
        assetPath: String?,
        bucketW: Int,
        bucketH: Int,
        fit: Int,
    ): Bitmap? {
        return try {
            val src = if (assetPath != null) {
                ImageDecoder.createSource(assets, assetPath)
            } else if (bytes != null) {
                ImageDecoder.createSource(ByteBuffer.wrap(bytes))
            } else {
                return null
            }
            ImageDecoder.decodeBitmap(src) { decoder, info, _ ->
                // Software allocator keeps GestureController software-canvas rendering safe (LLP 1240.003 D3).
                decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                decoder.memorySizePolicy = ImageDecoder.MEMORY_POLICY_LOW_RAM
                val nw = info.size.width
                val nh = info.size.height
                if (fit != FIT_NONE && bucketW > 0 && bucketH > 0 && nw > 0 && nh > 0) {
                    val sx = bucketW.toFloat() / nw.toFloat()
                    val sy = bucketH.toFloat() / nh.toFloat()
                    val scale = minOf(1f, maxOf(sx, sy))
                    if (scale < 1f) {
                        val tw = ceil(nw * scale).toInt().coerceAtLeast(1)
                        val th = ceil(nh * scale).toInt().coerceAtLeast(1)
                        decoder.setTargetSize(tw, th)
                    }
                }
            }
        } catch (_: Throwable) {
            null
        }
    }

    private fun enqueueDecode(priority: Int, block: () -> Unit) {
        decodePool.execute(DecodeTask(priority, seqGen.incrementAndGet(), block))
    }

    private fun cacheKey(url: String, reqWidthPx: Int, reqHeightPx: Int, fit: Int): ImageCacheKey {
        if (fit == FIT_NONE) {
            return ImageCacheKey(url, 0, 0, fit)
        }
        val bw = (((reqWidthPx.coerceIn(32, 2048) + 31) / 32) * 32)
        val bh = (((reqHeightPx.coerceIn(32, 2048) + 31) / 32) * 32)
        return ImageCacheKey(url, bw, bh, fit)
    }

    private fun bundledAssetPath(url: String): String? {
        var path = url
        while (path.startsWith("./")) {
            path = path.removePrefix("./")
        }
        val stripped = path.removePrefix("assets/")
        if (stripped == path || stripped.isEmpty() || stripped.startsWith("/") || stripped.contains('\\')) {
            return null
        }
        val parts = stripped.split('/')
        if (parts.any { it.isEmpty() || it == "." || it == ".." || it.startsWith('.') }) return null
        return "app_assets/$stripped"
    }

    private fun recordHttpFailure(url: String, status: Int, nowMs: Long) {
        if (failedHttp.size >= 1024 && !failedHttp.containsKey(url)) return
        failedHttp.compute(url) { _, prev -> nextHttpFailureBackoff(prev, status, nowMs) }
    }

    fun shutdown() {
        for (f in flights.values) {
            f.cancelled = true
            f.handle?.cancel()
        }
        flights.clear()
        lookupPool.shutdownNow()
        decodePool.shutdownNow()
        diskCache.shutdown()
        cache.evictAll()
        failedAssets.clear()
        failedHttp.clear()
        deliveredInSession.clear()
    }

    internal data class HttpFailureBackoff(
        val attempts: Int,
        val retryAfterMs: Long,
        val permanent: Boolean,
    )

    internal companion object {
        const val HTTP_RETRY_BASE_MS = 5_000L
        const val HTTP_RETRY_MAX_MS = 60_000L

        /** Permanent 4xx client errors (excluding 408/429) stop retrying for the session; transient/5xx back off exponentially. */
        fun nextHttpFailureBackoff(
            prev: HttpFailureBackoff?,
            status: Int,
            nowMs: Long,
        ): HttpFailureBackoff {
            val permanent = status in 400..499 && status != 408 && status != 429
            val attempts = ((prev?.attempts ?: 0) + 1).coerceAtMost(8)
            if (permanent) {
                return HttpFailureBackoff(attempts = attempts, retryAfterMs = Long.MAX_VALUE, permanent = true)
            }
            val delay = (HTTP_RETRY_BASE_MS shl (attempts - 1).coerceAtMost(4)).coerceAtMost(HTTP_RETRY_MAX_MS)
            return HttpFailureBackoff(attempts = attempts, retryAfterMs = nowMs + delay, permanent = false)
        }

        fun isHttpRetrySuppressed(backoff: HttpFailureBackoff, nowMs: Long): Boolean =
            backoff.permanent || nowMs < backoff.retryAfterMs
    }
}

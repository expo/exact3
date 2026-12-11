package exact.android.images

import java.io.File
import java.io.FileOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.MessageDigest
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Multi-session-safe persistent encoded image disk cache (`LLP 1240.003` D3, `P12`, `P13`).
 *
 * Stores each entry as one self-describing atomic file `<sha256(url)>.exic` with layout:
 * `[magic "EXIC" (4B) | version=1 (2B) | metaLen (4B) | metaUTF8 | encodedImageBytes]`.
 * Zero shared mutable index file prevents corruption across multi-window instances or crashes.
 */
class ImageDiskCache(
    baseCacheDir: File,
    partition: String = "public",
    maxBytes: Long = 128L * 1024L * 1024L,
) {
    private val maxBytes: Long = maxBytes.coerceAtLeast(1L)

    data class EntryMeta(
        val url: String,
        val etag: String?,
        val lastModified: String?,
        val storedAtWallMs: Long,
        val maxAgeMs: Long,
        val swrMs: Long,
        val mustRevalidate: Boolean,
        val noCache: Boolean,
        val immutable: Boolean,
        val byteLen: Int,
        val policyMaxAgeMs: Long = maxAgeMs.coerceAtLeast(0L),
        val policySwrMs: Long = swrMs.coerceAtLeast(0L),
        val staleRemainingMs: Long = if (swrMs > 0L) {
            saturatingAdd(maxAgeMs.coerceAtLeast(0L), swrMs.coerceAtLeast(0L))
        } else {
            0L
        },
    )

    data class CachedEntry(
        val meta: EntryMeta,
        val bytes: ByteArray,
    )

    enum class Freshness { FRESH, STALE_WHILE_REVALIDATE, REVALIDATE, EXPIRED }

    private val dir: File
    private val io = Executors.newSingleThreadExecutor { r ->
        Thread(r, "ExactImageDiskCache").apply { isDaemon = true }
    }
    private val closed = AtomicBoolean(false)
    private val ioLock = Any()
    @Volatile
    private var writeCount = 0

    init {
        val safePart = sanitizePartition(partition)
        dir = File(File(baseCacheDir, "exact-image-cache"), safePart)
        dir.mkdirs()
    }

    fun get(url: String): CachedEntry? {
        val file = entryFile(url)
        if (!file.isFile) return null
        return try {
            val raw = file.readBytes()
            val entry = decodeExic(raw) ?: return null
            if (entry.meta.url != url) return null
            val now = System.currentTimeMillis()
            if (now - file.lastModified() > 60_000L) {
                file.setLastModified(now)
            }
            entry
        } catch (_: Throwable) {
            null
        }
    }

    fun freshness(meta: EntryMeta, nowWallMs: Long, inSessionDelivered: Boolean): Freshness {
        if (meta.immutable) return Freshness.FRESH
        // Clamp against backward wall-clock jumps and signed overflow so TTL never extends past maxAgeMs.
        val delta = elapsedWallMs(nowWallMs, meta.storedAtWallMs)
        if (!meta.noCache && delta < meta.maxAgeMs) {
            return Freshness.FRESH
        }
        if (inSessionDelivered && !meta.mustRevalidate && !meta.noCache) {
            return Freshness.FRESH
        }
        if (!meta.mustRevalidate && !meta.noCache && meta.staleRemainingMs > 0L && delta < meta.staleRemainingMs) {
            return Freshness.STALE_WHILE_REVALIDATE
        }
        if (meta.etag != null || meta.lastModified != null) {
            return Freshness.REVALIDATE
        }
        return Freshness.EXPIRED
    }

    private fun executeIo(block: () -> Unit): Boolean {
        synchronized(ioLock) {
            if (closed.get() || io.isShutdown) return false
            return try {
                io.execute(block)
                true
            } catch (_: RejectedExecutionException) {
                false
            }
        }
    }

    fun storeAsync(
        url: String,
        headers: List<Pair<String, String>>,
        encodedBytes: ByteArray,
        nowWallMs: Long = System.currentTimeMillis(),
    ) {
        if (closed.get() || encodedBytes.isEmpty() || encodedBytes.size > 16 * 1024 * 1024) return
        val meta = parseMeta(url, headers, encodedBytes.size, nowWallMs) ?: return
        executeIo {
            writeAtomic(url, meta, encodedBytes)
            maybeSweepAfterWrite()
        }
    }

    fun refreshMetadataAsync(
        url: String,
        existing: CachedEntry,
        notModifiedHeaders: List<Pair<String, String>>,
        nowWallMs: Long = System.currentTimeMillis(),
    ) {
        if (closed.get()) return
        val merged = parseMeta(url, notModifiedHeaders, existing.bytes.size, nowWallMs, existing.meta)
        if (merged == null) {
            executeIo { entryFile(url).delete() }
            return
        }
        executeIo {
            writeAtomic(url, merged, existing.bytes)
            maybeSweepAfterWrite()
        }
    }

    fun currentDiskUsage(): Long {
        val files = dir.listFiles { f -> f.isFile && f.name.endsWith(".exic") } ?: return 0L
        var total = 0L
        for (f in files) {
            total = saturatingAdd(total, f.length().coerceAtLeast(0L))
        }
        return total
    }

    fun wipe() {
        executeIo {
            dir.listFiles()?.forEach { it.delete() }
        }
    }

    fun shutdown() {
        synchronized(ioLock) {
            closed.set(true)
            io.shutdown()
        }
    }

    internal fun awaitIdle(timeoutMs: Long = 5_000L): Boolean {
        return try {
            io.submit {}.get(timeoutMs, TimeUnit.MILLISECONDS)
            true
        } catch (_: Throwable) {
            false
        }
    }

    private fun maybeSweepAfterWrite() {
        writeCount += 1
        // Sweep on the first write of each instance so short launches enforce the disk budget,
        // then every 32nd write thereafter.
        if (writeCount == 1 || writeCount % 32 == 0) {
            evictIfNeeded()
        }
    }

    private fun writeAtomic(url: String, meta: EntryMeta, body: ByteArray) {
        try {
            dir.mkdirs()
            val payload = encodeExic(meta, body)
            val target = entryFile(url)
            val tmp = File(dir, "${target.name}.${System.nanoTime()}.${Thread.currentThread().id}.tmp")
            FileOutputStream(tmp).use { it.write(payload) }
            if (!tmp.renameTo(target)) {
                target.delete()
                if (!tmp.renameTo(target)) {
                    tmp.delete()
                }
            }
        } catch (_: Throwable) {
        }
    }

    private fun evictIfNeeded() {
        val files = dir.listFiles { f -> f.isFile && f.name.endsWith(".exic") } ?: return
        var total = 0L
        for (f in files) {
            total = saturatingAdd(total, f.length().coerceAtLeast(0L))
        }
        if (total <= maxBytes) return
        val target = (maxBytes / 5L) * 4L + ((maxBytes % 5L) * 4L) / 5L
        files.sortWith(compareBy<File> { it.lastModified() }.thenBy { it.name })
        for (f in files) {
            if (total <= target) break
            val len = f.length().coerceAtLeast(0L)
            if (f.delete()) {
                total = (total - len).coerceAtLeast(0L)
            }
        }
    }

    private fun entryFile(url: String): File = File(dir, "${sha256Hex(url)}.exic")

    companion object {
        private val MAGIC = byteArrayOf('E'.code.toByte(), 'X'.code.toByte(), 'I'.code.toByte(), 'C'.code.toByte())
        private const val VERSION: Short = 1
        private const val MAX_DELTA_SECONDS = Long.MAX_VALUE / 1000L

        fun sanitizePartition(raw: String): String {
            val clean = raw.lowercase().filter { it in 'a'..'z' || it in '0'..'9' || it == '_' || it == '-' }.take(64)
            return if (clean.isEmpty()) "public" else clean
        }

        private fun sha256Hex(text: String): String {
            val digest = MessageDigest.getInstance("SHA-256").digest(text.toByteArray(Charsets.UTF_8))
            val chars = CharArray(digest.size * 2)
            val hex = "0123456789abcdef"
            for (i in digest.indices) {
                val b = digest[i].toInt() and 0xFF
                chars[i * 2] = hex[b ushr 4]
                chars[i * 2 + 1] = hex[b and 0x0F]
            }
            return String(chars)
        }

        fun isSafeExicField(value: String): Boolean {
            for (ch in value) {
                if (ch == '\u0000' || ch == '\r' || ch == '\n') return false
            }
            return true
        }

        fun parseMeta(
            url: String,
            headers: List<Pair<String, String>>,
            byteLen: Int,
            nowWallMs: Long,
            prior: EntryMeta? = null,
        ): EntryMeta? {
            if (url.isEmpty() || !isSafeExicField(url)) return null
            var hasCacheControl = false
            var noStore = false
            var ccNoCache = false
            var ccMustRevalidate = false
            var ccImmutable = false
            var ccMaxAgeMs = 0L
            var ccSwrMs = 0L
            var ageMs = 0L
            var etag = prior?.etag?.takeIf(::isSafeExicField)
            var lastModified = prior?.lastModified?.takeIf(::isSafeExicField)

            for ((k, v) in headers) {
                if (k.equals("vary", ignoreCase = true)) {
                    for (tok in v.split(',')) {
                        val t = tok.trim()
                        if (t == "*" || t.equals("authorization", true) || t.equals("cookie", true)) {
                            return null
                        }
                    }
                } else if (k.equals("cache-control", ignoreCase = true)) {
                    hasCacheControl = true
                    for (part in v.split(',')) {
                        val d = part.trim()
                        when {
                            d.equals("no-store", true) -> noStore = true
                            d.equals("no-cache", true) -> ccNoCache = true
                            d.equals("must-revalidate", true) -> ccMustRevalidate = true
                            d.equals("immutable", true) -> ccImmutable = true
                            d.contains('=') -> {
                                val eq = d.indexOf('=')
                                val dk = d.substring(0, eq).trim()
                                val dv = d.substring(eq + 1).trim().trim('"')
                                if (dk.equals("no-cache", true)) {
                                    ccNoCache = true
                                } else {
                                    val ms = parseDeltaSecondsMs(dv)
                                    if (ms != null) {
                                        if (dk.equals("max-age", true)) ccMaxAgeMs = ms
                                        else if (dk.equals("stale-while-revalidate", true)) ccSwrMs = ms
                                    }
                                }
                            }
                        }
                    }
                } else if (k.equals("age", ignoreCase = true)) {
                    parseDeltaSecondsMs(v.trim())?.let { ageMs = it }
                } else if (k.equals("etag", ignoreCase = true)) {
                    val trimmed = v.trim()
                    if (trimmed.isNotEmpty()) {
                        if (!isSafeExicField(trimmed)) return null
                        etag = trimmed
                    }
                } else if (k.equals("last-modified", ignoreCase = true)) {
                    val trimmed = v.trim()
                    if (trimmed.isNotEmpty()) {
                        if (!isSafeExicField(trimmed)) return null
                        lastModified = trimmed
                    }
                }
            }
            if (noStore) return null
            // RFC 9111 §4.3.4: a 304 response replaces supplied header fields and preserves omitted ones.
            val useSupplied = hasCacheControl || prior == null
            val noCache = if (useSupplied) ccNoCache else prior!!.noCache
            val mustRevalidate = if (useSupplied) ccMustRevalidate else prior!!.mustRevalidate
            val immutable = if (useSupplied) ccImmutable else prior!!.immutable
            val policyMaxAgeMs = if (useSupplied) ccMaxAgeMs else prior!!.policyMaxAgeMs
            val policySwrMs = if (useSupplied) ccSwrMs else prior!!.policySwrMs
            val effectiveMaxAge = saturatingSubNonNeg(policyMaxAgeMs, ageMs)
            val staleRemaining: Long
            val effectiveSwr: Long
            if (mustRevalidate || noCache || policySwrMs == 0L) {
                staleRemaining = 0L
                effectiveSwr = 0L
            } else {
                val staleTotal = saturatingAdd(policyMaxAgeMs, policySwrMs)
                staleRemaining = saturatingSubNonNeg(staleTotal, ageMs)
                effectiveSwr = saturatingSubNonNeg(staleRemaining, effectiveMaxAge)
            }
            return EntryMeta(
                url = url,
                etag = etag,
                lastModified = lastModified,
                storedAtWallMs = nowWallMs,
                maxAgeMs = effectiveMaxAge,
                swrMs = effectiveSwr,
                mustRevalidate = mustRevalidate,
                noCache = noCache,
                immutable = immutable,
                byteLen = byteLen,
                policyMaxAgeMs = policyMaxAgeMs,
                policySwrMs = policySwrMs,
                staleRemainingMs = staleRemaining,
            )
        }

        private fun parseDeltaSecondsMs(s: String): Long? {
            if (s.isEmpty() || !s.all { it in '0'..'9' }) return null
            val secs = s.toLongOrNull() ?: return Long.MAX_VALUE
            return saturatingSecondsToMs(secs)
        }

        private fun saturatingSecondsToMs(secs: Long): Long {
            if (secs <= 0L) return 0L
            if (secs > MAX_DELTA_SECONDS) return Long.MAX_VALUE
            return secs * 1000L
        }

        private fun saturatingAdd(a: Long, b: Long): Long {
            val sum = a + b
            if (((a xor sum) and (b xor sum)) < 0L) {
                return if (b >= 0L) Long.MAX_VALUE else Long.MIN_VALUE
            }
            return sum
        }

        private fun saturatingSubNonNeg(a: Long, b: Long): Long {
            if (a <= b) return 0L
            val diff = a - b
            return if (diff < 0L) Long.MAX_VALUE else diff
        }

        private fun elapsedWallMs(nowWallMs: Long, storedAtWallMs: Long): Long {
            if (nowWallMs < storedAtWallMs) return Long.MAX_VALUE
            val diff = nowWallMs - storedAtWallMs
            return if (diff < 0L) Long.MAX_VALUE else diff
        }

        private fun encodeExic(meta: EntryMeta, body: ByteArray): ByteArray {
            require(isSafeExicField(meta.url)) { "EXIC url contains forbidden control character" }
            require(meta.etag == null || isSafeExicField(meta.etag)) { "EXIC etag contains forbidden control character" }
            require(meta.lastModified == null || isSafeExicField(meta.lastModified)) { "EXIC lastModified contains forbidden control character" }
            val metaStr = buildString {
                append(meta.url).append('\n')
                append(meta.etag ?: "").append('\n')
                append(meta.lastModified ?: "").append('\n')
                append(meta.storedAtWallMs).append('\n')
                append(meta.maxAgeMs).append('\n')
                append(meta.swrMs).append('\n')
                append(if (meta.mustRevalidate) '1' else '0')
                append(if (meta.noCache) '1' else '0')
                append(if (meta.immutable) '1' else '0')
                append('\n').append(meta.policyMaxAgeMs)
                append('\n').append(meta.policySwrMs)
                append('\n').append(meta.staleRemainingMs)
            }
            val metaBytes = metaStr.toByteArray(Charsets.UTF_8)
            val buf = ByteBuffer.allocate(10 + metaBytes.size + body.size).order(ByteOrder.LITTLE_ENDIAN)
            buf.put(MAGIC)
            buf.putShort(VERSION)
            buf.putInt(metaBytes.size)
            buf.put(metaBytes)
            buf.put(body)
            return buf.array()
        }

        private fun decodeExic(raw: ByteArray): CachedEntry? {
            if (raw.size < 10) return null
            if (raw[0] != MAGIC[0] || raw[1] != MAGIC[1] || raw[2] != MAGIC[2] || raw[3] != MAGIC[3]) return null
            val buf = ByteBuffer.wrap(raw).order(ByteOrder.LITTLE_ENDIAN)
            buf.position(4)
            if (buf.short != VERSION) return null
            val metaLen = buf.int
            if (metaLen <= 0 || 10 + metaLen > raw.size) return null
            val metaStr = String(raw, 10, metaLen, Charsets.UTF_8)
            val lines = metaStr.split('\n')
            if (lines.size != 7 && lines.size != 10) return null
            if (lines[0].isEmpty() || !isSafeExicField(lines[0])) return null
            if (!isSafeExicField(lines[1]) || !isSafeExicField(lines[2])) return null
            if (lines[6].length != 3) return null
            val bodyLen = raw.size - (10 + metaLen)
            val body = ByteArray(bodyLen)
            System.arraycopy(raw, 10 + metaLen, body, 0, bodyLen)
            val flags = lines[6]
            val maxAge = (lines[4].toLongOrNull() ?: return null).coerceAtLeast(0L)
            val swr = (lines[5].toLongOrNull() ?: return null).coerceAtLeast(0L)
            val policyMaxAge = lines.getOrNull(7)?.toLongOrNull()?.coerceAtLeast(0L) ?: maxAge
            val policySwr = lines.getOrNull(8)?.toLongOrNull()?.coerceAtLeast(0L) ?: swr
            val staleRemaining = lines.getOrNull(9)?.toLongOrNull()?.coerceAtLeast(0L)
                ?: if (swr > 0L) saturatingAdd(maxAge, swr) else 0L
            val meta = EntryMeta(
                url = lines[0],
                etag = lines[1].ifEmpty { null },
                lastModified = lines[2].ifEmpty { null },
                storedAtWallMs = lines[3].toLongOrNull() ?: return null,
                maxAgeMs = maxAge,
                swrMs = swr,
                mustRevalidate = flags[0] == '1',
                noCache = flags[1] == '1',
                immutable = flags[2] == '1',
                byteLen = bodyLen,
                policyMaxAgeMs = policyMaxAge,
                policySwrMs = policySwr,
                staleRemainingMs = staleRemaining,
            )
            return CachedEntry(meta, body)
        }
    }
}

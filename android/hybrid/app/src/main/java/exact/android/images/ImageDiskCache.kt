package exact.android.images

import java.io.File
import java.io.FileOutputStream
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.MessageDigest
import java.util.concurrent.Executors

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
    private val maxBytes: Long = 128L * 1024L * 1024L,
) {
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
        val rawDelta = nowWallMs - meta.storedAtWallMs
        // Clamp against backward wall-clock jumps so TTL never extends past maxAgeMs.
        val delta = if (rawDelta < 0L) Long.MAX_VALUE else rawDelta
        if (!meta.noCache && delta < meta.maxAgeMs) {
            return Freshness.FRESH
        }
        if (inSessionDelivered && !meta.mustRevalidate && !meta.noCache) {
            return Freshness.FRESH
        }
        if (!meta.mustRevalidate && !meta.noCache && meta.swrMs > 0L && delta < meta.maxAgeMs + meta.swrMs) {
            return Freshness.STALE_WHILE_REVALIDATE
        }
        if (meta.etag != null || meta.lastModified != null) {
            return Freshness.REVALIDATE
        }
        return Freshness.EXPIRED
    }

    fun storeAsync(
        url: String,
        headers: List<Pair<String, String>>,
        encodedBytes: ByteArray,
        nowWallMs: Long = System.currentTimeMillis(),
    ) {
        if (encodedBytes.isEmpty() || encodedBytes.size > 16 * 1024 * 1024) return
        val meta = parseMeta(url, headers, encodedBytes.size, nowWallMs) ?: return
        io.execute {
            writeAtomic(url, meta, encodedBytes)
            writeCount += 1
            if (writeCount % 32 == 0) {
                evictIfNeeded()
            }
        }
    }

    fun refreshMetadataAsync(
        url: String,
        existing: CachedEntry,
        notModifiedHeaders: List<Pair<String, String>>,
        nowWallMs: Long = System.currentTimeMillis(),
    ) {
        val merged = parseMeta(url, notModifiedHeaders, existing.bytes.size, nowWallMs, existing.meta)
        if (merged == null) {
            io.execute { entryFile(url).delete() }
            return
        }
        io.execute {
            writeAtomic(url, merged, existing.bytes)
        }
    }

    fun wipe() {
        io.execute {
            dir.listFiles()?.forEach { it.delete() }
        }
    }

    fun shutdown() {
        io.shutdown()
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
        for (f in files) total += f.length()
        if (total <= maxBytes) return
        val target = (maxBytes * 4L) / 5L
        files.sortBy { it.lastModified() }
        for (f in files) {
            if (total <= target) break
            val len = f.length()
            if (f.delete()) total -= len
        }
    }

    private fun entryFile(url: String): File = File(dir, "${sha256Hex(url)}.exic")

    companion object {
        private val MAGIC = byteArrayOf('E'.code.toByte(), 'X'.code.toByte(), 'I'.code.toByte(), 'C'.code.toByte())
        private const val VERSION: Short = 1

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

        fun parseMeta(
            url: String,
            headers: List<Pair<String, String>>,
            byteLen: Int,
            nowWallMs: Long,
            prior: EntryMeta? = null,
        ): EntryMeta? {
            var noStore = false
            var noCache = false
            var mustRevalidate = false
            var immutable = false
            var maxAgeMs = 0L
            var swrMs = 0L
            var ageMs = 0L
            var etag = prior?.etag
            var lastModified = prior?.lastModified

            for ((k, v) in headers) {
                if (k.equals("vary", ignoreCase = true)) {
                    for (tok in v.split(',')) {
                        val t = tok.trim()
                        if (t == "*" || t.equals("authorization", true) || t.equals("cookie", true)) {
                            return null
                        }
                    }
                } else if (k.equals("cache-control", ignoreCase = true)) {
                    for (part in v.split(',')) {
                        val d = part.trim()
                        when {
                            d.equals("no-store", true) -> noStore = true
                            d.equals("no-cache", true) -> noCache = true
                            d.equals("must-revalidate", true) -> mustRevalidate = true
                            d.equals("immutable", true) -> immutable = true
                            d.contains('=') -> {
                                val eq = d.indexOf('=')
                                val dk = d.substring(0, eq).trim()
                                val dv = d.substring(eq + 1).trim().trim('"')
                                val secs = parseDeltaSeconds(dv)
                                if (secs != null) {
                                    if (dk.equals("max-age", true)) maxAgeMs = secs * 1000L
                                    else if (dk.equals("stale-while-revalidate", true)) swrMs = secs * 1000L
                                }
                            }
                        }
                    }
                } else if (k.equals("age", ignoreCase = true)) {
                    parseDeltaSeconds(v.trim())?.let { ageMs = it * 1000L }
                } else if (k.equals("etag", ignoreCase = true)) {
                    val trimmed = v.trim()
                    if (trimmed.isNotEmpty()) etag = trimmed
                } else if (k.equals("last-modified", ignoreCase = true)) {
                    val trimmed = v.trim()
                    if (trimmed.isNotEmpty()) lastModified = trimmed
                }
            }
            if (noStore) return null
            val effectiveMaxAge = (maxAgeMs - ageMs).coerceAtLeast(0L)
            return EntryMeta(
                url = url,
                etag = etag,
                lastModified = lastModified,
                storedAtWallMs = nowWallMs,
                maxAgeMs = effectiveMaxAge,
                swrMs = if (mustRevalidate || noCache) 0L else swrMs,
                mustRevalidate = mustRevalidate,
                noCache = noCache,
                immutable = immutable,
                byteLen = byteLen,
            )
        }

        private fun parseDeltaSeconds(s: String): Long? {
            if (s.isEmpty() || !s.all { it in '0'..'9' }) return null
            return s.toLongOrNull()
        }

        private fun encodeExic(meta: EntryMeta, body: ByteArray): ByteArray {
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
            if (lines.size < 7 || lines[6].length < 3) return null
            val bodyLen = raw.size - (10 + metaLen)
            val body = ByteArray(bodyLen)
            System.arraycopy(raw, 10 + metaLen, body, 0, bodyLen)
            val flags = lines[6]
            val meta = EntryMeta(
                url = lines[0],
                etag = lines[1].ifEmpty { null },
                lastModified = lines[2].ifEmpty { null },
                storedAtWallMs = lines[3].toLongOrNull() ?: return null,
                maxAgeMs = lines[4].toLongOrNull() ?: return null,
                swrMs = lines[5].toLongOrNull() ?: return null,
                mustRevalidate = flags[0] == '1',
                noCache = flags[1] == '1',
                immutable = flags[2] == '1',
                byteLen = bodyLen,
            )
            return CachedEntry(meta, body)
        }
    }
}

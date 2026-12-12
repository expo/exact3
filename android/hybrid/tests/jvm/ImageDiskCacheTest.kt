package exact.android.images

import java.io.File
import java.nio.file.Files

private fun requireTrue(condition: Boolean, message: () -> String) {
    if (!condition) throw AssertionError(message())
}

private fun requireEquals(expected: Any?, actual: Any?, label: String) {
    if (expected != actual) {
        throw AssertionError("$label: expected <$expected>, got <$actual>")
    }
}

/**
 * JVM regression suite for `ImageDiskCache`:
 * 1. RFC 9111 §4.3.4 304 header merging preserves omitted `Cache-Control` directives (`no-cache`,
 *    `must-revalidate`, `max-age`, `stale-while-revalidate`, `immutable`) and permits explicit
 *    304 `Cache-Control` / `Vary` / `Age` headers to replace them.
 * 2. Repeated short sessions writing 1 admissible image per reopen enforce the configured disk
 *    budget instead of growing past `maxBytes` indefinitely.
 * 3. Huge `max-age`, `stale-while-revalidate`, and `Age` values on both sides of
 *    `Long.MAX_VALUE / 1000` saturate cleanly without wrapping negative.
 * 4. `Age` consumes both freshness and `stale-while-revalidate` windows independently so an
 *    already-expired response never receives a fresh stale window.
 */
object ImageDiskCacheTest {
    @JvmStatic
    fun main(args: Array<String>) {
        test304PreservesOmittedNoCacheAndPositiveMaxAge()
        test304AllowsExplicitPolicyReplacementAndNoStoreDeletion()
        test304PreservesOriginalPolicyMaxAgeAcrossPriorAgeAndReopen()
        testReopenOneEntryPerInstanceEnforcesDiskBudget()
        testLargeCacheDurationsSaturateWithoutWrapping()
        testAgeConsumesFreshnessAndStaleWhileRevalidateIndependently()
        testExicRejectsNewlineAndNulInjectionInUrlAndValidators()
        testDiskCacheOperationsAfterShutdownNeverThrowRejectedExecution()
        println("ImageDiskCacheTest: all 8 cases passed")
    }

    private fun withTempDir(block: (File) -> Unit) {
        val dir = Files.createTempDirectory("exact-image-disk-cache-test").toFile()
        try {
            block(dir)
        } finally {
            dir.deleteRecursively()
        }
    }

    private fun test304PreservesOmittedNoCacheAndPositiveMaxAge() {
        withTempDir { root ->
            val cache = ImageDiskCache(root, partition = "p304", maxBytes = 4L * 1024L * 1024L)
            try {
                // Case A: initial response has ETag + Cache-Control: no-cache.
                // Validator-only 304 (omitting Cache-Control) must keep no-cache so neither normal
                // freshness nor in-session delivery skips the next required validation.
                val noCacheUrl = "https://cdn.example/no-cache.png"
                val bytes = ByteArray(64 * 1024) { it.toByte() }
                cache.storeAsync(
                    noCacheUrl,
                    listOf("ETag" to "\"v1\"", "Cache-Control" to "no-cache"),
                    bytes,
                    nowWallMs = 1_000L,
                )
                requireTrue(cache.awaitIdle()) { "storeAsync timed out" }
                val stored = requireNotNull(cache.get(noCacheUrl)) { "no-cache entry stored" }
                requireEquals(true, stored.meta.noCache, "initial noCache")
                requireEquals(
                    ImageDiskCache.Freshness.REVALIDATE,
                    cache.freshness(stored.meta, nowWallMs = 1_001L, inSessionDelivered = true),
                    "initial no-cache requires revalidation even in-session",
                )

                cache.refreshMetadataAsync(
                    noCacheUrl,
                    stored,
                    listOf("ETag" to "\"v1\""),
                    nowWallMs = 2_000L,
                )
                requireTrue(cache.awaitIdle()) { "refreshMetadataAsync timed out" }
                val refreshed = requireNotNull(cache.get(noCacheUrl)) { "refreshed no-cache entry" }
                requireEquals(true, refreshed.meta.noCache, "304 without Cache-Control keeps noCache")
                requireEquals("\"v1\"", refreshed.meta.etag, "304 keeps ETag")
                requireTrue(stored.bytes.contentEquals(bytes)) { "stored image differs" }
                requireTrue(refreshed.bytes.contentEquals(bytes)) { "304 changed the image" }
                requireEquals(2_000L, refreshed.meta.storedAtWallMs, "304 updates storedAtWallMs")
                requireEquals(
                    ImageDiskCache.Freshness.REVALIDATE,
                    cache.freshness(refreshed.meta, nowWallMs = 2_001L, inSessionDelivered = true),
                    "refreshed no-cache still refuses in-session shortcut",
                )

                // Case B: initial response has ETag + max-age=60, stale-while-revalidate=30.
                // Validator-only 304 preserves max-age=60 and swr=30 and resets the freshness timer.
                val maxAgeUrl = "https://cdn.example/max-age.png"
                cache.storeAsync(
                    maxAgeUrl,
                    listOf(
                        "ETag" to "\"m1\"",
                        "Cache-Control" to "max-age=60, stale-while-revalidate=30",
                    ),
                    bytes,
                    nowWallMs = 10_000L,
                )
                requireTrue(cache.awaitIdle()) { "storeAsync max-age timed out" }
                val storedMax = requireNotNull(cache.get(maxAgeUrl)) { "max-age entry stored" }
                cache.refreshMetadataAsync(
                    maxAgeUrl,
                    storedMax,
                    listOf("ETag" to "\"m2\""),
                    nowWallMs = 100_000L,
                )
                requireTrue(cache.awaitIdle()) { "refreshMetadataAsync max-age timed out" }
                val refreshedMax = requireNotNull(cache.get(maxAgeUrl)) { "refreshed max-age entry" }
                requireEquals("\"m2\"", refreshedMax.meta.etag, "304 replaces ETag")
                requireEquals(60_000L, refreshedMax.meta.maxAgeMs, "304 preserves positive max-age")
                requireEquals(30_000L, refreshedMax.meta.swrMs, "304 preserves swr")
                requireEquals(90_000L, refreshedMax.meta.staleRemainingMs, "304 preserves stale window")
                requireEquals(
                    ImageDiskCache.Freshness.FRESH,
                    cache.freshness(refreshedMax.meta, nowWallMs = 159_999L, inSessionDelivered = false),
                    "refreshed entry is fresh across relaunch within preserved max-age",
                )
                requireEquals(
                    ImageDiskCache.Freshness.STALE_WHILE_REVALIDATE,
                    cache.freshness(refreshedMax.meta, nowWallMs = 160_000L, inSessionDelivered = false),
                    "refreshed entry enters SWR after preserved max-age",
                )
                requireEquals(
                    ImageDiskCache.Freshness.REVALIDATE,
                    cache.freshness(refreshedMax.meta, nowWallMs = 190_000L, inSessionDelivered = false),
                    "refreshed entry requires revalidation after preserved max-age + swr",
                )
            } finally {
                cache.shutdown()
            }
        }
    }

    private fun test304AllowsExplicitPolicyReplacementAndNoStoreDeletion() {
        withTempDir { root ->
            val cache = ImageDiskCache(root, partition = "p304rep", maxBytes = 4L * 1024L * 1024L)
            try {
                val url = "https://cdn.example/replaceable.png"
                val bytes = byteArrayOf(9, 8, 7)
                cache.storeAsync(
                    url,
                    listOf("ETag" to "\"e1\"", "Cache-Control" to "no-cache, must-revalidate"),
                    bytes,
                    nowWallMs = 1_000L,
                )
                requireTrue(cache.awaitIdle()) { "storeAsync timed out" }
                val initial = requireNotNull(cache.get(url)) { "initial entry stored" }
                requireEquals(true, initial.meta.noCache, "initial noCache")
                requireEquals(true, initial.meta.mustRevalidate, "initial mustRevalidate")

                // Explicit 304 Cache-Control replaces stored Cache-Control directives.
                cache.refreshMetadataAsync(
                    url,
                    initial,
                    listOf("Cache-Control" to "max-age=120"),
                    nowWallMs = 5_000L,
                )
                requireTrue(cache.awaitIdle()) { "refreshMetadataAsync replacement timed out" }
                val replaced = requireNotNull(cache.get(url)) { "replaced entry stored" }
                requireEquals(false, replaced.meta.noCache, "explicit 304 Cache-Control clears noCache")
                requireEquals(false, replaced.meta.mustRevalidate, "explicit 304 Cache-Control clears mustRevalidate")
                requireEquals(120_000L, replaced.meta.maxAgeMs, "explicit 304 max-age applied")
                requireEquals("\"e1\"", replaced.meta.etag, "omitted ETag preserved")
                requireEquals(
                    ImageDiskCache.Freshness.FRESH,
                    cache.freshness(replaced.meta, nowWallMs = 124_999L, inSessionDelivered = false),
                    "replaced policy is fresh",
                )

                // Explicit 304 with no-store removes the cached file.
                cache.refreshMetadataAsync(
                    url,
                    replaced,
                    listOf("Cache-Control" to "no-store"),
                    nowWallMs = 6_000L,
                )
                requireTrue(cache.awaitIdle()) { "refreshMetadataAsync no-store timed out" }
                requireEquals(null, cache.get(url), "304 with no-store deletes stored entry")
            } finally {
                cache.shutdown()
            }
        }
    }

    private fun test304PreservesOriginalPolicyMaxAgeAcrossPriorAgeAndReopen() {
        withTempDir { root ->
            val url = "https://cdn.example/aged.png"
            val bytes = byteArrayOf(4, 5, 6)
            val first = ImageDiskCache(root, partition = "paged", maxBytes = 4L * 1024L * 1024L)
            try {
                // Stored with max-age=60 and Age=60 (effective maxAgeMs=0 initially, policyMaxAgeMs=60_000).
                first.storeAsync(
                    url,
                    listOf("ETag" to "\"a1\"", "Cache-Control" to "max-age=60", "Age" to "60"),
                    bytes,
                    nowWallMs = 1_000L,
                )
                requireTrue(first.awaitIdle()) { "initial aged store timed out" }
            } finally {
                first.shutdown()
            }

            // Reopen from disk and revalidate with validator-only 304 (Age omitted -> fresh 60s window).
            val reopened = ImageDiskCache(root, partition = "paged", maxBytes = 4L * 1024L * 1024L)
            try {
                val disk = requireNotNull(reopened.get(url)) { "aged entry persisted across reopen" }
                requireEquals(0L, disk.meta.maxAgeMs, "initial aged entry has 0 remaining fresh time")
                requireEquals(60_000L, disk.meta.policyMaxAgeMs, "persisted policyMaxAgeMs survives reopen")

                reopened.refreshMetadataAsync(
                    url,
                    disk,
                    listOf("ETag" to "\"a1\""),
                    nowWallMs = 10_000L,
                )
                requireTrue(reopened.awaitIdle()) { "304 refresh timed out" }
                val refreshed = requireNotNull(reopened.get(url)) { "refreshed entry present" }
                requireEquals(60_000L, refreshed.meta.maxAgeMs, "validator-only 304 restores full policy max-age")
                requireEquals(
                    ImageDiskCache.Freshness.FRESH,
                    reopened.freshness(refreshed.meta, nowWallMs = 69_999L, inSessionDelivered = false),
                    "fresh for 60s after 304 without Age",
                )

                // Validator-only 304 carrying Age: 20 deducts 20s from preserved policy max-age=60.
                reopened.refreshMetadataAsync(
                    url,
                    refreshed,
                    listOf("ETag" to "\"a1\"", "Age" to "20"),
                    nowWallMs = 80_000L,
                )
                requireTrue(reopened.awaitIdle()) { "aged 304 refresh timed out" }
                val agedRefresh = requireNotNull(reopened.get(url)) { "aged 304 entry present" }
                requireEquals(40_000L, agedRefresh.meta.maxAgeMs, "304 with Age=20 leaves 40s fresh")
                requireEquals(
                    ImageDiskCache.Freshness.FRESH,
                    reopened.freshness(agedRefresh.meta, nowWallMs = 119_999L, inSessionDelivered = false),
                    "fresh just before 40s",
                )
                requireEquals(
                    ImageDiskCache.Freshness.REVALIDATE,
                    reopened.freshness(agedRefresh.meta, nowWallMs = 120_000L, inSessionDelivered = false),
                    "revalidates at 40s",
                )
            } finally {
                reopened.shutdown()
            }
        }
    }

    private fun testReopenOneEntryPerInstanceEnforcesDiskBudget() {
        withTempDir { root ->
            val maxBytes = 4_096L
            val payload = ByteArray(1_024) { (it and 0xFF).toByte() }
            val cacheDir = File(File(root, "exact-image-cache"), "budget")

            // Repeatedly reopen a fresh ImageDiskCache instance and write 1 distinct admissible image each.
            // Without first-write eviction, 12 instances would accumulate >12 KiB (>3x budget).
            for (i in 0 until 12) {
                val instance = ImageDiskCache(root, partition = "budget", maxBytes = maxBytes)
                try {
                    val url = "https://cdn.example/session-$i.jpg"
                    instance.storeAsync(
                        url,
                        listOf("Cache-Control" to "max-age=600"),
                        payload,
                        nowWallMs = 1_000L + i * 1_000L,
                    )
                    requireTrue(instance.awaitIdle()) { "storeAsync for session $i timed out" }
                    // Give each file a distinct monotonic mtime so oldest entries are deterministically evicted.
                    val files = cacheDir.listFiles { f -> f.isFile && f.name.endsWith(".exic") } ?: emptyArray()
                    val newest = files.maxByOrNull { it.lastModified() }
                    newest?.setLastModified(1_700_000_000_000L + i * 10_000L)
                    val usage = instance.currentDiskUsage()
                    requireTrue(usage <= maxBytes) {
                        "disk usage $usage exceeded configured maxBytes $maxBytes on session $i"
                    }
                } finally {
                    instance.shutdown()
                }
            }

            val verifier = ImageDiskCache(root, partition = "budget", maxBytes = maxBytes)
            try {
                val finalUsage = verifier.currentDiskUsage()
                requireTrue(finalUsage > 0L && finalUsage <= maxBytes) {
                    "expected final usage in (0, $maxBytes], got $finalUsage"
                }
                requireTrue(verifier.get("https://cdn.example/session-11.jpg") != null) {
                    "most recent session entry should remain cached"
                }
                requireEquals(
                    null,
                    verifier.get("https://cdn.example/session-0.jpg"),
                    "oldest session entry should have been evicted",
                )
            } finally {
                verifier.shutdown()
            }
        }
    }

    private fun testLargeCacheDurationsSaturateWithoutWrapping() {
        val boundarySecs = Long.MAX_VALUE / 1000L
        val overBoundarySecs = boundarySecs + 1L
        val maxSignedSecs = Long.MAX_VALUE
        val beyondSignedSecs = "99999999999999999999999999999"

        // 1. Exact representable boundary: (Long.MAX_VALUE / 1000) * 1000 fits in Long without wrapping.
        val atBoundary = requireNotNull(
            ImageDiskCache.parseMeta(
                url = "https://cdn.example/at-boundary.png",
                headers = listOf("Cache-Control" to "max-age=$boundarySecs, stale-while-revalidate=60"),
                byteLen = 16,
                nowWallMs = 10_000L,
            ),
        )
        requireEquals(boundarySecs * 1000L, atBoundary.maxAgeMs, "exact boundary max-age ms")
        requireEquals(Long.MAX_VALUE, atBoundary.staleRemainingMs, "boundary max-age + swr saturates")

        // 2. Just past the millisecond boundary, at Long.MAX_VALUE, and beyond 64-bit decimal range.
        for (rawSecs in listOf(overBoundarySecs.toString(), maxSignedSecs.toString(), beyondSignedSecs)) {
            val hugeMaxAge = requireNotNull(
                ImageDiskCache.parseMeta(
                    url = "https://cdn.example/huge-max-$rawSecs.png",
                    headers = listOf("Cache-Control" to "max-age=$rawSecs, stale-while-revalidate=$rawSecs"),
                    byteLen = 16,
                    nowWallMs = 10_000L,
                ),
            )
            requireEquals(Long.MAX_VALUE, hugeMaxAge.maxAgeMs, "huge max-age=$rawSecs saturates")
            requireEquals(Long.MAX_VALUE, hugeMaxAge.staleRemainingMs, "huge staleRemaining=$rawSecs saturates")
            requireTrue(hugeMaxAge.swrMs >= 0L) { "huge swrMs must stay non-negative" }

            val hugeAge = requireNotNull(
                ImageDiskCache.parseMeta(
                    url = "https://cdn.example/huge-age-$rawSecs.png",
                    headers = listOf(
                        "Cache-Control" to "max-age=60, stale-while-revalidate=30",
                        "Age" to rawSecs,
                        "ETag" to "\"v1\"",
                    ),
                    byteLen = 16,
                    nowWallMs = 10_000L,
                ),
            )
            requireEquals(0L, hugeAge.maxAgeMs, "huge Age=$rawSecs exhausts max-age without wrapping positive")
            requireEquals(0L, hugeAge.swrMs, "huge Age=$rawSecs exhausts swr")
            requireEquals(0L, hugeAge.staleRemainingMs, "huge Age=$rawSecs exhausts staleRemainingMs")
        }

        // 3. Freshness decisions stay deterministic and non-negative even near Long.MAX_VALUE timestamps.
        withTempDir { root ->
            val cache = ImageDiskCache(root, partition = "overflow", maxBytes = 1024L * 1024L)
            try {
                requireEquals(
                    ImageDiskCache.Freshness.FRESH,
                    cache.freshness(atBoundary, nowWallMs = 10_000L + 60_000L, inSessionDelivered = false),
                    "huge max-age stays fresh",
                )
                val hugeSwrOnly = requireNotNull(
                    ImageDiskCache.parseMeta(
                        url = "https://cdn.example/huge-swr.png",
                        headers = listOf("Cache-Control" to "max-age=10, stale-while-revalidate=$overBoundarySecs"),
                        byteLen = 16,
                        nowWallMs = 10_000L,
                    ),
                )
                requireEquals(10_000L, hugeSwrOnly.maxAgeMs, "normal max-age kept")
                requireEquals(Long.MAX_VALUE, hugeSwrOnly.staleRemainingMs, "huge swr saturates staleRemainingMs")
                requireEquals(
                    ImageDiskCache.Freshness.STALE_WHILE_REVALIDATE,
                    cache.freshness(hugeSwrOnly, nowWallMs = 20_000L, inSessionDelivered = false),
                    "huge swr enters SWR after max-age without wrapping",
                )
                // Backward clock jump (now < storedAt) must still expire/revalidate, never treat as fresh.
                requireEquals(
                    ImageDiskCache.Freshness.EXPIRED,
                    cache.freshness(atBoundary, nowWallMs = 9_999L, inSessionDelivered = false),
                    "backward wall clock jump expires entry",
                )
                // Signed subtraction overflow (now = Long.MAX_VALUE, storedAt = -10) clamps delta to Long.MAX_VALUE.
                val negStored = requireNotNull(
                    ImageDiskCache.parseMeta(
                        url = "https://cdn.example/neg-stored.png",
                        headers = listOf("Cache-Control" to "max-age=60", "ETag" to "\"z\""),
                        byteLen = 16,
                        nowWallMs = -10L,
                    ),
                )
                requireEquals(
                    ImageDiskCache.Freshness.REVALIDATE,
                    cache.freshness(negStored, nowWallMs = Long.MAX_VALUE, inSessionDelivered = false),
                    "overflowing elapsed wall delta must not wrap negative into FRESH",
                )
            } finally {
                cache.shutdown()
            }
        }
    }

    private fun testAgeConsumesFreshnessAndStaleWhileRevalidateIndependently() {
        withTempDir { root ->
            val cache = ImageDiskCache(root, partition = "swr-age", maxBytes = 1024L * 1024L)
            try {
                // Case 1: max-age=10, swr=20, Age=5 -> 5s fresh, 25s total stale window (20s SWR after fresh).
                val insideFresh = requireNotNull(
                    ImageDiskCache.parseMeta(
                        url = "https://cdn.example/inside-fresh.png",
                        headers = listOf(
                            "Cache-Control" to "max-age=10, stale-while-revalidate=20",
                            "Age" to "5",
                            "ETag" to "\"v1\"",
                        ),
                        byteLen = 16,
                        nowWallMs = 1_000L,
                    ),
                )
                requireEquals(5_000L, insideFresh.maxAgeMs, "insideFresh remaining fresh ms")
                requireEquals(25_000L, insideFresh.staleRemainingMs, "insideFresh remaining stale ms")
                requireEquals(
                    ImageDiskCache.Freshness.FRESH,
                    cache.freshness(insideFresh, nowWallMs = 5_999L, inSessionDelivered = false),
                    "just before fresh deadline",
                )
                requireEquals(
                    ImageDiskCache.Freshness.STALE_WHILE_REVALIDATE,
                    cache.freshness(insideFresh, nowWallMs = 6_000L, inSessionDelivered = false),
                    "at fresh deadline enters SWR",
                )
                requireEquals(
                    ImageDiskCache.Freshness.STALE_WHILE_REVALIDATE,
                    cache.freshness(insideFresh, nowWallMs = 25_999L, inSessionDelivered = false),
                    "just before stale deadline remains SWR",
                )
                requireEquals(
                    ImageDiskCache.Freshness.REVALIDATE,
                    cache.freshness(insideFresh, nowWallMs = 26_000L, inSessionDelivered = false),
                    "at stale deadline must revalidate",
                )

                // Case 2: max-age=10, swr=20, Age=15 -> 0s fresh, only 15s of stale allowance remaining.
                val insideStale = requireNotNull(
                    ImageDiskCache.parseMeta(
                        url = "https://cdn.example/inside-stale.png",
                        headers = listOf(
                            "Cache-Control" to "max-age=10, stale-while-revalidate=20",
                            "Age" to "15",
                            "ETag" to "\"v1\"",
                        ),
                        byteLen = 16,
                        nowWallMs = 1_000L,
                    ),
                )
                requireEquals(0L, insideStale.maxAgeMs, "insideStale has 0 fresh remaining")
                requireEquals(15_000L, insideStale.staleRemainingMs, "insideStale has 15s stale remaining")
                requireEquals(
                    ImageDiskCache.Freshness.STALE_WHILE_REVALIDATE,
                    cache.freshness(insideStale, nowWallMs = 15_999L, inSessionDelivered = false),
                    "just below 15s remaining stale deadline serves SWR",
                )
                requireEquals(
                    ImageDiskCache.Freshness.REVALIDATE,
                    cache.freshness(insideStale, nowWallMs = 16_000L, inSessionDelivered = false),
                    "at 15s remaining stale deadline must revalidate instead of restarting full 20s SWR",
                )

                // Case 3: Age == max-age + swr and Age > max-age + swr -> both windows exhausted immediately.
                for ((cc, age) in listOf(
                    "max-age=10, stale-while-revalidate=20" to "30",
                    "max-age=60, stale-while-revalidate=30" to "100",
                )) {
                    val exhausted = requireNotNull(
                        ImageDiskCache.parseMeta(
                            url = "https://cdn.example/exhausted-$age.png",
                            headers = listOf(
                                "Cache-Control" to cc,
                                "Age" to age,
                                "ETag" to "\"v1\"",
                            ),
                            byteLen = 16,
                            nowWallMs = 1_000L,
                        ),
                    )
                    requireEquals(0L, exhausted.maxAgeMs, "exhausted ($cc, Age=$age) fresh remaining")
                    requireEquals(0L, exhausted.swrMs, "exhausted ($cc, Age=$age) swr remaining")
                    requireEquals(0L, exhausted.staleRemainingMs, "exhausted ($cc, Age=$age) stale remaining")
                    requireEquals(
                        ImageDiskCache.Freshness.REVALIDATE,
                        cache.freshness(exhausted, nowWallMs = 1_001L, inSessionDelivered = false),
                        "exhausted ($cc, Age=$age) must revalidate 1ms after receipt",
                    )
                }

                // Case 4: exhausted without validator expires immediately and persists accurately across disk round-trip.
                val noValUrl = "https://cdn.example/exhausted-no-validator.png"
                cache.storeAsync(
                    noValUrl,
                    listOf("Cache-Control" to "max-age=60, stale-while-revalidate=30", "Age" to "100"),
                    byteArrayOf(7, 7, 7),
                    nowWallMs = 1_000L,
                )
                requireTrue(cache.awaitIdle()) { "storeAsync exhausted timed out" }
                val persisted = requireNotNull(cache.get(noValUrl)) { "persisted exhausted entry" }
                requireEquals(0L, persisted.meta.staleRemainingMs, "persisted staleRemainingMs stays 0")
                requireEquals(
                    ImageDiskCache.Freshness.EXPIRED,
                    cache.freshness(persisted.meta, nowWallMs = 1_001L, inSessionDelivered = false),
                    "exhausted entry without validator is EXPIRED after disk round-trip",
                )
            } finally {
                cache.shutdown()
            }
        }
    }

    private fun testExicRejectsNewlineAndNulInjectionInUrlAndValidators() {
        withTempDir { root ->
            val cache = ImageDiskCache(root, partition = "exic-inj", maxBytes = 4L * 1024L * 1024L)
            try {
                // Interior newline in ETag attempting to shift storedAtWallMs/maxAgeMs/immutable fields.
                val spoofedEtag = "\"v1\"\n\n9999999999999\n999999999\n0\n001"
                requireEquals(
                    null,
                    ImageDiskCache.parseMeta(
                        url = "https://cdn.example/img.png",
                        headers = listOf("ETag" to spoofedEtag, "Cache-Control" to "max-age=60"),
                        byteLen = 8,
                        nowWallMs = 1_000L,
                    ),
                    "parseMeta must refuse newline in ETag",
                )
                requireEquals(
                    null,
                    ImageDiskCache.parseMeta(
                        url = "https://cdn.example/img.png",
                        headers = listOf("Last-Modified" to "Wed, 21 Oct 2025\r\nInjected"),
                        byteLen = 8,
                        nowWallMs = 1_000L,
                    ),
                    "parseMeta must refuse CR/LF in Last-Modified",
                )
                requireEquals(
                    null,
                    ImageDiskCache.parseMeta(
                        url = "https://cdn.example/img.png",
                        headers = listOf("ETag" to "\"ok\u0000nul\""),
                        byteLen = 8,
                        nowWallMs = 1_000L,
                    ),
                    "parseMeta must refuse NUL in ETag",
                )
                requireEquals(
                    null,
                    ImageDiskCache.parseMeta(
                        url = "https://cdn.example/bad\nurl.png",
                        headers = listOf("Cache-Control" to "max-age=60"),
                        byteLen = 8,
                        nowWallMs = 1_000L,
                    ),
                    "parseMeta must refuse newline in URL",
                )

                // Verify storeAsync with injected ETag writes nothing to disk.
                val victimUrl = "https://cdn.example/victim.png"
                cache.storeAsync(
                    victimUrl,
                    listOf("ETag" to spoofedEtag, "Cache-Control" to "max-age=60"),
                    byteArrayOf(1, 2, 3, 4),
                    nowWallMs = 1_000L,
                )
                requireTrue(cache.awaitIdle()) { "awaitIdle after rejected storeAsync" }
                requireEquals(null, cache.get(victimUrl), "injected entry must not be stored")
            } finally {
                cache.shutdown()
            }
        }
    }

    private fun testDiskCacheOperationsAfterShutdownNeverThrowRejectedExecution() {
        withTempDir { root ->
            val cache = ImageDiskCache(root, partition = "shutdown-safe", maxBytes = 4L * 1024L * 1024L)
            val url = "https://cdn.example/before.png"
            val bytes = byteArrayOf(9, 8, 7, 6)
            cache.storeAsync(url, listOf("ETag" to "\"v1\"", "Cache-Control" to "max-age=60"), bytes, 1_000L)
            requireTrue(cache.awaitIdle()) { "initial store finished" }
            val existing = requireNotNull(cache.get(url)) { "initial entry present" }

            cache.shutdown()
            // Repeated async calls after shutdown must silently no-op instead of throwing RejectedExecutionException.
            cache.storeAsync("https://cdn.example/late.png", listOf("Cache-Control" to "max-age=60"), bytes, 2_000L)
            cache.refreshMetadataAsync(url, existing, listOf("ETag" to "\"v2\""), 2_000L)
            cache.refreshMetadataAsync(url, existing, listOf("Cache-Control" to "no-store"), 2_000L)
            cache.wipe()
            cache.shutdown()
        }
    }
}

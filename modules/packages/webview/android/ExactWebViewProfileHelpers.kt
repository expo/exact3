package exact.modules.exact_webview

import androidx.webkit.Profile
import androidx.webkit.WebStorageCompat
import androidx.webkit.WebViewFeature
import java.security.MessageDigest
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

internal const val PERSISTENT_PROFILE_PREFIX = "exact.webview.v1."
internal const val EPHEMERAL_PROFILE_PREFIX = "exact.webview.ephemeral.v2."

internal fun validatePartitionSegment(label: String, value: String) {
    require(
        value.isNotEmpty() &&
            value.length <= 128 &&
            !value.startsWith('.') &&
            !value.endsWith('.') &&
            !value.contains("..") &&
            value.all {
                it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' ||
                    it == '-' || it == '_' || it == '.'
            },
    ) {
        "invalid $label: identifier must be 1..=128 safe ASCII characters without leading/trailing `.` or `..`"
    }
}

/**
 * Profile name for a persistent `(appId, partitionId)`: the hex SHA-256 of the material
 * Swift's `exactPartitionUUID` hashes, then the partition ID. Segments exclude `:`, so
 * the digest is injective; the suffix lets `ProfileStore.allProfileNames` be enumerated,
 * and recomputing the digest proves the profile belongs to `appId`.
 */
internal fun exactPartitionProfileName(appId: String, partitionId: String): String {
    validatePartitionSegment("appId", appId)
    validatePartitionSegment("partitionId", partitionId)
    val material = "exact.webview.partition.v1:$appId:$partitionId".toByteArray(Charsets.UTF_8)
    val digest = MessageDigest.getInstance("SHA-256").digest(material)
    val hex = digest.joinToString("") { "%02x".format(it.toInt() and 0xff) }
    return "$PERSISTENT_PROFILE_PREFIX$hex.$partitionId"
}

/**
 * A profile name no earlier view can have used. Session and view counters restart after
 * process death, so a name derived from them would reopen a previous view's cookies and
 * storage; a random UUID cannot.
 */
internal fun newEphemeralProfileName(): String =
    "$EPHEMERAL_PROFILE_PREFIX${UUID.randomUUID()}"

/**
 * Runs orphan ephemeral-profile cleanup once per host lifecycle token [orphanSweepDone],
 * preventing O(n^2) retries of still-loaded profiles across successive sessions while keeping
 * all mutable state owned by the host/session (P12).
 */
internal fun sweepOrphanEphemeralProfiles(
    orphanSweepDone: AtomicBoolean,
    names: () -> Collection<String>,
    delete: (String) -> Unit,
): List<String> {
    if (!orphanSweepDone.compareAndSet(false, true)) return emptyList()
    return deleteEphemeralProfiles(names(), delete)
}

/**
 * Deletes each ephemeral profile among [names] that WebView lets go, and returns those deleted.
 * A profile a view of this process loaded stays in use until the process ends, and deleting it
 * throws `IllegalStateException`; it is skipped and left for a later process. Persistent
 * partitions are never touched.
 */
internal fun deleteEphemeralProfiles(names: Collection<String>, delete: (String) -> Unit): List<String> =
    names.filter { it.startsWith(EPHEMERAL_PROFILE_PREFIX) }.filter { name ->
        try {
            delete(name)
            true
        } catch (_: IllegalStateException) {
            false
        }
    }

/**
 * Clears cookies (flushed to disk) and profile-scoped browsing data (HTTP cache, service workers,
 * storage via `WebStorageCompat.deleteBrowsingData`), invoking [onDone] once both asynchronous
 * clears finish. Never calls application-wide `WebView.clearCache`.
 */
internal fun clearProfileBrowsingData(profile: Profile, onDone: () -> Unit) {
    val cookies = profile.cookieManager
    val storage = profile.webStorage
    clearBrowsingData(
        deleteCookies = { done -> cookies.removeAllCookies { done() } },
        flushCookies = { cookies.flush() },
        deleteBrowsingData = { done -> WebStorageCompat.deleteBrowsingData(storage, Runnable(done)) },
        onDone = onDone,
    )
}

internal fun clearBrowsingData(
    deleteCookies: ((() -> Unit) -> Unit),
    flushCookies: () -> Unit,
    deleteBrowsingData: ((() -> Unit) -> Unit),
    onDone: () -> Unit,
) {
    val remaining = AtomicInteger(2)
    val stepDone = {
        if (remaining.decrementAndGet() == 0) onDone()
    }
    deleteCookies {
        flushCookies()
        stepDone()
    }
    deleteBrowsingData(stepDone)
}

/**
 * Clears every ephemeral profile in [ephemeral] asynchronously, then attempts deletion of any
 * released profiles and invokes [onDone] only after every profile's clear callback completes.
 */
internal fun finishEphemeralTeardown(
    ephemeral: List<String>,
    clearOne: (String, () -> Unit) -> Unit,
    deleteOne: (String) -> Unit,
    onDone: () -> Unit,
) {
    if (ephemeral.isEmpty()) {
        onDone()
        return
    }
    val remaining = AtomicInteger(ephemeral.size)
    for (name in ephemeral) {
        clearOne(name) {
            if (remaining.decrementAndGet() == 0) {
                deleteEphemeralProfiles(ephemeral, deleteOne)
                onDone()
            }
        }
    }
}

/**
 * Deletes a persistent partition's profile through [delete], or refuses with nothing changed.
 * A profile this process loaded, through a view or `ProfileStore.getProfile`, stays in use until
 * the process ends, and deleting it throws `IllegalStateException`; the partition stays listed
 * with its data.
 */
internal fun deleteReleasedPartition(partitionId: String, delete: () -> Unit) {
    try {
        delete()
    } catch (inUse: IllegalStateException) {
        throw IllegalStateException(
            "partition $partitionId is loaded in this process until the app restarts; nothing was deleted",
            inUse,
        )
    }
}

/** The partition ID of a profile name `appId` owns, or `null` for any other profile. */
internal fun partitionIdOfProfile(appId: String, profileName: String): String? {
    if (profileName.startsWith(EPHEMERAL_PROFILE_PREFIX)) return null
    val rest = profileName.removePrefix(PERSISTENT_PROFILE_PREFIX)
    if (rest == profileName || rest.length < 66 || rest[64] != '.') return null
    val partitionId = rest.substring(65)
    val owned = runCatching { exactPartitionProfileName(appId, partitionId) == profileName }
    return partitionId.takeIf { owned.getOrDefault(false) }
}

/**
 * Refuses partitioned and ephemeral views on a WebView without profiles: without
 * `MULTI_PROFILE` every view shares one cookie jar and storage, so isolation cannot hold.
 */
internal fun requireMultiProfile() {
    check(WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) {
        "@exact/webview refused: this Android System WebView lacks MULTI_PROFILE, so " +
            "partitions cannot be isolated; update Android System WebView"
    }
}

/**
 * Refuses ephemeral views on a WebView without profile-scoped `DELETE_BROWSING_DATA`:
 * `WebView.clearCache(true)` is application-wide and would evict live persistent partitions,
 * so ephemeral mounts fail closed if the provider cannot erase a single profile safely.
 */
internal fun requireDeleteBrowsingData() {
    check(WebViewFeature.isFeatureSupported(WebViewFeature.DELETE_BROWSING_DATA)) {
        "@exact/webview refused: this Android System WebView lacks DELETE_BROWSING_DATA, so " +
            "ephemeral profiles cannot be erased safely; update Android System WebView"
    }
}

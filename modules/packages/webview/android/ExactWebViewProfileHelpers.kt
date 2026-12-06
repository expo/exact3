package exact.modules.exact_webview

import androidx.webkit.WebViewFeature
import java.security.MessageDigest
import java.util.UUID

internal const val PERSISTENT_PROFILE_PREFIX = "exact.webview.v1."
internal const val EPHEMERAL_PROFILE_PREFIX = "exact.webview.ephemeral.v2."

internal fun validatePartitionSegment(label: String, value: String) {
    require(
        value.isNotEmpty() &&
            value.length <= 128 &&
            !value.contains("..") &&
            value.all {
                it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' ||
                    it == '-' || it == '_' || it == '.'
            },
    ) {
        "invalid $label: identifier must be 1..=128 safe ASCII characters without `..`"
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

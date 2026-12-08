package exact.modules.exact_webview

import androidx.webkit.Profile
import androidx.webkit.ProfileStore
import exact.runtime.CallContext
import kotlin.coroutines.resume
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext

/**
 * Session-scoped Android persistent partition administration adapter (`partitioned` slice)
 * conforming directly to the schema-generated `ExactWebviewPartitionedSlice` interface.
 *
 * Enforces exact `(appId, partitionId)` isolation and `webview.partition.admin` grants.
 * Partitions are the app's persisted profiles in `ProfileStore`, so listing survives
 * relaunch. Every `ProfileStore` call runs on `Dispatchers.Main`; a WebView without
 * `MULTI_PROFILE` is refused rather than clearing the shared default profile.
 */
class ExactWebViewPartitionedSession(
    private val appId: String,
    private val sessionId: Long,
    private val generation: Long,
    private val hasAdminGrant: Boolean,
) : ExactWebviewPartitionedSlice {
    @Volatile
    private var destroyed = false

    private fun checkLive() {
        check(!destroyed) { "ExactWebViewPartitionedSession($sessionId) is destroyed" }
    }

    override suspend fun listPartitions(
        context: CallContext,
        args: ExactWebview_ListPartitionsArgs,
    ): List<PartitionSummary> {
        args.validate()
        check(context.sessionId == sessionId && context.generation == generation) {
            "stale lease for webview partitioned session $sessionId"
        }
        require(hasAdminGrant) { "missing webview.partition.admin grant" }
        requireMultiProfile()
        return withContext(Dispatchers.Main) {
            checkLive()
            ProfileStore.getInstance().allProfileNames
                .mapNotNull { partitionIdOfProfile(appId, it) }
                .sorted()
                .map { PartitionSummary(partitionId = it) }
        }
    }

    override suspend fun deletePartition(
        context: CallContext,
        args: ExactWebview_DeletePartitionArgs,
    ) {
        args.validate()
        check(context.sessionId == sessionId && context.generation == generation) {
            "stale lease for webview partitioned session $sessionId"
        }
        require(hasAdminGrant) { "missing webview.partition.admin grant" }
        clearPartition(callerAppId = appId, partitionId = args.partitionId, deleteProfile = true)
    }

    /**
     * Clears cookies and storage for a persistent `(appId, partitionId)` on sign-out.
     * Returns once the cookie removal has completed and been flushed to disk. With
     * `deleteProfile`, the profile and its data are deleted instead, or nothing changes.
     */
    suspend fun clearPartition(
        callerAppId: String,
        partitionId: String,
        deleteProfile: Boolean = false,
    ) {
        require(callerAppId == appId) { "cross-app partition administration refused" }
        require(hasAdminGrant) { "missing webview.partition.admin grant" }
        val name = exactPartitionProfileName(appId, partitionId)
        requireMultiProfile()
        withContext(Dispatchers.Main) {
            checkLive()
            val store = ProfileStore.getInstance()
            if (name !in store.allProfileNames) return@withContext
            if (deleteProfile) {
                // `getProfile` loads the profile, and WebView refuses to delete a loaded one.
                deleteReleasedPartition(partitionId) { store.deleteProfile(name) }
                return@withContext
            }
            val profile: Profile = store.getProfile(name) ?: return@withContext
            suspendCancellableCoroutine { cont ->
                clearProfileBrowsingData(profile) {
                    if (cont.isActive) cont.resume(Unit)
                }
            }
        }
    }

    override fun destroy(sessionId: Long) {
        if (sessionId != this.sessionId) return
        destroy()
    }

    fun destroy() {
        destroyed = true
    }
}

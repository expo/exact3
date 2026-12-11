package exact.modules.exact_webview

import android.content.Context
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.view.ViewGroup
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.webkit.ProfileStore
import androidx.webkit.WebViewCompat
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

data class ExactWebViewPolicy(
    val allowedOrigins: Set<String>,
    val allowHttpsOnly: Boolean = true,
) {
    private val normalizedOrigins = allowedOrigins.map { it.lowercase() }.toSet()

    fun allows(uri: Uri?): Boolean {
        if (uri == null) return false
        val raw = uri.toString()
        if (raw.isEmpty() || raw.length > 4096) return false
        if (raw.any { it.code < 0x20 || it.code == 0x7f || it == '\\' || it.isWhitespace() }) {
            return false
        }
        val scheme = uri.scheme?.lowercase() ?: return false
        if (allowHttpsOnly && scheme != "https") return false
        if (scheme != "https" && scheme != "http") return false
        val authority = uri.encodedAuthority.orEmpty()
        if (
            authority.isEmpty() ||
            !uri.userInfo.isNullOrEmpty() ||
            !uri.encodedUserInfo.isNullOrEmpty() ||
            authority.contains('@')
        ) {
            return false
        }
        val host = uri.host?.lowercase() ?: return false
        if (host.isEmpty()) return false
        val origin = if (uri.port != -1) "$scheme://$host:${uri.port}" else "$scheme://$host"
        return origin in normalizedOrigins
    }
}

internal fun requireMainThread() {
    check(Looper.myLooper() == Looper.getMainLooper()) {
        "@exact/webview: WebView and ProfileStore calls must run on the main thread"
    }
}

/**
 * Host-owned factory holding the once-per-process orphan-sweep token shared by every
 * [ExactWebViewSession] created for this host (P12: no process-wide static mutable state).
 */
class ExactWebViewHost {
    internal val orphanSweepDone = AtomicBoolean(false)

    fun newSession(
        context: Context,
        appId: String,
        sessionId: Long,
        generation: Long,
    ): ExactWebViewSession = ExactWebViewSession(context, appId, sessionId, generation, orphanSweepDone)
}

/**
 * Session-scoped Android WebView host (`embed` slice) conforming directly to the
 * schema-generated `ExactWebviewEmbedSlice` interface.
 *
 * Every `WebView` and `ProfileStore` call runs on the main thread, which also serializes
 * mount, navigation and teardown. Each ephemeral view gets its own randomly named
 * profile, held in session state; teardown clears its profile-scoped cookies and browsing data
 * before signaling completion, and the first mount of a later process deletes it.
 */
class ExactWebViewSession(
    private val context: Context,
    private val appId: String,
    private val sessionId: Long,
    private val generation: Long,
    private val orphanSweepDone: AtomicBoolean,
) : ExactWebviewEmbedSlice {

    private class LiveView(val view: WebView, val ephemeralProfile: String?)

    private val mainHandler = Handler(Looper.getMainLooper())
    private val liveViews = LinkedHashMap<Long, LiveView>()
    private val teardownWaiters = mutableListOf<() -> Unit>()
    private var teardownFinished = false
    private var nextViewId = 0L

    @Volatile
    private var destroyed = false

    fun profileName(partitionId: String): String = exactPartitionProfileName(appId, partitionId)

    /** Mounts a view on the main thread; `partitionId == null` mounts an ephemeral view. */
    fun mount(
        initialUrl: String,
        policy: ExactWebViewPolicy,
        partitionId: String?,
        hasAttachGrant: Boolean,
        onCommit: ((String) -> Unit)? = null,
    ): Pair<Long, WebView> {
        requireMainThread()
        check(!destroyed) { "ExactWebViewSession($sessionId) is destroyed" }
        require(policy.allows(Uri.parse(initialUrl))) {
            "initial URL origin is outside the WebView navigation allowlist"
        }
        if (partitionId != null) {
            require(hasAttachGrant) { "missing webview.partition.attach grant" }
        }
        requireMultiProfile()
        val store = ProfileStore.getInstance()
        runOrphanSweep({ store.allProfileNames }) { name -> store.deleteProfile(name) }
        if (partitionId == null) {
            requireDeleteBrowsingData()
        }

        val viewId = nextViewId + 1
        val profile =
            if (partitionId != null) profileName(partitionId) else newEphemeralProfileName()
        val ephemeralProfile = profile.takeIf { partitionId == null }
        ProfileStore.getInstance().getOrCreateProfile(profile)

        val view = WebView(context).apply {
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            settings.allowFileAccess = false
            settings.allowContentAccess = false
            webViewClient = object : WebViewClient() {
                override fun shouldOverrideUrlLoading(
                    view: WebView?,
                    request: WebResourceRequest?,
                ): Boolean = !policy.allows(request?.url)

                override fun onPageFinished(view: WebView?, url: String?) {
                    if (url != null) {
                        onCommit?.invoke(url)
                    }
                }
            }
        }
        // The profile must be set before the view loads anything.
        WebViewCompat.setProfile(view, profile)
        view.loadUrl(initialUrl)

        nextViewId = viewId
        liveViews[viewId] = LiveView(view, ephemeralProfile)
        return viewId to view
    }

    fun navigate(viewId: Long, url: String, policy: ExactWebViewPolicy) {
        requireMainThread()
        check(!destroyed) { "ExactWebViewSession($sessionId) is destroyed" }
        require(policy.allows(Uri.parse(url))) {
            "navigation target origin is outside the WebView allowlist"
        }
        val live = liveViews[viewId] ?: throw IllegalArgumentException("unknown viewId $viewId")
        live.view.loadUrl(url)
    }

    internal fun runOrphanSweep(
        names: () -> Collection<String>,
        delete: (String) -> Unit,
    ): List<String> = sweepOrphanEphemeralProfiles(orphanSweepDone, names, delete)

    override fun destroy(sessionId: Long) {
        if (sessionId != this.sessionId) return
        if (Looper.myLooper() == Looper.getMainLooper()) {
            val pendingEphemeral = liveViews.values.any { it.ephemeralProfile != null } ||
                (destroyed && !teardownFinished)
            check(!pendingEphemeral) {
                "ExactWebViewSession($sessionId): destroy(sessionId) cannot synchronously await " +
                    "async ephemeral profile erasure on the main thread; call destroy(sessionId) " +
                    "from a background thread or use destroy(onDone)"
            }
            destroyOnMain(null)
            return
        }
        val done = CountDownLatch(1)
        check(mainHandler.post { destroyOnMain { done.countDown() } }) {
            "ExactWebViewSession($sessionId) failed to schedule teardown on main looper"
        }
        check(done.await(5, TimeUnit.SECONDS)) {
            "ExactWebViewSession($sessionId) teardown did not complete within 5s"
        }
    }

    /** Tears down every view on the main thread; [onDone] fires once profile erasure finishes. */
    fun destroy(onDone: (() -> Unit)? = null) {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            destroyOnMain(onDone)
        } else {
            mainHandler.post { destroyOnMain(onDone) }
        }
    }

    internal fun finishTeardownOnMain(
        onDone: (() -> Unit)?,
        teardownWork: (onComplete: () -> Unit) -> Unit,
    ) {
        if (teardownFinished) {
            onDone?.invoke()
            return
        }
        if (onDone != null) {
            teardownWaiters += onDone
        }
        if (destroyed) {
            return
        }
        destroyed = true
        teardownWork {
            teardownFinished = true
            val waiters = teardownWaiters.toList()
            teardownWaiters.clear()
            for (waiter in waiters) {
                waiter()
            }
        }
    }

    private fun destroyOnMain(onDone: (() -> Unit)?) {
        finishTeardownOnMain(onDone) { complete ->
            val views = liveViews.values.toList()
            liveViews.clear()
            for (live in views) {
                val view = live.view
                view.stopLoading()
                view.webViewClient = WebViewClient()
                (view.parent as? ViewGroup)?.removeView(view)
                view.destroy()
            }
            val ephemeral = views.mapNotNull { it.ephemeralProfile }
            if (ephemeral.isEmpty()) {
                complete()
                return@finishTeardownOnMain
            }
            // WebView keeps a profile a view loaded until the process ends, so profile-scoped cookies
            // and browsing data (including HTTP cache and storage) are cleared before signaling
            // teardown completion, and the empty profile directory is deleted once by a later
            // process's first mount.
            val store = ProfileStore.getInstance()
            finishEphemeralTeardown(
                ephemeral = ephemeral,
                clearOne = { name, done ->
                    val profile = store.getProfile(name)
                    if (profile != null) {
                        clearProfileBrowsingData(profile, done)
                    } else {
                        done()
                    }
                },
                deleteOne = { name -> store.deleteProfile(name) },
                onDone = complete,
            )
        }
    }
}

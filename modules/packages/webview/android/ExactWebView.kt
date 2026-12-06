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

data class ExactWebViewPolicy(
    val allowedOrigins: Set<String>,
    val allowHttpsOnly: Boolean = true,
) {
    private val normalizedOrigins = allowedOrigins.map { it.lowercase() }.toSet()

    fun allows(uri: Uri?): Boolean {
        if (uri == null) return false
        val scheme = uri.scheme?.lowercase() ?: return false
        if (allowHttpsOnly && scheme != "https") return false
        if (scheme != "https" && scheme != "http") return false
        if (!uri.userInfo.isNullOrEmpty()) return false
        val host = uri.host?.lowercase() ?: return false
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
 * Session-scoped Android WebView host (`embed` slice) conforming directly to the
 * schema-generated `ExactWebviewEmbedSlice` interface.
 *
 * Every `WebView` and `ProfileStore` call runs on the main thread, which also serializes
 * mount, navigation and teardown. Each ephemeral view gets its own randomly named
 * profile, held in session state and deleted after the view is destroyed.
 */
class ExactWebViewSession(
    private val context: Context,
    private val appId: String,
    private val sessionId: Long,
    private val generation: Long,
) : ExactWebviewEmbedSlice {
    private class LiveView(val view: WebView, val ephemeralProfile: String?)

    private val mainHandler = Handler(Looper.getMainLooper())
    private val liveViews = LinkedHashMap<Long, LiveView>()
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

    override fun destroy(sessionId: Long) {
        if (sessionId != this.sessionId) return
        destroy()
    }

    /** Tears down every view on the main thread; callable from any thread. */
    fun destroy() {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            destroyOnMain()
        } else {
            mainHandler.post { destroyOnMain() }
        }
    }

    private fun destroyOnMain() {
        if (destroyed) return
        destroyed = true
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
        if (ephemeral.isNotEmpty()) {
            // Deleted on a later turn of the main loop, once the destroyed views release them.
            mainHandler.post {
                val store = ProfileStore.getInstance()
                for (name in ephemeral) {
                    store.deleteProfile(name)
                }
            }
        }
    }
}

// Native Android session adapter for `@exact/auth-session`
// (LLP 1209.003 D1 row 1, LLP 1172.008 E2/E3/E7/E12).
// Conforms directly to generated `ExactAuthSessionCoreSlice` (`package exact.modules.exact_auth_session`).
package exact.modules.exact_auth_session

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.net.Uri
import androidx.browser.customtabs.CustomTabsIntent
import exact.runtime.CallContext
import java.security.MessageDigest
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.CancellableContinuation
import kotlinx.coroutines.suspendCancellableCoroutine

/** Unwraps [ContextWrapper] layers to see whether [context] delegates to an [Activity]. */
internal fun hasActivityContext(context: Context): Boolean {
    var current: Context? = context
    repeat(32) {
        if (current is Activity) return true
        val wrapper = current as? ContextWrapper ?: return false
        val next = wrapper.baseContext
        if (next == null || next === current) return false
        current = next
    }
    return false
}

/**
 * Opens [uri] in a Custom Tab with sharing off and no history entry. A context that is not backed
 * by an Activity, such as the application context, has no task to add the tab to, so it starts one.
 */
internal fun launchCustomTab(context: Context, uri: Uri, ephemeral: Boolean) {
    val customTabsIntent = CustomTabsIntent.Builder()
        .setShareState(CustomTabsIntent.SHARE_STATE_OFF)
        .setEphemeralBrowsingEnabled(ephemeral)
        .build()
    customTabsIntent.intent.addFlags(Intent.FLAG_ACTIVITY_NO_HISTORY)
    if (!hasActivityContext(context)) customTabsIntent.intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    customTabsIntent.launchUrl(context, uri)
}

/**
 * Session-scoped Android native adapter conforming to generated [ExactAuthSessionCoreSlice] (P12).
 *
 * [launcher] opens the auth page. [atLaunchBoundary] runs after a flow is registered and before
 * its ownership check and launch; it does nothing in production and gives tests a pause point.
 */
class ExactAuthSessionSlice internal constructor(
    private val context: Context,
    private val allowedCallbacks: Set<String>,
    private val launcher: (Context, Uri, Boolean) -> Unit,
    private val atLaunchBoundary: () -> Unit,
    private val sessionId: Long? = null,
) : ExactAuthSessionCoreSlice, AutoCloseable {
    constructor(context: Context, allowedCallbacks: Set<String>) :
        this(context, allowedCallbacks, ::launchCustomTab, {}, null)

    constructor(context: Context, allowedCallbacks: Set<String>, sessionId: Long) :
        this(context, allowedCallbacks, ::launchCustomTab, {}, sessionId)

    companion object {
        const val PACKAGE_ID: String = "@exact/auth-session"
        const val SLICE_NAME: String = "core"

        /**
         * Parses [rawUrl] first, rejects any URL userinfo (`@`), and allows only `https:` or
         * strict loopback `http:` (`127.0.0.1`, `::1`, or `localhost`).
         */
        fun validateAuthUrl(rawUrl: String): Uri {
            val uri = Uri.parse(rawUrl)
            val scheme = uri.scheme?.lowercase()
            val host = uri.host?.lowercase()
            val authority = uri.encodedAuthority.orEmpty()
            require(
                !scheme.isNullOrEmpty() &&
                    !host.isNullOrEmpty() &&
                    uri.userInfo.isNullOrEmpty() &&
                    !authority.contains('@'),
            ) {
                "InvalidUrl: auth URL must be valid and must not contain userinfo"
            }
            val allowed = scheme == "https" ||
                (scheme == "http" && (host == "127.0.0.1" || host == "::1" || host == "[::1]" || host == "localhost"))
            require(allowed) { "InvalidUrl: auth URL must use https or strict loopback http" }
            return uri
        }

        fun callbackMatchesGrant(callback: String, grant: String): Boolean {
            if (callback == grant) return true
            for (prefix in listOf("http://127.0.0.1", "http://localhost", "http://[::1]")) {
                if (grant.startsWith(prefix)) {
                    val grantPath = grant.removePrefix(prefix)
                    if (grantPath.isNotEmpty() && !grantPath.startsWith("/")) continue
                    val withColon = "$prefix:"
                    if (callback.startsWith(withColon)) {
                        val rest = callback.removePrefix(withColon)
                        val slash = rest.indexOf('/')
                        if (slash > 0) {
                            val port = rest.substring(0, slash).toIntOrNull()
                            val cbPath = rest.substring(slash)
                            if (port != null && port in 1..65535) {
                                return cbPath == grantPath || (grantPath.isEmpty() && cbPath == "/")
                            }
                        }
                    }
                }
            }
            return false
        }

        fun verifyCallbackRedirect(
            expectedCallback: String,
            expectedState: String,
            redirectUrl: String,
        ): String {
            val base = redirectUrl.substringBefore('?').substringBefore('#')
            require(callbackMatchesGrant(base, expectedCallback)) {
                "CallbackMismatch: expected $expectedCallback, got $base"
            }
            val parsed = Uri.parse(redirectUrl)
            val states = parsed.getQueryParameters("state")
            val codes = parsed.getQueryParameters("code")
            val errors = parsed.getQueryParameters("error")
            require(states.size <= 1 && codes.size <= 1 && errors.size <= 1) {
                "InvalidUrl: OAuth callback contains duplicate state, code, or error parameter"
            }
            val actualState = states.firstOrNull().orEmpty()
            require(
                expectedState.isNotBlank() &&
                    actualState.isNotBlank() &&
                    MessageDigest.isEqual(
                        actualState.toByteArray(Charsets.UTF_8),
                        expectedState.toByteArray(Charsets.UTF_8),
                    ),
            ) {
                "StateMismatch: returned OAuth state does not match request state"
            }
            return redirectUrl
        }
    }

    private data class ActiveFlow(
        val expectedCallback: String,
        val expectedState: String,
        val ephemeral: Boolean,
        val continuation: CancellableContinuation<AuthResult>,
    )

    private val destroyed = AtomicBoolean(false)
    private val activeFlow = AtomicReference<ActiveFlow?>(null)

    // Held by the ownership check plus launch, and by every removal of the active flow. A cancel
    // or destroy therefore either lands first, and nothing launches, or waits for the launch and
    // then resolves the flow.
    private val launchLock = Any()

    override suspend fun openAuthSession(
        context: CallContext,
        args: ExactAuthSession_OpenAuthSessionArgs,
    ): AuthResult {
        ensureAlive()
        args.validate()
        require(context.foreground) { "FOREGROUND_REQUIRED: openAuthSession requires foreground state" }
        require(context.userActivation) {
            "USER_ACTIVATION_REQUIRED: openAuthSession requires user activation"
        }
        require(args.state.isNotBlank()) { "InvalidUrl: state must be non-empty" }
        require(allowedCallbacks.any { callbackMatchesGrant(args.callback, it) }) {
            "GrantDenied: auth.callback grant missing for ${args.callback}"
        }
        val uri = validateAuthUrl(args.url)
        return awaitFlow(args.callback, args.state, args.ephemeral ?: false, uri)
    }

    /** Registers the single active flow, launches [uri] unless it was cancelled first, and awaits it. */
    internal suspend fun awaitFlow(
        expectedCallback: String,
        expectedState: String,
        ephemeral: Boolean,
        uri: Uri,
    ): AuthResult = suspendCancellableCoroutine { continuation ->
        val flow = ActiveFlow(
            expectedCallback = expectedCallback,
            expectedState = expectedState,
            ephemeral = ephemeral,
            continuation = continuation,
        )
        if (!activeFlow.compareAndSet(null, flow)) {
            continuation.resumeWithException(
                IllegalStateException("Busy: auth-sheet already active in session"),
            )
            return@suspendCancellableCoroutine
        }
        continuation.invokeOnCancellation {
            synchronized(launchLock) { activeFlow.compareAndSet(flow, null) }
        }
        atLaunchBoundary()
        val failure: Throwable = synchronized(launchLock) {
            // cancelActive() or destroy() may already have removed and resumed this flow.
            if (activeFlow.get() !== flow) {
                return@suspendCancellableCoroutine
            }
            if (destroyed.get()) {
                IllegalStateException("$PACKAGE_ID session is destroyed")
            } else {
                try {
                    launcher(this.context, uri, ephemeral)
                    return@suspendCancellableCoroutine
                } catch (t: Throwable) {
                    t
                }
            }
        }
        resumeIfOwned(flow) { it.continuation.resumeWithException(failure) }
    }

    /**
     * Verifies callback base and CSRF `state` BEFORE consuming [activeFlow] so stray or
     * mismatched redirects cannot prematurely wedge or abort a live authentication flow.
     */
    fun handleRedirect(redirectUrl: String): Boolean {
        if (destroyed.get()) return false
        val flow = activeFlow.get() ?: return false
        val verified = try {
            verifyCallbackRedirect(
                expectedCallback = flow.expectedCallback,
                expectedState = flow.expectedState,
                redirectUrl = redirectUrl,
            )
        } catch (_: Throwable) {
            return false
        }
        return resumeIfOwned(flow) {
            it.continuation.resume(AuthResult(callbackUrl = verified, ephemeral = it.ephemeral))
        }
    }

    fun cancelActive(): Boolean {
        while (true) {
            val flow = activeFlow.get() ?: return false
            if (resumeIfOwned(flow) { it.continuation.resumeWithException(IllegalStateException("Cancelled")) }) {
                return true
            }
        }
    }

    /**
     * Resumes [flow]'s continuation only after atomically removing it from [activeFlow], so
     * redirect, cancel, destroy and launch failure can never resume the same continuation twice.
     * The removal takes [launchLock], so it never lands between the launch's ownership check and
     * the launch itself.
     */
    private inline fun resumeIfOwned(flow: ActiveFlow, resume: (ActiveFlow) -> Unit): Boolean {
        val owned = synchronized(launchLock) { activeFlow.compareAndSet(flow, null) }
        if (!owned) {
            return false
        }
        resume(flow)
        return true
    }

    override fun destroy(sessionId: Long) {
        if (this.sessionId != null && sessionId != this.sessionId) {
            return
        }
        if (!destroyed.compareAndSet(false, true)) {
            return
        }
        cancelActive()
    }

    override fun close() = destroy(this.sessionId ?: 0L)

    private fun ensureAlive() {
        check(!destroyed.get()) { "$PACKAGE_ID session is destroyed" }
    }
}

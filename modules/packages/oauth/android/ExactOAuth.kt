// Native Android session adapter for `@exact/oauth`
// (LLP 1209.003 D1 row 2, LLP 1172.008 E2/E3/E7/E12).
// Conforms directly to generated `ExactOauthProtocolSlice` (`package exact.modules.exact_oauth`).
package exact.modules.exact_oauth

import exact.runtime.CallContext
import java.net.URI
import java.net.URLEncoder
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Base64
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CompletableDeferred

data class ExchangeOutcome(
    val bundle: TokenBundle,
    val refreshToken: String?,
    val returnedState: String? = null,
    val idToken: String? = null,
)

data class SignOutOptions(
    val endSession: Boolean = false,
    val endSessionEndpoint: String? = null,
    val clientId: String? = null,
    val idTokenHint: String? = null,
    val postLogoutRedirectUri: String? = null,
    val grantedOrigins: Set<String> = emptySet(),
    val allowLanDevHttp: Boolean = false,
)

data class SignOutOutcome(
    val revoked: Boolean,
    val endSessionCompleted: Boolean,
    val code: String? = null,
)

interface OAuthTransport {
    fun signIn(
        issuer: String,
        codeChallenge: String,
        codeVerifier: String,
        state: String,
    ): ExchangeOutcome

    fun refresh(issuer: String, refreshToken: String): ExchangeOutcome

    fun revoke(issuer: String, token: String)

    fun endSession(logoutUrl: String, postLogoutRedirectUri: String?, state: String) {
        throw IllegalStateException("Unavailable: no platform OAuth end-session bridge bound")
    }
}

/**
 * Session-scoped Android OAuth 2.0 / OIDC PKCE adapter conforming to [ExactOauthProtocolSlice] (P12).
 */
class ExactOAuthSession(
    private val transport: OAuthTransport,
    private val sessionId: Long? = null,
) : ExactOauthProtocolSlice, AutoCloseable {
    companion object {
        const val PACKAGE_ID: String = "@exact/oauth"
        const val SLICE_NAME: String = "protocol"
        private val RFC7636_VERIFIER_REGEX = Regex("^[A-Za-z0-9\\-._~]{43,128}$")

        fun generateRandomToken(): String {
            val bytes = ByteArray(32)
            SecureRandom().nextBytes(bytes)
            return Base64.getUrlEncoder().withoutPadding().encodeToString(bytes)
        }

        fun generatePkceVerifier(): String = generateRandomToken()

        fun pkceS256Challenge(verifier: String): String {
            require(RFC7636_VERIFIER_REGEX.matches(verifier)) {
                "InvalidPkce: verifier must be 43..128 RFC 7636 unreserved ASCII chars"
            }
            val bytes = verifier.toByteArray(Charsets.US_ASCII)
            val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
            return Base64.getUrlEncoder().withoutPadding().encodeToString(digest)
        }

        fun constantTimeEquals(a: String, b: String): Boolean {
            val ab = a.toByteArray(Charsets.UTF_8)
            val bb = b.toByteArray(Charsets.UTF_8)
            return MessageDigest.isEqual(ab, bb)
        }

        private fun encodeQueryComponent(value: String): String =
            URLEncoder.encode(value, "UTF-8").replace("+", "%20")

        /**
         * Validates [endSessionEndpoint] against [grantedOrigins] (HTTPS, strict loopback HTTP, or
         * explicit LAN dev HTTP when opted in) and builds the RP-initiated logout URL carrying
         * `id_token_hint`, `client_id`, `post_logout_redirect_uri`, and CSRF `state`.
         */
        fun buildLogoutUrl(
            endSessionEndpoint: String,
            clientId: String?,
            idTokenHint: String?,
            postLogoutRedirectUri: String?,
            state: String,
            grantedOrigins: Set<String>,
            allowLanDevHttp: Boolean = false,
        ): String {
            val uri = try {
                URI(endSessionEndpoint)
            } catch (_: Exception) {
                throw SecurityException("UngrantedOrigin: invalid end_session_endpoint")
            }
            val scheme = uri.scheme?.lowercase()
            val rawHost = uri.host
            val rawAuthority = uri.rawAuthority.orEmpty()
            if (scheme.isNullOrEmpty() || rawHost.isNullOrEmpty() || uri.rawUserInfo != null || rawAuthority.contains('@')) {
                throw SecurityException("UngrantedOrigin: invalid end_session_endpoint authority")
            }
            val bareHost = rawHost.lowercase().trim('[', ']')
            val isLoopback = bareHost == "127.0.0.1" || bareHost == "localhost" || bareHost == "::1"
            if (scheme != "https" && !(scheme == "http" && (allowLanDevHttp || isLoopback))) {
                throw SecurityException("UngrantedOrigin: scheme $scheme refused for end_session_endpoint")
            }
            val defaultPort = if (scheme == "https") 443 else 80
            val port = if (uri.port == -1) defaultPort else uri.port
            val canonicalHost = if (bareHost.contains(':')) "[$bareHost]" else bareHost
            val originWithPort = "$scheme://$canonicalHost:$port"
            val originDefault = if (port == defaultPort) "$scheme://$canonicalHost" else originWithPort
            val allowed = grantedOrigins.any { grant ->
                val g = grant.trim().lowercase()
                g == originDefault || g == originWithPort
            }
            if (!allowed) {
                throw SecurityException("UngrantedOrigin: end_session_endpoint origin is not granted")
            }
            val pairs = mutableListOf<String>()
            if (!idTokenHint.isNullOrEmpty()) {
                pairs.add("id_token_hint=${encodeQueryComponent(idTokenHint)}")
            }
            if (!clientId.isNullOrEmpty()) {
                pairs.add("client_id=${encodeQueryComponent(clientId)}")
            }
            if (!postLogoutRedirectUri.isNullOrEmpty()) {
                pairs.add("post_logout_redirect_uri=${encodeQueryComponent(postLogoutRedirectUri)}")
            }
            if (state.isNotEmpty()) {
                pairs.add("state=${encodeQueryComponent(state)}")
            }
            if (pairs.isEmpty()) return endSessionEndpoint
            val hashIdx = endSessionEndpoint.indexOf('#')
            val base = if (hashIdx >= 0) endSessionEndpoint.substring(0, hashIdx) else endSessionEndpoint
            val fragment = if (hashIdx >= 0) endSessionEndpoint.substring(hashIdx) else ""
            val sep = if (base.contains('?')) '&' else '?'
            return "$base$sep${pairs.joinToString("&")}$fragment"
        }
    }

    private val destroyed = AtomicBoolean(false)
    private val lock = Any()
    private var issuer: String? = null
    private var refreshToken: String? = null
    private var idToken: String? = null
    private var rotationEpoch: Long = 0L
    private var authEpoch: Long = 0L
    private var nextFlightId: Long = 0L
    private var activeRefreshFlightId: Long? = null
    private var inFlightRefresh: CompletableDeferred<TokenBundle>? = null

    override suspend fun signIn(
        context: CallContext,
        args: ExactOauth_SignInArgs,
    ): TokenBundle {
        args.validate()
        // Starting a sign-in advances authEpoch and supersedes any in-flight refresh; the result
        // commits only if no later signIn, signOut or destroy advanced it again.
        val (capturedEpoch, supersededAtStart) = synchronized(lock) {
            ensureAlive()
            authEpoch += 1L
            val prev = inFlightRefresh
            inFlightRefresh = null
            activeRefreshFlightId = null
            Pair(authEpoch, prev)
        }
        supersededAtStart?.cancel()
        val verifier = generatePkceVerifier()
        val challenge = pkceS256Challenge(verifier)
        val state = generateRandomToken()
        val outcome = transport.signIn(
            issuer = args.issuer,
            codeChallenge = challenge,
            codeVerifier = verifier,
            state = state,
        )
        val returnedState = outcome.returnedState
            ?: throw IllegalStateException("StateMismatch: OAuth exchange missing returnedState")
        if (!constantTimeEquals(returnedState, state)) {
            throw IllegalStateException("StateMismatch: returned OAuth state did not match request state")
        }
        val superseded = synchronized(lock) {
            ensureAlive()
            if (authEpoch != capturedEpoch) {
                throw IllegalStateException("AuthEpochStale: signIn superseded by signOut or a newer signIn")
            }
            // A refresh admitted while this sign-in was pending used the previous token: fence it.
            authEpoch += 1L
            val prev = inFlightRefresh
            inFlightRefresh = null
            activeRefreshFlightId = null
            issuer = args.issuer
            refreshToken = outcome.refreshToken
            idToken = outcome.idToken
            rotationEpoch += 1L
            prev
        }
        superseded?.cancel()
        return outcome.bundle
    }

    /** Coalesces concurrent callers onto one rotating refresh exchange fenced by [authEpoch]. */
    override suspend fun refresh(
        context: CallContext,
        args: ExactOauth_RefreshArgs,
    ): TokenBundle {
        args.validate()
        val flight = synchronized(lock) {
            ensureAlive()
            val existing = inFlightRefresh
            if (existing != null) {
                RefreshFlight(
                    deferred = existing,
                    isLeader = false,
                    issuer = null,
                    refreshToken = null,
                    capturedEpoch = authEpoch,
                    flightId = activeRefreshFlightId ?: 0L,
                )
            } else {
                val iss = issuer ?: error("NoRefreshToken: missing issuer")
                val rt = refreshToken ?: error("NoRefreshToken: no refresh token stored")
                val created = CompletableDeferred<TokenBundle>()
                nextFlightId += 1L
                val fid = nextFlightId
                activeRefreshFlightId = fid
                inFlightRefresh = created
                RefreshFlight(
                    deferred = created,
                    isLeader = true,
                    issuer = iss,
                    refreshToken = rt,
                    capturedEpoch = authEpoch,
                    flightId = fid,
                )
            }
        }
        if (!flight.isLeader) {
            return flight.deferred.await()
        }
        return try {
            val outcome = transport.refresh(flight.issuer!!, flight.refreshToken!!)
            synchronized(lock) {
                if (destroyed.get()) {
                    error("$PACKAGE_ID session is destroyed")
                }
                if (authEpoch != flight.capturedEpoch || activeRefreshFlightId != flight.flightId) {
                    throw IllegalStateException("AuthEpochStale: refresh superseded by signOut or new signIn")
                }
                if (outcome.refreshToken != null) {
                    refreshToken = outcome.refreshToken
                }
                if (outcome.idToken != null) {
                    idToken = outcome.idToken
                }
                rotationEpoch += 1L
                inFlightRefresh = null
                activeRefreshFlightId = null
            }
            flight.deferred.complete(outcome.bundle)
            outcome.bundle
        } catch (t: Throwable) {
            synchronized(lock) {
                if (activeRefreshFlightId == flight.flightId) {
                    inFlightRefresh = null
                    activeRefreshFlightId = null
                }
            }
            flight.deferred.completeExceptionally(t)
            throw t
        }
    }

    fun signOut() {
        signOut(SignOutOptions())
    }

    fun signOut(options: SignOutOptions): SignOutOutcome {
        val snapshot = synchronized(lock) {
            ensureAlive()
            authEpoch += 1L
            val prev = inFlightRefresh
            inFlightRefresh = null
            activeRefreshFlightId = null
            val currentIssuer = issuer
            val currentTok = refreshToken
            val currentIdTok = idToken
            refreshToken = null
            idToken = null
            SignOutSnapshot(currentIssuer, currentTok, currentIdTok, prev)
        }
        snapshot.pending?.cancel()
        var revoked = false
        if (snapshot.issuer != null && snapshot.refreshToken != null) {
            transport.revoke(snapshot.issuer, snapshot.refreshToken)
            revoked = true
        }
        if (!options.endSession) {
            return SignOutOutcome(revoked = revoked, endSessionCompleted = false, code = null)
        }
        val endpoint = options.endSessionEndpoint
        if (endpoint.isNullOrEmpty()) {
            return SignOutOutcome(revoked = revoked, endSessionCompleted = false, code = "end_session")
        }
        val state = generateRandomToken()
        val logoutUrl = buildLogoutUrl(
            endSessionEndpoint = endpoint,
            clientId = options.clientId,
            idTokenHint = options.idTokenHint ?: snapshot.idToken,
            postLogoutRedirectUri = options.postLogoutRedirectUri,
            state = state,
            grantedOrigins = options.grantedOrigins,
            allowLanDevHttp = options.allowLanDevHttp,
        )
        return try {
            transport.endSession(logoutUrl, options.postLogoutRedirectUri, state)
            SignOutOutcome(revoked = revoked, endSessionCompleted = true, code = null)
        } catch (err: SecurityException) {
            throw err
        } catch (_: Throwable) {
            SignOutOutcome(revoked = revoked, endSessionCompleted = false, code = "end_session")
        }
    }

    override fun destroy(sessionId: Long) {
        if (this.sessionId != null && sessionId != this.sessionId) {
            return
        }
        if (!destroyed.compareAndSet(false, true)) {
            return
        }
        val pending = synchronized(lock) {
            authEpoch += 1L
            val prev = inFlightRefresh
            inFlightRefresh = null
            activeRefreshFlightId = null
            refreshToken = null
            idToken = null
            issuer = null
            prev
        }
        pending?.cancel()
    }

    override fun close() = destroy(this.sessionId ?: 0L)

    private fun ensureAlive() {
        check(!destroyed.get()) { "$PACKAGE_ID session is destroyed" }
    }

    private data class SignOutSnapshot(
        val issuer: String?,
        val refreshToken: String?,
        val idToken: String?,
        val pending: CompletableDeferred<TokenBundle>?,
    )

    private data class RefreshFlight(
        val deferred: CompletableDeferred<TokenBundle>,
        val isLeader: Boolean,
        val issuer: String?,
        val refreshToken: String?,
        val capturedEpoch: Long,
        val flightId: Long,
    )
}

// Native Android session adapter for `@exact/sign-in` (`google` slice)
// (LLP 1209.003 D1 row 3, LLP 1172.008 E2/E3/E7/E12).
// Conforms directly to generated `ExactSignInGoogleSlice` (`package exact.modules.exact_sign_in`).
package exact.modules.exact_sign_in

import android.content.Context
import android.os.CancellationSignal
import androidx.core.content.ContextCompat
import androidx.credentials.ClearCredentialStateRequest
import androidx.credentials.CredentialManager
import androidx.credentials.CredentialManagerCallback
import androidx.credentials.GetCredentialRequest
import androidx.credentials.GetCredentialResponse
import androidx.credentials.exceptions.GetCredentialException
import com.google.android.libraries.identity.googleid.GetGoogleIdOption
import com.google.android.libraries.identity.googleid.GoogleIdTokenCredential
import exact.runtime.CallContext
import java.security.MessageDigest
import java.util.Base64
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executor
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.CancellableContinuation
import kotlinx.coroutines.suspendCancellableCoroutine
import org.json.JSONObject

/** `CredentialManager.getCredentialAsync`'s shape, so tests can stand in for the provider. */
internal typealias GetCredential = (
    Context,
    GetCredentialRequest,
    CancellationSignal,
    Executor,
    CredentialManagerCallback<GetCredentialResponse, GetCredentialException>,
) -> Unit

/**
 * One `signInWithGoogle` in flight: its cancellation signal and continuation travel in a single
 * request-owned slot, so one request finishing can never clear a subsequent request's state.
 */
private class ActiveSignIn(val signal: CancellationSignal) {
    private val continuation = AtomicReference<CancellableContinuation<GetCredentialResponse>?>(null)
    private val settled = AtomicBoolean(false)
    private val destroyedError = AtomicReference<Throwable?>(null)

    fun attach(cont: CancellableContinuation<GetCredentialResponse>) {
        continuation.set(cont)
        destroyedError.get()?.let { error ->
            settle { it.resumeWithException(error) }
        }
    }

    fun settle(block: (CancellableContinuation<GetCredentialResponse>) -> Unit) {
        val cont = continuation.get() ?: return
        if (settled.compareAndSet(false, true) && cont.isActive) block(cont)
    }

    fun failDestroyed(error: Throwable) {
        destroyedError.set(error)
        signal.cancel()
        settle { it.resumeWithException(error) }
    }
}

/**
 * Session-scoped Android Google Credential Manager adapter conforming to [ExactSignInGoogleSlice].
 */
class ExactSignInSession internal constructor(
    private val context: Context,
    private val googleServerClientId: String,
    getCredential: GetCredential?,
    private val sessionId: Long? = null,
) : ExactSignInGoogleSlice, AutoCloseable {
    constructor(context: Context, googleServerClientId: String) : this(context, googleServerClientId, null, null)
    constructor(context: Context, googleServerClientId: String, sessionId: Long) :
        this(context, googleServerClientId, null, sessionId)

    companion object {
        const val PACKAGE_ID: String = "@exact/sign-in"
        const val SLICE_NAME: String = "google"

        fun hashNonceSha256Hex(rawNonce: String): String {
            val bytes = rawNonce.toByteArray(Charsets.UTF_8)
            require(bytes.size in 16..256) { "InvalidNonce: nonce must be 16..256 bytes" }
            val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
            return digest.joinToString("") { "%02x".format(it) }
        }

        /** Decodes a three-segment compact JWT payload and verifies its `nonce` claim and immutable `sub`. */
        fun verifyJwtAndExtractSub(identityToken: String, expectedHashedNonce: String): String {
            val parts = identityToken.split('.')
            if (parts.size != 3 || parts[0].isEmpty() || parts[1].isEmpty() || parts[2].isEmpty()) {
                throw IllegalStateException("InvalidCredential: Google identity token is not a compact JWT")
            }
            val payload = try {
                val decoded = Base64.getUrlDecoder().decode(parts[1])
                JSONObject(String(decoded, Charsets.UTF_8))
            } catch (_: Throwable) {
                throw IllegalStateException("InvalidCredential: failed to decode Google identity token payload")
            }
            val tokenNonce = payload.optString("nonce", "")
            val expectedBytes = expectedHashedNonce.toByteArray(Charsets.UTF_8)
            val actualBytes = tokenNonce.toByteArray(Charsets.UTF_8)
            if (tokenNonce.isEmpty() || !MessageDigest.isEqual(actualBytes, expectedBytes)) {
                throw IllegalStateException("NonceMismatch: Google identity token nonce claim mismatch")
            }
            val sub = payload.optString("sub", "")
            if (sub.isEmpty()) {
                throw IllegalStateException("InvalidCredential: Google identity token carries no sub claim")
            }
            return sub
        }
    }

    private val destroyed = AtomicBoolean(false)
    private val activeRequest = AtomicReference<ActiveSignIn?>(null)
    private val revokedUsers = ConcurrentHashMap.newKeySet<String>()
    private val credentialManager = CredentialManager.create(context)
    private val getCredential: GetCredential = getCredential
        ?: { ctx, request, signal, executor, callback ->
            credentialManager.getCredentialAsync(ctx, request, signal, executor, callback)
        }

    override suspend fun signInWithGoogle(
        context: CallContext,
        args: ExactSignIn_SignInWithGoogleArgs,
    ): SignInCredential {
        ensureAlive()
        args.validate()
        require(context.foreground) { "FOREGROUND_REQUIRED: signInWithGoogle requires foreground state" }
        require(context.userActivation) {
            "USER_ACTIVATION_REQUIRED: signInWithGoogle requires user activation"
        }
        require(googleServerClientId.isNotBlank()) {
            "ClientIdGrantDenied: missing google.serverClientId"
        }
        val hashedNonce = hashNonceSha256Hex(args.nonce)

        val signal = CancellationSignal()
        val active = ActiveSignIn(signal)
        check(activeRequest.compareAndSet(null, active)) { "Busy: google-sheet already active" }
        try {
            val option = GetGoogleIdOption.Builder()
                .setServerClientId(googleServerClientId)
                .setFilterByAuthorizedAccounts(false)
                .setNonce(hashedNonce)
                .build()
            val request = GetCredentialRequest.Builder()
                .addCredentialOption(option)
                .build()
            val response: GetCredentialResponse = suspendCancellableCoroutine { continuation ->
                continuation.invokeOnCancellation {
                    activeRequest.compareAndSet(active, null)
                    signal.cancel()
                }
                active.attach(continuation)
                // A provider need not answer a cancelled request, so `destroy()` settles the call
                // itself; checked after the slot is attached, a destroy is never missed.
                if (destroyed.get()) {
                    active.failDestroyed(IllegalStateException("$PACKAGE_ID session is destroyed"))
                    return@suspendCancellableCoroutine
                }
                val executor = ContextCompat.getMainExecutor(this.context)
                try {
                    getCredential(
                        this.context,
                        request,
                        signal,
                        executor,
                        object : CredentialManagerCallback<GetCredentialResponse, GetCredentialException> {
                            override fun onResult(result: GetCredentialResponse) {
                                active.settle { it.resume(result) }
                            }

                            override fun onError(e: GetCredentialException) {
                                active.settle { it.resumeWithException(e) }
                            }
                        },
                    )
                } catch (t: Throwable) {
                    signal.cancel()
                    active.settle { it.resumeWithException(t) }
                }
            }
            ensureAlive()
            val googleCred = GoogleIdTokenCredential.createFrom(response.credential.data)
            val sub = verifyJwtAndExtractSub(googleCred.idToken, hashedNonce)
            revokedUsers.remove(sub)
            return SignInCredential(
                provider = SignInProvider.GOOGLE,
                identityToken = googleCred.idToken,
                userId = sub,
            )
        } finally {
            activeRequest.compareAndSet(active, null)
        }
    }

    suspend fun signOut(userId: String) {
        ensureAlive()
        revokedUsers.add(userId)
        credentialManager.clearCredentialState(ClearCredentialStateRequest())
    }

    override fun destroy(sessionId: Long) {
        if (this.sessionId != null && sessionId != this.sessionId) {
            return
        }
        if (!destroyed.compareAndSet(false, true)) {
            return
        }
        activeRequest.getAndSet(null)?.failDestroyed(
            IllegalStateException("$PACKAGE_ID session is destroyed"),
        )
        revokedUsers.clear()
    }

    override fun close() = destroy(this.sessionId ?: 0L)

    private fun ensureAlive() {
        check(!destroyed.get()) { "$PACKAGE_ID session is destroyed" }
    }
}

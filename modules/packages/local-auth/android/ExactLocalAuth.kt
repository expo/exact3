// Native Android session adapter for `@exact/local-auth`
// (LLP 1209.003 D1 row 4, LLP 1172.008 E2/E3/E7/E12).
// Conforms directly to generated `ExactLocalAuthCoreSlice` (`package exact.modules.exact_local_auth`).
package exact.modules.exact_local_auth

import android.os.Build
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricManager.Authenticators
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import exact.runtime.CallContext
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.CancellableContinuation
import kotlinx.coroutines.suspendCancellableCoroutine

/**
 * One in-flight biometric prompt slot binding its [BiometricPrompt] and continuation together so
 * cancelling or completing caller 1 can never clear caller 2's prompt and `destroy()` always
 * settles a hung continuation.
 */
private class ActivePromptSlot(
    val continuation: CancellableContinuation<Boolean>,
) {
    private val promptRef = AtomicReference<BiometricPrompt?>(null)
    private val settled = AtomicBoolean(false)

    fun attachPrompt(prompt: BiometricPrompt) {
        promptRef.set(prompt)
    }

    fun settleSuccess() {
        if (settled.compareAndSet(false, true) && continuation.isActive) {
            continuation.resume(true)
        }
    }

    fun settleFailure(error: Throwable) {
        if (settled.compareAndSet(false, true) && continuation.isActive) {
            continuation.resumeWithException(error)
        }
    }

    fun cancelPrompt() {
        runCatching { promptRef.getAndSet(null)?.cancelAuthentication() }
    }
}

/**
 * Session-scoped Android BiometricPrompt adapter conforming to [ExactLocalAuthCoreSlice] (P12).
 */
class ExactLocalAuthSession(
    private val activity: FragmentActivity,
    private val sessionId: Long? = null,
) : ExactLocalAuthCoreSlice, AutoCloseable {
    companion object {
        const val PACKAGE_ID: String = "@exact/local-auth"
        const val SLICE_NAME: String = "core"
    }

    private val destroyed = AtomicBoolean(false)
    private val activeSlot = AtomicReference<ActivePromptSlot?>(null)
    private val inFlight = AtomicBoolean(false)

    override suspend fun canAuthenticate(
        context: CallContext,
        args: ExactLocalAuth_CanAuthenticateArgs,
    ): LocalAuthCapabilities {
        ensureAlive()
        args.validate()
        val manager = BiometricManager.from(activity.applicationContext)
        val strong = manager.canAuthenticate(Authenticators.BIOMETRIC_STRONG) ==
            BiometricManager.BIOMETRIC_SUCCESS
        val weak = !strong &&
            manager.canAuthenticate(Authenticators.BIOMETRIC_WEAK) ==
            BiometricManager.BIOMETRIC_SUCCESS
        val deviceCred = manager.canAuthenticate(Authenticators.DEVICE_CREDENTIAL) ==
            BiometricManager.BIOMETRIC_SUCCESS
        val strength = when {
            strong -> BiometricStrength.STRONG_CLASS3
            weak -> BiometricStrength.WEAK_CLASS2
            else -> BiometricStrength.NONE
        }
        return LocalAuthCapabilities(
            biometry = strength,
            canProtectSecrets = strong || deviceCred,
        )
    }

    override suspend fun authenticate(
        context: CallContext,
        args: ExactLocalAuth_AuthenticateArgs,
    ): Boolean {
        ensureAlive()
        args.validate()
        require(context.foreground) { "FOREGROUND_REQUIRED: authenticate requires foreground session state" }
        require(context.userActivation) {
            "USER_ACTIVATION_REQUIRED: authenticate requires user activation"
        }
        require(args.reason.isNotBlank()) { "INVALID_ARGUMENT: localized reason must be non-empty" }

        if (!inFlight.compareAndSet(false, true)) {
            throw IllegalStateException("Busy: biometric prompt already active")
        }

        val executor = ContextCompat.getMainExecutor(activity)
        var slotRef: ActivePromptSlot? = null
        try {
            return suspendCancellableCoroutine { continuation ->
                val slot = ActivePromptSlot(continuation)
                slotRef = slot
                activeSlot.set(slot)
                continuation.invokeOnCancellation {
                    if (activeSlot.compareAndSet(slot, null)) {
                        executor.execute { slot.cancelPrompt() }
                    }
                }
                if (destroyed.get()) {
                    activeSlot.compareAndSet(slot, null)
                    slot.settleFailure(IllegalStateException("SESSION_DESTROYED: $PACKAGE_ID session is destroyed"))
                    return@suspendCancellableCoroutine
                }
                executor.execute {
                    if (destroyed.get()) {
                        activeSlot.compareAndSet(slot, null)
                        slot.settleFailure(
                            IllegalStateException("SESSION_DESTROYED: $PACKAGE_ID session is destroyed"),
                        )
                        return@execute
                    }
                    if (!continuation.isActive || activeSlot.get() !== slot) {
                        return@execute
                    }
                    try {
                        val callback = object : BiometricPrompt.AuthenticationCallback() {
                            override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                                activeSlot.compareAndSet(slot, null)
                                if (destroyed.get()) {
                                    slot.settleFailure(
                                        IllegalStateException("SESSION_DESTROYED: $PACKAGE_ID session is destroyed"),
                                    )
                                } else {
                                    slot.settleSuccess()
                                }
                            }

                            override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                                activeSlot.compareAndSet(slot, null)
                                if (destroyed.get()) {
                                    slot.settleFailure(
                                        IllegalStateException("SESSION_DESTROYED: $PACKAGE_ID session is destroyed"),
                                    )
                                    return
                                }
                                val code = when (errorCode) {
                                    BiometricPrompt.ERROR_USER_CANCELED,
                                    BiometricPrompt.ERROR_CANCELED,
                                    BiometricPrompt.ERROR_NEGATIVE_BUTTON,
                                    -> "UserCancelled"
                                    BiometricPrompt.ERROR_LOCKOUT,
                                    BiometricPrompt.ERROR_LOCKOUT_PERMANENT,
                                    -> "BiometryLockedOut"
                                    else -> "LocalAuthFailed"
                                }
                                slot.settleFailure(IllegalStateException("$code: $errString"))
                            }
                        }

                        val prompt = BiometricPrompt(activity, executor, callback)
                        slot.attachPrompt(prompt)
                        if (destroyed.get() || !continuation.isActive || activeSlot.get() !== slot) {
                            activeSlot.compareAndSet(slot, null)
                            slot.cancelPrompt()
                            if (destroyed.get()) {
                                slot.settleFailure(
                                    IllegalStateException("SESSION_DESTROYED: $PACKAGE_ID session is destroyed"),
                                )
                            }
                            return@execute
                        }

                        val builder = BiometricPrompt.PromptInfo.Builder()
                            .setTitle(args.reason)
                        // API 28-29 does not allow combining BIOMETRIC_STRONG with DEVICE_CREDENTIAL.
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                            builder.setAllowedAuthenticators(
                                Authenticators.BIOMETRIC_STRONG or Authenticators.DEVICE_CREDENTIAL,
                            )
                        } else {
                            builder.setAllowedAuthenticators(
                                Authenticators.BIOMETRIC_WEAK or Authenticators.DEVICE_CREDENTIAL,
                            )
                        }
                        prompt.authenticate(builder.build())
                    } catch (t: Throwable) {
                        activeSlot.compareAndSet(slot, null)
                        slot.settleFailure(t)
                    }
                }
            }
        } finally {
            slotRef?.let { activeSlot.compareAndSet(it, null) }
            inFlight.set(false)
        }
    }

    override fun destroy(sessionId: Long) {
        if (this.sessionId != null && sessionId != this.sessionId) {
            return
        }
        if (!destroyed.compareAndSet(false, true)) {
            return
        }
        val slot = activeSlot.getAndSet(null)
        if (slot != null) {
            slot.settleFailure(IllegalStateException("SESSION_DESTROYED: $PACKAGE_ID session is destroyed"))
            ContextCompat.getMainExecutor(activity).execute {
                slot.cancelPrompt()
            }
        }
    }

    override fun close() = destroy(this.sessionId ?: 0L)

    private fun ensureAlive() {
        check(!destroyed.get()) { "SESSION_DESTROYED: $PACKAGE_ID session is destroyed" }
    }
}

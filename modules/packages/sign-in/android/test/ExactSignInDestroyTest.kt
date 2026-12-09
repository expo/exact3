package exact.modules.exact_sign_in

import android.os.Looper
import exact.runtime.CallContext
import exact.runtime.CallOrigin
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Runnable
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import kotlin.coroutines.CoroutineContext

/**
 * A provider need not answer a cancelled request (Google Play services on Android 14 did not),
 * so `destroy()` ends a sign-in in flight itself, once, and delayed cleanup of an earlier
 * request cannot clear a later request's slot.
 */
@RunWith(RobolectricTestRunner::class)
class ExactSignInDestroyTest {
    private val context = CallContext(1, 1, 1, 1, CallOrigin.USER_GESTURE, true, true)

    private class ManualDispatcher : CoroutineDispatcher() {
        private val queue = ArrayDeque<Runnable>()

        override fun dispatch(context: CoroutineContext, block: Runnable) {
            queue.addLast(block)
        }

        fun drain() {
            while (queue.isNotEmpty()) {
                queue.removeFirst().run()
            }
        }
    }

    @Test
    fun destroyEndsASignInTheProviderNeverAnswers() = runBlocking {
        val asked = CompletableDeferred<Unit>()
        var cancelled = 0
        val session = ExactSignInSession(RuntimeEnvironment.getApplication(), "client.apps.example", { _, _, signal, _, _ ->
            signal.setOnCancelListener { cancelled += 1 }
            asked.complete(Unit)
        })
        val call = async {
            runCatching { session.signInWithGoogle(context, ExactSignIn_SignInWithGoogleArgs("n".repeat(32))) }
        }
        asked.await()
        session.destroy(0)
        shadowOf(Looper.getMainLooper()).idle()
        val out = withTimeoutOrNull(5_000) { call.await() }
        assertTrue("a sign-in the provider never answered outlived destroy()", out != null)
        assertTrue("destroy() ended the sign-in without saying so", out!!.exceptionOrNull()?.message?.contains("destroyed") == true)
        assertEquals("the provider's request was not cancelled once", 1, cancelled)
    }

    @Test
    fun aCompletedRequestCannotStrandASubsequentRequestOnDestroy() = runBlocking {
        var calls = 0
        val firstAsked = CompletableDeferred<Unit>()
        val secondAsked = CompletableDeferred<Unit>()
        var secondCancelled = 0
        val session = ExactSignInSession(RuntimeEnvironment.getApplication(), "client.apps.example", { _, _, signal, _, _ ->
            calls += 1
            if (calls == 1) {
                firstAsked.complete(Unit)
            } else {
                signal.setOnCancelListener { secondCancelled += 1 }
                secondAsked.complete(Unit)
            }
        })
        // Run request A on a manual dispatcher so its `finally` block can be held pending
        // while request B acquires the active-request slot.
        val firstDispatcher = ManualDispatcher()
        val firstJob = async(firstDispatcher) {
            session.signInWithGoogle(context, ExactSignIn_SignInWithGoogleArgs("a".repeat(32)))
        }
        firstDispatcher.drain()
        firstAsked.await()

        // Cancelling request A clears the slot synchronously via `invokeOnCancellation`, while
        // A's `finally` resumption stays queued on `firstDispatcher`.
        firstJob.cancel()

        // Request B now acquires the slot and suspends waiting for the provider.
        val second = async(Dispatchers.Unconfined) {
            runCatching { session.signInWithGoogle(context, ExactSignIn_SignInWithGoogleArgs("b".repeat(32))) }
        }
        secondAsked.await()

        // Now run request A's delayed `finally`: it must NOT wipe out request B's active slot.
        firstDispatcher.drain()

        session.destroy(0)
        shadowOf(Looper.getMainLooper()).idle()
        val out = withTimeoutOrNull(5_000) { second.await() }
        assertTrue("second sign-in was stranded after first request's delayed cleanup", out != null)
        assertTrue("destroy() did not settle second sign-in", out!!.exceptionOrNull()?.message?.contains("destroyed") == true)
        assertEquals("second sign-in was not cancelled once", 1, secondCancelled)
    }
}

package exact.modules.exact_photos

import android.os.Looper
import androidx.activity.result.ActivityResultCallback
import androidx.activity.result.ActivityResultCaller
import androidx.activity.result.ActivityResultLauncher
import androidx.activity.result.ActivityResultRegistry
import androidx.activity.result.contract.ActivityResultContract
import androidx.core.app.ActivityOptionsCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import java.io.File
import java.util.Collections
import java.util.concurrent.atomic.AtomicReference

/**
 * `destroy()` from a thread other than the main one, with launchers registered against a real
 * Lifecycle: it settles the pending pick and deletes the staging directory, and both launchers
 * actually unregister on the main thread, where their Lifecycle requires it.
 */
@RunWith(RobolectricTestRunner::class)
class ExactPhotosDestroyOffMainTest {
    /** Registers launchers the way an activity does, against its own created Lifecycle. */
    private class Caller : ActivityResultCaller, LifecycleOwner {
        private val owner = LifecycleRegistry(this).apply { currentState = Lifecycle.State.CREATED }
        override val lifecycle: Lifecycle get() = owner
        private var next = 0
        val unregisteredOnMain: MutableList<Boolean> = Collections.synchronizedList(mutableListOf())
        private val results = object : ActivityResultRegistry() {
            override fun <I, O> onLaunch(
                requestCode: Int,
                contract: ActivityResultContract<I, O>,
                input: I,
                options: ActivityOptionsCompat?,
            ) {}
        }

        override fun <I, O> registerForActivityResult(
            contract: ActivityResultContract<I, O>,
            callback: ActivityResultCallback<O>,
        ): ActivityResultLauncher<I> = registerForActivityResult(contract, results, callback)

        override fun <I, O> registerForActivityResult(
            contract: ActivityResultContract<I, O>,
            registry: ActivityResultRegistry,
            callback: ActivityResultCallback<O>,
        ): ActivityResultLauncher<I> {
            val inner = registry.register("pick-${next++}", this, contract, callback)
            return object : ActivityResultLauncher<I>() {
                override fun launch(input: I, options: ActivityOptionsCompat?) = inner.launch(input, options)
                override fun unregister() {
                    unregisteredOnMain.add(Looper.myLooper() == Looper.getMainLooper())
                    inner.unregister()
                }
                override val contract: ActivityResultContract<I, *> get() = inner.contract
            }
        }
    }

    @Test
    fun destroyOffTheMainThreadSettlesThePickAndUnregisters() {
        val app = RuntimeEnvironment.getApplication()
        val caller = Caller()
        val session = ExactPhotosSession(app, 9L, 1L, ExactPhotoPickPolicy(maxCount = 2))
        session.registerLaunchers(caller)
        val settled = AtomicReference<Result<List<ExactPickedPhoto>>>()
        session.launchPicker { settled.set(it) }
        val staging = File(app.cacheDir, "exact-photos-9-1").apply { mkdirs() }

        val thrown = AtomicReference<Throwable?>()
        val destroying = Thread { thrown.set(runCatching { session.destroy() }.exceptionOrNull()) }
        destroying.start()
        destroying.join(10_000)
        shadowOf(Looper.getMainLooper()).idle()

        assertNull("destroy() off the main thread threw", thrown.get())
        assertEquals("the pending pick was not settled", "Destroyed", settled.get()?.exceptionOrNull()?.message)
        assertFalse("the staging directory survived destroy()", staging.exists())
        assertEquals("both launchers must unregister during destroy()", 2, caller.unregisteredOnMain.size)
        assertTrue("launchers must unregister on the main thread", caller.unregisteredOnMain.all { it })
    }
}

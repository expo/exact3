package exact.modules.exact_photos

import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import androidx.activity.result.ActivityResultCallback
import androidx.activity.result.ActivityResultCaller
import androidx.activity.result.ActivityResultLauncher
import androidx.activity.result.ActivityResultRegistry
import androidx.activity.result.contract.ActivityResultContract
import androidx.core.app.ActivityOptionsCompat
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import java.io.ByteArrayInputStream
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.CyclicBarrier
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

/**
 * `destroy()` arriving after a pick is claimed and before its callback returns: the caller
 * receives files that exist, and teardown deletes them only afterwards. Two `destroy()` calls
 * settle a pending pick once, and one made inside the callback defers deletion until it returns.
 */
@RunWith(RobolectricTestRunner::class)
class ExactPhotosDestroyDuringDeliveryTest {
    /** The media provider a picked URI resolves through: one three-byte PNG. */
    class MediaProvider : ContentProvider() {
        override fun onCreate() = true

        override fun getType(uri: Uri) = "image/png"

        override fun query(
            uri: Uri,
            projection: Array<out String>?,
            selection: String?,
            selectionArgs: Array<out String>?,
            sortOrder: String?,
        ): Cursor = MatrixCursor(arrayOf(OpenableColumns.SIZE)).apply { addRow(arrayOf<Any>(3L)) }

        override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
            val file = File.createTempFile("picked", ".png").apply { writeBytes(byteArrayOf(1, 2, 3)) }
            return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
        }

        override fun insert(uri: Uri, values: ContentValues?): Uri? = null

        override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?) = 0

        override fun update(
            uri: Uri,
            values: ContentValues?,
            selection: String?,
            selectionArgs: Array<out String>?,
        ) = 0
    }

    /** Registers launchers that launch nothing and keeps the single-pick result callback. */
    private class Caller : ActivityResultCaller {
        var single: ActivityResultCallback<Uri?>? = null

        override fun <I, O> registerForActivityResult(
            contract: ActivityResultContract<I, O>,
            callback: ActivityResultCallback<O>,
        ): ActivityResultLauncher<I> {
            @Suppress("UNCHECKED_CAST")
            single = callback as ActivityResultCallback<Uri?>
            return object : ActivityResultLauncher<I>() {
                override val contract: ActivityResultContract<I, *> = contract

                override fun launch(input: I, options: ActivityOptionsCompat?) {}

                override fun unregister() {}
            }
        }

        override fun <I, O> registerForActivityResult(
            contract: ActivityResultContract<I, O>,
            registry: ActivityResultRegistry,
            callback: ActivityResultCallback<O>,
        ): ActivityResultLauncher<I> = registerForActivityResult(contract, callback)
    }

    private val uri = Uri.parse("content://media/external/images/media/42")

    /** A single-pick session whose picker returns [uri], and the caller holding its callback. */
    private fun session(id: Long): Pair<ExactPhotosSession, Caller> {
        val app = RuntimeEnvironment.getApplication()
        Robolectric.setupContentProvider(MediaProvider::class.java, "media")
        shadowOf(app.contentResolver).registerInputStream(uri, ByteArrayInputStream(byteArrayOf(1, 2, 3)))
        val session = ExactPhotosSession(app, id, 1L, ExactPhotoPickPolicy(maxCount = 1))
        val caller = Caller()
        session.registerLaunchers(caller)
        return Pair(session, caller)
    }

    @Test
    fun destroyWaitsUntilAClaimedPickIsDelivered() {
        val (session, caller) = session(3L)

        val claimed = CountDownLatch(1)
        val release = CountDownLatch(1)
        val delivered = AtomicReference<Result<List<ExactPickedPhoto>>>()
        val presentWhenDelivered = AtomicBoolean(false)
        session.launchPicker { result ->
            claimed.countDown()
            release.await(10, TimeUnit.SECONDS)
            presentWhenDelivered.set(result.getOrNull()?.all { it.stagedFile.exists() } == true)
            delivered.set(result)
        }
        caller.single!!.onActivityResult(uri)
        assertTrue("the pick was never claimed", claimed.await(10, TimeUnit.SECONDS))

        val destroyed = CountDownLatch(1)
        Thread {
            session.destroy()
            destroyed.countDown()
        }.start()
        val returnedDuringDelivery = destroyed.await(500, TimeUnit.MILLISECONDS)
        release.countDown()
        assertTrue("destroy() never returned", destroyed.await(10, TimeUnit.SECONDS))

        assertFalse("destroy() returned while a claimed pick was being delivered", returnedDuringDelivery)
        assertTrue("the delivered pick names deleted files", presentWhenDelivered.get())
        val photos = delivered.get().getOrThrow()
        assertEquals(1, photos.size)
        assertFalse("destroy() kept the staged file", photos.single().stagedFile.exists())
    }

    @Test
    fun aPickPendingWhenTwoDestroysRaceIsSettledExactlyOnce() {
        // The first pick's callback holds the delivery while a second pick is pending. One
        // `destroy()` wins the pending pick and waits out the delivery; the delivering thread then
        // destroys too, and its teardown runs first.
        val (session, caller) = session(4L)
        val inCallback = CountDownLatch(1)
        val release = CountDownLatch(1)
        session.launchPicker {
            inCallback.countDown()
            release.await(10, TimeUnit.SECONDS)
            session.destroy()
        }
        caller.single!!.onActivityResult(uri)
        assertTrue("the first pick was never delivered", inCallback.await(10, TimeUnit.SECONDS))
        val settled = AtomicInteger()
        val outcome = AtomicReference<Result<List<ExactPickedPhoto>>>()
        session.launchPicker { result ->
            settled.incrementAndGet()
            outcome.set(result)
        }
        val first = Thread { session.destroy() }.apply { start() }
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(10)
        while (first.state != Thread.State.WAITING && System.nanoTime() < deadline) {
            Thread.sleep(1)
        }
        assertEquals("destroy() did not wait out the delivery", Thread.State.WAITING, first.state)
        release.countDown()
        first.join(10_000)
        assertFalse("destroy() never returned", first.isAlive)
        assertEquals("a pick pending across two destroys was settled ${settled.get()} times", 1, settled.get())
        assertEquals("Destroyed", outcome.get().exceptionOrNull()?.message)

        // Two plain threads racing on a pending pick settle it once too.
        repeat(50) { round ->
            val (racing, _) = session(100L + round)
            val count = AtomicInteger()
            racing.launchPicker { count.incrementAndGet() }
            val barrier = CyclicBarrier(2)
            val threads = List(2) {
                Thread {
                    barrier.await()
                    racing.destroy()
                }.apply { start() }
            }
            threads.forEach { it.join(10_000) }
            assertEquals("round $round settled a pending pick ${count.get()} times", 1, count.get())
        }
    }

    @Test
    fun destroyInsideTheSuccessCallbackDeletesFilesOnlyAfterItReturns() {
        val (session, caller) = session(5L)
        val returned = CountDownLatch(1)
        val presentAfterDestroy = AtomicBoolean(false)
        val staged = AtomicReference<File>()
        session.launchPicker { result ->
            val file = result.getOrThrow().single().stagedFile
            staged.set(file)
            session.destroy()
            presentAfterDestroy.set(file.exists() && file.readBytes().contentEquals(byteArrayOf(1, 2, 3)))
            returned.countDown()
        }
        caller.single!!.onActivityResult(uri)
        assertTrue("the callback never returned", returned.await(10, TimeUnit.SECONDS))
        assertTrue("destroy() inside the callback deleted the file it was reading", presentAfterDestroy.get())
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(10)
        while (staged.get().exists() && System.nanoTime() < deadline) {
            Thread.sleep(1)
        }
        assertFalse("the staged file outlived the callback", staged.get().exists())
    }
}

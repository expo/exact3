package exact.modules.exact_photos

import android.content.Context
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.provider.OpenableColumns
import androidx.activity.result.ActivityResultCaller
import androidx.activity.result.ActivityResultLauncher
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import exact.runtime.CallContext
import kotlinx.coroutines.suspendCancellableCoroutine
import java.io.File
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.CountDownLatch
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.locks.ReentrantReadWriteLock
import kotlin.concurrent.read
import kotlin.concurrent.write
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

data class ExactPhotoPickPolicy(
    val maxCount: Int = 16,
    val maxBytesPerItem: Long = 50L * 1024L * 1024L,
    val allowImages: Boolean = true,
    val allowVideos: Boolean = true,
) {
    val boundedMaxCount: Int = maxCount.coerceIn(1, 64)
}

data class ExactPickedPhoto(
    val id: String,
    val kind: String,
    val mimeType: String,
    val byteLength: Long,
    val stagedFile: File,
)

/**
 * Session-scoped Android permissionless Photo Picker adapter conforming directly to
 * the schema-generated `ExactPhotosPickerSlice` interface.
 *
 * Uses `ActivityResultContracts.PickVisualMedia` / `PickMultipleVisualMedia`, strict
 * MediaStore/PhotoPicker URI allowlisting, MIME/size validation, and `ReentrantReadWriteLock`
 * so active picker calls never race with `destroy()` launcher unregistration and temp cleanup (P12).
 * Picked files are copied on a session-owned single-thread executor, never on the UI thread.
 */
class ExactPhotosSession(
    private val context: Context,
    private val sessionId: Long,
    private val generation: Long,
    private val policy: ExactPhotoPickPolicy = ExactPhotoPickPolicy(),
) : ExactPhotosPickerSlice {
    private val rwLock = ReentrantReadWriteLock()
    private val stateMonitor = Any()
    private val stagingDir = File(context.cacheDir, "exact-photos-$sessionId-$generation")
    private val stagedFiles = ArrayList<File>()
    private var singleLauncher: ActivityResultLauncher<PickVisualMediaRequest>? = null
    private var multiLauncher: ActivityResultLauncher<PickVisualMediaRequest>? = null
    private var pending: PendingPick? = null
    private var nextRequestId = 0L
    private var nextPickNumber = 0L

    // A won success being delivered to its caller; `destroy()` waits it out before deleting the
    // files that success names. Guarded by `stateMonitor`.
    private var delivery: Delivery? = null
    private var tornDown = false

    // The pick `destroy()` won in its first phase; whichever call tears down settles it, so a
    // second `destroy()` that reaches teardown first cannot drop it. Guarded by `stateMonitor`.
    private var destroyClaimed: PendingPick? = null

    // `destroy()` ran inside a success's callback: that delivery tears down once its callback
    // returns, so the callback can still read the files it was handed. Guarded by `stateMonitor`.
    private var teardownDeferred = false

    @Volatile
    private var destroyed = false
    private val stagingExecutor = ThreadPoolExecutor(
        1,
        1,
        0L,
        TimeUnit.MILLISECONDS,
        ArrayBlockingQueue(2),
    )

    fun registerLaunchers(caller: ActivityResultCaller) {
        rwLock.read {
            check(!destroyed) { "ExactPhotosSession($sessionId) is destroyed" }
            val single = caller.registerForActivityResult(
                ActivityResultContracts.PickVisualMedia(),
            ) { uri ->
                handlePickedUris(if (uri != null) listOf(uri) else emptyList())
            }
            val multi = if (policy.boundedMaxCount > 1) {
                caller.registerForActivityResult(
                    ActivityResultContracts.PickMultipleVisualMedia(policy.boundedMaxCount),
                ) { uris ->
                    handlePickedUris(uris)
                }
            } else {
                null
            }
            synchronized(stateMonitor) {
                singleLauncher = single
                multiLauncher = multi
            }
        }
    }

    override suspend fun pickMedia(
        context: CallContext,
        args: ExactPhotos_PickMediaArgs,
    ): List<PhotoAsset> {
        args.validate()
        check(context.sessionId == sessionId && context.generation == generation) {
            "stale lease for photos session $sessionId"
        }
        check(context.userActivation && context.foreground) {
            "pickMedia requires foreground user activation"
        }
        val picked = suspendCancellableCoroutine<List<ExactPickedPhoto>> { cont ->
            try {
                val requestId = launchPicker { result ->
                    if (!cont.isActive) return@launchPicker
                    result.fold(
                        onSuccess = { cont.resume(it) },
                        onFailure = { cont.resumeWithException(it) },
                    )
                }
                cont.invokeOnCancellation { cancelPick(requestId) }
            } catch (err: Throwable) {
                if (cont.isActive) {
                    cont.resumeWithException(err)
                }
            }
        }
        return picked.map { item ->
            PhotoAsset(
                id = item.id,
                kind = if (item.kind == "video") MediaKind.VIDEO else MediaKind.IMAGE,
            )
        }
    }

    /** Launches the picker and returns the request ID that [cancelPick] retires. */
    fun launchPicker(callback: (Result<List<ExactPickedPhoto>>) -> Unit): Long {
        return rwLock.read {
            check(!destroyed) { "ExactPhotosSession($sessionId) is destroyed" }
            val (launcher, pick) = synchronized(stateMonitor) {
                check(!destroyed) { "ExactPhotosSession($sessionId) is destroyed" }
                check(pending == null) { "picker-sheet busy" }
                val active = if (policy.boundedMaxCount > 1) multiLauncher else singleLauncher
                checkNotNull(active) { "call registerLaunchers(caller) before launchPicker" }
                nextRequestId += 1
                val registered = PendingPick(nextRequestId, callback)
                pending = registered
                Pair(active, registered)
            }
            val mediaType = when {
                policy.allowImages && policy.allowVideos -> ActivityResultContracts.PickVisualMedia.ImageAndVideo
                policy.allowVideos -> ActivityResultContracts.PickVisualMedia.VideoOnly
                else -> ActivityResultContracts.PickVisualMedia.ImageOnly
            }
            val request = PickVisualMediaRequest.Builder()
                .setMediaType(mediaType)
                .build()
            try {
                launcher.launch(request)
            } catch (err: Throwable) {
                synchronized(stateMonitor) { claimLocked(pick.id) }
                throw err
            }
            pick.id
        }
    }

    /** Retires [requestId]; a staging worker still running for it loses its claim and deletes its files. */
    fun cancelPick(requestId: Long) {
        synchronized(stateMonitor) { claimLocked(requestId) }
    }

    /**
     * Removes [requestId]'s registration if it is still current. Exactly one of completion,
     * cancellation and `destroy()` wins a pick; only the winner settles its callback. Hold [stateMonitor].
     */
    private fun claimLocked(requestId: Long): PendingPick? {
        val current = pending
        if (current == null || current.id != requestId) return null
        pending = null
        return current
    }

    private fun isCurrent(pick: PendingPick): Boolean = synchronized(stateMonitor) {
        !destroyed && pending === pick
    }

    fun validateMediaUri(uri: Uri): String {
        val raw = uri.toString()
        require(
            !raw.contains("..") &&
                !raw.contains('?') &&
                !raw.contains('#') &&
                !raw.contains('\\') &&
                !raw.contains('%') &&
                raw.none { it.code < 0x20 || it.code == 0x7f || it.isWhitespace() },
        ) {
            "unsafe media URI: $raw"
        }
        // Mirrors Rust `validate_android_media_uri` segment for segment.
        val images = "content://media/external/images/media/"
        val videos = "content://media/external/video/media/"
        val picker = "content://media/picker/"
        return when {
            raw.startsWith(images) && isDigits(raw.removePrefix(images)) -> "image"
            raw.startsWith(videos) && isDigits(raw.removePrefix(videos)) -> "video"
            raw.startsWith(picker) && isPickerPath(raw.removePrefix(picker)) -> "image"
            else -> throw IllegalArgumentException("untrusted content URI refused: $raw")
        }
    }

    private fun isDigits(s: String): Boolean = s.isNotEmpty() && s.all { it in '0'..'9' }

    // `<user-digits>/com.android.providers.media.photopicker/media/<id-digits>`.
    private fun isPickerPath(rest: String): Boolean {
        val segs = rest.split('/')
        return segs.size == 4 &&
            isDigits(segs[0]) &&
            segs[1] == "com.android.providers.media.photopicker" &&
            segs[2] == "media" &&
            isDigits(segs[3])
    }

    private fun validateMime(mime: String): String {
        val norm = mime.trim().lowercase()
        val images = setOf("image/jpeg", "image/png", "image/webp", "image/heic", "image/heif", "image/gif")
        val videos = setOf("video/mp4", "video/quicktime", "video/webm")
        return when {
            policy.allowImages && norm in images -> "image"
            policy.allowVideos && norm in videos -> "video"
            else -> throw IllegalArgumentException("unsupported MIME type: $norm")
        }
    }

    // The pick stays registered while its files stage, so `destroy()` and cancellation can still win it.
    private fun handlePickedUris(uris: List<Uri>) {
        val pick = rwLock.read {
            if (destroyed) return
            synchronized(stateMonitor) { pending }
        } ?: return
        if (uris.isEmpty()) {
            finish(pick, Result.failure(IllegalStateException("Cancelled")))
            return
        }
        if (uris.size > policy.boundedMaxCount) {
            finish(pick, Result.failure(IllegalArgumentException("selection exceeds limit ${policy.boundedMaxCount}")))
            return
        }
        try {
            stagingExecutor.execute { finish(pick, stageBatch(pick, uris)) }
        } catch (err: RejectedExecutionException) {
            finish(pick, Result.failure(IllegalStateException("photos staging unavailable", err)))
        }
    }

    /**
     * Settles [pick] only if this call wins its claim. A won success hands the batch to the session's
     * staged files and marks its delivery in the same critical section, and `destroy()` deletes no
     * file until that delivery returns; a lost claim deletes whatever the batch staged.
     */
    private fun finish(pick: PendingPick, result: Result<List<ExactPickedPhoto>>) {
        val (won, orphans, delivered) = synchronized(stateMonitor) {
            val claimed = claimLocked(pick.id) === pick
            val files = pick.batch.toList()
            pick.batch.clear()
            if (claimed && result.isSuccess) {
                stagedFiles.addAll(files)
                val publishing = Delivery(Thread.currentThread())
                delivery = publishing
                Triple(true, emptyList(), publishing)
            } else {
                Triple(claimed, files, null)
            }
        }
        for (file in orphans) {
            file.delete()
        }
        if (!won && destroyed) {
            stagingDir.delete()
        }
        if (!won) return
        try {
            pick.callback(result)
        } finally {
            if (delivered != null) {
                val deferred = synchronized(stateMonitor) {
                    if (delivery === delivered) delivery = null
                    teardownDeferred
                }
                try {
                    if (deferred) tearDown()
                } finally {
                    delivered.done.countDown()
                }
            }
        }
    }

    /** Stages a whole selection or none of it: any failure deletes every file of the batch (P13). */
    private fun stageBatch(pick: PendingPick, uris: List<Uri>): Result<List<ExactPickedPhoto>> {
        val batch = pick.batch
        return try {
            val out = ArrayList<ExactPickedPhoto>(uris.size)
            for (uri in uris) {
                validateMediaUri(uri)
                val mime = context.contentResolver.getType(uri)
                    ?: throw IllegalArgumentException("missing MIME type for $uri")
                val kind = validateMime(mime)
                val declared = querySize(uri)
                require(declared <= policy.maxBytesPerItem) {
                    "attachment size $declared exceeds ${policy.maxBytesPerItem}"
                }
                val (assetId, dest) = synchronized(stateMonitor) {
                    check(!destroyed) { "Destroyed" }
                    check(pending === pick) { "Cancelled" }
                    nextPickNumber += 1
                    stagingDir.mkdirs()
                    val id = "picked-$nextPickNumber"
                    val file = File(stagingDir, "$id.bin")
                    batch.add(file)
                    Pair(id, file)
                }
                val copied = copyBounded(pick, uri, dest)
                out.add(ExactPickedPhoto(assetId, kind, mime.lowercase(), copied, dest))
            }
            Result.success(out)
        } catch (err: Throwable) {
            val files = synchronized(stateMonitor) {
                val f = batch.toList()
                batch.clear()
                f
            }
            for (file in files) {
                file.delete()
            }
            Result.failure(err)
        }
    }

    /** Copies in fixed chunks and stops as soon as the item passes its byte cap or the session ends. */
    private fun copyBounded(pick: PendingPick, uri: Uri, dest: File): Long {
        val input = context.contentResolver.openInputStream(uri)
            ?: throw IllegalStateException("unable to open stream for $uri")
        var total = 0L
        input.use { source ->
            dest.outputStream().use { sink ->
                val buffer = ByteArray(64 * 1024)
                while (true) {
                    check(isCurrent(pick) && !Thread.currentThread().isInterrupted) { "Destroyed or cancelled" }
                    val n = source.read(buffer)
                    if (n < 0) break
                    total += n
                    require(total <= policy.maxBytesPerItem) {
                        "attachment exceeds ${policy.maxBytesPerItem} bytes"
                    }
                    sink.write(buffer, 0, n)
                }
            }
        }
        require(total >= 1) { "attachment is empty" }
        return total
    }

    private fun querySize(uri: Uri): Long {
        context.contentResolver.query(uri, arrayOf(OpenableColumns.SIZE), null, null, null)?.use { c ->
            if (c.moveToFirst()) {
                val idx = c.getColumnIndex(OpenableColumns.SIZE)
                if (idx >= 0) return c.getLong(idx)
            }
        }
        return 0L
    }

    override fun destroy(sessionId: Long) {
        if (sessionId != this.sessionId) return
        destroy()
    }

    /**
     * Ends the session. The first phase, under the monitor, marks it destroyed and wins the pending
     * pick, so no pick can be registered or won afterwards, then waits until a success already won
     * has been delivered. Only then are files deleted. Called from inside that delivery's
     * callback, it returns at once and the delivery tears down after its callback returns.
     */
    fun destroy() {
        val inFlight = synchronized(stateMonitor) {
            if (!destroyed) {
                destroyed = true
                destroyClaimed = pending?.let { claimLocked(it.id) }
            }
            val active = delivery
            if (active != null && active.thread === Thread.currentThread()) {
                teardownDeferred = true
                return
            }
            active
        }
        inFlight?.done?.await()
        tearDown()
    }

    /** Settles the pick `destroy()` won, unregisters the launchers and deletes every staged file, once. */
    private fun tearDown() {
        rwLock.write {
            val (files, pick, single, multi) = synchronized(stateMonitor) {
                if (tornDown) return
                tornDown = true
                val p = destroyClaimed ?: pending?.let { claimLocked(it.id) }
                destroyClaimed = null
                val f = stagedFiles.toList() + (p?.batch?.toList() ?: emptyList())
                val s = singleLauncher
                val m = multiLauncher
                stagedFiles.clear()
                singleLauncher = null
                multiLauncher = null
                Quad(f, p, s, m)
            }
            stagingExecutor.shutdownNow()
            unregisterOnMain(single, multi)
            pick?.callback?.invoke(Result.failure(IllegalStateException("Destroyed")))
            for (file in files) {
                file.delete()
            }
            stagingDir.deleteRecursively()
        }
    }

    /**
     * A launcher unregisters through its Lifecycle, which only the main thread may touch, and
     * `destroy()` may come from any thread: off it, the unregistration is posted there.
     */
    private fun unregisterOnMain(vararg launchers: ActivityResultLauncher<PickVisualMediaRequest>?) {
        val unregister = Runnable { launchers.forEach { it?.unregister() } }
        if (Looper.myLooper() == Looper.getMainLooper()) {
            unregister.run()
        } else {
            Handler(Looper.getMainLooper()).post(unregister)
        }
    }

    private data class Quad<A, B, C, D>(val first: A, val second: B, val third: C, val fourth: D)

    /** A won success's callback in progress on [thread]; [done] opens when it returns. */
    private class Delivery(val thread: Thread) {
        val done = CountDownLatch(1)
    }

    /** One pick from launch until it is claimed; [batch] is guarded by `stateMonitor`. */
    private class PendingPick(val id: Long, val callback: (Result<List<ExactPickedPhoto>>) -> Unit) {
        val batch = ArrayList<File>()
    }
}

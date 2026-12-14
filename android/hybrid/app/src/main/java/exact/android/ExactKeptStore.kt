package exact.android

import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException

/**
 * Single-threaded daemon I/O helper for persisted kept-answers snapshots (`exact-kept.bin`)
 * and early background launch work.
 */
internal class ExactKeptStore(private val cacheDir: File) {
    private val target = File(cacheDir, "exact-kept.bin")
    private val executor = Executors.newSingleThreadExecutor { r ->
        Thread(r, "exact-kept-io").apply { isDaemon = true }
    }

    fun execute(block: () -> Unit): Boolean {
        return try {
            executor.execute(block)
            true
        } catch (_: RejectedExecutionException) {
            false
        }
    }

    fun read(): ByteArray? {
        if (!target.isFile || target.length() !in 1..MAX_KEPT_BYTES) return null
        return try {
            target.readBytes()
        } catch (_: IOException) {
            null
        }
    }

    fun writeAsync(windowSessionId: Long, bytes: ByteArray) {
        execute {
            if (!writeAtomically(windowSessionId, bytes)) {
                android.util.Log.w("Exact", "Could not save kept answers. Check cache space and permissions.")
            }
        }
    }

    /** Reject new work and drain accepted writes in order without waiting on the activity thread. */
    fun shutdown() = executor.shutdown()

    /**
     * Sync a sibling file before publishing it. Never unlink the last good snapshot to retry a
     * failed rename. Kept answers are a relaxed cache (LLP 1172.009 E4), so the queued update can
     * be lost if Android kills the process before the rename.
     */
    internal fun writeAtomically(
        windowSessionId: Long,
        bytes: ByteArray,
        syncFile: (FileOutputStream) -> Unit = { it.fd.sync() },
        renameFile: (File, File) -> Boolean = { src, dst -> src.renameTo(dst) },
    ): Boolean {
        if (bytes.isEmpty() || bytes.size.toLong() > MAX_KEPT_BYTES) return false
        val tmp = try {
            File.createTempFile("exact-kept.$windowSessionId.", ".tmp", cacheDir)
        } catch (_: IOException) {
            return false
        }
        try {
            FileOutputStream(tmp).use { stream ->
                stream.write(bytes)
                syncFile(stream)
            }
            if (renameFile(tmp, target)) return true
        } catch (_: IOException) {
            // A failed write, sync or close leaves only the unpublished file to discard.
        }
        tmp.delete()
        return false
    }

    private companion object {
        const val MAX_KEPT_BYTES = 512L * 1024L
    }
}

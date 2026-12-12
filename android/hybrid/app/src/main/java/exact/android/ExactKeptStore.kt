package exact.android

import android.os.Process
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.atomic.AtomicInteger

/**
 * Single-threaded daemon I/O helper for persisted kept-answers snapshots (`exact-kept.bin`)
 * and early background launch work.
 */
internal class ExactKeptStore(private val cacheDir: File) {
    private val writeSeq = AtomicInteger(0)
    private val lock = Any()
    private var destroyed: Boolean = false
    private val executor = Executors.newSingleThreadExecutor { r ->
        Thread(r, "exact-kept-io").apply { isDaemon = true }
    }

    fun execute(block: () -> Unit): Boolean {
        synchronized(lock) {
            if (destroyed || executor.isShutdown) return false
            return try {
                executor.execute(block)
                true
            } catch (_: RejectedExecutionException) {
                false
            }
        }
    }

    fun read(): ByteArray? {
        val file = File(cacheDir, KEPT_FILE_NAME)
        if (!file.isFile || file.length() <= 0L || file.length() > MAX_KEPT_BYTES) return null
        return try {
            file.readBytes()
        } catch (_: Throwable) {
            null
        }
    }

    fun writeAsync(windowSessionId: Long, bytes: ByteArray) {
        val seq = writeSeq.incrementAndGet()
        val pid = Process.myPid()
        val target = File(cacheDir, KEPT_FILE_NAME)
        execute {
            val tmp = File(cacheDir, "exact-kept.$pid.$windowSessionId.$seq.tmp")
            try {
                tmp.writeBytes(bytes)
                if (!tmp.renameTo(target) && (!target.delete() || !tmp.renameTo(target))) {
                    tmp.delete()
                }
            } catch (_: Throwable) {
                tmp.delete()
            }
        }
    }

    fun markDestroyed() {
        synchronized(lock) {
            destroyed = true
        }
    }

    fun shutdown() {
        synchronized(lock) {
            destroyed = true
            executor.shutdown()
        }
    }

    private companion object {
        const val KEPT_FILE_NAME = "exact-kept.bin"
        const val MAX_KEPT_BYTES = 512L * 1024L
    }
}

package exact.android

import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger

/**
 * Session-owned async persistence helper for the primary window's `exact-kept.bin` snapshot
 * (`LLP 1240.002` D4, `P12`).
 */
internal class KeptFileStore(private val cacheDir: File) {
    private val writeSeq = AtomicInteger(0)
    private val lock = Any()
    private val executor = Executors.newSingleThreadExecutor { r ->
        Thread(r, "exact-kept-io").apply { isDaemon = true }
    }

    fun read(): ByteArray? {
        val file = File(cacheDir, "exact-kept.bin")
        if (!file.isFile || file.length() <= 0L || file.length() > 512L * 1024L) return null
        return try { file.readBytes() } catch (_: Throwable) { null }
    }

    fun writeAsync(windowSessionId: Long, bytes: ByteArray) {
        val seq = writeSeq.incrementAndGet()
        val pid = android.os.Process.myPid()
        val target = File(cacheDir, "exact-kept.bin")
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

    fun shutdown() {
        synchronized(lock) {
            executor.shutdown()
        }
    }

    fun execute(block: () -> Unit): Boolean {
        synchronized(lock) {
            if (executor.isShutdown) return false
            return try {
                executor.execute(block)
                true
            } catch (_: java.util.concurrent.RejectedExecutionException) {
                false
            }
        }
    }
}

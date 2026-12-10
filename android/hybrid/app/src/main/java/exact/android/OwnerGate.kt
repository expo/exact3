package exact.android

import java.util.concurrent.Callable
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import java.util.concurrent.Future
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Lossless, teardown-safe single-thread owner-lane coordinator (`LLP 1247.000` D3).
 *
 * - Never drops HTTP completions, discrete inputs, field edits, or `onSaveInstanceState`.
 * - Coalesces idempotent `scheduleDrain` nudges via [drainScheduled].
 * - Fences `onDestroy` cleanly: [close] atomically stops accepting new posts, enqueues the
 *   final owner-thread teardown block after all previously accepted FIFO tasks, and shuts
 *   down the executor without throwing [RejectedExecutionException] to late UI/network callbacks.
 */
internal class OwnerGate(threadName: String) : Executor {
    private val executor = Executors.newSingleThreadExecutor { r ->
        Thread(r, threadName).apply { priority = Thread.NORM_PRIORITY + 1 }
    }
    private val closed = AtomicBoolean(false)
    private val drainScheduled = AtomicBoolean(false)
    private val lock = Any()

    fun isClosed(): Boolean = closed.get()

    override fun execute(command: Runnable) {
        post { command.run() }
    }

    /** Post a FIFO task on the owner thread; returns false (no-op) once closed. */
    fun post(block: () -> Unit): Boolean {
        synchronized(lock) {
            if (closed.get()) return false
            return try {
                executor.execute(block)
                true
            } catch (_: RejectedExecutionException) {
                false
            }
        }
    }

    /** Coalesce redundant drain nudges into at most one queued drain task. */
    fun scheduleDrain(drain: () -> Unit): Boolean {
        if (closed.get()) return false
        if (!drainScheduled.compareAndSet(false, true)) return true
        val ok = post {
            drainScheduled.set(false)
            if (!closed.get()) {
                drain()
            }
        }
        if (!ok) {
            drainScheduled.set(false)
        }
        return ok
    }

    /** Run a synchronous query (such as `onSaveInstanceState` nav export), returning null once closed. */
    fun <T> submitSync(block: () -> T): T? {
        val future: Future<T> = synchronized(lock) {
            if (closed.get()) return null
            try {
                executor.submit(Callable { block() })
            } catch (_: RejectedExecutionException) {
                return null
            }
        }
        return try {
            future.get()
        } catch (_: Throwable) {
            null
        }
    }

    /**
     * Permanently close admission, run [finalOwnerTask] as the last FIFO task on the owner thread
     * (after any already-queued boot/input tasks), and shut down the executor cleanly.
     */
    fun close(finalOwnerTask: () -> Unit) {
        synchronized(lock) {
            if (!closed.compareAndSet(false, true)) return
            try {
                executor.execute(finalOwnerTask)
            } catch (_: RejectedExecutionException) {
            }
            executor.shutdown()
        }
    }
}

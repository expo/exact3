package exact.android

import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import kotlin.math.ceil

/**
 * Single cancellable timer coordinator for engine `every(...)` / `after(...)`
 * deadlines (mirrors Apple's `Wake.swift`, P9 opt-in link unit, P12 session-scoped).
 *
 * - At most one callback is armed at a time, keyed by `(token, targetAtMs)` so redundant
 *   drains never churn the looper queue.
 * - `onPause()` / `onDestroy()` increment a lifecycle generation and cancel the pending
 *   callback immediately; queued owner-thread wakes from before the pause are rejected by
 *   generation check (`P12`), and Rust's live clock freezes across backgrounding.
 * - Firing dispatches `Native.wakeDeadline` on the single-writer owner thread; recorded
 *   turns always trigger `onDrained()`, while pure refusals log and avoid tight re-arm spins.
 */
internal class DeadlineWake(
    private val owner: OwnerGate,
    private val handleProvider: () -> Long,
    private val elapsedMs: () -> Long,
    private val onDrained: () -> Unit,
) {
    // Not the UI looper: a wake there waits for the frame being drawn, and `every(frame)` misses its beat.
    private val thread = HandlerThread("ExactClock").apply { start() }
    private val handler = Handler(thread.looper)
    private val lock = Any()
    private val scratch = DoubleArray(2)
    private var paused: Boolean = false
    private var destroyed: Boolean = false
    private var lifecycleGen: Long = 0L
    private var armedToken: Long = 0L
    private var armedAtMs: Double = Double.NaN
    private var pendingRunnable: Runnable? = null

    /**
     * Query the engine's next deadline on the owner thread and arm or cancel the single
     * delayed wake callback. `scratch` is owner-thread confined.
     */
    fun syncOnOwner(handle: Long) {
        if (handle == 0L) {
            cancel()
            return
        }
        val token = try {
            Native.nextDeadline(handle, scratch)
        } catch (_: UnsatisfiedLinkError) {
            0L
        }
        if (token == 0L) {
            cancel()
            return
        }
        val delayMs = computeDelayMs(scratch[0])
        val atMs = scratch[1]
        if (!atMs.isFinite()) {
            cancel()
            return
        }
        // When an armed wake's target timestamp did not move, keep the existing Handler callback
        // and only refresh its token if an unrelated turn rotated the engine's ClockArm serial.
        // When `atMs` moved or no runnable is pending, schedule a fresh Handler callback.
        synchronized(lock) {
            if (paused || destroyed) {
                clearLocked()
                return
            }
            if (armedAtMs == atMs && pendingRunnable != null) {
                armedToken = token
                return
            }
            clearLocked()
            val gen = lifecycleGen
            val nowUptimeMs = SystemClock.uptimeMillis()
            val fireAtUptimeMs = computeFireAtUptimeMs(nowUptimeMs, delayMs)
            val runnable = Runnable { fire(atMs, gen) }
            armedToken = token
            armedAtMs = atMs
            pendingRunnable = runnable
            handler.postAtTime(runnable, fireAtUptimeMs)
        }
    }

    /** Cancel any pending wake callback and freeze the session live clock while backgrounded. */
    fun onPause() {
        synchronized(lock) {
            paused = true
            lifecycleGen++
            clearLocked()
        }
        owner.post {
            val h = handleProvider()
            if (h != 0L) {
                try {
                    Native.setClockPaused(h, true)
                } catch (_: UnsatisfiedLinkError) {
                }
            }
        }
    }

    /** Resume the session live clock and re-arm on the owner thread if a timer is due. */
    fun onResume() {
        val gen: Long
        synchronized(lock) {
            if (destroyed) return
            paused = false
            gen = lifecycleGen
        }
        owner.post {
            if (!isGenerationActive(gen)) return@post
            val h = handleProvider()
            if (h != 0L) {
                try {
                    Native.setClockPaused(h, false)
                } catch (_: UnsatisfiedLinkError) {
                }
                syncOnOwner(h)
            }
        }
    }

    /** Permanently cancel any pending wake callback during Activity teardown. */
    fun onDestroy() {
        synchronized(lock) {
            destroyed = true
            paused = true
            lifecycleGen++
            clearLocked()
        }
        thread.quit()
    }

    private fun cancel() {
        synchronized(lock) {
            clearLocked()
        }
    }

    private fun clearLocked() {
        pendingRunnable?.let { handler.removeCallbacks(it) }
        pendingRunnable = null
        armedToken = 0L
        armedAtMs = Double.NaN
    }

    private fun fire(targetAtMs: Double, expectedGen: Long) {
        val token: Long
        synchronized(lock) {
            if (paused || destroyed || lifecycleGen != expectedGen || armedAtMs != targetAtMs) {
                return
            }
            token = armedToken
            pendingRunnable = null
            armedToken = 0L
            armedAtMs = Double.NaN
        }
        if (token == 0L) return
        owner.post {
            if (!isGenerationActive(expectedGen)) return@post
            val h = handleProvider()
            if (h == 0L) return@post
            val outcome = try {
                Native.wakeDeadline(h, token, elapsedMs())
            } catch (_: UnsatisfiedLinkError) {
                OUTCOME_IGNORED
            }
            when (outcome) {
                OUTCOME_RAN -> onDrained()
                OUTCOME_REFUSED -> {
                    val err = Native.lastError(h)
                    if (err.isNotEmpty()) {
                        android.util.Log.w("Exact", "deadline wake refused: $err")
                    }
                }
                else -> syncOnOwner(h)
            }
        }
    }

    private fun isGenerationActive(expectedGen: Long): Boolean =
        synchronized(lock) { !paused && !destroyed && lifecycleGen == expectedGen }

    internal companion object {
        const val OUTCOME_IGNORED: Int = 0
        const val OUTCOME_RAN: Int = 1
        const val OUTCOME_REFUSED: Int = 2
        const val MAX_DELAY_MS: Long = 86_400_000L

        /** Clamp engine deadline wait into a safe non-negative millisecond delay for `Handler`. */
        fun computeDelayMs(rawDelayMs: Double): Long {
            if (!rawDelayMs.isFinite() || rawDelayMs <= 0.0) return 0L
            return ceil(rawDelayMs).toLong().coerceIn(0L, MAX_DELAY_MS)
        }

        /** Compute `Handler.postAtTime` deadline without signed `Long` overflow. */
        fun computeFireAtUptimeMs(nowUptimeMs: Long, delayMs: Long): Long {
            val clamped = delayMs.coerceIn(0L, MAX_DELAY_MS)
            val headroom = Long.MAX_VALUE - nowUptimeMs.coerceAtLeast(0L)
            return nowUptimeMs + clamped.coerceAtMost(headroom)
        }
    }
}

package exact.android

import android.util.Log

/**
 * Owner-thread backpressure queue and animation-frame retry coordinator for Contract
 * `postMessage` calls targeting an embedded native world surface (`LLP 1221.000` D4.3).
 */
internal class ExactWorldPostQueue {
    private val pending = ArrayDeque<Pair<String, String>>(MAX_PENDING)
    private var retryScheduled: Boolean = false

    fun isNotEmpty(): Boolean = pending.isNotEmpty()

    fun clearRetryScheduled() {
        retryScheduled = false
    }

    fun drainOnOwner(
        sessionHandle: Long,
        worldHost: ExactWorldHost,
        scheduleRetry: () -> Unit,
    ) {
        var backpressured = false
        while (pending.isNotEmpty()) {
            val (target, body) = pending.first()
            when (worldHost.postMessage(target, body)) {
                ExactWorldHost.POST_ACCEPTED -> pending.removeFirst()
                ExactWorldHost.POST_FULL -> {
                    backpressured = true
                    break
                }
                ExactWorldHost.POST_OVERSIZED -> {
                    Log.w("Exact", "world postMessage refused (oversized): target=$target bytes=${body.length}")
                    pending.removeFirst()
                }
                else -> {
                    Log.e("Exact", "world postMessage refused (world closed): target=$target")
                    pending.clear()
                    backpressured = true
                    break
                }
            }
        }
        while (!backpressured) {
            val msg = try {
                Native.takeSurfaceMessage(sessionHandle)
            } catch (_: UnsatisfiedLinkError) {
                null
            } ?: break
            if (msg.size >= 2) {
                when (worldHost.postMessage(msg[0], msg[1])) {
                    ExactWorldHost.POST_ACCEPTED -> {}
                    ExactWorldHost.POST_FULL -> {
                        if (pending.size < MAX_PENDING) {
                            pending.addLast(msg[0] to msg[1])
                        } else {
                            Log.w("Exact", "world postMessage retry slot full: target=${msg[0]}")
                        }
                        backpressured = true
                    }
                    ExactWorldHost.POST_OVERSIZED -> {
                        Log.w("Exact", "world postMessage refused (oversized): target=${msg[0]} bytes=${msg[1].length}")
                    }
                    else -> {
                        Log.e("Exact", "world postMessage refused (world closed): target=${msg[0]}")
                        backpressured = true
                    }
                }
            }
        }
        if (pending.isNotEmpty() && !retryScheduled) {
            retryScheduled = true
            scheduleRetry()
        }
    }

    private companion object {
        const val MAX_PENDING = 16
    }
}

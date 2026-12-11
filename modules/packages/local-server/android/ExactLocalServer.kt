// Native Android session adapter for `@exact/local-server`
// (LLP 1172.008 E2/E3/E7/E12, LLP 1209.003 D1).
// Implements the generated `ExactLocalServerLoopbackSlice` over the shared Rust loopback core's
// JNI entry points (`src/ffi.rs`). Each session owns one core handle; a read-write lock keeps
// `destroy` from freeing it under a call in flight. Nothing is process-wide (P12).
package exact.modules.exact_local_server

import exact.runtime.CallContext
import java.util.concurrent.locks.ReentrantReadWriteLock
import kotlin.concurrent.read
import kotlin.concurrent.write

/** A loopback literal and its core host code, read without consulting any resolver. */
enum class LoopbackHost(val code: Int, val urlHost: String) {
    IPV4(0, "127.0.0.1"),
    IPV6(1, "[::1]"),
    LOCALHOST(2, "127.0.0.1");

    companion object {
        fun parse(host: String): LoopbackHost = when (host) {
            "127.0.0.1" -> IPV4
            "::1" -> IPV6
            "localhost" -> LOCALHOST
            else -> throw IllegalArgumentException(
                "NON_LOOPBACK_REFUSED: local-server binds only 127.0.0.1, ::1 or localhost; refused $host",
            )
        }
    }
}

/** The core's JNI entry points: primitives in and out; a negative result is a status, negated. */
interface LocalServerNativeBridge {
    fun createSession(): Long
    fun bindLoopback(handle: Long, host: Int, port: Int): Long
    fun listenerPort(handle: Long, listenerId: Long): Int
    fun closeListener(handle: Long, listenerId: Long): Int
    fun destroySession(handle: Long)
}

/** `src/ffi.rs`'s `Java_exact_modules_exact_1local_1server_JniLocalServerBridge_*` symbols. */
class JniLocalServerBridge : LocalServerNativeBridge {
    override fun createSession(): Long = nativeCreateSession()

    override fun bindLoopback(handle: Long, host: Int, port: Int): Long =
        nativeBindLoopback(handle, host, port)

    override fun listenerPort(handle: Long, listenerId: Long): Int =
        nativeListenerPort(handle, listenerId)

    override fun closeListener(handle: Long, listenerId: Long): Int =
        nativeCloseListener(handle, listenerId)

    override fun destroySession(handle: Long) = nativeDestroySession(handle)

    private external fun nativeCreateSession(): Long
    private external fun nativeBindLoopback(handle: Long, host: Int, port: Int): Long
    private external fun nativeListenerPort(handle: Long, listenerId: Long): Int
    private external fun nativeCloseListener(handle: Long, listenerId: Long): Int
    private external fun nativeDestroySession(handle: Long)
}

/** `ExactLocalServerStatus` in `src/ffi.rs`. */
private object CoreStatus {
    const val OK = 0
    const val NULL_HANDLE = 1
    const val NON_LOOPBACK_HOST = 2
    const val UNKNOWN_LISTENER = 4
}

/** Session-scoped Android adapter for `@exact/local-server`. */
class ExactLocalServerSession(
    private val sessionId: Long,
    private val bridge: LocalServerNativeBridge = JniLocalServerBridge(),
) : ExactLocalServerLoopbackSlice, AutoCloseable {
    companion object {
        const val PACKAGE_ID: String = "@exact/local-server"
        const val SLICE_NAME: String = "loopback"
    }

    private val lock = ReentrantReadWriteLock()

    /** Read under the read lock; freed and zeroed only under the write lock. */
    private var handle: Long = bridge.createSession()

    override suspend fun bindLoopback(
        context: CallContext,
        args: ExactLocalServer_BindLoopbackArgs,
    ): ListenerInfo {
        ensureOwnSession(context)
        args.validate()
        val host = LoopbackHost.parse(args.host)
        return lock.read {
            val live = liveHandle()
            val id = bridge.bindLoopback(live, host.code, args.port.toInt())
            if (id <= 0L) throw refusal((-id).toInt())
            val port = bridge.listenerPort(live, id)
            if (port <= 0) throw refusal(-port)
            ListenerInfo(listenerId = id, address = "http://${host.urlHost}:$port")
        }
    }

    override suspend fun closeListener(
        context: CallContext,
        args: ExactLocalServer_CloseListenerArgs,
    ): Boolean {
        ensureOwnSession(context)
        args.validate()
        return lock.read {
            when (val status = bridge.closeListener(liveHandle(), args.listenerId)) {
                CoreStatus.OK -> true
                CoreStatus.UNKNOWN_LISTENER -> false
                else -> throw refusal(status)
            }
        }
    }

    /** Frees this session's core handle once; a destroy naming another session changes nothing. */
    override fun destroy(sessionId: Long) {
        if (sessionId != this.sessionId) return
        lock.write {
            val freed = handle
            handle = 0L
            if (freed != 0L) bridge.destroySession(freed)
        }
    }

    override fun close() = destroy(sessionId)

    private fun ensureOwnSession(context: CallContext) {
        check(context.sessionId == sessionId) {
            "FOREIGN_SESSION: a call for session ${context.sessionId} reached session $sessionId"
        }
    }

    private fun liveHandle(): Long {
        val live = handle
        check(live != 0L) { "SESSION_DESTROYED: $PACKAGE_ID session is destroyed" }
        return live
    }

    private fun refusal(status: Int): RuntimeException = when (status) {
        CoreStatus.NULL_HANDLE -> IllegalStateException("SESSION_DESTROYED: $PACKAGE_ID session is destroyed")
        CoreStatus.NON_LOOPBACK_HOST -> IllegalArgumentException("NON_LOOPBACK_REFUSED: the core refused the host")
        else -> IllegalStateException("BIND_FAILED: loopback core status $status")
    }
}

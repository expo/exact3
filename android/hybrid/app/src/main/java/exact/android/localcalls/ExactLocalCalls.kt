package exact.android

import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import kotlin.coroutines.Continuation
import kotlin.coroutines.EmptyCoroutineContext
import kotlin.coroutines.startCoroutine
import kotlin.coroutines.suspendCoroutine

internal const val EXACT_LOCAL_CALLS = true
internal typealias LocalCallSlot = LocalCalls
internal fun localCallHost(context: Activity) = LocalCalls(context)

/** Implemented by the generated, isolated Kotlin library. */
interface ExactOperationEntry {
    /** A null entry runs on the worker and has no presenter. */
    fun presentation(packageId: String, operation: String): Set<String>?

    suspend fun invoke(
        context: ExactModuleContext,
        packageId: String,
        operation: String,
        arguments: ByteArray,
        command: ExactCommand,
    ): ByteArray

    suspend fun emitSample(context: ExactModuleContext, bytes: ByteArray, latest: Boolean) {
        if (latest) context.publishLatest(bytes) else checkNotNull(context.publish)(bytes)
    }
}

/** The worker can outlive the activity until an SDK resumes. Only the owner can deliver a reply. */
internal class LocalCalls(context: Activity) {
    private val presentation = ExactPresentationGate()
    private var permissionReply: Continuation<Boolean>? = null
    private var activityReply: Continuation<ExactActivityResult>? = null
    private val moduleContext = ExactModuleContext(androidContext = context)
    private val leases = ConcurrentHashMap<Long, ExactModuleContext>()
    private val worker = Executors.newSingleThreadExecutor()
    private val entry by lazy {
        Class.forName("exact.android.app.GeneratedLocalCalls").getDeclaredConstructor().newInstance() as ExactOperationEntry
    }
    private var published: CommandTargets = emptyMap()
    private val deferred = ArrayList<(CommandTargets?) -> Unit>()

    private external fun take(handle: Long): ByteArray?
    private external fun complete(handle: Long, id: Long, reply: ByteArray?, now: Long): Boolean

    private external fun sample(handle: Long, id: Long, sequence: Long, bytes: ByteArray): Boolean

    fun restoreRequests(state: Bundle?) {
        presentation.restore(state?.getInt("exact.modules.nextCode") ?: 0)
    }

    fun saveRequests(state: Bundle) {
        state.putInt("exact.modules.nextCode", presentation.nextCode)
    }

    fun activityResult(code: Int, result: Int, data: Intent?): Boolean {
        if (!presentation.take(code, null)) return false
        presentation.deliverWhenResumed(leases) {
            val reply = activityReply
            activityReply = null
            reply?.resumeWith(Result.success(ExactActivityResult(result, data)))
        }
        return true
    }

    fun permissionResult(code: Int, names: Array<out String>, grants: IntArray): Boolean {
        val matched = if (names.isEmpty()) presentation.cancelPermission(code)
            else names.size == 1 && presentation.take(code, names[0])
        if (!matched) return false
        val granted = names.size == 1 && grants.singleOrNull() == PackageManager.PERMISSION_GRANTED
        presentation.deliverWhenResumed(leases) {
            val reply = permissionReply
            permissionReply = null
            reply?.resumeWith(Result.success(granted))
        }
        return true
    }

    private fun releasePresentation(id: Long) {
        if (!presentation.release(id)) return
        val permission = permissionReply
        val activity = activityReply
        permissionReply = null
        activityReply = null
        permission?.resumeWith(Result.failure(IllegalStateException("Permission request retired")))
        activity?.resumeWith(Result.failure(IllegalStateException("Activity request retired")))
    }

    private fun authorize(
        id: Long, activation: Long, observed: Long, lease: ExactModuleContext, permissions: Set<String>,
    ) {
        val activity = lease.requireAndroidContext() as Activity
        check(leases[id] === lease && !activity.isFinishing && !activity.isDestroyed)
        check(presentation.acquire(id, activation, observed)) { "Cannot present without a foreground activation" }
        lease.onStop { releasePresentation(id) }
        lease.permission = { name ->
            check(name in permissions) { "Undeclared Android permission" }
            suspendCoroutine { callback ->
                lease.postMain {
                    runCatching {
                        check(leases[id] === lease)
                        val code = presentation.begin(id, name)
                        permissionReply = callback
                        activity.requestPermissions(arrayOf(name), code)
                    }.onFailure {
                        if (permissionReply === callback) releasePresentation(id)
                        else callback.resumeWith(Result.failure(it))
                    }
                }
            }
        }
        lease.launch = { intent ->
            suspendCoroutine { callback ->
                lease.postMain {
                    runCatching {
                        check(leases[id] === lease)
                        val code = presentation.begin(id, null)
                        activityReply = callback
                        activity.startActivityForResult(intent, code)
                    }.onFailure {
                        if (activityReply === callback) releasePresentation(id)
                        else callback.resumeWith(Result.failure(it))
                    }
                }
            }
        }
    }

    fun pauseCalls() {
        presentation.pause()
        for (lease in leases.values) lease.onPause()
    }
    fun resumeCalls() {
        for (lease in leases.values) lease.onResume()
        presentation.resume()
    }
    fun closeCalls() {
        worker.shutdownNow()
        moduleContext.close()
        for (lease in leases.values) lease.close()
        leases.clear()
    }

    fun publishTargets(targets: CommandTargets?) {
        published = targets.orEmpty()
        if (deferred.isEmpty()) return
        val batch = deferred.toList()
        deferred.clear()
        for (send in batch) send(targets)
    }

    fun refreshTargets(targets: CommandTargets) {
        published = targets
    }

    private fun retire(id: Long, expected: ExactModuleContext? = leases[id]): Boolean {
        if (expected == null || !leases.remove(id, expected)) return false
        expected.postMain { expected.close() }
        return true
    }

    private fun issue(
        ticket: Long,
        lease: ExactModuleContext,
        before: CommandTargets,
        after: CommandTargets?,
    ): ExactCommand = { tag, id, op, args ->
        val key = tag to id
        val (token, command) = checkNotNull(after?.get(key))
        before[key]?.let { check(it.first === token) }
        suspendCoroutine { continuation ->
            moduleContext.postMain {
                continuation.resumeWith(runCatching {
                    lease.ifCurrent(ticket, leases) { command(op, args) }
                })
            }
        }
    }

    fun drainCalls(h: Long, owner: OwnerGate, handle: () -> Long, now: () -> Long, pending: Boolean, drain: () -> Unit) {
        val frame = ByteBuffer.wrap(take(h) ?: return).order(ByteOrder.LITTLE_ENDIAN)
        fun text() = ByteArray(frame.int).also { frame.get(it) }.decodeToString(throwOnInvalidSequence = true)
        while (frame.hasRemaining()) {
            val size = frame.int
            val end = frame.position() + size
            val id = frame.long
            if (id < 0L) {
                retire(-id)
                continue
            }
            val activation = frame.long
            val observed = presentation.generation
            val pkg = text()
            val op = text()
            val args = ByteArray(end - frame.position()).also { frame.get(it) }
            val before = if ('.' in op) published else emptyMap()
            if (worker.isShutdown) return
            var sequence = 0L
            // Back pressure crosses the owner lane. Resume the adapter only on its worker.
            val lease = ExactModuleContext(
                androidContext = runCatching { moduleContext.requireAndroidContext() }.getOrNull() ?: return,
                publish = { bytes ->
                    suspendCoroutine { continuation ->
                        val posted = owner.post {
                            val ok = handle() == h && leases.containsKey(id) && sample(h, id, sequence + 1, bytes)
                            if (ok) {
                                sequence++
                                drain()
                            }
                            try {
                                worker.execute {
                                    continuation.resumeWith(runCatching { check(ok) { "Subscription retired" } })
                                }
                            } catch (_: RejectedExecutionException) {
                                // Session teardown already released the observer.
                            }
                        }
                        if (!posted) continuation.resumeWith(Result.failure(IllegalStateException("Session closed")))
                    }
                },
            )
            leases[id] = lease
            if (worker.isShutdown) {
                retire(id)
                return
            }
            val reply = object : Continuation<ByteArray> {
                override val context = EmptyCoroutineContext
                override fun resumeWith(result: Result<ByteArray>) {
                    lease.finishSamples()
                    owner.post {
                        if (retire(id, lease) && !worker.isShutdown && handle() == h) {
                            complete(h, id, result.getOrNull(), now())
                            drain()
                        }
                    }
                }
            }
            fun send(after: CommandTargets?) {
                try {
                    worker.execute {
                        if (worker.isShutdown || leases[id] !== lease) return@execute
                        val invoke: suspend () -> ByteArray = {
                            entry.invoke(lease, pkg, op, args, issue(id, lease, before, after))
                        }
                        try {
                            val permissions = entry.presentation(pkg, op)
                            if (permissions == null) {
                                invoke.startCoroutine(reply)
                            } else {
                                lease.postMain {
                                    val present: suspend () -> ByteArray = {
                                        authorize(id, activation, observed, lease, permissions)
                                        invoke()
                                    }
                                    present.startCoroutine(reply)
                                }
                            }
                        } catch (error: Exception) {
                            reply.resumeWith(Result.failure(error))
                        }
                    }
                } catch (_: RejectedExecutionException) {
                    // onDestroy closed the worker while the owner was draining.
                }
            }
            if ('.' in op && pending) deferred.add(::send) else send(before)
        }
    }
}

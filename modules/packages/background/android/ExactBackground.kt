package exact.modules.exact_background

import android.content.Context
import android.content.SharedPreferences
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.Data
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.ListenableWorker
import androidx.work.NetworkType
import androidx.work.Operation
import androidx.work.PeriodicWorkRequest
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerFactory
import androidx.work.WorkerParameters
import exact.runtime.CallContext
import kotlinx.coroutines.CancellationException
import java.util.UUID
import java.util.concurrent.TimeUnit
import java.util.concurrent.locks.ReentrantReadWriteLock
import kotlin.concurrent.read
import kotlin.concurrent.write

data class ExactBackgroundSyncRequest(
    val taskId: String,
    val accountId: String,
    val minIntervalMs: Long,
    val unmetered: Boolean = false,
    val charging: Boolean = false,
)

enum class ExactWakeOutcome {
    DRAINED,
    UNKNOWN,
    BUDGET_EXHAUSTED,
}

interface ExactBackgroundStoreOwnerWake {
    suspend fun drainOutbox(taskId: String, accountId: String): ExactWakeOutcome
    fun recordInterruptedUnknown(taskId: String, accountId: String, reason: String)
}

/**
 * WorkManager CoroutineWorker re-entering the LLP 1192 D4 store owner.
 * Cooperative cancellation records `Unknown` cleanly without mutating storage directly.
 */
class ExactOutboxWakeWorker(
    appContext: Context,
    params: WorkerParameters,
    private val storeOwner: ExactBackgroundStoreOwnerWake,
) : CoroutineWorker(appContext, params) {
    override suspend fun doWork(): Result {
        val taskId = inputData.getString(KEY_TASK_ID) ?: return Result.failure()
        val accountId = inputData.getString(KEY_ACCOUNT_ID) ?: return Result.failure()
        return try {
            when (storeOwner.drainOutbox(taskId, accountId)) {
                ExactWakeOutcome.DRAINED -> Result.success()
                ExactWakeOutcome.BUDGET_EXHAUSTED -> Result.retry()
                ExactWakeOutcome.UNKNOWN -> {
                    storeOwner.recordInterruptedUnknown(taskId, accountId, "interrupted")
                    Result.retry()
                }
            }
        } catch (cancel: CancellationException) {
            storeOwner.recordInterruptedUnknown(taskId, accountId, "os-expiration")
            throw cancel
        }
    }

    companion object {
        const val KEY_TASK_ID = "exact.taskId"
        const val KEY_ACCOUNT_ID = "exact.accountId"
        const val KEY_SESSION_ID = "exact.sessionId"
    }
}

/**
 * Builds `ExactOutboxWakeWorker` with the app's store owner, since WorkManager's default
 * factory needs a two-argument constructor. The app installs it through
 * `Configuration.Builder().setWorkerFactory(...)` in its `Configuration.Provider`, so a wake
 * that cold-starts the process still reaches the store owner. Other workers fall through to
 * the default factory.
 */
class ExactOutboxWorkerFactory(
    private val storeOwner: ExactBackgroundStoreOwnerWake,
) : WorkerFactory() {
    override fun createWorker(
        appContext: Context,
        workerClassName: String,
        workerParameters: WorkerParameters,
    ): ListenableWorker? =
        if (workerClassName == ExactOutboxWakeWorker::class.java.name) {
            ExactOutboxWakeWorker(appContext, workerParameters, storeOwner)
        } else {
            null
        }
}

/**
 * The WorkManager calls a session makes. Each returns once WorkManager has applied the change
 * and throws if it failed, so a session never records an owner for work that was not enqueued.
 */
interface ExactWorkScheduler {
    fun enqueueUniquePeriodicWork(name: String, policy: ExistingPeriodicWorkPolicy, work: PeriodicWorkRequest)
    fun cancelUniqueWork(name: String)
    fun cancelAllWorkByTag(tag: String)
}

/**
 * Returns once [operation] has succeeded and throws its failure otherwise. It waits through
 * interrupts, so an interrupt cannot report a change WorkManager applied as failed; the
 * thread's interrupt status is restored before it returns.
 */
fun awaitResult(operation: Operation) {
    var interrupted = false
    try {
        while (true) {
            try {
                operation.result.get()
                return
            } catch (_: InterruptedException) {
                interrupted = true
            }
        }
    } finally {
        if (interrupted) Thread.currentThread().interrupt()
    }
}

/** [ExactWorkScheduler] over the app's `WorkManager`, waiting for each operation's result. */
class ExactWorkManagerScheduler(private val context: Context) : ExactWorkScheduler {
    private fun workManager() = WorkManager.getInstance(context)

    override fun enqueueUniquePeriodicWork(
        name: String,
        policy: ExistingPeriodicWorkPolicy,
        work: PeriodicWorkRequest,
    ) {
        awaitResult(workManager().enqueueUniquePeriodicWork(name, policy, work))
    }

    override fun cancelUniqueWork(name: String) {
        awaitResult(workManager().cancelUniqueWork(name))
    }

    override fun cancelAllWorkByTag(tag: String) {
        awaitResult(workManager().cancelAllWorkByTag(tag))
    }
}

/**
 * Session-scoped Android WorkManager adapter conforming directly to the schema-generated
 * `ExactBackgroundSyncSlice` interface.
 *
 * Each schedule's current owner and account are recorded durably in [OWNERS_PREFS], and each
 * work request carries its owner token as a tag. Owner changes, the enqueue or cancel they
 * gate and the destroy-time compare-and-clear all run under the monitor of that preferences
 * instance, which `getSharedPreferences` returns once per name per process, so every session
 * sees one order. A replacement whose enqueue fails restores the previous owner. Teardown
 * cancels work by this session's owner tag, so it never touches a schedule another session
 * took over. A rollback that cannot be committed is reported and kept; this session's next
 * owner change commits it first and is refused while it cannot, and teardown commits it with
 * the records it clears. A teardown whose commit fails keeps what it could not settle, and the
 * next `destroy()` commits it. Lock order: `rwLock`, then the preferences monitor, then
 * `stateMonitor`.
 * No global mutable state is held (P12).
 */
class ExactBackgroundSession(
    private val context: Context,
    private val sessionId: Long,
    private val generation: Long,
    private val defaultAccountId: String = "default",
    private val scheduler: ExactWorkScheduler = ExactWorkManagerScheduler(context),
) : ExactBackgroundSyncSlice {
    private val rwLock = ReentrantReadWriteLock()
    private val stateMonitor = Any()
    private val activeTasks = LinkedHashSet<String>()
    private var destroyed = false
    private val ownerToken = "exact.bg.owner.$sessionId.$generation.${UUID.randomUUID()}"
    private val owners: SharedPreferences =
        context.getSharedPreferences(OWNERS_PREFS, Context.MODE_PRIVATE)

    // Rollbacks a failed enqueue could not commit, by task: the owner and account to put back
    // while this session's token is still on record. Guarded by the preferences monitor.
    private val pendingRestores = LinkedHashMap<String, Pair<String?, String?>>()

    // Work names and account tags carry no session id: a schedule outlives the process, and a
    // later session must be able to update, unregister or sign out of it after a relaunch.
    private fun accountTag(accountId: String): String = "exact.bg.account.$accountId"
    private fun uniqueWorkName(taskId: String): String = "exact.bg.task.$taskId"
    private fun ownerKey(taskId: String): String = "owner:${uniqueWorkName(taskId)}"
    private fun accountKey(taskId: String): String = "account:${uniqueWorkName(taskId)}"

    private fun commitOrThrow(editor: SharedPreferences.Editor) {
        check(editor.commit()) { "background schedule owners were not persisted" }
    }

    /** Puts [owner] and [account] back on record for [taskId], removing whichever was absent. */
    private fun putPrior(editor: SharedPreferences.Editor, taskId: String, owner: String?, account: String?) {
        if (owner == null) editor.remove(ownerKey(taskId)) else editor.putString(ownerKey(taskId), owner)
        if (account == null) editor.remove(accountKey(taskId)) else editor.putString(accountKey(taskId), account)
    }

    /**
     * Whether this session may write [owner] and [account] for [taskId]: it holds the record,
     * or the record already reads so. A commit that fails on disk still updates the in-memory
     * map, so a write whose commit failed reads as done here and must be committed again;
     * a record another session wrote since reads as neither and is left alone.
     */
    private fun mayWriteLocked(taskId: String, owner: String?, account: String?): Boolean {
        val current = owners.getString(ownerKey(taskId), null)
        return current == ownerToken ||
            (current == owner && owners.getString(accountKey(taskId), null) == account)
    }

    /**
     * Commits the rollbacks earlier failures left, for tasks no other session took since, and
     * throws, keeping them, if the commit fails again: an owner change made behind a rollback
     * still to come would be overwritten by it. Hold the preferences monitor.
     */
    private fun restorePendingLocked() {
        if (pendingRestores.isEmpty()) return
        val editor = owners.edit()
        for ((taskId, prior) in pendingRestores) {
            if (mayWriteLocked(taskId, prior.first, prior.second)) {
                putPrior(editor, taskId, prior.first, prior.second)
            }
        }
        check(editor.commit()) { "an earlier rollback of ${pendingRestores.keys} was not persisted" }
        pendingRestores.clear()
    }

    override suspend fun registerSync(
        context: CallContext,
        args: ExactBackground_RegisterSyncArgs,
    ): Boolean {
        args.validate()
        check(context.sessionId == sessionId && context.generation == generation) {
            "stale lease for background session $sessionId"
        }
        registerSync(
            ExactBackgroundSyncRequest(
                taskId = args.taskId,
                accountId = defaultAccountId,
                minIntervalMs = args.minIntervalMs,
                unmetered = args.unmetered ?: false,
                charging = args.charging ?: false,
            ),
        )
        return true
    }

    override suspend fun unregisterSync(
        context: CallContext,
        args: ExactBackground_UnregisterSyncArgs,
    ): Boolean {
        args.validate()
        check(context.sessionId == sessionId && context.generation == generation) {
            "stale lease for background session $sessionId"
        }
        return unregisterSync(args.taskId)
    }

    fun registerSync(request: ExactBackgroundSyncRequest) {
        require(request.taskId.isNotBlank() && request.taskId.length <= 128) {
            "taskId must be 1..=128 non-blank chars"
        }
        require(request.accountId.isNotBlank()) {
            "accountId must be non-blank"
        }
        require(request.minIntervalMs >= MIN_SYNC_INTERVAL_MS) {
            "minIntervalMs (${request.minIntervalMs}) below floor ($MIN_SYNC_INTERVAL_MS)"
        }

        rwLock.read {
            check(!destroyed) { "ExactBackgroundSession($sessionId) is destroyed" }

            val constraints = Constraints.Builder()
                .setRequiredNetworkType(
                    if (request.unmetered) NetworkType.UNMETERED else NetworkType.CONNECTED,
                )
                .setRequiresCharging(request.charging)
                .build()

            val input = Data.Builder()
                .putString(ExactOutboxWakeWorker.KEY_TASK_ID, request.taskId)
                .putString(ExactOutboxWakeWorker.KEY_ACCOUNT_ID, request.accountId)
                .putLong(ExactOutboxWakeWorker.KEY_SESSION_ID, sessionId)
                .build()

            // WorkManager runs periodic work no more often than every 15 minutes.
            val periodMs = request.minIntervalMs
                .coerceAtLeast(PeriodicWorkRequest.MIN_PERIODIC_INTERVAL_MILLIS)
            val work = PeriodicWorkRequestBuilder<ExactOutboxWakeWorker>(
                periodMs,
                TimeUnit.MILLISECONDS,
            )
                .setConstraints(constraints)
                .setInputData(input)
                .addTag(accountTag(request.accountId))
                .addTag(ownerToken)
                .build()

            synchronized(owners) {
                restorePendingLocked()
                val priorOwner = owners.getString(ownerKey(request.taskId), null)
                val priorAccount = owners.getString(accountKey(request.taskId), null)
                val claim = owners.edit()
                    .putString(ownerKey(request.taskId), ownerToken)
                    .putString(accountKey(request.taskId), request.accountId)
                if (!claim.commit()) {
                    // The claim may already read as made: the prior record goes back first.
                    pendingRestores[request.taskId] = Pair(priorOwner, priorAccount)
                    throw IllegalStateException("background schedule owners were not persisted")
                }
                // A schedule changing owner or account is re-enqueued so its tags follow the
                // new owner; otherwise the existing schedule is updated in place.
                val policy = if (priorOwner == ownerToken && priorAccount == request.accountId) {
                    ExistingPeriodicWorkPolicy.UPDATE
                } else {
                    ExistingPeriodicWorkPolicy.CANCEL_AND_REENQUEUE
                }
                try {
                    scheduler.enqueueUniquePeriodicWork(uniqueWorkName(request.taskId), policy, work)
                } catch (failure: Throwable) {
                    // The previous schedule still runs: its owner goes back on record.
                    val restore = owners.edit()
                    putPrior(restore, request.taskId, priorOwner, priorAccount)
                    if (!restore.commit()) {
                        pendingRestores[request.taskId] = Pair(priorOwner, priorAccount)
                        throw IllegalStateException(
                            "enqueue of ${request.taskId} failed and its previous owner was not restored",
                            failure,
                        )
                    }
                    throw failure
                }
                synchronized(stateMonitor) { activeTasks.add(request.taskId) }
            }
        }
    }

    /** Cancels the unique work and clears the owner record, whichever session owns it. */
    fun unregisterSync(taskId: String): Boolean = rwLock.read {
        check(!destroyed) { "ExactBackgroundSession($sessionId) is destroyed" }
        synchronized(owners) {
            restorePendingLocked()
            val existed = owners.contains(ownerKey(taskId))
            scheduler.cancelUniqueWork(uniqueWorkName(taskId))
            commitOrThrow(owners.edit().remove(ownerKey(taskId)).remove(accountKey(taskId)))
            synchronized(stateMonitor) { activeTasks.remove(taskId) }
            existed
        }
    }

    /**
     * Sign-out fencing (LLP 1209.003 D2): cancels work tagged with `accountId` and clears every
     * recorded schedule of `accountId`, including ones registered before a relaunch.
     */
    fun cancelAccountSchedules(accountId: String): Int = rwLock.read {
        if (destroyed) return 0
        synchronized(owners) {
            restorePendingLocked()
            val prefix = accountKey("")
            val taskIds = owners.all
                .filter { (key, value) -> key.startsWith(prefix) && value == accountId }
                .keys
                .map { it.removePrefix(prefix) }
            scheduler.cancelAllWorkByTag(accountTag(accountId))
            val editor = owners.edit()
            for (taskId in taskIds) {
                editor.remove(ownerKey(taskId)).remove(accountKey(taskId))
            }
            commitOrThrow(editor)
            synchronized(stateMonitor) { activeTasks.removeAll(taskIds.toSet()) }
            taskIds.size
        }
    }

    override fun destroy(sessionId: Long) {
        if (sessionId != this.sessionId) return
        destroy()
    }

    /**
     * Clears the owner records still naming this session and cancels the work tagged with its
     * owner token. Work another session took over carries that session's tag and is left alone.
     * The first call refuses every later owner change. A call whose commit fails keeps its
     * tasks and rollbacks, and a later call commits them; once one commits, later calls return.
     */
    fun destroy() {
        rwLock.write {
            // The write lock excludes every other change to `activeTasks` and `pendingRestores`.
            if (destroyed && activeTasks.isEmpty() && pendingRestores.isEmpty()) return
            destroyed = true
            val tracked = synchronized(stateMonitor) { activeTasks.toList() }
            synchronized(owners) {
                // The rollbacks still to come and the records this session clears go in one
                // commit: a task whose previous owner was another session's is put back to it,
                // and every other task this session holds is cleared. A task another session
                // took since is left alone; both sets are kept whole until the commit succeeds.
                val editor = owners.edit()
                for (taskId in tracked.union(pendingRestores.keys)) {
                    val prior = pendingRestores[taskId]?.takeIf { it.first != ownerToken }
                    if (mayWriteLocked(taskId, prior?.first, prior?.second)) {
                        putPrior(editor, taskId, prior?.first, prior?.second)
                    }
                }
                // Destroy does not throw: what a failed commit leaves is kept for the next
                // destroy, and this session's own work is cancelled below either way.
                if (editor.commit()) {
                    pendingRestores.clear()
                    synchronized(stateMonitor) { activeTasks.clear() }
                }
                try {
                    scheduler.cancelAllWorkByTag(ownerToken)
                } catch (_: Exception) {
                    // Work left by a failed cancel carries only this session's tag; a later
                    // register of its task replaces it.
                }
            }
        }
    }

    companion object {
        const val MIN_SYNC_INTERVAL_MS: Long = 15_000L
        const val OWNERS_PREFS = "exact.background.owners"
    }
}

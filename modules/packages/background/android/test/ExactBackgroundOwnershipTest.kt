package exact.modules.exact_background

import android.content.Context
import android.content.ContextWrapper
import android.content.SharedPreferences
import androidx.lifecycle.LiveData
import androidx.lifecycle.MutableLiveData
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.Operation
import androidx.work.PeriodicWorkRequest
import com.google.common.util.concurrent.ListenableFuture
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import java.util.concurrent.CompletableFuture
import java.util.concurrent.Executor
import java.util.concurrent.Future
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

/**
 * A replacement enqueue that fails while the first session's work is live, one interrupted
 * while WorkManager applies it, a rollback whose commit fails, a teardown whose commit fails,
 * and a teardown after a third session took a task back from a failed rollback.
 */
@RunWith(RobolectricTestRunner::class)
class ExactBackgroundOwnershipTest {
    /** Unique work by name, with the tags each request carries. */
    private class Scheduler : ExactWorkScheduler {
        val work = LinkedHashMap<String, Set<String>>()
        val cancelledNames = ArrayList<String>()
        var failNextEnqueue = false
        var beforeFailing: () -> Unit = {}

        override fun enqueueUniquePeriodicWork(
            name: String,
            policy: ExistingPeriodicWorkPolicy,
            work: PeriodicWorkRequest,
        ) {
            if (failNextEnqueue) {
                failNextEnqueue = false
                beforeFailing()
                throw IllegalStateException("enqueue failed")
            }
            this.work[name] = work.tags
        }

        override fun cancelUniqueWork(name: String) {
            cancelledNames += name
            work.remove(name)
        }

        override fun cancelAllWorkByTag(tag: String) {
            work.entries.removeAll { tag in it.value }
        }
    }

    private val app = RuntimeEnvironment.getApplication()
    private val owners = app.getSharedPreferences(ExactBackgroundSession.OWNERS_PREFS, Context.MODE_PRIVATE)

    private fun request(taskId: String) = ExactBackgroundSyncRequest(taskId, "acct", 900_000L)

    @Test
    fun aFailedReplacementKeepsTheFirstOwnerAndItsWork() {
        val scheduler = Scheduler()
        val first = ExactBackgroundSession(app, 1L, 1L, scheduler = scheduler)
        val second = ExactBackgroundSession(app, 2L, 1L, scheduler = scheduler)
        first.registerSync(request("t"))
        val firstWork = scheduler.work.getValue("exact.bg.task.t")
        val firstOwner = firstWork.single { it.startsWith("exact.bg.owner.1.1.") }
        assertEquals(firstOwner, owners.getString("owner:exact.bg.task.t", null))

        scheduler.failNextEnqueue = true
        assertThrows(IllegalStateException::class.java) { second.registerSync(request("t")) }
        assertEquals("a failed enqueue took ownership", firstOwner, owners.getString("owner:exact.bg.task.t", null))
        assertEquals("acct", owners.getString("account:exact.bg.task.t", null))

        // The second session's own schedule goes with it; the first session's stays.
        second.registerSync(request("u"))
        second.destroy()
        assertEquals("teardown cancelled another session's work", firstWork, scheduler.work["exact.bg.task.t"])
        assertNull("teardown left its own work", scheduler.work["exact.bg.task.u"])
        assertTrue("teardown cancelled work by name", scheduler.cancelledNames.isEmpty())

        first.destroy()
        assertNull("the owner's teardown left its work", scheduler.work["exact.bg.task.t"])
        assertNull(owners.getString("owner:exact.bg.task.t", null))
    }

    @Test
    fun aFailedFirstEnqueueLeavesNoOwner() {
        val scheduler = Scheduler()
        val session = ExactBackgroundSession(app, 3L, 1L, scheduler = scheduler)
        scheduler.failNextEnqueue = true
        assertThrows(IllegalStateException::class.java) { session.registerSync(request("v")) }
        assertNull(owners.getString("owner:exact.bg.task.v", null))
        assertNull(owners.getString("account:exact.bg.task.v", null))
        assertTrue(scheduler.work.isEmpty())
    }

    /** An operation WorkManager is still applying; [done] settles its result. */
    private class PendingOperation(
        val done: CompletableFuture<Operation.State.SUCCESS> = CompletableFuture(),
    ) : Operation {
        private val result = object :
            ListenableFuture<Operation.State.SUCCESS>,
            Future<Operation.State.SUCCESS> by done {
            override fun addListener(listener: Runnable, executor: Executor) {
                done.whenComplete { _, _ -> executor.execute(listener) }
            }
        }

        override fun getState(): LiveData<Operation.State> = MutableLiveData()

        override fun getResult(): ListenableFuture<Operation.State.SUCCESS> = result
    }

    @Test
    fun anInterruptedEnqueueThatSucceedsKeepsTheNewOwner() {
        val operation = PendingOperation()
        val scheduler = object : ExactWorkScheduler {
            var enqueueing = false

            override fun enqueueUniquePeriodicWork(
                name: String,
                policy: ExistingPeriodicWorkPolicy,
                work: PeriodicWorkRequest,
            ) {
                if (enqueueing) awaitResult(operation)
            }

            override fun cancelUniqueWork(name: String) {}

            override fun cancelAllWorkByTag(tag: String) {}
        }
        val first = ExactBackgroundSession(app, 4L, 1L, scheduler = scheduler)
        val second = ExactBackgroundSession(app, 5L, 1L, scheduler = scheduler)
        first.registerSync(request("w"))
        scheduler.enqueueing = true
        val failure = AtomicReference<Throwable>()
        val stillInterrupted = AtomicBoolean(false)
        val registering = Thread {
            try {
                second.registerSync(request("w"))
            } catch (error: Throwable) {
                failure.set(error)
            }
            stillInterrupted.set(Thread.currentThread().isInterrupted)
        }.apply { start() }
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(10)
        while (registering.state != Thread.State.WAITING && System.nanoTime() < deadline) {
            Thread.sleep(1)
        }
        registering.interrupt()
        Thread.sleep(50)
        operation.done.complete(Operation.SUCCESS)
        registering.join(10_000)

        assertNull("an interrupted enqueue that succeeded was reported as failed", failure.get())
        val owner = owners.getString("owner:exact.bg.task.w", null)
        assertTrue("an interrupted enqueue that succeeded lost its owner: $owner", owner!!.startsWith("exact.bg.owner.5.1."))
        assertTrue("the interrupt was swallowed", stillInterrupted.get())
        second.destroy()
        first.destroy()
    }

    /**
     * Preferences whose commits fail while [failCommits] is set, and the next [failNext]. Reads
     * see [inMemory]; [durable] is what survives the process. As on Android, a commit applies
     * its edits in memory before writing them, so one that fails leaves them in memory only. A
     * commit that succeeds writes only its own edits, so nothing relies on a whole-map write.
     */
    private class FlakyPreferences : SharedPreferences {
        val inMemory = LinkedHashMap<String, String>()
        val durable = LinkedHashMap<String, String>()
        var failCommits = false
        var failNext = 0

        override fun getAll(): Map<String, *> = LinkedHashMap(inMemory)

        override fun getString(key: String, defValue: String?): String? = inMemory[key] ?: defValue

        override fun getStringSet(key: String, defValues: Set<String>?): Set<String>? = defValues

        override fun getInt(key: String, defValue: Int) = defValue

        override fun getLong(key: String, defValue: Long) = defValue

        override fun getFloat(key: String, defValue: Float) = defValue

        override fun getBoolean(key: String, defValue: Boolean) = defValue

        override fun contains(key: String) = key in inMemory

        override fun edit(): SharedPreferences.Editor = object : SharedPreferences.Editor {
            val puts = LinkedHashMap<String, String>()
            val removes = LinkedHashSet<String>()

            override fun putString(key: String, value: String?) = apply {
                if (value == null) removes += key else puts[key] = value
            }

            override fun putStringSet(key: String, values: Set<String>?) = this

            override fun putInt(key: String, value: Int) = this

            override fun putLong(key: String, value: Long) = this

            override fun putFloat(key: String, value: Float) = this

            override fun putBoolean(key: String, value: Boolean) = this

            override fun remove(key: String) = apply { removes += key }

            override fun clear() = this

            override fun commit(): Boolean {
                removes.forEach { inMemory.remove(it) }
                inMemory.putAll(puts)
                if (failCommits) return false
                if (failNext > 0) {
                    failNext -= 1
                    return false
                }
                removes.forEach { durable.remove(it) }
                durable.putAll(puts)
                return true
            }

            override fun apply() {
                commit()
            }
        }

        override fun registerOnSharedPreferenceChangeListener(
            listener: SharedPreferences.OnSharedPreferenceChangeListener,
        ) {}

        override fun unregisterOnSharedPreferenceChangeListener(
            listener: SharedPreferences.OnSharedPreferenceChangeListener,
        ) {}
    }

    @Test
    fun aRollbackThatCannotBeCommittedIsReportedAndRetried() {
        val prefs = FlakyPreferences()
        val context = object : ContextWrapper(app) {
            override fun getSharedPreferences(name: String, mode: Int): SharedPreferences = prefs
        }
        val failRollback = AtomicBoolean(false)
        val scheduler = object : ExactWorkScheduler {
            override fun enqueueUniquePeriodicWork(
                name: String,
                policy: ExistingPeriodicWorkPolicy,
                work: PeriodicWorkRequest,
            ) {
                if (failRollback.getAndSet(false)) {
                    prefs.failCommits = true
                    throw IllegalStateException("enqueue failed")
                }
            }

            override fun cancelUniqueWork(name: String) {}

            override fun cancelAllWorkByTag(tag: String) {}
        }
        val first = ExactBackgroundSession(context, 6L, 1L, scheduler = scheduler)
        val second = ExactBackgroundSession(context, 7L, 1L, scheduler = scheduler)
        first.registerSync(request("r"))
        val firstOwner = prefs.durable.getValue("owner:exact.bg.task.r")

        failRollback.set(true)
        val error = assertThrows(IllegalStateException::class.java) { second.registerSync(request("r")) }
        assertTrue(
            "a failed rollback went unreported: ${error.message}",
            error.message.orEmpty().contains("previous owner was not restored"),
        )
        assertEquals("enqueue failed", error.cause?.message)

        prefs.failCommits = false
        second.registerSync(request("s"))
        assertEquals("the failed rollback was not retried", firstOwner, prefs.durable["owner:exact.bg.task.r"])
        assertEquals("acct", prefs.durable["account:exact.bg.task.r"])
    }

    @Test
    fun aRegistrationIsRefusedWhileAnEarlierRollbackStillCannotBeCommitted() {
        val prefs = FlakyPreferences()
        val context = object : ContextWrapper(app) {
            override fun getSharedPreferences(name: String, mode: Int): SharedPreferences = prefs
        }
        val enqueued = ArrayList<String>()
        val failRollback = AtomicBoolean(false)
        val scheduler = object : ExactWorkScheduler {
            override fun enqueueUniquePeriodicWork(
                name: String,
                policy: ExistingPeriodicWorkPolicy,
                work: PeriodicWorkRequest,
            ) {
                if (failRollback.getAndSet(false)) {
                    prefs.failNext = 1
                    throw IllegalStateException("enqueue failed")
                }
                enqueued += work.tags.single { it.startsWith("exact.bg.account.") }.removePrefix("exact.bg.account.")
            }

            override fun cancelUniqueWork(name: String) {}

            override fun cancelAllWorkByTag(tag: String) {}
        }
        val first = ExactBackgroundSession(context, 8L, 1L, scheduler = scheduler)
        val second = ExactBackgroundSession(context, 9L, 1L, scheduler = scheduler)
        first.registerSync(ExactBackgroundSyncRequest("q", "a", 900_000L))
        val firstOwner = prefs.durable.getValue("owner:exact.bg.task.q")

        // The move to account "b" fails and so does its rollback.
        failRollback.set(true)
        val move = ExactBackgroundSyncRequest("q", "b", 900_000L)
        assertThrows(IllegalStateException::class.java) { second.registerSync(move) }

        // The rollback fails again: the retry must not enqueue "b" behind it.
        prefs.failNext = 1
        assertThrows(
            "a registration ran behind an uncommitted rollback",
            IllegalStateException::class.java,
        ) { second.registerSync(move) }
        assertEquals(listOf("a"), enqueued)

        // Once the rollback commits, the retry takes the task and keeps it.
        second.registerSync(move)
        assertEquals(listOf("a", "b"), enqueued)
        second.registerSync(request("p"))
        val secondOwner = prefs.durable.getValue("owner:exact.bg.task.p")
        assertEquals("a rollback overwrote a later registration", secondOwner, prefs.durable["owner:exact.bg.task.q"])
        assertEquals("b", prefs.durable["account:exact.bg.task.q"])
        assertTrue(firstOwner != secondOwner)

        // A claim whose commit fails already reads as made; the next call puts the prior back.
        prefs.failNext = 1
        assertThrows(IllegalStateException::class.java) {
            second.registerSync(ExactBackgroundSyncRequest("q", "c", 900_000L))
        }
        assertEquals("c", prefs.inMemory["account:exact.bg.task.q"])
        second.registerSync(request("o"))
        assertEquals("a claim whose commit failed stayed on record", "b", prefs.inMemory["account:exact.bg.task.q"])
        assertEquals(listOf("a", "b", "acct", "acct"), enqueued)
    }

    @Test
    fun aTeardownWhoseCommitFailsIsRetriedByTheNextDestroy() {
        val prefs = FlakyPreferences()
        val context = object : ContextWrapper(app) {
            override fun getSharedPreferences(name: String, mode: Int): SharedPreferences = prefs
        }
        val scheduler = Scheduler()
        val first = ExactBackgroundSession(context, 10L, 1L, scheduler = scheduler)
        val second = ExactBackgroundSession(context, 11L, 1L, scheduler = scheduler)
        first.registerSync(ExactBackgroundSyncRequest("d", "a", 900_000L))
        second.registerSync(ExactBackgroundSyncRequest("f", "b", 900_000L))
        val firstOwner = prefs.durable.getValue("owner:exact.bg.task.d")
        val firstWork = scheduler.work.getValue("exact.bg.task.d")

        // The takeover fails and so does its rollback: memory reads the first session's
        // record again while the disk still names the second.
        scheduler.beforeFailing = { prefs.failNext = 1 }
        scheduler.failNextEnqueue = true
        assertThrows(IllegalStateException::class.java) {
            second.registerSync(ExactBackgroundSyncRequest("d", "b", 900_000L))
        }
        assertEquals(firstOwner, prefs.inMemory["owner:exact.bg.task.d"])
        assertTrue(prefs.durable.getValue("owner:exact.bg.task.d").startsWith("exact.bg.owner.11.1."))

        // The first teardown cannot commit; the second, once storage recovers, can.
        prefs.failNext = 1
        second.destroy()
        assertEquals("b", prefs.durable["account:exact.bg.task.d"])
        assertNull(prefs.inMemory["owner:exact.bg.task.f"])
        second.destroy()
        assertEquals("a second destroy did not retry the failed teardown", firstOwner, prefs.durable["owner:exact.bg.task.d"])
        assertEquals("a", prefs.durable["account:exact.bg.task.d"])
        assertNull("a second destroy did not retry clearing its own task", prefs.durable["owner:exact.bg.task.f"])
        assertEquals("teardown cancelled the first session's work", firstWork, scheduler.work["exact.bg.task.d"])
        assertThrows(IllegalStateException::class.java) { second.registerSync(request("e")) }

        first.destroy()
        assertNull(prefs.durable["owner:exact.bg.task.d"])
        assertNull(scheduler.work["exact.bg.task.d"])
    }

    @Test
    fun aTeardownLeavesATaskAThirdSessionTookAfterAFailedRollback() {
        val prefs = FlakyPreferences()
        val context = object : ContextWrapper(app) {
            override fun getSharedPreferences(name: String, mode: Int): SharedPreferences = prefs
        }
        val scheduler = Scheduler()
        val first = ExactBackgroundSession(context, 12L, 1L, scheduler = scheduler)
        val second = ExactBackgroundSession(context, 13L, 1L, scheduler = scheduler)
        val third = ExactBackgroundSession(context, 14L, 1L, scheduler = scheduler)
        first.registerSync(ExactBackgroundSyncRequest("g", "a", 900_000L))
        scheduler.beforeFailing = { prefs.failNext = 1 }
        scheduler.failNextEnqueue = true
        assertThrows(IllegalStateException::class.java) {
            second.registerSync(ExactBackgroundSyncRequest("g", "b", 900_000L))
        }

        third.registerSync(ExactBackgroundSyncRequest("g", "c", 900_000L))
        val thirdOwner = prefs.durable.getValue("owner:exact.bg.task.g")
        val thirdWork = scheduler.work.getValue("exact.bg.task.g")
        assertTrue(thirdOwner.startsWith("exact.bg.owner.14.1."))
        second.destroy()
        assertEquals("teardown overwrote a third session's record", thirdOwner, prefs.durable["owner:exact.bg.task.g"])
        assertEquals(thirdOwner, prefs.inMemory["owner:exact.bg.task.g"])
        assertEquals("c", prefs.durable["account:exact.bg.task.g"])
        assertEquals(thirdWork, scheduler.work["exact.bg.task.g"])

        third.destroy()
        first.destroy()
        assertNull(prefs.durable["owner:exact.bg.task.g"])
    }
}

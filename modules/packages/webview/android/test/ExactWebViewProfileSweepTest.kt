package exact.modules.exact_webview

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment

/**
 * WebView refuses to delete a profile a view of this process loaded (`IllegalStateException`,
 * "Cannot delete in-use profile"), and an uncaught refusal on the main loop ends the app. The
 * sweep deletes the ephemeral profiles it can, skips the ones still in use, and never touches a
 * persistent partition. Deleting a partition loaded in this process refuses by name and changes
 * nothing. Sessions created from one [ExactWebViewHost] share its sweep token so orphan cleanup
 * runs once across sessions, and ephemeral teardown waits for every profile-erasure callback
 * before attempting deletion and reporting completion.
 */
@RunWith(RobolectricTestRunner::class)
class ExactWebViewProfileSweepTest {
    private val partition = exactPartitionProfileName("app.one", "account")
    private val earlier = "${EPHEMERAL_PROFILE_PREFIX}00000000-0000-0000-0000-000000000001"
    private val loaded = "${EPHEMERAL_PROFILE_PREFIX}00000000-0000-0000-0000-000000000002"

    @Test
    fun theSweepDeletesReleasedEphemeralProfilesAndSkipsOnesInUse() {
        val attempted = mutableListOf<String>()
        val deleted = deleteEphemeralProfiles(listOf("Default", partition, earlier, loaded)) { name ->
            attempted += name
            if (name == loaded) throw IllegalStateException("Cannot delete in-use profile $name")
        }
        assertEquals("a profile in use was reported deleted, or a released one was not", listOf(earlier), deleted)
        assertEquals("the sweep tried a profile that is not ephemeral", listOf(earlier, loaded), attempted)
    }

    @Test
    fun aSharedHostSweepTokenRunsOrphanCleanupOnlyOnceAcrossSessions() {
        val app = RuntimeEnvironment.getApplication()
        val host = ExactWebViewHost()
        val firstSession = host.newSession(app, "app.one", 1L, 1L)
        val secondSession = host.newSession(app, "app.one", 2L, 1L)
        var deleteCalls = 0
        val first = firstSession.runOrphanSweep({ listOf(earlier, loaded) }) { name ->
            deleteCalls += 1
            if (name == loaded) throw IllegalStateException("Cannot delete in-use profile $name")
        }
        val second = secondSession.runOrphanSweep({ listOf(earlier, loaded) }) {
            deleteCalls += 1
        }
        assertEquals(listOf(earlier), first)
        assertEquals(emptyList<String>(), second)
        assertEquals("second session must not retry loaded ephemeral profiles", 2, deleteCalls)
    }

    @Test
    fun browsingDataClearWaitsForBothCookieAndProfileErasureCallbacks() {
        // Order 1: cookies complete first, storage withheld until later.
        val events = mutableListOf<String>()
        var cookieFinish: (() -> Unit)? = null
        var storageFinish: (() -> Unit)? = null
        var doneCount = 0
        clearBrowsingData(
            deleteCookies = { cb ->
                events += "cookies-started"
                cookieFinish = cb
            },
            flushCookies = { events += "cookies-flushed" },
            deleteBrowsingData = { cb ->
                events += "storage-started"
                storageFinish = cb
            },
            onDone = { doneCount += 1 },
        )
        assertEquals("completion fired before either clear finished", 0, doneCount)
        cookieFinish!!.invoke()
        assertEquals(listOf("cookies-started", "storage-started", "cookies-flushed"), events)
        assertEquals("completion fired while profile browsing-data erasure was still pending", 0, doneCount)
        storageFinish!!.invoke()
        assertEquals("completion callback must fire once after both clears finish", 1, doneCount)

        // Order 2: storage completes first, cookies withheld until later.
        var cookieFinish2: (() -> Unit)? = null
        var storageFinish2: (() -> Unit)? = null
        var doneCount2 = 0
        clearBrowsingData(
            deleteCookies = { cb -> cookieFinish2 = cb },
            flushCookies = {},
            deleteBrowsingData = { cb -> storageFinish2 = cb },
            onDone = { doneCount2 += 1 },
        )
        storageFinish2!!.invoke()
        assertEquals("completion fired while cookie erasure was still pending", 0, doneCount2)
        cookieFinish2!!.invoke()
        assertEquals("completion callback must fire once after both clears finish", 1, doneCount2)
    }

    @Test
    fun ephemeralTeardownWaitsForEveryProfileClearBeforeDeletingAndCompleting() {
        val pending = linkedMapOf<String, () -> Unit>()
        val deleted = mutableListOf<String>()
        var doneCount = 0
        finishEphemeralTeardown(
            ephemeral = listOf(earlier, loaded),
            clearOne = { name, cb -> pending[name] = cb },
            deleteOne = { name -> deleted += name },
            onDone = { doneCount += 1 },
        )
        assertEquals("deletion ran before profiles finished clearing", emptyList<String>(), deleted)
        assertEquals("teardown reported done before profiles finished clearing", 0, doneCount)

        pending[earlier]!!.invoke()
        assertEquals("deletion ran while second profile was still clearing", emptyList<String>(), deleted)
        assertEquals("teardown reported done while second profile was still clearing", 0, doneCount)

        pending[loaded]!!.invoke()
        assertEquals("both profiles should be offered for deletion after clearing finishes", listOf(earlier, loaded), deleted)
        assertEquals("teardown must report done once after all profiles clear", 1, doneCount)
    }

    @Test
    fun aSecondDestroyWhileTeardownIsInProgressWaitsForTheSameCompletion() {
        val app = RuntimeEnvironment.getApplication()
        val session = ExactWebViewHost().newSession(app, "app.one", 7L, 1L)
        var pendingComplete: (() -> Unit)? = null
        var workStarts = 0
        var firstDone = 0
        var secondDone = 0
        var thirdDone = 0

        session.finishTeardownOnMain(onDone = { firstDone += 1 }) { complete ->
            workStarts += 1
            pendingComplete = complete
        }
        session.finishTeardownOnMain(onDone = { secondDone += 1 }) { _ ->
            workStarts += 1
        }
        assertEquals("teardown work must start once", 1, workStarts)
        assertEquals("first destroy reported completion before erasure finished", 0, firstDone)
        assertEquals("second destroy reported completion while first teardown was in progress", 0, secondDone)

        pendingComplete!!.invoke()
        assertEquals("first destroy waiter did not fire", 1, firstDone)
        assertEquals("second destroy waiter did not fire", 1, secondDone)

        session.finishTeardownOnMain(onDone = { thirdDone += 1 }) { _ ->
            workStarts += 1
        }
        assertEquals("already-finished teardown must not restart work", 1, workStarts)
        assertEquals("destroy after completed teardown must complete immediately", 1, thirdDone)
    }

    @Test
    fun aPartitionInUseIsRefusedByNameAndAReleasedOneIsDeleted() {
        var deletes = 0
        deleteReleasedPartition("account") { deletes++ }
        assertEquals("a released partition was not deleted once", 1, deletes)

        val refused = assertThrows(IllegalStateException::class.java) {
            deleteReleasedPartition("account") { throw IllegalStateException("Cannot delete in-use profile $partition") }
        }
        val message = refused.message.orEmpty()
        assertTrue(
            "an in-use partition was not refused by name with nothing deleted: $message",
            message.contains("partition account is loaded in this process") && message.contains("nothing was deleted"),
        )
    }
}

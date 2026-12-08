package exact.modules.exact_notifications

import android.app.Activity
import android.app.AlarmManager
import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.SharedPreferences
import androidx.core.app.OnNewIntentProvider
import androidx.core.util.Consumer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.ShadowNotificationManager
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * The notification service as the system runs it: a cancel is applied later, so the active
 * notifications still show a post just cancelled until [flush], and while [postsLag] a post
 * is applied later too, in order with the cancels.
 */
@Implements(NotificationManager::class)
class LaggingNotificationManager : ShadowNotificationManager() {
    /** Tag, id and the post, or no post for a cancel. */
    private val queued = ArrayList<Triple<String?, Int, Notification?>>()

    @Volatile
    var postsLag = false

    @Implementation
    override fun notify(tag: String?, id: Int, notification: Notification) {
        if (!postsLag) return super.notify(tag, id, notification)
        synchronized(queued) { queued.add(Triple(tag, id, notification)) }
    }

    @Implementation
    override fun cancel(tag: String?, id: Int) {
        synchronized(queued) { queued.add(Triple(tag, id, null)) }
    }

    fun flush() {
        val due = synchronized(queued) { queued.toList().also { queued.clear() } }
        for ((tag, id, post) in due) if (post == null) super.cancel(tag, id) else super.notify(tag, id, post)
    }
}

/**
 * Each post keeps its own tap and alarm, even when two tags hash alike, and a session's posts
 * sit in one group under a summary the app owns, which never alerts.
 */
@RunWith(RobolectricTestRunner::class)
class ExactNotificationsGroupTest {
    private val app = RuntimeEnvironment.getApplication()
    private val manager = app.getSystemService(NotificationManager::class.java)
    private val alarms = shadowOf(app.getSystemService(AlarmManager::class.java))

    private fun session(generation: Long = 1L, context: Context = app) =
        ExactNotificationsSession(context, 7L, generation, setOf("https"), setOf("example.com"), Activity::class.java)

    /**
     * Holds [paused] where it records its post, after the child is posted and before its
     * summary, until [release] opens.
     */
    private class PausingContext(base: Context) : ContextWrapper(base) {
        @Volatile
        var paused: Thread? = null
        val reached = CountDownLatch(1)
        val release = CountDownLatch(1)

        override fun getSharedPreferences(name: String?, mode: Int): SharedPreferences? {
            if (name == "exact.modules.exact_notifications.posted" && Thread.currentThread() === paused) {
                reached.countDown()
                release.await(10, TimeUnit.SECONDS)
            }
            return super.getSharedPreferences(name, mode)
        }
    }

    private fun isSummary(n: Notification) = n.flags and Notification.FLAG_GROUP_SUMMARY != 0
    private fun children() = shadowOf(manager).allNotifications.filterNot(::isSummary)
    private fun summaries() = shadowOf(manager).allNotifications.filter(::isSummary)
    private fun title(n: Notification) = n.extras.getCharSequence(Notification.EXTRA_TITLE).toString()
    private fun tap(n: Notification): Intent = shadowOf(n.contentIntent).savedIntent

    private fun child(id: String) = children().single { title(it) == id }

    /** The user dismisses the post [id]: the system removes it, then sends its delete intent. */
    private fun dismiss(id: String) {
        val post = child(id)
        val tag = "exact.7.1.$id"
        manager.cancel(tag, tag.hashCode())
        ExactNotificationDeliveryReceiver().onReceive(app, shadowOf(post.deleteIntent).savedIntent)
    }

    /** Every post's tap opens its own reminder. */
    private fun assertOwnTaps(what: String) {
        for (n in children()) {
            assertEquals("a colliding tag's post opened another post ($what)", title(n), tap(n).getStringExtra("exact.notificationId"))
        }
    }

    @Test
    fun postsWhoseTagsHashAlikeKeepTheirOwnTapsAndAlarms() {
        val now = session(1L)
        assertEquals("the tags must collide", now.scopedId("Aa").hashCode(), now.scopedId("BB").hashCode())
        now.scheduleLocal(ExactLocalReminder(id = "Aa", title = "Aa"))
        now.scheduleLocal(ExactLocalReminder(id = "BB", title = "BB"))
        assertEquals(2, children().size)
        assertOwnTaps("posted now")
        now.destroy()

        val timed = session(2L)
        timed.scheduleLocal(ExactLocalReminder(id = "Aa", title = "Aa", delayMs = 60_000L))
        timed.scheduleLocal(ExactLocalReminder(id = "BB", title = "BB", delayMs = 60_000L))
        val fired = alarms.scheduledAlarms.map { shadowOf(it.operation).savedIntent }
        assertEquals(
            "a colliding tag's alarm carried another reminder",
            listOf("Aa", "BB"),
            fired.map { it.getStringExtra("exact.id").orEmpty() }.sorted(),
        )
        fired.forEach { ExactNotificationDeliveryReceiver().onReceive(app, it) }
        assertEquals(2, children().size)
        assertOwnTaps("posted by their alarms")

        timed.scheduleLocal(ExactLocalReminder(id = "Aa", title = "Aa", delayMs = 60_000L))
        timed.cancelLocal("Aa")
        assertEquals(
            "cancelling one reminder cancelled a colliding one's alarm",
            listOf("BB"),
            alarms.scheduledAlarms.map { shadowOf(it.operation).savedIntent.getStringExtra("exact.id") },
        )
        timed.destroy()
    }

    @Test
    fun fourPostsKeepTheirTapsUnderOneSummaryThatNeverAlerts() {
        val session = session()
        val group = "exact.7.1"
        for (i in 0 until 4) {
            session.scheduleLocal(ExactLocalReminder(id = "r$i", title = "r$i", tapUrl = "https://example.com/r$i"))
        }
        val posts = children()
        assertEquals(4, posts.size)
        for (n in posts) {
            assertEquals("a post outside its session's group", group, n.group)
            assertEquals("a post does not alert", Notification.GROUP_ALERT_ALL, n.groupAlertBehavior)
            assertEquals("a post opened another post's page", "https://example.com/${title(n)}", tap(n).dataString)
        }
        assertOwnTaps("four in a group")

        fun assertOneSilentSummary(what: String) {
            val summary = summaries()
            assertEquals("not one summary ($what)", 1, summary.size)
            assertEquals("a summary outside the session's group ($what)", group, summary[0].group)
            assertEquals("the summary alerts ($what)", Notification.GROUP_ALERT_CHILDREN, summary[0].groupAlertBehavior)
        }
        assertOneSilentSummary("four posts")
        // An update re-posts its child and the summary, which stays silent.
        session.scheduleLocal(ExactLocalReminder(id = "r0", title = "r0", body = "updated", tapUrl = "https://example.com/r0"))
        assertEquals(4, children().size)
        assertOneSilentSummary("an update")
        // A post its alarm makes joins the same group under the same summary.
        session.scheduleLocal(ExactLocalReminder(id = "late", title = "late", delayMs = 60_000L))
        ExactNotificationDeliveryReceiver().onReceive(app, shadowOf(alarms.scheduledAlarms.single().operation).savedIntent)
        assertEquals(5, children().size)
        assertTrue("a timed post outside its session's group", children().all { it.group == group })
        assertOneSilentSummary("a timed post")

        for (id in listOf("r0", "r1", "r2", "r3")) session.cancelLocal(id)
        assertOneSilentSummary("one post left")
        session.cancelLocal("late")
        assertEquals("the summary outlived its last post", 0, summaries().size)

        session.scheduleLocal(ExactLocalReminder(id = "r0", title = "r0"))
        session.destroy()
        assertEquals("destroy() left the summary", 0, shadowOf(manager).allNotifications.size)
    }

    @Test
    fun aCancelDuringAnImmediatePostWaitsForItAndLeavesNoSummary() {
        val context = PausingContext(app)
        val session = session(context = context)
        val posting = Thread({ session.scheduleLocal(ExactLocalReminder(id = "r", title = "r")) }, "post")
        context.paused = posting
        posting.start()
        assertTrue("the post never reached its record", context.reached.await(10, TimeUnit.SECONDS))

        val cancelled = CountDownLatch(1)
        val cancelling = Thread {
            session.cancelLocal("r")
            cancelled.countDown()
        }
        cancelling.start()
        val returnedMidPost = cancelled.await(500, TimeUnit.MILLISECONDS)
        context.release.countDown()
        posting.join(10_000)
        cancelling.join(10_000)

        assertFalse("cancelLocal returned while a post was half made", returnedMidPost)
        assertEquals("a cancel during a post left its post", 0, children().size)
        assertEquals("a cancel during a post left its summary", 0, summaries().size)
        session.destroy()
    }

    @Test
    @Config(shadows = [LaggingNotificationManager::class])
    fun theSummaryGoesWithTheLastPostWhileTheSystemStillShowsCancelledOnes() {
        val lagging = Shadow.extract<LaggingNotificationManager>(manager)
        val solo = session(1L)
        solo.scheduleLocal(ExactLocalReminder(id = "only", title = "only"))
        solo.cancelLocal("only")
        assertEquals("the system applied a cancel at once", 1, children().size)
        lagging.flush()
        assertEquals("the summary outlived its session's last post", 0, summaries().size)
        solo.destroy()
        lagging.flush()

        val session = session(2L)
        for (id in listOf("r0", "r1", "r2")) session.scheduleLocal(ExactLocalReminder(id = id, title = id))
        session.cancelLocal("r0")
        session.cancelLocal("r1")
        lagging.flush()
        assertEquals(1, children().size)
        assertEquals("the summary went while a post remained", 1, summaries().size)
        session.scheduleLocal(ExactLocalReminder(id = "r3", title = "r3"))
        session.cancelLocal("r2")
        session.cancelLocal("r3")
        assertEquals("the system applied a cancel at once", 2, children().size)
        lagging.flush()
        assertEquals(0, children().size)
        assertEquals("the summary outlived its session's last post (consecutive cancels)", 0, summaries().size)
        session.destroy()
    }

    @Test
    fun aPostTheUserDismissesIsForgottenAndTheSummaryGoesWithTheLast() {
        val session = session()
        session.scheduleLocal(ExactLocalReminder(id = "a", title = "a"))
        val firstDelete = child("a").deleteIntent
        session.scheduleLocal(ExactLocalReminder(id = "b", title = "b"))
        dismiss("a")
        assertEquals("the summary went while a post remained", 1, summaries().size)
        // A dismissal PendingIntent retained from the first post keeps its own post number after
        // the tag is posted again, so delivering it late leaves the new post recorded.
        session.scheduleLocal(ExactLocalReminder(id = "a", title = "a"))
        ExactNotificationDeliveryReceiver().onReceive(app, shadowOf(firstDelete).savedIntent)
        dismiss("b")
        assertEquals("the summary went while a post made again remained", 1, summaries().size)
        dismiss("a")
        assertEquals("the summary outlived its session's last dismissed post", 0, summaries().size)
        session.destroy()
    }

    @Test
    fun aPostATapRemovedIsForgottenWhenAnotherIsCancelled() {
        val session = session()
        session.scheduleLocal(ExactLocalReminder(id = "a", title = "a"))
        session.scheduleLocal(ExactLocalReminder(id = "b", title = "b"))
        // A tap auto-cancels its post: the system removes it and sends no delete intent.
        manager.cancel("exact.7.1.a", "exact.7.1.a".hashCode())
        session.cancelLocal("b")
        assertEquals("the summary outlived its session's last post after a tap removed another", 0, summaries().size)
        session.destroy()
    }

    class ReusedTapActivity : Activity(), OnNewIntentProvider {
        private val listeners = mutableListOf<Consumer<Intent>>()
        override fun addOnNewIntentListener(listener: Consumer<Intent>) {
            listeners.add(listener)
        }
        override fun removeOnNewIntentListener(listener: Consumer<Intent>) {
            listeners.remove(listener)
        }
        override fun onNewIntent(intent: Intent) {
            super.onNewIntent(intent)
            for (listener in listeners.toList()) listener.accept(intent)
        }
    }

    @Test
    fun tappingTheLastPostRetiresItsRecordAndSummaryAndCounterIsSessionScoped() {
        // Start and resume the tap activity BEFORE the session starts, without calling setIntent().
        val reused = Robolectric.buildActivity(ReusedTapActivity::class.java, Intent()).create().start().resume()
        val session = ExactNotificationsSession(
            app,
            7L,
            1L,
            setOf("https"),
            setOf("example.com"),
            ReusedTapActivity::class.java,
        )
        val posted = app.getSharedPreferences("exact.modules.exact_notifications.posted", Context.MODE_PRIVATE)
        // Repeated post + auto-cancel tap stays bounded even without cancelLocal.
        for (i in 0 until 4) {
            val id = "tap$i"
            session.scheduleLocal(ExactLocalReminder(id = id, title = id))
            manager.cancel("exact.7.1.$id", "exact.7.1.$id".hashCode())
        }
        // A retained first tap PendingIntent keeps its own post number across reposting, so
        // delivering it after a repost leaves the new post and summary intact.
        session.scheduleLocal(ExactLocalReminder(id = "last", title = "last"))
        val firstTap = child("last").contentIntent
        manager.cancel("exact.7.1.last", "exact.7.1.last".hashCode())
        session.scheduleLocal(ExactLocalReminder(id = "last", title = "last"))
        val remainingBeforeTap = posted.all.keys.filter { it.startsWith("exact.7.1.") }
        assertEquals(
            "tapped posts leaked in posted prefs across subsequent posts",
            listOf("exact.7.1.last"),
            remainingBeforeTap,
        )
        // Pause the already-running activity before delivering incoming taps, as Android does.
        reused.pause()
        reused.newIntent(shadowOf(firstTap).savedIntent)
        assertEquals("a stale retained tap retired a reposted child's summary", 1, summaries().size)
        assertEquals(
            "a stale retained tap removed the reposted child's record",
            listOf("exact.7.1.last"),
            posted.all.keys.filter { it.startsWith("exact.7.1.") },
        )
        // Tapping the last child delivers the tap intent through onNewIntent on the reused
        // activity (even while NotificationManager still reports the child active and without
        // setIntent() or cancelLocal()), retiring both its record and the summary.
        val lastTapIntent = tap(child("last"))
        reused.newIntent(lastTapIntent).resume()
        assertEquals("the summary outlived its last post", 0, summaries().size)
        assertEquals(
            "the tapped last post remained recorded",
            emptyList<String>(),
            posted.all.keys.filter { it.startsWith("exact.7.1.") },
        )
        reused.destroy()
        session.destroy()
        assertEquals(
            "session teardown left keys in posted prefs",
            emptyList<String>(),
            posted.all.keys.filter { it.startsWith("exact.7.1") },
        )
    }

    @Test
    @Config(shadows = [LaggingNotificationManager::class])
    fun theSummaryStaysWithAPostTheSystemHasNotYetShown() {
        val lagging = Shadow.extract<LaggingNotificationManager>(manager)
        val session = session()
        session.scheduleLocal(ExactLocalReminder(id = "r0", title = "r0"))
        lagging.postsLag = true
        session.scheduleLocal(ExactLocalReminder(id = "r1", title = "r1"))
        session.cancelLocal("r0")
        assertEquals("the system applied a post at once", listOf("r0"), children().map(::title))
        lagging.flush()
        lagging.postsLag = false
        assertEquals(listOf("r1"), children().map(::title))
        assertEquals("the summary went while a post the system had not yet shown remained", 1, summaries().size)
        session.destroy()
        lagging.flush()
    }
}

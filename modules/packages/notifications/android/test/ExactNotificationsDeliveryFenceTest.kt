package exact.modules.exact_notifications

import android.app.Activity
import android.app.AlarmManager
import android.app.NotificationManager
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * A delayed reminder whose alarm fires while its session is torn down: once `destroy()` or
 * `cancelLocal` returns, no post of that reminder remains or follows.
 */
@RunWith(RobolectricTestRunner::class)
class ExactNotificationsDeliveryFenceTest {
    /**
     * Pauses [paused]'s second notification-service lookup, the one the receiver makes to post
     * (the first creates the default channel), until [release] opens.
     */
    private class PausingContext(base: Context) : ContextWrapper(base) {
        @Volatile
        var paused: Thread? = null
        private var lookups = 0
        val reached = CountDownLatch(1)
        val release = CountDownLatch(1)

        override fun getSystemService(name: String): Any? {
            if (name == Context.NOTIFICATION_SERVICE && Thread.currentThread() === paused) {
                lookups += 1
                if (lookups == 2) {
                    reached.countDown()
                    release.await(10, TimeUnit.SECONDS)
                }
            }
            return super.getSystemService(name)
        }
    }

    private val app = RuntimeEnvironment.getApplication()

    private fun session(context: Context) =
        ExactNotificationsSession(context, 7L, 1L, setOf("https"), setOf("example.com"), Activity::class.java)

    private fun alarmIntent(): Intent {
        val alarms = shadowOf(app.getSystemService(AlarmManager::class.java)).scheduledAlarms
        return shadowOf(alarms.single().operation).savedIntent
    }

    private fun posted() = shadowOf(app.getSystemService(NotificationManager::class.java)).allNotifications.size

    @Test
    fun destroyReturnsOnlyAfterAPostThatPassedItsCheckIsSwept() {
        val context = PausingContext(app)
        val session = session(context)
        session.scheduleLocal(ExactLocalReminder(id = "r1", title = "Reminder", delayMs = 60_000L))
        val intent = alarmIntent()

        val receiving = Thread({ ExactNotificationDeliveryReceiver().onReceive(context, intent) }, "receiver")
        context.paused = receiving
        receiving.start()
        assertTrue("the receiver never reached its post", context.reached.await(10, TimeUnit.SECONDS))

        val destroyed = CountDownLatch(1)
        val destroying = Thread {
            session.destroy()
            destroyed.countDown()
        }
        destroying.start()
        val returnedBeforePost = destroyed.await(500, TimeUnit.MILLISECONDS)
        context.release.countDown()
        receiving.join(10_000)
        destroying.join(10_000)

        assertFalse("destroy() returned while a checked post was still to come", returnedBeforePost)
        assertEquals("a post survived destroy()", 0, posted())
        // The same alarm firing again after teardown posts nothing.
        ExactNotificationDeliveryReceiver().onReceive(app, intent)
        assertEquals("an alarm posted after destroy() returned", 0, posted())
    }

    @Test
    fun anAlarmFiringAfterCancelOrDestroyPostsNothing() {
        val first = session(app)
        first.scheduleLocal(ExactLocalReminder(id = "cancelled", title = "Reminder", delayMs = 60_000L))
        val cancelled = alarmIntent()
        first.cancelLocal("cancelled")
        ExactNotificationDeliveryReceiver().onReceive(app, cancelled)
        assertEquals("a cancelled reminder posted", 0, posted())

        first.scheduleLocal(ExactLocalReminder(id = "live", title = "Reminder", delayMs = 60_000L))
        val live = alarmIntent()
        ExactNotificationDeliveryReceiver().onReceive(app, live)
        assertEquals("a live reminder did not post", 1, posted())
        first.destroy()
        assertEquals("destroy() left a posted reminder", 0, posted())
        ExactNotificationDeliveryReceiver().onReceive(app, live)
        assertEquals("a reminder posted after destroy()", 0, posted())
    }
}

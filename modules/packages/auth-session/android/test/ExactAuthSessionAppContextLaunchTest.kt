// JVM unit test for the Android `@exact/auth-session` adapter: the default launcher opens its
// Custom Tab from the application context, which Android allows only for an intent that starts
// a new task. Runs under Robolectric for `Context` and `Uri`.
package exact.modules.exact_auth_session

import android.app.Activity
import android.content.ContextWrapper
import android.content.Intent
import android.net.Uri
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf

@RunWith(RobolectricTestRunner::class)
class ExactAuthSessionAppContextLaunchTest {
    @Test
    fun theDefaultLauncherStartsANewTaskFromTheApplicationContext() {
        val app = RuntimeEnvironment.getApplication()
        val uri = Uri.parse("https://idp.exact.example/auth")
        launchCustomTab(app, uri, false)
        val started = shadowOf(app).nextStartedActivity
        assertNotNull("the launcher started no activity", started)
        assertEquals(uri, started.data)
        assertEquals(
            "an application-context launch must carry FLAG_ACTIVITY_NEW_TASK",
            Intent.FLAG_ACTIVITY_NEW_TASK,
            started.flags and Intent.FLAG_ACTIVITY_NEW_TASK,
        )
        assertEquals(Intent.FLAG_ACTIVITY_NO_HISTORY, started.flags and Intent.FLAG_ACTIVITY_NO_HISTORY)

        val activity = Robolectric.buildActivity(Activity::class.java).create().get()
        val wrapped = ContextWrapper(ContextWrapper(activity))
        launchCustomTab(wrapped, uri, false)
        val wrappedStarted = shadowOf(activity).nextStartedActivity
        assertNotNull("a wrapped Activity launch started no activity", wrappedStarted)
        assertEquals(
            "an Activity-backed ContextWrapper must not add FLAG_ACTIVITY_NEW_TASK",
            0,
            wrappedStarted.flags and Intent.FLAG_ACTIVITY_NEW_TASK,
        )
    }
}

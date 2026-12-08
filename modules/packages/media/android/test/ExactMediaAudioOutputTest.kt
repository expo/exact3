package exact.modules.exact_media

import exact.runtime.CallContext
import exact.runtime.CallOrigin
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import java.io.File

/**
 * `MediaRecorder`'s `MPEG_4` output carries one `moov` box written at stop, with no `moof`
 * fragments (read from recordings on Android 14 and 16), so the recording says so.
 */
@RunWith(RobolectricTestRunner::class)
class ExactMediaAudioOutputTest {
    private val context = CallContext(1, 1, 1, 1, CallOrigin.USER_GESTURE, true, true)

    @Test
    fun aRecordingDoesNotClaimFragmentedFraming() = runBlocking {
        val app = RuntimeEnvironment.getApplication()
        val dir = File(app.cacheDir, "media-output-test").apply { mkdirs() }
        val session = ExactMediaSession(app, dir)
        session.startAudioRecording(context, ExactMedia_StartAudioRecordingArgs)
        val output = session.stopAudioRecording(context, ExactMedia_StopAudioRecordingArgs)
        assertFalse("an MPEG_4 recording claimed fragmented MP4 framing", output.fragmentedMp4)
        assertTrue("the recording reported a negative duration", output.durationMs >= 0)
        session.destroy(0)
    }
}

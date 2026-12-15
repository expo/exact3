package exact.android.orientation

import android.app.Activity
import android.content.pm.ActivityInfo
import android.content.res.Configuration
import android.os.Build
import android.os.Bundle

/** Resolve the manifest's natural orientation from the display mode, even in a rotated window. */
open class ScreenActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        followDisplay()
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        followDisplay()
    }

    @Suppress("DEPRECATION")
    private fun followDisplay() {
        val screen = if (Build.VERSION.SDK_INT >= 30) display else windowManager.defaultDisplay
        val mode = screen?.mode ?: return
        val orientation = if (mode.physicalWidth > mode.physicalHeight) {
            ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
        } else {
            ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
        }
        if (requestedOrientation != orientation) requestedOrientation = orientation
    }
}

package exact.android

import android.app.Activity
import android.util.Log
import android.view.KeyEvent
import android.widget.FrameLayout
import dev.exact.shell.ExactWorldSurface

/**
 * Opt-in world host compiled only when an app declares embedded worlds (LLP 1221.000 D4.3).
 * Mounts ExactWorldSurface (libexact_surface.so) behind ExactCanvasView (libexact_android.so).
 */
internal class ExactWorldHost {
    private var surface: ExactWorldSurface? = null
    @Volatile private var latestJson: String? = null

    fun attach(
        activity: Activity,
        rootLayout: FrameLayout,
        canvasView: ExactCanvasView,
        onRecord: (String, String) -> Unit,
    ) {
        val game = try {
            activity.assets.open("world.name").bufferedReader().use { it.readText().trim() }
        } catch (_: Throwable) {
            return
        }
        if (game.isEmpty()) return
        canvasView.passThroughUnclaimedTouches = true
        val host = ExactWorldSurface(
            activity,
            game,
            object : ExactWorldSurface.Listener {
                override fun onReady() {
                    Log.i("ExactWorldHost", "world ready: $game")
                }

                override fun onFailure(message: String) {
                    Log.e("ExactWorldHost", "world failure ($game): $message")
                }

                override fun onRecord(json: String) {
                    latestJson = json
                    onRecord("world", json)
                }
            },
        )
        host.attachTo(rootLayout)
        surface = host
    }

    fun latestRecord(): String? = latestJson

    fun postMessage(target: String, text: String) {
        if (target == "world") {
            surface?.postMessage(text)
        }
    }

    fun onStart() {
        surface?.onStart()
    }

    fun onStop() {
        surface?.onStop()
    }

    fun onPause() {
        surface?.onPause()
    }

    fun onResume() {
        surface?.onResume()
    }

    fun onDestroy() {
        surface?.onDestroy()
        surface = null
    }

    fun onWindowFocusChanged(hasFocus: Boolean) {
        surface?.onWindowFocusChanged(hasFocus)
    }

    fun onTrimMemory(level: Int) {
        surface?.onTrimMemory(level)
    }

    fun dispatchKeyEvent(event: KeyEvent): Boolean {
        return surface?.dispatchKeyEvent(event) ?: false
    }
}

package exact.android

import android.app.Activity
import android.util.Log
import android.view.KeyEvent
import android.view.MotionEvent
import android.widget.FrameLayout
import dev.exact.shell.ExactWorldSurface

/**
 * Opt-in world host compiled only when an app declares embedded worlds
 * (LLP 1221.000 D4.3, LLP 1225.004 D1/D4). Mounts ExactWorldSurface
 * (libexact_surface.so) behind ExactCanvasView (libexact_android.so).
 */
internal class ExactWorldHost {
    companion object {
        const val POST_ACCEPTED: Int = ExactWorldSurface.POST_ACCEPTED
        const val POST_FULL: Int = ExactWorldSurface.POST_FULL
        const val POST_OVERSIZED: Int = ExactWorldSurface.POST_OVERSIZED
        const val POST_CLOSED: Int = ExactWorldSurface.POST_CLOSED

        internal const val STATE_UNATTACHED = 0
        internal const val STATE_ATTACHED = 1
        internal const val STATE_CLOSED = 2

        /**
         * Map lifecycle state + optional surface post result into the wire outcome:
         * - While unattached (before `attach()` finishes), return `POST_FULL` so callers
         *   queue initial messages in `pendingWorldPosts` until `attach()` / `onReady()` wakes them.
         * - Once permanently closed (no world asset, attach failure, or `onDestroy()`), return
         *   `POST_CLOSED`.
         */
        internal fun resolvePostStatus(
            target: String,
            state: Int,
            surfacePost: (() -> Int)?,
        ): Int {
            if (target != "world") return POST_ACCEPTED
            return when (state) {
                STATE_ATTACHED -> surfacePost?.invoke() ?: POST_CLOSED
                STATE_UNATTACHED -> POST_FULL
                else -> POST_CLOSED
            }
        }
    }

    private val stateLock = Any()
    @Volatile private var state: Int = STATE_UNATTACHED
    @Volatile private var surface: ExactWorldSurface? = null
    @Volatile private var latestJson: String? = null

    fun attach(
        activity: Activity,
        rootLayout: FrameLayout,
        canvasView: ExactCanvasView,
        onRecord: (String, String) -> Unit,
        onWake: () -> Unit = {},
    ) {
        val game = try {
            activity.assets.open("world.name").bufferedReader().use { it.readText().trim() }
        } catch (_: Throwable) {
            markClosedAndWake(onWake)
            return
        }
        if (game.isEmpty()) {
            markClosedAndWake(onWake)
            return
        }
        canvasView.passThroughUnclaimedTouches = true
        val host = ExactWorldSurface(
            activity,
            game,
            object : ExactWorldSurface.Listener {
                override fun onReady() {
                    Log.i("ExactWorldHost", "world ready: $game")
                    onWake()
                }

                override fun onFailure(message: String) {
                    Log.e("ExactWorldHost", "world failure ($game): $message")
                    onWake()
                }

                override fun onRecord(json: String) {
                    latestJson = json
                    onRecord("world", json)
                }
            },
        )
        val destroyedDuringAttach = synchronized(stateLock) {
            if (state == STATE_CLOSED) {
                true
            } else {
                surface = host
                state = STATE_ATTACHED
                false
            }
        }
        if (destroyedDuringAttach) {
            host.onDestroy()
            return
        }
        val surfaceView = host.attachTo(rootLayout)
        // Keep the background world surface strictly below negative-Z video/native-view underlays
        // so touches declined by ExactCanvasView reach interactive underlays first.
        if (EXACT_NATIVE_VIEWS_ENABLED) {
            surfaceView.z = -1_000_000f
        }
        // Wake the owner thread so any boot messages queued while unattached flush immediately.
        onWake()
    }

    private fun markClosedAndWake(onWake: () -> Unit) {
        synchronized(stateLock) {
            state = STATE_CLOSED
            surface = null
        }
        onWake()
    }

    fun latestRecord(): String? = latestJson

    fun postMessage(target: String, text: String): Int {
        if (target != "world") return POST_ACCEPTED
        val currentState: Int
        val currentSurface: ExactWorldSurface?
        synchronized(stateLock) {
            currentState = state
            currentSurface = surface
        }
        return resolvePostStatus(target, currentState, currentSurface?.let { s -> { s.postMessage(text) } })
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
        val old = synchronized(stateLock) {
            state = STATE_CLOSED
            val prev = surface
            surface = null
            prev
        }
        old?.onDestroy()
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

    fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
        return surface?.dispatchGenericMotionEvent(event) ?: false
    }
}

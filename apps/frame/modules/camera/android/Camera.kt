package exact.local.camera

import android.Manifest.permission.CAMERA
import android.app.Activity
import android.app.Application
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import exact.android.ExactModule
import exact.android.ExactModuleContext
import exact.android.ExactNativeEvents
import exact.android.ExactNativeFactory
import exact.android.ExactNativeInstance

suspend fun enable(context: ExactModuleContext): String =
    if (context.requestPermission(CAMERA)) "live" else "denied"

fun exactModule(context: ExactModuleContext): ExactModule = object : ExactModule(context) {
    override val views = mapOf(
        "camera-preview" to ExactNativeFactory { owner, props, events ->
            Finder(owner.androidContext as Activity, events).apply { setProps(props) }
        },
    )
}

private class Finder(private val activity: Activity, events: ExactNativeEvents) :
    ExactNativeInstance(events), Application.ActivityLifecycleCallbacks {
    override val view = Viewfinder(activity)
    private var feed = ""
    private var phase = ""
    private var paused = false
    private var camera: Capture? = null
    private var seconds = 0
    private val tick = Runnable { shutterStep() }

    init {
        if (Build.VERSION.SDK_INT >= 33) activity.setRecentsScreenshotEnabled(false)
        activity.registerActivityLifecycleCallbacks(this)
        view.onTap = { x, y ->
            when (phase) {
                "live" -> {
                    camera?.focus(x, y)
                    view.mark(x, y, transient = true)
                }
                "review" -> pick(x, y)
            }
        }
        view.onVisible = { visible -> if (visible) resume() else stop() }
    }

    override fun setProps(props: Map<String, String>) {
        view.grid = props.getValue("grid").toBooleanStrict()
        val next = props.getValue("feed")
        if (feed != next) {
            feed = next
            view.post { if (feed == next) resume() }
        }
    }

    private fun show(state: String) {
        if (phase == state) return
        phase = state
        view.phase = state
        events.event("phase", state)
    }

    private fun resume() {
        if (paused || !view.isShown || feed.isEmpty()) return
        if (phase == "review") {
            view.obscured = false
            return
        }
        val authorized = activity.checkSelfPermission(CAMERA) == PackageManager.PERMISSION_GRANTED
        if (camera != null && feed != "sample" && authorized) return
        stop()
        view.obscured = false
        when {
            feed == "sample" -> show("sample")
            authorized -> {
                show("busy")
                view.hasCamera = true
                val current = Capture(view.preview)
                camera = current
                current.start { ok ->
                    if (camera !== current) return@start
                    if (!ok) stop()
                    view.obscured = false
                    show(if (ok) "live" else "error")
                }
            }
            feed == "denied" || activity.shouldShowRequestPermissionRationale(CAMERA) -> show("denied")
            else -> show("ask")
        }
    }

    private fun stop() {
        view.removeCallbacks(tick)
        view.clearMarker()
        view.obscured = true
        val previous = camera
        camera = null
        previous?.close()
        view.hasCamera = false
    }

    override fun command(name: String, arguments: Map<String, Any?>) {
        if (paused || !view.isShown) return
        when (name) {
            "settings" -> activity.startActivity(
                Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:" + activity.packageName)),
            )
            "retake" -> if (phase == "review" || phase == "error") {
                view.discard()
                phase = ""
                resume()
            }
            "shutter" -> if (phase == "live" || phase == "sample") {
                seconds = if (arguments.getValue("delay") == true) 3 else 0
                show("busy")
                shutterStep()
            }
            else -> super.command(name, arguments)
        }
    }

    private fun shutterStep() {
        if (paused || phase != "busy" || !view.isShown) return
        view.count = seconds
        if (seconds > 0) {
            seconds--
            view.postDelayed(tick, 1000)
            return
        }
        val ok = view.freeze(camera != null)
        stop()
        view.obscured = false
        show(if (ok) "review" else "error")
        if (ok) pick(view.width / 2f, view.height / 2f)
    }

    private fun pick(x: Float, y: Float) {
        val color = view.sample(x, y) ?: return
        view.mark(x, y, transient = false)
        events.event("picked", color)
    }

    override fun onActivityPaused(activity: Activity) {
        paused = true
        stop()
    }

    override fun onActivityResumed(activity: Activity) {
        paused = false
        resume()
    }

    override fun destroy() {
        activity.unregisterActivityLifecycleCallbacks(this)
        feed = ""
        paused = true
        stop()
        view.discard()
    }

    override fun onActivityCreated(activity: Activity, state: Bundle?) {}
    override fun onActivityStarted(activity: Activity) {}
    override fun onActivityStopped(activity: Activity) {}
    override fun onActivitySaveInstanceState(activity: Activity, state: Bundle) {}
    override fun onActivityDestroyed(activity: Activity) {}
}

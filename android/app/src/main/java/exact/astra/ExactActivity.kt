package exact.astra

import android.app.Activity
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.view.View
import android.view.WindowInsets
import android.widget.Button
import android.widget.FrameLayout
import android.widget.TextView
import kotlin.math.roundToInt

private data class Shown(
    val kind: Int,
    val revision: Long,
    val node: Int,
    val generation: Int,
    val text: String,
    val frame: FloatArray,
    val enabled: Boolean,
)

class ExactActivity : Activity() {
    private val ownerThread = HandlerThread("Exact owner").apply { start() }
    private val owner = Handler(ownerThread.looper)
    private lateinit var root: FrameLayout
    private val controls = mutableMapOf<Int, View>()
    private var session = 0L

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        root = FrameLayout(this)
        setContentView(root)
        root.post {
            val density = resources.displayMetrics.density
            val bars = root.rootWindowInsets.getInsets(WindowInsets.Type.systemBars())
            root.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            val plan = assets.open("app.plan").use { it.readBytes() }
            owner.post {
                session = Native.create(
                    plan,
                    (root.width - bars.left - bars.right) / density,
                    (root.height - bars.top - bars.bottom) / density,
                    17f,
                )
                publish(density)
            }
        }
    }

    private fun publish(density: Float) {
        val shown = List(Native.pendingCount(session)) { index ->
            Shown(
                Native.kind(session, index),
                Native.revision(session, index),
                Native.node(session, index),
                Native.generation(session, index),
                Native.text(session, index),
                floatArrayOf(
                    Native.x(session, index),
                    Native.y(session, index),
                    Native.width(session, index),
                    Native.height(session, index),
                ),
                Native.enabled(session, index),
            )
        }
        runOnUiThread {
            apply(shown, density)
            owner.post {
                Native.acknowledge(session)
                if (Native.pendingCount(session) != 0) publish(density)
            }
        }
    }

    private fun apply(shown: List<Shown>, density: Float) {
        val live = shown.mapTo(mutableSetOf()) { it.node }
        controls.keys.filterNot(live::contains).toList().forEach { node ->
            root.removeView(controls.remove(node))
        }
        for (record in shown) {
            val view = controls[record.node]?.takeIf {
                record.kind == 1 && it is TextView && it !is Button ||
                    record.kind == 2 && it is Button
            } ?: when (record.kind) {
                1 -> TextView(this)
                2 -> Button(this).also { it.isAllCaps = false }
                else -> error("unknown Exact Android view kind ${record.kind}")
            }.also {
                controls[record.node]?.let(root::removeView)
                controls[record.node] = it
                root.addView(it)
            }
            (view as TextView).text = record.text
            view.isEnabled = record.enabled
            view.contentDescription = record.text
            if (view is Button) {
                view.setOnClickListener {
                    owner.post {
                        Native.press(session, record.revision, record.node, record.generation)
                        publish(density)
                    }
                }
            }
            val frame = record.frame.map { (it * density).roundToInt() }
            view.layoutParams = FrameLayout.LayoutParams(frame[2], frame[3]).apply {
                leftMargin = frame[0]
                topMargin = frame[1]
            }
        }
    }

    override fun onDestroy() {
        val closing = session
        session = 0
        if (closing != 0L) owner.post { Native.close(closing) }
        ownerThread.quitSafely()
        super.onDestroy()
    }
}

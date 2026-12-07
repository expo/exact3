// Native Android showcase Activity driving `ExactSduiBridge` (`libsdui_android.so`) against
// `sdui_demo_server` (`LLP 1210.000`, `LLP 1020`).
package dev.exact.sduidemo

import android.app.Activity
import android.os.Bundle
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.SeekBar
import android.widget.TextView
import dev.exact.sdui.ExactSduiBridge
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.Executors

class SduiDemoActivity : Activity() {
    private val io = Executors.newSingleThreadExecutor()
    private lateinit var baseUrl: String
    private lateinit var bridge: ExactSduiBridge
    private lateinit var statusView: TextView
    private lateinit var bodyContainer: LinearLayout
    private var localIslandClicks: Double = 0.0

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        ExactSduiBridge.loadLibrary("sdui_android")
        baseUrl = intent.getStringExtra("sdui_base_url") ?: "http://127.0.0.1:8787"
        val viewportPx = resources.displayMetrics.heightPixels.toFloat()
        bridge = ExactSduiBridge(sessionId = 1L, envelopeDigest = 0L, viewportHeightPx = viewportPx)
        bridge.registerComponent("NoteScratchpad")
        bridge.registerAction("bump_counter")
        bridge.registerAction("refresh_feed")
        bridge.registerAction("toggle_unknown")

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(32, 32, 32, 32)
        }
        val tabs = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        tabs.addView(makeButton("X3RS Feed") { loadRemoteFeed("overview") })
        tabs.addView(makeButton("X3WD Widgets") { loadMortgageWidget() })
        tabs.addView(makeButton("Tier 2b Jail") { showArtifactPreview() })

        statusView = TextView(this)
        bodyContainer = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }

        root.addView(tabs)
        root.addView(statusView)
        root.addView(bodyContainer)
        setContentView(ScrollView(this).apply { addView(root) })

        loadRemoteFeed("overview")
    }

    override fun onDestroy() {
        super.onDestroy()
        io.shutdownNow()
        if (::bridge.isInitialized) bridge.close()
    }

    private fun loadRemoteFeed(section: String) {
        statusView.text = "Fetching FirstParty X3RS frame ($section)..."
        fetchBytes("$baseUrl/api/screen?section=$section", method = "GET") { bytes ->
            val rc = bridge.deliverRemoteFrame(arenaId = 1, streamId = 1L, frame = bytes)
            statusView.text = "X3RS delivered (${bytes.size} B, rc=$rc)"
            renderRemoteProjection(section)
        }
    }

    private fun triggerServerAction(action: String, section: String) {
        fetchBytes("$baseUrl/api/action?name=$action&section=$section", method = "POST") { bytes ->
            bridge.deliverRemoteFrame(arenaId = 1, streamId = 1L, frame = bytes)
            renderRemoteProjection(section)
        }
    }

    private fun renderRemoteProjection(section: String) {
        bodyContainer.removeAllViews()
        localIslandClicks = bridge.getRemoteIslandNumber(
            arenaId = 1,
            component = "NoteScratchpad",
            slot = "scratch",
            key = "clicks",
        ) ?: localIslandClicks

        val sceneBytes = bridge.copyProjectedSceneJson()
        if (sceneBytes != null) {
            bodyContainer.addView(TextView(this).apply {
                text = "CoreSession ProjectedScene (${sceneBytes.size} B):\n" +
                    String(sceneBytes, Charsets.UTF_8).take(420)
            })
        }
        bodyContainer.addView(makeButton("Client Island Local Clicks: ${localIslandClicks.toInt()}") {
            localIslandClicks += 1.0
            bridge.setRemoteIslandNumber(1, "NoteScratchpad", "scratch", "clicks", localIslandClicks)
            renderRemoteProjection(section)
        })
        bodyContainer.addView(makeButton("Dispatch Server Action (+1)") {
            triggerServerAction("bump_counter", section)
        })
    }

    private fun loadMortgageWidget() {
        bodyContainer.removeAllViews()
        statusView.text = "Fetching Sandboxed X3WD Mortgage frame..."
        fetchBytes("$baseUrl/api/widget/mortgage", method = "GET") { bytes ->
            val rc = bridge.mountSandboxedWidget(
                arenaId = 2,
                messageId = 1L,
                widgetHash = 0x1210L,
                frame = bytes,
                fallback = "Mortgage unavailable",
            )
            statusView.text = "X3WD Mortgage mounted (${bytes.size} B, rc=$rc) — 0 fetches on drag"
            renderMortgageWidget()
        }
    }

    private fun renderMortgageWidget() {
        bodyContainer.removeAllViews()
        val output = TextView(this)
        val slider = SeekBar(this).apply {
            max = 95 // 50k .. 1,000k in 10k steps
            progress = 35 // $400,000
            setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
                override fun onProgressChanged(seekBar: SeekBar?, progress: Int, fromUser: Boolean) {
                    val loan = 50_000.0 + progress * 10_000.0
                    bridge.setWidgetNumberCell(arenaId = 2, cellIdx = 0, value = loan)
                    val vec = bridge.lowerChartVectorWire(2, 0, 360f, 200f)
                    val texts = bridge.copyLastTextsJson()?.let { String(it, Charsets.UTF_8) } ?: "[]"
                    output.text = "Loan=$${loan.toInt()} | Chart VectorScene=${vec?.size ?: 0} B\n$texts"
                }

                override fun onStartTrackingTouch(seekBar: SeekBar?) {}
                override fun onStopTrackingTouch(seekBar: SeekBar?) {}
            })
        }
        bodyContainer.addView(slider)
        bodyContainer.addView(output)
        val vec = bridge.lowerChartVectorWire(2, 0, 360f, 200f)
        val texts = bridge.copyLastTextsJson()?.let { String(it, Charsets.UTF_8) } ?: "[]"
        output.text = "Loan=$400000 | Chart VectorScene=${vec?.size ?: 0} B\n$texts"
    }

    private fun showArtifactPreview() {
        bodyContainer.removeAllViews()
        statusView.text = "Tier 2b Artifact Preview Card (0 live WebViews in hierarchy)."
        bodyContainer.addView(makeButton("Open Jailed Material BottomSheetDialog") {
            fetchBytes("$baseUrl/api/artifact/html", method = "GET") { bytes ->
                val html = String(bytes, Charsets.UTF_8)
                bridge.openArtifactSheet(this, "pendulum", html) { eventJson ->
                    runOnUiThread {
                        statusView.text = "Verified <= 4 KiB WidgetEvent: $eventJson"
                    }
                }
            }
        })
    }

    private fun makeButton(label: String, onClick: () -> Unit): Button =
        Button(this).apply {
            text = label
            setOnClickListener { onClick() }
        }

    private fun fetchBytes(url: String, method: String, onReady: (ByteArray) -> Unit) {
        io.execute {
            val conn = (URL(url).openConnection() as HttpURLConnection).apply {
                requestMethod = method
                connectTimeout = 5000
                readTimeout = 5000
            }
            try {
                val bytes = conn.inputStream.use { it.readBytes() }
                runOnUiThread { onReady(bytes) }
            } finally {
                conn.disconnect()
            }
        }
    }
}

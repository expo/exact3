package exact.android

import android.app.Activity
import android.app.Instrumentation
import android.content.Intent
import android.os.Bundle
import android.os.SystemClock
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityNodeInfo.AccessibilityAction
import exact.android.images.ImageStore

// Run in a separate process so the test reads the tree through Android's accessibility service.
class ProbeActivity : Activity() {
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        val scene = SceneState()
        fun node(id: Int, parent: Int, vararg children: Int) = SceneNode(id).apply {
            parentId = parent
            this.children = children
            width = 200f
            height = 100f
            scene.nodes[id] = this
        }
        scene.roots = intArrayOf(1)
        node(1, 0, 2, 5, 6).apply {
            testId = "products"
            flags = FLAG_SCROLLS
            contentWidth = 360f
            contentHeight = 180f
        }
        node(2, 1, 3).apply {
            flags = FLAG_PRESSABLE
            width = 120f
        }
        node(3, 2, 4) // Layout only. The label's accessible parent is the button.
        fun label(id: Int, parent: Int, name: String) = node(id, parent).apply {
            kind = KIND_TEXT
            text = name
            fontSize = 18f
            textColor = android.graphics.Color.BLACK
            width = 96f
            height = 32f
        }
        val add = label(4, 3, "Add")
        label(5, 1, "Details").x = 240f
        label(6, 1, "Shipping").y = 120f
        val images = ImageStore(this, assets, HttpTransport({ error("no requests") }, false), { it }, {})
        lateinit var canvas: ExactCanvasView
        canvas = ExactCanvasView(
            this, scene, TextMeasurer(resources.displayMetrics.density), images,
            vectors = ExactVectorRenderer(assets),
            themeState = ExactThemeState(),
            onPress = { _, id, _ ->
                check(id == 2)
                add.text = "Added"
                scene.revision++
                canvas.onSceneUpdated()
            },
            onScrollReport = { _, _ -> },
            onGestureCommit = { _, _, _, _, _ -> },
            onLocalScroll = {},
        )
        setContentView(canvas)
    }
}

class CanvasProbe : Instrumentation() {
    override fun onCreate(arguments: Bundle?) = start()

    override fun onStart() {
        val run = runCatching {
            targetContext.startActivity(
                Intent(targetContext, ProbeActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            )
            val button = checkNotNull(label("Add").parent) { "Missing virtual button parent" }
            check(button.isClickable && button.text.toString() == "Add")
            val products = checkNotNull(button.parent)
            check(products.isScrollable && products.parent != null)
            check(button.performAction(AccessibilityNodeInfo.ACTION_CLICK))
            val start = checkNotNull(label("Added").parent?.parent)
            check(AccessibilityAction.ACTION_SCROLL_RIGHT in start.actionList)
            check(AccessibilityAction.ACTION_SCROLL_DOWN in start.actionList)
            check(AccessibilityAction.ACTION_SCROLL_LEFT !in start.actionList)
            check(start.performAction(AccessibilityAction.ACTION_SCROLL_RIGHT.id))
            val end = checkNotNull(label("Details").parent)
            check(!button.performAction(AccessibilityNodeInfo.ACTION_CLICK)) // Scrolled out of view.
            check(AccessibilityAction.ACTION_SCROLL_LEFT in end.actionList)
            check(AccessibilityAction.ACTION_SCROLL_RIGHT !in end.actionList)
            check(!end.performAction(AccessibilityAction.ACTION_SCROLL_RIGHT.id))
            check(end.performAction(AccessibilityAction.ACTION_SCROLL_LEFT.id))
            val restored = checkNotNull(label("Added").parent?.parent)
            check(restored.performAction(AccessibilityAction.ACTION_SCROLL_DOWN.id))
            val bottom = checkNotNull(label("Shipping").parent)
            check(AccessibilityAction.ACTION_SCROLL_UP in bottom.actionList)
            check(!bottom.performAction(AccessibilityAction.ACTION_SCROLL_DOWN.id))
            check(bottom.performAction(AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD))
            label("Added")
        }
        val result = Bundle()
        result.putString("result", run.exceptionOrNull()?.stackTraceToString() ?: "passed")
        finish(if (run.isSuccess) Activity.RESULT_OK else Activity.RESULT_CANCELED, result)
    }

    private fun label(text: String): AccessibilityNodeInfo {
        val deadline = SystemClock.uptimeMillis() + 5000
        do {
            uiAutomation.rootInActiveWindow?.let { root ->
                find(root, text)?.let { return it }
            }
            SystemClock.sleep(50)
        } while (SystemClock.uptimeMillis() < deadline)
        error("No visible label $text")
    }

    private fun find(node: AccessibilityNodeInfo, text: String): AccessibilityNodeInfo? {
        if (node.className == "android.widget.TextView" && node.text?.toString() == text) return node
        for (i in 0 until node.childCount) {
            val child = node.getChild(i) ?: continue
            find(child, text)?.let { return it }
        }
        return null
    }
}

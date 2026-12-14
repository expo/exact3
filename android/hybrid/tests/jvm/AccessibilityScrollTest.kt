package exact.android

/** Run against the SDK stubs. No device or Android framework methods needed. */
object AccessibilityScrollTest {
    @JvmStatic
    fun main(args: Array<String>) {
        val node = SceneNode(1).apply {
            flags = FLAG_SCROLLS
            width = 200f
            height = 100f
            contentWidth = 360f
            contentHeight = 180f
        }

        fun page(forward: Boolean, x: Float, y: Float) {
            val step = ExactCanvasView.computeAccessibilityScrollStep(node, forward)
            check(step != null && step.nextX == x && step.nextY == y) {
                "Expected ($x, $y), got $step"
            }
        }

        // A fractional residue below the action threshold must not consume a whole page.
        page(true, 0f, 80f)
        node.scrollY = 79.9f
        page(true, 160f, node.scrollY)
        node.scrollX = 160f
        check(ExactCanvasView.computeAccessibilityScrollStep(node, true) == null)
        node.scrollY = 0.1f
        page(false, 0f, node.scrollY)
        node.flags = 0
        check(ExactCanvasView.computeAccessibilityScrollStep(node, false) == null)
    }
}

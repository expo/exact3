package exact.android

import kotlin.math.cos
import kotlin.math.sin

internal data class CanvasHitResult(
    var pressableId: Int = 0,
    var pressableGen: Int = 0,
    var pressableX: Float = 0f,
    var pressableY: Float = 0f,
    var pressableW: Float = 0f,
    var pressableH: Float = 0f,
    var scrollId: Int = 0,
    val scrollables: ArrayList<Int> = ArrayList(4),
    val gestures: ArrayList<Int> = ArrayList(4),
) {
    fun gestureChain(): IntArray =
        if (gestures.isEmpty()) SceneNode.EMPTY_INTS else IntArray(gestures.size) { gestures[it] }

    fun scrollChain(): IntArray =
        if (scrollables.isEmpty()) SceneNode.EMPTY_INTS else IntArray(scrollables.size) { scrollables[it] }
}

internal fun hitTestScene(
    scene: SceneState,
    renderRootOverride: Int,
    transformFor: (Int) -> GestureController.TransformState?,
    xDp: Float,
    yDp: Float,
): CanvasHitResult {
    val result = CanvasHitResult()
    if (renderRootOverride != 0) {
        val root = scene.nodes[renderRootOverride]
        if (root != null) {
            val colX = scene.columnOf(renderRootOverride)?.colX ?: 0f
            val offX = root.x + colX
            hitTestNode(
                scene,
                transformFor,
                root,
                xDp + offX,
                yDp + root.y,
                -offX,
                -root.y,
                result,
                allowDialogRoot = true,
            )
        }
        return result
    }
    for (i in scene.roots.size - 1 downTo 0) {
        val root = scene.nodes[scene.roots[i]] ?: continue
        if (hitTestNode(scene, transformFor, root, xDp, yDp, 0f, 0f, result)) break
    }
    return result
}

private fun hitTestNode(
    scene: SceneState,
    transformFor: (Int) -> GestureController.TransformState?,
    node: SceneNode,
    localX: Float,
    localY: Float,
    screenOffsetX: Float,
    screenOffsetY: Float,
    out: CanvasHitResult,
    allowDialogRoot: Boolean = false,
): Boolean {
    if (node.inert || node.isCovered || (node.isDialogRoot && !allowDialogRoot) || node.opacity <= 0f) return false
    val gt = transformFor(node.id)
    val effH = if (gt != null && !gt.heightOverride.isNaN() && gt.heightOverride > 0f) gt.heightOverride else node.height
    val column = scene.columnOf(node.id)
    val colX = column?.colX ?: 0f
    val nx: Float
    val ny: Float
    val sx: Float
    val sy: Float
    if (gt != null && gt.hasNonIdentity()) {
        val cx = node.width * 0.5f
        val cy = effH * 0.5f
        val dx = localX - (node.x + colX + gt.tx + cx)
        val dy = localY - (node.y + gt.ty + cy)
        val rad = -gt.rotateDeg * (Math.PI / 180.0)
        val c = cos(rad).toFloat()
        val s = sin(rad).toFloat()
        val sc = gt.scale.coerceAtLeast(0.05f)
        nx = (dx * c - dy * s) / sc + cx
        ny = (dx * s + dy * c) / sc + cy
        sx = screenOffsetX + node.x + colX + gt.tx
        sy = screenOffsetY + node.y + gt.ty
    } else {
        nx = localX - node.x - colX
        ny = localY - node.y
        sx = screenOffsetX + node.x + colX
        sy = screenOffsetY + node.y
    }
    if (nx < 0f || ny < 0f || nx > node.width || ny > effH) return false
    if (column != null && nx > column.colW) return false

    val childX = if (node.isScrollable) nx + node.scrollX else nx
    val childY = if (node.isScrollable) ny + node.scrollY else ny
    val childSx = if (node.isScrollable) sx - node.scrollX else sx
    val childSy = if (node.isScrollable) sy - node.scrollY else sy
    // Children outside a clipping container's rect are not drawn, so they are not hit.
    val clipped = !node.isScrollable && node.clipEnabled &&
        (nx < node.clipX || ny < node.clipY || nx > node.clipX + node.clipW || ny > node.clipY + node.clipH)
    for (i in node.children.size - 1 downTo 0) {
        if (clipped) break
        val child = scene.nodes[node.children[i]] ?: continue
        if (hitTestNode(scene, transformFor, child, childX, childY, childSx, childSy, out)) {
            if (node.gestureSpec.isNotEmpty() || node.isReorderHandle) out.gestures.add(node.id)
            if (node.isScrollable) {
                out.scrollables.add(node.id)
                if (out.scrollId == 0) out.scrollId = node.id
            }
            if (out.pressableId == 0 && node.isPressable && !node.isDisabled) {
                out.pressableId = node.id
                out.pressableGen = node.generation
                out.pressableX = sx
                out.pressableY = sy
                out.pressableW = node.width
                out.pressableH = node.height
            }
            return true
        }
    }
    if (node.gestureSpec.isNotEmpty() || node.isReorderHandle) out.gestures.add(node.id)
    if (node.isScrollable) {
        out.scrollables.add(node.id)
        if (out.scrollId == 0) out.scrollId = node.id
    }
    if (node.isPressable && !node.isDisabled && out.pressableId == 0) {
        out.pressableId = node.id
        out.pressableGen = node.generation
        out.pressableX = sx
        out.pressableY = sy
        out.pressableW = node.width
        out.pressableH = node.height
        return true
    }
    return node.gestureSpec.isNotEmpty() || node.isReorderHandle || node.isScrollable || node.bgColor != 0
}

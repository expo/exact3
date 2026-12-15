package exact.android

import java.nio.ByteBuffer

// NativeEvent tags from scene/tables/scene.json, carried by the Rust projection.
internal const val HEIGHT_HANDLE = 12
internal const val PHOTO_HANDLE = 24

internal data class CanvasMotion(
    val kind: Int, val depth: Int, val touch: Int,
    val tx: Float, val ty: Float, val scale: Float,
    val timing: CanvasTiming?,
) {
    val hasScale get() = scale != 1f || timing != null
    val hasTransform get() = hasScale || tx != 0f || ty != 0f
    val empty get() = kind == 0 && touch == 0 && !hasTransform
}

internal data class CanvasTiming(val curve: Int, val duration: Float, val delay: Float,
    val p1: Float, val p2: Float, val p3: Float, val p4: Float)

internal fun ByteBuffer.readTiming(): CanvasTiming {
    val curve = int
    check(curve in 0..6 && remaining() >= if (curve == 6) 24 else 20) { "Invalid motion timing" }
    val timing = CanvasTiming(curve, float, float, float, float, float, if (curve == 6) float else 0f)
    with(timing) {
        check(duration.isFinite() && duration >= 0 && delay.isFinite())
        check(p1.isFinite() && p2.isFinite() && p3.isFinite() && p4.isFinite())
        check(curve != 5 || (p1 > 0 && p2 >= 0 && p3 > 0 && delay >= 0))
        check(curve != 6 || (p1 in 0f..1f && p3 in 0f..1f))
    }
    return timing
}

internal val SceneNode.hasGesture get() = gestureSpec.isNotEmpty() || motion?.kind == HEIGHT_HANDLE

// LLP 1215.005.000 D1. A missing key retains its value. An identity record clears it.
internal fun SceneState.readMotion(buf: ByteBuffer) {
    if (buf.remaining() < 4 || buf.getInt(buf.position()) != 0x4e544f4d) return
    buf.int
    check(buf.remaining() >= 4) { "Missing motion count" }
    val count = buf.int
    check(count in 1..buf.remaining() / 56) { "Invalid motion count" }
    repeat(count) {
        val node = checkNotNull(nodes[buf.int]) { "Missing motion node" }
        val kind = buf.int
        val depth = buf.int
        val touch = buf.int
        check((kind == 0 && depth == 0) ||
            ((kind == HEIGHT_HANDLE || kind == PHOTO_HANDLE) && depth in 1..MAX_SCENE_DEPTH))
        check(touch in 0..3)
        val tx = buf.float
        val ty = buf.float
        val scale = buf.float
        val timed = buf.int
        check(tx.isFinite() && ty.isFinite() && scale.isFinite() && timed in 0..3)
        val timing = buf.readTiming()
        val m = CanvasMotion(kind, depth, touch, tx, ty, scale, timing.takeIf { timed and 1 != 0 })
        layoutMotion.read(node, buf, timed and 2 != 0)
        val next = m.takeUnless { it.empty }
        if (next != node.motion) {
            node.motion = next
            if (next == null) motionIds.remove(node.id) else motionIds.add(node.id)
            gesturesChanged = true
            axTopologyChanged = true
            node.renderDirty = true
            markEnclosingRowDirty(node.id)
        }
    }
}

internal data class MotionBinding(
    val generation: Int, val spec: String, val kind: Int, val target: Int,
    val path: List<Pair<Int, Int>>, val clip: Int,
)

internal fun SceneState.motionBinding(handle: SceneNode, root: Int): MotionBinding? {
    val spec = handle.gestureSpec
    val m = handle.motion
    val kind = m?.kind ?: 0
    if (kind == 0) return MotionBinding(handle.generation, spec, 0, handle.id, emptyList(), 0)
    if (handle.inert || handle.isDisabled || handle.isCovered) return null
    val path = ArrayList<Pair<Int, Int>>()
    var node = handle
    repeat(m!!.depth) {
        if (node.id == root || node.isDialogRoot) return null
        node = nodes[node.parentId] ?: return null
        if (node.inert || node.isCovered || node.id == handle.id) return null
        path.add(node.id to node.generation)
    }
    val target = node.id
    var clip = 0
    if (kind == PHOTO_HANDLE) {
        if (node.id == root || node.isDialogRoot) return null
        node = nodes[node.parentId] ?: return null
        clip = node.id
        path.add(node.id to node.generation)
    }
    // A dialog has its own canvas, even though it shares the scene.
    repeat(MAX_SCENE_DEPTH) {
        if (node.id == root || (root == 0 && node.parentId == 0 && !node.isDialogRoot)) {
            return MotionBinding(handle.generation, spec, kind, target, path, clip)
        }
        if (node.isDialogRoot || node.isCovered) return null
        node = nodes[node.parentId] ?: return null
    }
    return null
}

internal data class PhotoSize(val cw: Float, val ch: Float, val width: Float, val height: Float) {
    fun payload() = "$cw,$ch,$width,$height"
}

internal fun SceneState.geometry(binding: MotionBinding): PhotoSize? {
    val clip = nodes[binding.clip] ?: return null
    val photo = nodes[binding.target] ?: return null
    return PhotoSize(clip.width, clip.height, photo.width, photo.height)
}

internal fun SceneState.readGestureStyles(buf: ByteBuffer) {
    check(buf.remaining() >= 4) { "truncated gesture style count" }
    val styleCount = buf.int
    check(styleCount >= 0 && styleCount <= buf.remaining() / 29) {
        "invalid gesture style count $styleCount (remaining=${buf.remaining()})"
    }
    for (i in 0 until styleCount) {
        val gid = buf.int
        val smask = buf.get().toInt() and 0xFF
        val tx = buf.float
        val ty = buf.float
        val sc = buf.float
        val rot = buf.float
        val op = buf.float
        val h = buf.float
        val node = nodes[gid]
        if (node != null) {
            node.gestureStyleMask = smask
            node.gestureAuthoredTx = tx
            node.gestureAuthoredTy = ty
            node.gestureAuthoredScale = sc
            node.gestureAuthoredRot = rot
            node.gestureAuthoredOpacity = op
            node.gestureAuthoredHeight = h
            gesturesChanged = true
        }
    }
}

internal fun SceneNode.canCull(scene: SceneState, sample: GestureController.TransformState?) =
    (sample == null || (sample.scale <= 1f && sample.rotateDeg == 0f)) &&
        id !in scene.gestureAncestors &&
        !scene.isOverflowAncestor(id)

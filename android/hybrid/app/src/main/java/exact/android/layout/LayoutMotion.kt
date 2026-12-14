package exact.android

import android.animation.ValueAnimator
import android.view.Choreographer
import java.nio.ByteBuffer

internal val SceneNode.animatingLayout get() = layoutSample != null
internal val SceneNode.shownX get() = layoutSample?.get(0)?.toFloat() ?: x
internal val SceneNode.shownY get() = layoutSample?.get(1)?.toFloat() ?: y
internal val SceneNode.shownWidth get() = layoutSample?.get(2)?.toFloat()?.coerceAtLeast(0f) ?: width
internal val SceneNode.shownHeight get() = layoutSample?.get(3)?.toFloat()?.coerceAtLeast(0f) ?: height

private object LayoutNative {
    @JvmStatic external fun create(): Long
    @JvmStatic external fun destroy(handle: Long)
    @JvmStatic external fun remove(handle: Long, id: Int)
    @JvmStatic external fun advance(handle: Long, time: Double): Boolean
    @JvmStatic external fun observe(handle: Long, id: Int, x: Double, y: Double, w: Double, h: Double,
        curve: Int, duration: Double, delay: Double, p1: Double, p2: Double, p3: Double, p4: Double): Boolean
    @JvmStatic external fun sample(handle: Long, id: Int, out: DoubleArray): Boolean
}

internal inline fun CanvasTiming.updateLayout(changed: Boolean, active: Boolean, enabled: Boolean,
    observe: (CanvasTiming?) -> Unit) {
    val timing = takeIf { enabled && duration + delay > 0f }
    if (changed || (active && timing == null)) observe(timing)
}

private data class Box(val x: Float, val y: Float, val w: Float, val h: Float) {
    constructor(node: SceneNode) : this(node.x, node.y, node.width, node.height)
}

internal class LayoutMotion(private val scene: SceneState) : Choreographer.FrameCallback {
    private class Slot(val generation: Int, val parent: Int, var timing: CanvasTiming, var target: Box? = null)
    private val slots = HashMap<Int, Slot>()
    private val seen = HashSet<Int>()
    private val before = HashMap<Int, Box>()
    private val dirty = HashSet<Int>()
    private val active = HashSet<Int>()
    private val scratch = DoubleArray(4)
    private var handle = 0L
    private var scheduled = false
    private var topologyChanged = false
    private var invalidate: (() -> Unit)? = null

    fun onFrame(invalidate: () -> Unit) { this.invalidate = invalidate }
    fun forEachNode(visit: (Int) -> Unit) { for (id in slots.keys) visit(id) }

    fun read(node: SceneNode, buf: ByteBuffer, timed: Boolean) {
        val id = node.id
        if (!timed) {
            remove(id)
            return
        }
        val timing = buf.readTiming()
        seen.add(id)
        val slot = slots[id]
        if (slot == null || slot.generation != node.generation || slot.parent != node.parentId) {
            remove(id)
            slots[id] = Slot(node.generation, node.parentId, timing)
            scene.markEnclosingRowDirty(id)
            topologyChanged = true
        } else {
            slot.timing = timing
        }
        dirty.add(id)
    }

    fun geometry(node: SceneNode, gen: Int, parent: Int, x: Float, y: Float, w: Float, h: Float) {
        if (gen != node.generation) {
            remove(node.id)
        } else if (parent != node.parentId) {
            val timing = slots[node.id]?.timing ?: return
            remove(node.id)
            slots[node.id] = Slot(gen, node.parentId, timing)
            dirty.add(node.id)
        } else if (x != node.x || y != node.y || w != node.width || h != node.height) {
            before[node.id] = Box(x, y, w, h)
            dirty.add(node.id)
        }
    }

    fun remove(id: Int) {
        if (slots.remove(id) == null) return
        if (handle != 0L) LayoutNative.remove(handle, id)
        scene.nodes[id]?.layoutSample = null
        scene.markEnclosingRowDirty(id)
        active.remove(id)
        topologyChanged = true
    }

    fun clear() {
        if (scheduled) Choreographer.getInstance().removeFrameCallback(this)
        scheduled = false
        for (id in slots.keys) scene.nodes[id]?.layoutSample = null
        if (handle != 0L) LayoutNative.destroy(handle)
        handle = 0L
        slots.clear()
        before.clear()
        dirty.clear()
        seen.clear()
        active.clear()
        topologyChanged = false
    }

    private fun observe(id: Int, box: Box, t: CanvasTiming?) {
        check(LayoutNative.observe(handle, id, box.x.toDouble(), box.y.toDouble(), box.w.toDouble(),
            box.h.toDouble(), t?.curve ?: -1, t?.duration?.toDouble() ?: 0.0, t?.delay?.toDouble() ?: 0.0,
            t?.p1?.toDouble() ?: 0.0, t?.p2?.toDouble() ?: 0.0, t?.p3?.toDouble() ?: 0.0, t?.p4?.toDouble() ?: 0.0))
    }

    fun commit(whole: Boolean): Boolean {
        if (whole) for (id in slots.keys.filter { it !in seen }) remove(id)
        seen.clear()
        if (slots.isNotEmpty() && dirty.isNotEmpty()) {
            if (handle == 0L) handle = LayoutNative.create()
            check(LayoutNative.advance(handle, System.nanoTime() * 1e-9))
            val animate = ValueAnimator.areAnimatorsEnabled()
            for (id in dirty) {
                val slot = slots[id] ?: continue
                val node = scene.nodes[id] ?: continue
                val target = Box(node)
                slot.timing.updateLayout(target != slot.target, id in active, animate) { timing ->
                    if (slot.target == null) before[id]?.let { observe(id, it, null) }
                    observe(id, target, timing)
                    slot.target = target
                    active.add(id)
                }
            }
            sample()
        }
        before.clear()
        dirty.clear()
        val changed = topologyChanged
        topologyChanged = false
        if (slots.isEmpty()) clear()
        return changed
    }

    override fun doFrame(frameTimeNanos: Long) {
        scheduled = false
        if (handle == 0L) return
        check(LayoutNative.advance(handle, frameTimeNanos * 1e-9))
        if (!ValueAnimator.areAnimatorsEnabled()) {
            for (id in active) slots[id]?.target?.let { observe(id, it, null) }
        }
        sample()
        invalidate?.invoke()
    }

    private fun sample() {
        val iter = active.iterator()
        while (iter.hasNext()) {
            val id = iter.next()
            val node = scene.nodes[id]
            if (node != null && LayoutNative.sample(handle, id, scratch)) {
                val box = node.layoutSample ?: DoubleArray(4).also { node.layoutSample = it }
                scratch.copyInto(box)
            } else {
                node?.layoutSample = null
                iter.remove()
            }
        }
        if (active.isNotEmpty() && !scheduled) {
            scheduled = true
            Choreographer.getInstance().postFrameCallback(this)
        }
    }
}

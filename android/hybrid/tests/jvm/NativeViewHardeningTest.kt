package exact.android

import android.content.Context
import android.graphics.Canvas
import android.view.MotionEvent
import android.view.View
import android.widget.FrameLayout
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.StandardCharsets

internal object NativeViewHardeningTest {
    private fun requireTrue(cond: Boolean, msg: () -> String) {
        if (!cond) throw AssertionError(msg())
    }

    private fun requireEquals(expected: Any?, actual: Any?, label: String) {
        if (expected != actual) throw AssertionError("$label: expected <$expected>, got <$actual>")
    }

    private fun addNode(
        scene: SceneState,
        id: Int,
        parentId: Int = 0,
        kind: Int = KIND_BOX,
        x: Float = 0f,
        y: Float = 0f,
        w: Float = 100f,
        h: Float = 100f,
        opacity: Float = 1f,
        flags: Int = 0,
        inert: Boolean = false,
        children: IntArray = SceneNode.EMPTY_INTS,
    ): SceneNode {
        val n = SceneNode(id)
        n.parentId = parentId
        n.kind = kind
        n.x = x
        n.y = y
        n.width = w
        n.height = h
        n.opacity = opacity
        n.flags = flags
        n.inert = inert
        n.children = children
        scene.nodes[id] = n
        return n
    }

    fun runAll() {
        testIncrementalOverflowIndexUnclipAndReparent()
        testTranslucentParentFullOpaqueSiblingErasesNativeForAccessibility()
        testCanvasInvalidatedOnResizeAndVisibilityPunchTransitions()
        testReusedBindingGatesSynchronousEventsByFreshDisabledState()
        testDuplicateMountedViewRejectedAcrossSameAndSheetHosts()
        testModuleAfterDelayClamped()
        testUnsupportedSurfacePlacementAndRetry()
        testPresentationCodesAndRetirement()
        testDetachedTouchTarget()
        testLatestSamplesOnlyPublishOncePerFrame()
        testClippedAccessibilityBounds()
        testHiddenOccludedNativeViewSkipsPreLayerAndLeafPunchAndDialogScoping()
        testDisabledNativeViewBlocksTouchClickThrough()
        testDuplicateInstanceRejectedWithoutDestroyingOwnerAndCancelExceptionRedacted()
        testSanitizedActionCancelAcrossHidePointerNonePlatformAndScrollHandoff()
        testDisabledVisibleNativeViewBlocksWorldHostFallthrough()
        testCoveredIncomingRouteNativeViewDetectedBySpecAncestorCheckNotVisibleCheck()
        testPropagateClearsInGroupRespectsFullAndPartialOpaqueSiblings()
        testStatefulCancelThrowDoesNotCrashNextDownGesture()
        testHitVirtualAtNativeViewsMatchesHitVirtualNodeParity()
        testRetiredVideoMediaOmitsBackdropClear()
        testDeeplyNestedCoverHidesNativeViewFromTalkBackBeyondFourLevels()
        testScheduledModuleCallbacksSanitizeErrorsAndStopOnReentrantPause()
        testFlushPendingEventsIsolatesOuterBatchFromDeferredSyncReplay()
    }

    private fun encodeExnvTail(
        whole: Boolean,
        upserts: List<Triple<Int, String, String>> = emptyList(),
    ): ByteBuffer {
        val buf = ByteBuffer.allocate(1024).order(ByteOrder.LITTLE_ENDIAN)
        buf.putInt(NATIVE_VIEW_TAIL_MAGIC)
        buf.put(if (whole) 1 else 0)
        buf.putInt(0)
        buf.putInt(upserts.size)
        for ((id, tag, props) in upserts) {
            buf.putInt(id)
            val tb = tag.toByteArray(StandardCharsets.UTF_8)
            buf.putInt(tb.size).put(tb)
            val pb = props.toByteArray(StandardCharsets.UTF_8)
            buf.putInt(pb.size).put(pb)
        }
        buf.flip()
        return buf
    }

    private fun testIncrementalOverflowIndexUnclipAndReparent() {
        fun putGeom(
            b: ByteBuffer,
            id: Int,
            parentId: Int,
            x: Float,
            y: Float,
            w: Float,
            h: Float,
            children: IntArray? = null,
            clipEnabled: Boolean? = null,
        ) {
            var mask = MASK_GEOM
            if (clipEnabled != null) mask = mask or MASK_CLIP
            if (children != null) mask = mask or MASK_CHILDREN
            b.putInt(id).put(mask.toByte())
            b.putInt(1)
            b.put(KIND_BOX.toByte()).put(0.toByte()).putInt(0)
            b.putInt(parentId)
            b.putFloat(x).putFloat(y).putFloat(w).putFloat(h)
            b.put(0.toByte())
            if (clipEnabled != null) {
                b.put(if (clipEnabled) 1.toByte() else 0.toByte())
                b.putFloat(0f).putFloat(0f).putFloat(w).putFloat(h)
            }
            if (children != null) {
                b.putInt(children.size)
                for (cid in children) b.putInt(cid)
            }
        }

        fun buildFrame(rev: Long, whole: Boolean, roots: IntArray, nodeCount: Int, body: (ByteBuffer) -> Unit): ByteArray {
            val b = ByteBuffer.allocate(1024).order(ByteOrder.LITTLE_ENDIAN)
            b.putLong(rev).putInt(1).put(if (whole) 1.toByte() else 0.toByte())
            b.putInt(roots.size)
            for (r in roots) b.putInt(r)
            b.putInt(0).putInt(0)
            b.putInt(nodeCount)
            body(b)
            b.putInt(0).putInt(0).putInt(0).putInt(0)
            val out = ByteArray(b.position())
            b.flip()
            b.get(out)
            return out
        }

        val sA = SceneState()
        sA.applyDelta(
            buildFrame(1L, true, intArrayOf(1), 3) { b ->
                putGeom(b, 1, 0, 0f, 0f, 100f, 100f, children = intArrayOf(2), clipEnabled = true)
                putGeom(b, 2, 1, 0f, 0f, 100f, 100f, children = intArrayOf(3))
                putGeom(b, 3, 2, 120f, 0f, 40f, 40f)
            },
        )
        requireEquals(true, sA.isOverflowAncestor(2), "P holds overflowing child C")
        requireEquals(false, sA.isOverflowAncestor(1), "clipped GP is not an overflow ancestor")

        sA.applyDelta(
            buildFrame(2L, false, intArrayOf(1), 1) { b ->
                b.putInt(1).put(MASK_CLIP.toByte())
                b.put(0.toByte()).putFloat(0f).putFloat(0f).putFloat(100f).putFloat(100f)
            },
        )
        requireEquals(true, sA.isOverflowAncestor(2), "P stays overflow ancestor after GP unclips")
        requireEquals(true, sA.isOverflowAncestor(1), "unclipped GP becomes overflow ancestor on incremental delta")

        val sB = SceneState()
        sB.applyDelta(
            buildFrame(1L, true, intArrayOf(1), 4) { b ->
                putGeom(b, 1, 0, 0f, 0f, 300f, 300f, children = intArrayOf(2, 3))
                putGeom(b, 2, 1, 0f, 0f, 50f, 50f, children = intArrayOf(4))
                putGeom(b, 3, 1, 0f, 60f, 50f, 50f, children = SceneNode.EMPTY_INTS)
                putGeom(b, 4, 2, 80f, 0f, 30f, 30f)
            },
        )
        requireEquals(true, sB.isOverflowAncestor(2), "P1 initially overflow ancestor")
        requireEquals(false, sB.isOverflowAncestor(3), "P2 initially has no overflowing child")

        sB.applyDelta(
            buildFrame(2L, false, intArrayOf(1), 3) { b ->
                b.putInt(2).put(MASK_CHILDREN.toByte()).putInt(0)
                b.putInt(3).put(MASK_CHILDREN.toByte()).putInt(1).putInt(4)
                putGeom(b, 4, 3, 80f, 0f, 30f, 30f)
            },
        )
        requireEquals(false, sB.isOverflowAncestor(2), "P1 ceases to be overflow ancestor after C reparents away")
        requireEquals(true, sB.isOverflowAncestor(3), "P2 becomes overflow ancestor after already-overflowing C reparents in")
    }

    private fun testTranslucentParentFullOpaqueSiblingErasesNativeForAccessibility() {
        val s = SceneState().apply { trackNativeViews = true }
        addNode(s, 1, w = 200f, h = 200f, opacity = 0.5f, children = intArrayOf(2, 3))
        addNode(s, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 100f, h = 100f)
        val cover = addNode(s, 3, parentId = 1, x = 0f, y = 0f, w = 100f, h = 100f).apply {
            bgColor = 0xFFFF0000.toInt()
        }
        s.roots = intArrayOf(1)
        s.nativeViewIds = hashSetOf(2)

        requireEquals(
            true,
            s.coveredByLaterSibling(2, 0f, 0f, 100f, 100f, forAccessibility = true, cache = null),
            "uncached: opaque later sibling inside 0.5-opacity parent erases native view for accessibility",
        )
        requireEquals(
            true,
            s.coveredByLaterSibling(2, 0f, 0f, 100f, 100f, forAccessibility = true, cache = OcclusionSyncCache()),
            "cached: opaque later sibling inside 0.5-opacity parent erases native view for accessibility",
        )

        val ctx = Context().apply { resources.displayMetrics.density = 1f }
        val rootLayout = FrameLayout(ctx)
        val canvasView = ExactCanvasView(ctx).apply { setSizeForTest(200, 200) }
        rootLayout.addView(canvasView)
        val mc = ExactModuleContext(ctx, postDelayedHook = { _, _ -> }, removeCallbacksHook = {}, postMainHook = { it() })
        val mod = object : ExactModule(mc) {
            override val views: Map<String, ExactNativeFactory> = mapOf(
                "box" to ExactNativeFactory { _, _, ev ->
                    object : ExactNativeInstance(ev) {
                        override val view = View(ctx)
                        override fun setProps(props: Map<String, String>) {}
                    }
                },
            )
        }
        val host = ExactNativeViewHost(
            context = ctx,
            packageName = "dev.exact.test",
            rootLayout = rootLayout,
            scene = s,
            canvasView = canvasView,
            onNativeEvent = { _, _, _, _, _ -> },
            moduleFactory = { mod },
            moduleContext = mc,
        )
        host.applyTail(encodeExnvTail(true, listOf(Triple(2, "box", "{}"))), deltaWhole = true)
        s.nativeViewLayoutSeq++
        host.sync(failClosed = true)
        val container = (rootLayout.getChildAt(0) as NativeViewport).container
        requireEquals(View.GONE, container.visibility, "fully covered native view inside 0.5-opacity parent hides")
        requireEquals(
            View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS,
            container.importantForAccessibility,
            "fully covered native view inside 0.5-opacity parent hides from TalkBack",
        )
        requireEquals(true, container.hideAccessibilityHover, "fully covered native view blocks TalkBack hover")

        cover.bgColor = 0x80FF0000.toInt()
        requireEquals(
            false,
            s.coveredByLaterSibling(2, 0f, 0f, 100f, 100f, forAccessibility = true, cache = OcclusionSyncCache()),
            "translucent bgColor sibling inside 0.5-opacity parent does not occlude native view",
        )
        cover.bgColor = 0xFFFF0000.toInt()
        cover.opacity = 0.5f
        requireEquals(
            false,
            s.coveredByLaterSibling(2, 0f, 0f, 100f, 100f, forAccessibility = true, cache = OcclusionSyncCache()),
            "translucent opacity sibling inside 0.5-opacity parent does not occlude native view",
        )
        host.onDestroy()
    }

    private fun testCanvasInvalidatedOnResizeAndVisibilityPunchTransitions() {
        val ctx = Context().apply { resources.displayMetrics.density = 1f }
        val rootLayout = FrameLayout(ctx)
        val canvasView = ExactCanvasView(ctx).apply { setSizeForTest(300, 300) }
        rootLayout.addView(canvasView)
        val s = SceneState().apply { trackNativeViews = true }
        addNode(s, 1, w = 300f, h = 300f, opacity = 0.5f, children = intArrayOf(2, 3, 4))
        addNode(s, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 100f, h = 100f)
        addNode(s, 3, parentId = 1, kind = KIND_NATIVE_VIEW, x = 150f, y = 0f, w = 100f, h = 100f)
        addNode(s, 4, parentId = 1, x = 50f, y = 0f, w = 50f, h = 100f).bgColor = 0xFFFF0000.toInt()
        s.roots = intArrayOf(1)
        s.nativeViewIds = hashSetOf(2, 3)

        val mc = ExactModuleContext(ctx, postDelayedHook = { _, _ -> }, removeCallbacksHook = {}, postMainHook = { it() })
        val mod = object : ExactModule(mc) {
            override val views: Map<String, ExactNativeFactory> = mapOf(
                "box" to ExactNativeFactory { _, _, ev ->
                    object : ExactNativeInstance(ev) {
                        override val view = View(ctx)
                        override fun setProps(props: Map<String, String>) {}
                    }
                },
            )
        }
        val host = ExactNativeViewHost(
            context = ctx,
            packageName = "dev.exact.test",
            rootLayout = rootLayout,
            scene = s,
            canvasView = canvasView,
            onNativeEvent = { _, _, _, _, _ -> },
            moduleFactory = { mod },
            moduleContext = mc,
        )
        host.applyTail(
            encodeExnvTail(true, listOf(Triple(2, "box", "{}"), Triple(3, "box", "{}"))),
            deltaWhole = true,
        )
        host.sync(failClosed = true)

        val invBeforeHide = canvasView.invalidateCount
        canvasView.setSizeForTest(120, 300)
        host.sync()
        requireTrue(canvasView.invalidateCount > invBeforeHide) {
            "hiding one native view on resize while another stays visible must invalidate canvasView"
        }

        // Android draws the focus outline from layout bounds, even when the reported
        // accessibility node and the pixels have already been clipped.
        val viewport = rootLayout.getChildAt(0) as FrameLayout
        val child = viewport.getChildAt(0)
        val ancestor = s.nodes.getValue(1)
        ancestor.clipEnabled = true
        ancestor.clipX = 8f
        ancestor.clipY = 80f
        ancestor.clipW = 40f
        ancestor.clipH = 20f
        s.nativeViewLayoutSeq++
        host.sync()
        fun frame(view: View): List<Int> = (view.layoutParams as FrameLayout.LayoutParams).run {
            listOf(leftMargin, topMargin, width, height)
        }
        requireEquals(listOf(8, 80, 40, 20), frame(viewport), "focus outline follows the visible strip")
        requireEquals(listOf(-8, -80, 100, 100), frame(child), "clip preserves the full widget")
        requireTrue(host.hasVisibleNativeViewAt(16f, 90f) && !host.hasVisibleNativeViewAt(16f, 70f)) {
            "only the visible strip receives input"
        }
        ancestor.clipEnabled = false
        s.nativeViewLayoutSeq++
        host.sync()
        requireEquals(listOf(0, 0, 100, 100), frame(viewport), "removing the clip restores focus bounds")
        requireEquals(listOf(0, 0, 100, 100), frame(child), "removing the clip restores the child origin")
        requireTrue(child.parent === viewport && viewport.parent === rootLayout) { "clip changes retain the mount" }

        val invBeforeExclShift = canvasView.invalidateCount
        s.nodes[4]!!.x = 60f
        s.nativeViewLayoutSeq++
        host.sync()
        requireTrue(canvasView.invalidateCount > invBeforeExclShift) {
            "changing canvasPunchExclusions alone must invalidate canvasView"
        }

        val invBeforeReveal = canvasView.invalidateCount
        canvasView.setSizeForTest(300, 300)
        host.sync()
        requireTrue(canvasView.invalidateCount > invBeforeReveal) {
            "revealing one native view on resize while another stays visible must invalidate canvasView"
        }
        host.onDestroy()
    }

    private fun testReusedBindingGatesSynchronousEventsByFreshDisabledState() {
        val ctx = Context().apply { resources.displayMetrics.density = 1f }
        val rootLayout = FrameLayout(ctx)
        val canvasView = ExactCanvasView(ctx).apply { setSizeForTest(200, 200) }
        rootLayout.addView(canvasView)
        val s = SceneState().apply { trackNativeViews = true }
        addNode(s, 1, w = 200f, h = 200f, children = intArrayOf(2))
        val nv = addNode(s, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 100f, h = 80f)
        s.roots = intArrayOf(1)
        s.nativeViewIds = hashSetOf(2)

        var createCount = 0
        val emitted = ArrayList<String>()
        val mc = ExactModuleContext(ctx, postDelayedHook = { _, _ -> }, removeCallbacksHook = {}, postMainHook = { it() })
        val mod = object : ExactModule(mc) {
            override val views: Map<String, ExactNativeFactory> = mapOf(
                "box" to ExactNativeFactory { _, _, ev ->
                    createCount++
                    if (createCount == 2) ev.change("v1")
                    object : ExactNativeInstance(ev) {
                        override val view = View(ctx)
                        override fun setProps(props: Map<String, String>) {}
                    }
                },
            )
        }
        val host = ExactNativeViewHost(
            context = ctx,
            packageName = "dev.exact.test",
            rootLayout = rootLayout,
            scene = s,
            canvasView = canvasView,
            onNativeEvent = { _, _, _, _, payload -> emitted.add(payload) },
            moduleFactory = { mod },
            moduleContext = mc,
        )
        host.applyTail(encodeExnvTail(true, listOf(Triple(2, "box", "{}"))), deltaWhole = true)
        host.sync(failClosed = true)
        requireEquals(0, emitted.size, "first mount emitted no events")

        nv.generation = 2
        nv.flags = FLAG_DISABLED
        s.nativeViewLayoutSeq++
        host.sync(failClosed = false)
        requireEquals(2, createCount, "reused binding recreated instance for new generation")
        requireEquals(
            0,
            emitted.size,
            "synchronous event emitted during recreated mount must respect fresh FLAG_DISABLED",
        )
        host.onDestroy()
    }

    private fun testDuplicateMountedViewRejectedAcrossSameAndSheetHosts() {
        val ctx = Context().apply { resources.displayMetrics.density = 1f }
        val rootLayout = FrameLayout(ctx)
        val canvasView = ExactCanvasView(ctx).apply { setSizeForTest(300, 300) }
        rootLayout.addView(canvasView)
        val sharedChildView = View(ctx)
        val s = SceneState().apply { trackNativeViews = true }
        val root = addNode(s, 1, w = 300f, h = 300f, children = intArrayOf(2))
        addNode(s, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 100f, h = 80f)
        s.roots = intArrayOf(1)
        s.nativeViewIds = hashSetOf(2)

        val mc = ExactModuleContext(ctx, postDelayedHook = { _, _ -> }, removeCallbacksHook = {}, postMainHook = { it() })
        val mod = object : ExactModule(mc) {
            override val views: Map<String, ExactNativeFactory> = mapOf(
                "dup" to ExactNativeFactory { _, _, ev ->
                    object : ExactNativeInstance(ev) {
                        override val view = sharedChildView
                        override fun setProps(props: Map<String, String>) {}
                    }
                },
            )
        }
        val host = ExactNativeViewHost(
            context = ctx,
            packageName = "dev.exact.test",
            rootLayout = rootLayout,
            scene = s,
            canvasView = canvasView,
            onNativeEvent = { _, _, _, _, _ -> },
            moduleFactory = { mod },
            moduleContext = mc,
        )
        host.applyTail(encodeExnvTail(true, listOf(Triple(2, "dup", "{}"))), deltaWhole = true)
        host.sync(failClosed = true)
        val originalParent = sharedChildView.parent
        requireTrue(originalParent is ExactNativeContainer) { "node 2 mounted sharedChildView" }

        addNode(s, 3, parentId = 1, kind = KIND_NATIVE_VIEW, x = 120f, y = 0f, w = 100f, h = 80f)
        root.children = intArrayOf(2, 3)
        s.nativeViewIds = hashSetOf(2, 3)
        s.nativeViewTopologySeq++
        host.applyTail(encodeExnvTail(false, listOf(Triple(3, "dup", "{}"))), deltaWhole = false)
        var sameHostErr: Throwable? = null
        try {
            host.sync(failClosed = true)
        } catch (t: Throwable) {
            sameHostErr = t
        }
        requireTrue(sameHostErr != null) { "duplicate View across sibling native views must fail closed" }
        requireTrue(sharedChildView.parent === originalParent) {
            "rejecting duplicate View must leave node 2's mounted View attached"
        }

        s.nodes.remove(3)
        addNode(s, 10, parentId = 1, w = 200f, h = 200f, flags = FLAG_DIALOG_ROOT, children = intArrayOf(11))
        addNode(s, 11, parentId = 10, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 100f, h = 80f)
        root.children = intArrayOf(2, 10)
        s.nativeViewIds = hashSetOf(2, 11)
        s.nativeViewTopologySeq++
        val sheetCard = FrameLayout(ctx)
        val sheetCanvas = ExactCanvasView(ctx).apply {
            setSizeForTest(200, 200)
            renderRootOverride = 10
        }
        sheetCard.addView(sheetCanvas)
        val sheetHost = host.createSheetHost(sheetCard, sheetCanvas)
        host.applyTail(encodeExnvTail(true, listOf(Triple(2, "dup", "{}"), Triple(11, "dup", "{}"))), deltaWhole = true)
        var sheetErr: Throwable? = null
        try {
            sheetHost.sync(failClosed = true)
        } catch (t: Throwable) {
            sheetErr = t
        }
        requireTrue(sheetErr != null) { "duplicate View across main and sheet hosts must fail closed" }
        requireTrue(sharedChildView.parent === originalParent) {
            "rejecting cross-host duplicate View must leave main host's View attached"
        }
        sheetHost.onDestroy()
        host.onDestroy()
    }

    private fun testClippedAccessibilityBounds() {
        val root = ExactNativeContainer(Context())
        root.setScreenLocForTest(169, -129)
        val binding = NativeBinding(7, root, 1)
        binding.clipRect = android.graphics.Rect(0, 504, 825, 550)
        val node = android.view.accessibility.AccessibilityNodeInfo.obtain()
        node.setBoundsInScreen(android.graphics.Rect(169, 0, 994, 421))
        binding.clipAccessibility(node)
        val actual = android.graphics.Rect()
        node.getBoundsInScreen(actual)
        requireEquals(android.graphics.Rect(169, 375, 994, 421), actual, "only the exposed QR strip is accessible")
        node.setBoundsInScreen(android.graphics.Rect(200, 40, 375, 140))
        node.isVisibleToUser = true
        binding.clipAccessibility(node)
        requireEquals(false, node.isVisibleToUser, "fully clipped virtual child must leave accessibility")
    }

    private fun testLatestSamplesOnlyPublishOncePerFrame() {
        val work = ArrayList<() -> Unit>()
        val received = ArrayList<Byte>()
        lateinit var ack: kotlin.coroutines.Continuation<Unit>
        val samples = LatestSamples({ work.add(it) }) { bytes ->
            received.add(bytes.single())
            kotlin.coroutines.suspendCoroutine { ack = it }
        }
        samples.offer(byteArrayOf(1))
        samples.offer(byteArrayOf(2))
        requireEquals(1, work.size, "one frame for a burst")
        work.removeAt(0)()
        requireEquals(listOf<Byte>(2), received, "newest sample wins")
        samples.offer(byteArrayOf(3))
        samples.offer(byteArrayOf(4))
        requireEquals(0, work.size, "bounded while owner is busy")
        ack.resumeWith(Result.success(Unit))
        work.removeAt(0)()
        requireEquals(listOf<Byte>(2, 4), received, "next frame takes the newest buffered value")
        ack.resumeWith(Result.success(Unit))
        samples.offer(byteArrayOf(5))
        samples.finish()
        received.add(6)
        work.removeAt(0)()
        requireEquals(listOf<Byte>(2, 4, 6), received, "a late frame cannot overwrite the terminal reply")
        requireTrue(runCatching { samples.offer(byteArrayOf(7)) }.isFailure) { "retired producer must stop" }
    }

    private fun testDetachedTouchTarget() {
        val ctx = Context()
        for (removeAll in listOf(false, true)) {
            val parent = FrameLayout(ctx)
            val actions = mutableListOf<Int>()
            val view = object : View(ctx) {
                override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
                    actions.add(ev.actionMasked)
                    return true
                }
            }
            parent.addView(view)
            fun send(action: Int) = parent.dispatchTouchEvent(MotionEvent.obtain(0, 0, action, 0f, 0f, 0))
            send(MotionEvent.ACTION_DOWN)
            if (removeAll) parent.removeAllViews() else parent.removeView(view)
            send(MotionEvent.ACTION_UP)
            requireEquals(listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_CANCEL), actions, "detach cancels touch")
        }
    }

    private fun testPresentationCodesAndRetirement() {
        val gate = ExactPresentationGate()
        requireEquals(false, gate.acquire(1, 1, 0), "no presentation before resume")
        gate.resume()
        requireEquals(false, gate.acquire(1, 0, 0), "no activation from a background resource")
        requireEquals(true, gate.acquire(1, 1, 0), "admit one active presentation")
        requireEquals(false, gate.acquire(2, 2, 0), "second presentation while busy")
        val permission = gate.begin(1, "camera")
        requireEquals(false, gate.take(permission, null), "activity cannot answer permission")
        requireEquals(false, gate.take(permission, "location"), "wrong permission")
        requireEquals(true, gate.take(permission, "camera"), "matching permission")
        requireEquals(false, gate.take(permission, "camera"), "duplicate permission answer")
        val first = gate.begin(1, null)
        requireEquals(false, gate.release(2), "foreign cancellation")
        requireEquals(true, gate.release(1), "cancel the presentation")
        requireEquals(false, gate.acquire(2, 1, 0), "spent activation")
        requireEquals(true, gate.acquire(3, 3, 0), "fresh activation")
        val second = gate.begin(3, null)
        requireEquals(false, gate.take(first, null), "late result cannot answer next activation")
        requireEquals(true, gate.take(second, null), "only the correct request code settles")
        requireEquals(false, gate.take(second, null), "second completion refused")
        val work = mutableListOf<() -> Unit>()
        val lease = ExactModuleContext(postMainHook = { work.add(it) })
        val calls = mutableMapOf(3L to lease)
        var successes = 0
        lease.postMain { runCatching { lease.ifCurrent(3, calls) { successes++ } } }
        gate.pause()
        gate.deliverWhenResumed(calls) { successes++ }
        calls.remove(3L)
        work.single().invoke()
        gate.resume()
        requireEquals(0, successes, "queued command and buffered result lost their lease")
        gate.release(3)
        requireEquals(false, gate.acquire(4, 4, 0), "queued intent must not cross foreground generation")
        val recreated = ExactPresentationGate()
        recreated.restore(gate.nextCode)
        recreated.resume()
        requireEquals(true, recreated.acquire(1, 1, 0), "new activity gets a new session")
        val next = recreated.begin(1, "camera")
        requireEquals(false, recreated.take(permission, "camera"), "late result after recreation")
        requireEquals(true, recreated.cancelPermission(next), "empty grant list consumes request once")
        requireEquals(false, recreated.cancelPermission(next), "duplicate empty grant list")
    }

    private fun testUnsupportedSurfacePlacementAndRetry() {
        val ctx = Context()
        val root = FrameLayout(ctx)
        val canvas = ExactCanvasView(ctx).apply { setSizeForTest(300, 300) }
        root.addView(canvas)
        val scene = SceneState().apply { trackNativeViews = true }
        val node = addNode(scene, 1, kind = KIND_NATIVE_VIEW)
        scene.roots = intArrayOf(1)
        scene.nativeViewIds = hashSetOf(1)
        val mc = ExactModuleContext(androidContext = ctx, postMainHook = { it() })
        val mounted = ArrayList<ExactNativeInstance>()
        val events = ArrayList<String>()
        var destroyed = 0
        val provider = object : ExactModule(mc) {
            override val views = mapOf(
                "camera" to ExactNativeFactory(separateSurface = true) { _, _, emitter ->
                    object : ExactNativeInstance(emitter) {
                        override val view = View(ctx)
                        override fun setProps(props: Map<String, String>) {}
                        override fun destroy() { destroyed++ }
                    }.also { mounted.add(it) }
                },
            )
        }
        val host = ExactNativeViewHost(ctx, "dev.exact.test", root, scene, canvas,
            onNativeEvent = { _, _, _, _, payload -> events.add(payload) },
            moduleFactory = { provider }, moduleContext = mc)
        var targets: CommandTargets = emptyMap()
        host.shared.onRetry = { targets = it }
        host.applyTail(encodeExnvTail(true, listOf(Triple(1, "camera", """{"@exact:id":"preview"}"""))), deltaWhole = true)
        fun opacity(value: Float) {
            node.opacity = value
            scene.nativeViewLayoutSeq++
            host.sync(failClosed = true)
        }
        opacity(0.5f)
        requireEquals(0, mounted.size, "refuse an unsupported initial placement before creation")
        val container = (root.getChildAt(0) as NativeViewport).container
        opacity(1f)
        (container.getChildAt(0) as android.widget.Button).performClick()
        requireEquals(1, mounted.size, "retry mounts a fresh instance")
        val first = targets.getValue("camera" to "preview")
        opacity(0.5f)
        mounted.first().events.message("late")
        requireEquals(1, destroyed, "retire a live surface on unsupported placement")
        requireEquals(2, events.size, "a retired instance cannot emit through the fallback")
        requireTrue(events.all { "presentationFailed" in it }) { "expected a typed presentation failure" }
        opacity(1f)
        (container.getChildAt(0) as android.widget.Button).performClick()
        requireEquals(2, mounted.size, "retry after transition")
        requireTrue(first.first !== targets.getValue("camera" to "preview").first) { "retry republishes command targets" }
        mounted.first().events.message("retired")
        mounted.last().events.message("replacement")
        requireEquals(listOf("replacement"), events.drop(2), "only fresh mount may emit after retry")
        val key = "camera" to "preview"
        val active = mounted.last()
        val binding = host.shared.mountedInstances.getValue(active) as NativeBinding
        binding.isHidden = true
        requireTrue(key !in host.captureCommandTargets()) { "hidden targets must not shadow a visible command" }
        binding.isHidden = false
        val token = host.captureCommandTargets().getValue(key).first
        fun props(json: String) {
            host.applyTail(encodeExnvTail(false, listOf(Triple(1, "camera", json))), deltaWhole = false)
            host.sync(failClosed = true)
        }
        props("{}")
        requireTrue(key !in host.captureCommandTargets()) { "removed command target" }
        props("""{"@exact:id":"preview"}""")
        requireTrue(host.captureCommandTargets().getValue(key).first !== token) { "reused ID must get a fresh token" }
        host.onDestroy()
    }

    private fun testModuleAfterDelayClamped() {
        val ctx = Context()
        var recordedDelayMs = -1L
        val mc = ExactModuleContext(
            androidContext = ctx,
            postDelayedHook = { delayMs, _ -> recordedDelayMs = delayMs },
            removeCallbacksHook = {},
            postMainHook = { it() },
        )
        mc.after(1e300) {}
        requireEquals(31_536_000_000L, recordedDelayMs, "huge finite after() delay clamps cleanly to 1 year in ms")
        mc.close()

        val msg = "Intrinsic size must be finite and positive"
        val log = ExactNativeViewHost.formatNativeViewErrorLog("x-box", "event", UnsupportedOperationException(msg))
        requireTrue(log.contains(msg)) {
            "intrinsicSize remediation hint preserved in allowlisted diagnostic: $log"
        }
    }

    private fun testHiddenOccludedNativeViewSkipsPreLayerAndLeafPunchAndDialogScoping() {
        val ctx = Context().apply { resources.displayMetrics.density = 1f }
        val rootLayout = FrameLayout(ctx)
        val canvasView = ExactCanvasView(ctx).apply { setSizeForTest(300, 300) }
        rootLayout.addView(canvasView)
        val s = SceneState().apply { trackNativeViews = true }
        addNode(s, 1, w = 300f, h = 300f, children = intArrayOf(2, 10)).bgColor = 0xFFFFFFFF.toInt()
        val group = addNode(s, 2, parentId = 1, w = 300f, h = 200f, opacity = 0.5f, children = intArrayOf(3, 4, 5))
        addNode(s, 3, parentId = 2, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 100f, h = 100f)
        addNode(s, 4, parentId = 2, kind = KIND_NATIVE_VIEW, x = 150f, y = 0f, w = 100f, h = 100f)
        val cover = addNode(s, 5, parentId = 2, x = 50f, y = 0f, w = 50f, h = 100f).apply {
            bgColor = 0xFFFF0000.toInt()
        }
        addNode(s, 10, parentId = 1, w = 200f, h = 200f, flags = FLAG_DIALOG_ROOT, children = intArrayOf(11))
        addNode(s, 11, parentId = 10, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 80f, h = 80f)
        s.roots = intArrayOf(1)
        s.nativeViewIds = hashSetOf(3, 4, 11)

        val mc = ExactModuleContext(ctx, postDelayedHook = { _, _ -> }, removeCallbacksHook = {}, postMainHook = { it() })
        val mod = object : ExactModule(mc) {
            override val views: Map<String, ExactNativeFactory> = mapOf(
                "box" to ExactNativeFactory { _, _, ev ->
                    object : ExactNativeInstance(ev) {
                        override val view = View(ctx)
                        override fun setProps(props: Map<String, String>) {}
                    }
                },
            )
        }
        val host = ExactNativeViewHost(
            context = ctx,
            packageName = "dev.exact.test",
            rootLayout = rootLayout,
            scene = s,
            canvasView = canvasView,
            onNativeEvent = { _, _, _, _, _ -> },
            moduleFactory = { mod },
            moduleContext = mc,
        )
        host.applyTail(
            encodeExnvTail(true, listOf(Triple(3, "box", "{}"), Triple(4, "box", "{}"), Triple(11, "box", "{}"))),
            deltaWhole = true,
        )
        host.sync(failClosed = true)

        requireEquals(true, host.isNativeViewAncestor(2), "translucent group with visible native views is ancestor")
        val partialPunched = ArrayList<Int>()
        host.punchNativeViewDescendants(Canvas(), group, 300f, 200f, 1f, 300f, 0, { null }) { _, n, _, _ ->
            partialPunched.add(n.id)
        }
        requireEquals(listOf(3, 4), partialPunched, "partial overlap punches both visible native views")

        cover.x = 0f
        cover.width = 100f
        s.nativeViewLayoutSeq++
        host.sync()
        requireEquals(true, host.isNativeViewAncestor(2), "group stays ancestor while sibling native view 4 is visible")
        requireEquals(
            ExactCanvasView.PUNCH_SKIP_HIDDEN,
            canvasView.nativeViewPunchClipOut?.invoke(Canvas(), 3, 1f, 100f, 100f),
            "fully occluded hidden native view returns PUNCH_SKIP_HIDDEN so leaf punch is skipped",
        )
        val mixedPunched = ArrayList<Int>()
        host.punchNativeViewDescendants(Canvas(), group, 300f, 200f, 1f, 300f, 0, { null }) { _, n, _, _ ->
            mixedPunched.add(n.id)
        }
        requireEquals(listOf(4), mixedPunched, "pre-layer punch skips fully occluded native view 3 while punching 4")

        cover.width = 250f
        s.nativeViewLayoutSeq++
        host.sync()
        requireEquals(false, host.isNativeViewAncestor(2), "group with only hidden native views is not a visible ancestor")
        requireEquals(false, host.isNativeViewAncestor(1), "dialog-contained native view 11 never pollutes main root ancestor set")
        host.onDestroy()
    }

    private fun testDisabledNativeViewBlocksTouchClickThrough() {
        val s = SceneState().apply { trackNativeViews = true }
        addNode(s, 1, w = 200f, h = 200f, children = intArrayOf(2, 3))
        addNode(s, 2, parentId = 1, kind = KIND_BUTTON, x = 0f, y = 0f, w = 100f, h = 100f, flags = FLAG_PRESSABLE)
        addNode(s, 3, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 100f, h = 100f, flags = FLAG_DISABLED)
        s.roots = intArrayOf(1)
        val hit = hitTestScene(s, 0, { null }, 50f, 50f, nativeViewsEnabled = true)
        requireEquals(0, hit.nativeViewId, "disabled native view does not claim nativeViewId")
        requireEquals(0, hit.pressableId, "disabled native view with bgColor==0 blocks click-through to earlier button")
        requireEquals(true, hit.hitAny, "disabled native view claims hitAny")
    }

    private fun testDuplicateInstanceRejectedWithoutDestroyingOwnerAndCancelExceptionRedacted() {
        val ctx = Context().apply { resources.displayMetrics.density = 1f }
        val rootLayout = FrameLayout(ctx)
        val canvasView = ExactCanvasView(ctx).apply { setSizeForTest(300, 300) }
        rootLayout.addView(canvasView)
        val s = SceneState().apply { trackNativeViews = true }
        val root = addNode(s, 1, w = 300f, h = 300f, children = intArrayOf(2))
        val n2 = addNode(s, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 100f, h = 80f)
        s.roots = intArrayOf(1)
        s.nativeViewIds = hashSetOf(2)

        var destroyCalls = 0
        val cancelThrowingView = object : View(ctx) {
            override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
                if (ev.action == MotionEvent.ACTION_CANCEL) {
                    throw IllegalStateException("secret_cancel_token_77")
                }
                return true
            }
        }
        var sharedInst: ExactNativeInstance? = null
        val mc = ExactModuleContext(ctx, postDelayedHook = { _, _ -> }, removeCallbacksHook = {}, postMainHook = { it() })
        val mod = object : ExactModule(mc) {
            override val views: Map<String, ExactNativeFactory> = mapOf(
                "same-inst" to ExactNativeFactory { _, _, ev ->
                    sharedInst ?: object : ExactNativeInstance(ev) {
                        override val view = cancelThrowingView
                        override fun setProps(props: Map<String, String>) {}
                        override fun destroy() {
                            destroyCalls++
                        }
                    }.also { sharedInst = it }
                },
            )
        }
        val host = ExactNativeViewHost(
            context = ctx,
            packageName = "dev.exact.test",
            rootLayout = rootLayout,
            scene = s,
            canvasView = canvasView,
            onNativeEvent = { _, _, _, _, _ -> },
            moduleFactory = { mod },
            moduleContext = mc,
        )
        host.applyTail(encodeExnvTail(true, listOf(Triple(2, "same-inst", "{}"))), deltaWhole = true)
        host.sync(failClosed = true)
        val origParent = cancelThrowingView.parent
        requireTrue(origParent is ExactNativeContainer) { "node 2 mounted sharedInst" }

        addNode(s, 3, parentId = 1, kind = KIND_NATIVE_VIEW, x = 120f, y = 0f, w = 100f, h = 80f)
        root.children = intArrayOf(2, 3)
        s.nativeViewIds = hashSetOf(2, 3)
        s.nativeViewTopologySeq++
        host.applyTail(encodeExnvTail(false, listOf(Triple(3, "same-inst", "{}"))), deltaWhole = false)
        var dupInstErr: Throwable? = null
        try {
            host.sync(failClosed = true)
        } catch (t: Throwable) {
            dupInstErr = t
        }
        requireTrue(dupInstErr != null) { "duplicate ExactNativeInstance must fail closed" }
        requireTrue(dupInstErr?.message?.contains("ExactNativeInstance already mounted by another native view") == true) {
            "duplicate ExactNativeInstance diagnostic preserved: ${dupInstErr?.message}"
        }
        requireEquals(0, destroyCalls, "rejecting duplicate ExactNativeInstance must NOT destroy node 2's live instance")
        requireTrue(cancelThrowingView.parent === origParent) { "node 2 view stays attached" }

        s.nodes.remove(3)
        root.children = intArrayOf(2)
        s.nativeViewIds = hashSetOf(2)
        s.nativeViewTopologySeq++
        host.applyTail(encodeExnvTail(true, listOf(Triple(2, "same-inst", "{}"))), deltaWhole = true)
        val container = origParent as ExactNativeContainer
        val down = MotionEvent.obtain(10L, 10L, MotionEvent.ACTION_DOWN, 10f, 10f, 0)
        container.dispatchTouchEvent(down)
        n2.flags = FLAG_DISABLED
        s.nativeViewLayoutSeq++
        val pubErr = host.publishScene(rev = 2L, whole = false, onCanvasUpdated = {}, onSyncDialogs = {})
        requireEquals(null, pubErr, "throwing child ACTION_CANCEL during disable sync is caught and sanitized cleanly")
        host.onDestroy()
    }

    private fun testSanitizedActionCancelAcrossHidePointerNonePlatformAndScrollHandoff() {
        val ctx = Context().apply { resources.displayMetrics.density = 1f }
        val rootLayout = FrameLayout(ctx)
        val canvasView = ExactCanvasView(ctx).apply { setSizeForTest(300, 300) }
        rootLayout.addView(canvasView)
        val s = SceneState().apply { trackNativeViews = true }
        val scroll = addNode(s, 1, w = 300f, h = 300f, flags = FLAG_SCROLLS, children = intArrayOf(2)).apply {
            contentHeight = 1200f
        }
        val n2 = addNode(s, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 120f, h = 100f)
        s.roots = intArrayOf(1)
        s.nativeViewIds = hashSetOf(2)

        var cancelCalls = 0
        val hostileView = object : View(ctx) {
            override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
                if (ev.actionMasked == MotionEvent.ACTION_CANCEL) {
                    cancelCalls++
                    throw IllegalStateException("secret_cancel_99")
                }
                return true
            }
        }
        val mc = ExactModuleContext(ctx, postDelayedHook = { _, _ -> }, removeCallbacksHook = {}, postMainHook = { it() })
        val mod = object : ExactModule(mc) {
            override val views: Map<String, ExactNativeFactory> = mapOf(
                "hostile" to ExactNativeFactory { _, _, ev ->
                    object : ExactNativeInstance(ev) {
                        override val view = hostileView
                        override fun setProps(props: Map<String, String>) {}
                        override fun destroy() {}
                    }
                },
            )
        }
        val host = ExactNativeViewHost(
            context = ctx,
            packageName = "dev.exact.test",
            rootLayout = rootLayout,
            scene = s,
            canvasView = canvasView,
            onNativeEvent = { _, _, _, _, _ -> },
            moduleFactory = { mod },
            moduleContext = mc,
        )
        host.applyTail(encodeExnvTail(true, listOf(Triple(2, "hostile", "{}"))), deltaWhole = true)
        host.sync(failClosed = true)
        val container = hostileView.parent as ExactNativeContainer

        // (a) Throwing ACTION_CANCEL during hideBinding is caught cleanly.
        container.dispatchTouchEvent(MotionEvent.obtain(10L, 10L, MotionEvent.ACTION_DOWN, 20f, 20f, 0))
        addNode(s, 3, parentId = 1, kind = KIND_BOX, x = 0f, y = 0f, w = 120f, h = 100f).apply {
            bgColor = 0xFF000000.toInt()
        }
        scroll.children = intArrayOf(2, 3)
        s.nativeViewTopologySeq++
        s.nativeViewLayoutSeq++
        host.sync(failClosed = true)
        requireEquals(1, cancelCalls, "hideBinding dispatched ACTION_CANCEL to hostile child")

        // Uncover and test (b) pointer-events: none.
        s.nodes.remove(3)
        scroll.children = intArrayOf(2)
        s.nativeViewTopologySeq++
        s.nativeViewLayoutSeq++
        host.sync(failClosed = true)
        container.dispatchTouchEvent(MotionEvent.obtain(20L, 20L, MotionEvent.ACTION_DOWN, 20f, 20f, 0))
        n2.textFlags = 32
        s.nativeViewLayoutSeq++
        host.sync(failClosed = true)
        requireEquals(2, cancelCalls, "pointer-events: none dispatched ACTION_CANCEL cleanly")

        // Clear pointer-events: none and test (c) platform ACTION_CANCEL.
        n2.textFlags = 0
        s.nativeViewLayoutSeq++
        host.sync(failClosed = true)
        container.dispatchTouchEvent(MotionEvent.obtain(30L, 30L, MotionEvent.ACTION_DOWN, 20f, 20f, 0))
        val platformCancelResult = container.dispatchTouchEvent(
            MotionEvent.obtain(30L, 31L, MotionEvent.ACTION_CANCEL, 20f, 20f, 0),
        )
        requireEquals(false, platformCancelResult, "throwing platform ACTION_CANCEL caught and returns false")
        requireEquals(3, cancelCalls, "platform ACTION_CANCEL invoked child once")

        // (d) Scroll handoff: set handedOffToCanvas before cancelActiveTouch so canvas never keeps orphaned DOWN.
        val forwarded = ArrayList<Int>()
        container.forwardTouchToCanvas = { ev ->
            forwarded.add(ev.actionMasked)
            true
        }
        val d = MotionEvent.obtain(40L, 40L, MotionEvent.ACTION_DOWN, 20f, 20f, 0).apply { setRawForTest(20f, 20f) }
        requireTrue(container.dispatchTouchEvent(d)) { "child handles initial DOWN" }
        val m = MotionEvent.obtain(40L, 45L, MotionEvent.ACTION_MOVE, 20f, 80f, 0).apply { setRawForTest(20f, 80f) }
        requireTrue(container.dispatchTouchEvent(m)) { "scroll handoff forwards MOVE despite throwing cancel" }
        val u = MotionEvent.obtain(40L, 50L, MotionEvent.ACTION_UP, 20f, 90f, 0).apply { setRawForTest(20f, 90f) }
        requireTrue(container.dispatchTouchEvent(u)) { "subsequent UP forwards to canvas (handedOffToCanvas active)" }
        requireEquals(4, cancelCalls, "scroll handoff cancelled hostile child")
        requireEquals(
            listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE, MotionEvent.ACTION_UP),
            forwarded,
            "canvas receives complete DOWN -> MOVE -> UP stream without orphaned DOWN",
        )
        host.onDestroy()
    }

    private fun testDisabledVisibleNativeViewBlocksWorldHostFallthrough() {
        val ctx = Context().apply { resources.displayMetrics.density = 1f }
        val rootLayout = FrameLayout(ctx)
        val canvasView = ExactCanvasView(ctx).apply { setSizeForTest(300, 300) }
        rootLayout.addView(canvasView)
        val s = SceneState().apply { trackNativeViews = true }
        val root = addNode(s, 1, w = 300f, h = 300f, children = intArrayOf(2))
        val n2 = addNode(s, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 10f, y = 10f, w = 100f, h = 80f, flags = FLAG_DISABLED)
        s.roots = intArrayOf(1)
        s.nativeViewIds = hashSetOf(2)

        val mc = ExactModuleContext(ctx, postDelayedHook = { _, _ -> }, removeCallbacksHook = {}, postMainHook = { it() })
        val mod = object : ExactModule(mc) {
            override val views: Map<String, ExactNativeFactory> = mapOf(
                "box" to ExactNativeFactory { _, _, ev ->
                    object : ExactNativeInstance(ev) {
                        override val view = View(ctx)
                        override fun setProps(props: Map<String, String>) {}
                        override fun destroy() {}
                    }
                },
            )
        }
        val host = ExactNativeViewHost(
            context = ctx,
            packageName = "dev.exact.test",
            rootLayout = rootLayout,
            scene = s,
            canvasView = canvasView,
            onNativeEvent = { _, _, _, _, _ -> },
            moduleFactory = { mod },
            moduleContext = mc,
        )
        host.applyTail(encodeExnvTail(true, listOf(Triple(2, "box", "{}"))), deltaWhole = true)
        host.sync(failClosed = true)
        requireTrue(host.hasVisibleNativeViewAt(50f, 50f)) {
            "visible disabled native view must claim hit so canvas does not leak tap to ExactWorldHost"
        }
        requireTrue(!host.hasVisibleNativeViewAt(200f, 200f)) { "outside tap passes through" }

        n2.textFlags = 32
        s.nativeViewLayoutSeq++
        host.sync(failClosed = true)
        requireTrue(!host.hasVisibleNativeViewAt(50f, 50f)) { "pointer-events: none passes through" }

        n2.textFlags = 0
        n2.inert = true
        s.nativeViewLayoutSeq++
        host.sync(failClosed = true)
        requireTrue(!host.hasVisibleNativeViewAt(50f, 50f)) { "inert native view passes through" }

        n2.inert = false
        addNode(s, 3, parentId = 1, kind = KIND_BOX, x = 10f, y = 10f, w = 100f, h = 80f).apply {
            bgColor = 0xFF000000.toInt()
        }
        root.children = intArrayOf(2, 3)
        s.nativeViewTopologySeq++
        s.nativeViewLayoutSeq++
        host.sync(failClosed = true)
        requireTrue(!host.hasVisibleNativeViewAt(50f, 50f)) { "occluded hidden native view does not claim hit" }
        host.onDestroy()
    }

    private fun testCoveredIncomingRouteNativeViewDetectedBySpecAncestorCheckNotVisibleCheck() {
        val ctx = Context().apply { resources.displayMetrics.density = 1f }
        val rootLayout = FrameLayout(ctx)
        val canvasView = ExactCanvasView(ctx).apply { setSizeForTest(300, 300) }
        rootLayout.addView(canvasView)
        val s = SceneState().apply { trackNativeViews = true }
        addNode(s, 1, w = 300f, h = 300f, flags = FLAG_COVERED, children = intArrayOf(2))
        addNode(s, 2, parentId = 1, kind = KIND_NATIVE_VIEW, w = 100f, h = 100f)
        addNode(s, 3, w = 300f, h = 300f)
        addNode(s, 4, w = 300f, h = 300f, flags = FLAG_DIALOG_ROOT, children = intArrayOf(5))
        addNode(s, 5, parentId = 4, kind = KIND_NATIVE_VIEW, w = 80f, h = 80f)
        s.roots = intArrayOf(1, 3, 4)
        s.nativeViewIds = hashSetOf(2, 5)

        val mc = ExactModuleContext(ctx, postDelayedHook = { _, _ -> }, removeCallbacksHook = {}, postMainHook = { it() })
        val mod = object : ExactModule(mc) {
            override val views: Map<String, ExactNativeFactory> = mapOf(
                "box" to ExactNativeFactory { _, _, ev ->
                    object : ExactNativeInstance(ev) {
                        override val view = View(ctx)
                        override fun setProps(props: Map<String, String>) {}
                        override fun destroy() {}
                    }
                },
            )
        }
        val host = ExactNativeViewHost(
            context = ctx,
            packageName = "dev.exact.test",
            rootLayout = rootLayout,
            scene = s,
            canvasView = canvasView,
            onNativeEvent = { _, _, _, _, _ -> },
            moduleFactory = { mod },
            moduleContext = mc,
        )
        host.applyTail(
            encodeExnvTail(true, listOf(Triple(2, "box", "{}"), Triple(5, "box", "{}"))),
            deltaWhole = true,
        )
        host.sync(failClosed = true)

        requireEquals(false, host.isNativeViewAncestor(1), "covered route excluded from visible draw/cache ancestor set")
        requireEquals(true, host.isAnyNativeViewSpecAncestor(1), "covered incoming route detected for Predictive Back")
        requireEquals(true, host.isAnyNativeViewSpecAncestor(2), "covered incoming native leaf detected for Predictive Back")
        requireEquals(false, host.isAnyNativeViewSpecAncestor(3), "active plain route has no native views")
        requireEquals(false, host.isAnyNativeViewSpecAncestor(4), "dialog root excluded from main-canvas spec ancestor check")
        requireEquals(false, host.isAnyNativeViewSpecAncestor(5), "dialog native leaf excluded from main-canvas spec ancestor check")
        requireTrue(canvasView.nativeViewSpecAncestorCheck?.invoke(1) == true) {
            "host wires nativeViewSpecAncestorCheck on canvasView"
        }
        host.onDestroy()
        requireEquals(null, canvasView.nativeViewSpecAncestorCheck, "onDestroy clears nativeViewSpecAncestorCheck")
    }

    private fun testPropagateClearsInGroupRespectsFullAndPartialOpaqueSiblings() {
        // Case A: Full opaque sibling Mid inside translucent G(0.5) covers earlier underlay V1 -> do NOT hoist CLEAR past G.
        val sFull = SceneState().apply { trackNativeViews = true }
        addNode(sFull, 1, w = 200f, h = 200f, children = intArrayOf(2)).apply { bgColor = 0xFF00AA00.toInt() }
        addNode(sFull, 2, parentId = 1, w = 100f, h = 100f, opacity = 0.5f, children = intArrayOf(3, 4, 5))
        addNode(sFull, 3, parentId = 2, kind = KIND_NATIVE_VIEW, w = 100f, h = 100f)
        addNode(sFull, 4, parentId = 2, kind = KIND_BOX, w = 100f, h = 100f).apply { bgColor = 0xFF0000FF.toInt() }
        addNode(sFull, 5, parentId = 2, kind = KIND_NATIVE_VIEW, w = 100f, h = 100f, opacity = 0.5f)
        sFull.roots = intArrayOf(1)
        val planFull = resolveNativeBackdropPlan(sFull, 5)
        val gIdxFull = planFull.layers.indexOfFirst { !it.isClear && it.groupChildren.isEmpty() && it.alpha < 0.999f }
        requireTrue(gIdxFull >= 1) { "translucent group layer present after root" }
        requireTrue(planFull.layers.subList(0, gIdxFull).none { it.isClear }) {
            "fully covered earlier underlay V1 must NOT hoist CLEAR before translucent group G"
        }

        // Case B: Partial opaque sibling Mid [0,0,50,100] inside G(0.5) -> hoisted CLEAR carries clipOut for Mid.
        val sPart = SceneState().apply { trackNativeViews = true }
        addNode(sPart, 1, w = 200f, h = 200f, children = intArrayOf(2)).apply { bgColor = 0xFF00AA00.toInt() }
        addNode(sPart, 2, parentId = 1, w = 100f, h = 100f, opacity = 0.5f, children = intArrayOf(3, 4, 5))
        addNode(sPart, 3, parentId = 2, kind = KIND_NATIVE_VIEW, w = 100f, h = 100f)
        addNode(sPart, 4, parentId = 2, kind = KIND_BOX, w = 50f, h = 100f).apply { bgColor = 0xFF0000FF.toInt() }
        addNode(sPart, 5, parentId = 2, kind = KIND_NATIVE_VIEW, w = 100f, h = 100f, opacity = 0.5f)
        sPart.roots = intArrayOf(1)
        val planPart = resolveNativeBackdropPlan(sPart, 5)
        val gIdxPart = planPart.layers.indexOfFirst { !it.isClear && it.groupChildren.isEmpty() && it.alpha < 0.999f }
        val hoisted = planPart.layers.subList(0, gIdxPart).filter { it.isClear }
        requireEquals(1, hoisted.size, "partially covered V1 hoists one CLEAR before G")
        requireEquals(1, hoisted[0].clipOut.size, "hoisted CLEAR clips out partial opaque sibling Mid")
        requireEquals(50f, hoisted[0].clipOut[0].rightDp, "clipOut matches Mid right bound")

        // Verify container dispatchDraw executes clipOutRect before the hoisted CLEAR op.
        val ctx = Context().apply { resources.displayMetrics.density = 1f }
        val container = ExactNativeContainer(ctx).apply {
            setSizeForTest(100, 100)
            setBackdropLayers(planPart.layers, 1f, planPart.needsRootSaveLayer, planPart.finalCutouts)
        }
        val canvas = Canvas()
        container.draw(canvas)
        val clipOutIdx = canvas.ops.indexOfFirst { it.op == "clipOutRect" && it.r == 50f }
        val clearIdx = canvas.ops.indexOfFirst { it.isClear }
        requireTrue(clipOutIdx >= 0 && clearIdx > clipOutIdx) {
            "hoisted CLEAR draws with Mid clipped out via clipOutRect (clipOutIdx=$clipOutIdx, clearIdx=$clearIdx)"
        }

        // Case C: Opaque Mid inside a nested translucent group G2(0.5) does NOT occlude outer V1 in G1(0.5).
        val sNested = SceneState().apply { trackNativeViews = true }
        addNode(sNested, 1, w = 200f, h = 200f, children = intArrayOf(2)).apply { bgColor = 0xFF00AA00.toInt() }
        addNode(sNested, 2, parentId = 1, w = 100f, h = 100f, opacity = 0.5f, children = intArrayOf(3, 4))
        addNode(sNested, 3, parentId = 2, kind = KIND_NATIVE_VIEW, w = 100f, h = 100f)
        addNode(sNested, 4, parentId = 2, w = 100f, h = 100f, opacity = 0.5f, children = intArrayOf(5, 6))
        addNode(sNested, 5, parentId = 4, kind = KIND_BOX, w = 100f, h = 100f).apply { bgColor = 0xFF0000FF.toInt() }
        addNode(sNested, 6, parentId = 4, kind = KIND_NATIVE_VIEW, w = 100f, h = 100f, opacity = 0.5f)
        sNested.roots = intArrayOf(1)
        val planNested = resolveNativeBackdropPlan(sNested, 6)
        val g1Idx = planNested.layers.indexOfFirst { !it.isClear && it.groupChildren.isEmpty() && it.alpha < 0.999f }
        val hoistedNested = planNested.layers.subList(0, g1Idx).filter { it.isClear }
        requireEquals(1, hoistedNested.size, "outer V1 still hoists CLEAR past G1 when Mid is inside translucent G2")
        requireEquals(0, hoistedNested[0].clipOut.size, "Mid inside translucent G2 does not clip out outer V1")

        // Case D: Earlier sibling translucent group SibG(0.5) -> [V1, Mid(opaque full)] before NV2(0.5).
        val sSib = SceneState().apply { trackNativeViews = true }
        addNode(sSib, 1, w = 200f, h = 200f, children = intArrayOf(2, 5)).apply { bgColor = 0xFF00AA00.toInt() }
        addNode(sSib, 2, parentId = 1, w = 100f, h = 100f, opacity = 0.5f, children = intArrayOf(3, 4))
        addNode(sSib, 3, parentId = 2, kind = KIND_NATIVE_VIEW, w = 100f, h = 100f)
        addNode(sSib, 4, parentId = 2, kind = KIND_BOX, w = 100f, h = 100f).apply { bgColor = 0xFF0000FF.toInt() }
        addNode(sSib, 5, parentId = 1, kind = KIND_NATIVE_VIEW, w = 100f, h = 100f, opacity = 0.5f)
        sSib.roots = intArrayOf(1)
        val planSib = resolveNativeBackdropPlan(sSib, 5)
        val sibGroupIdx = planSib.layers.indexOfFirst { it.groupChildren.isNotEmpty() }
        requireTrue(sibGroupIdx >= 1) { "sibling translucent group preserved" }
        requireTrue(planSib.layers.subList(0, sibGroupIdx).none { it.isClear }) {
            "fully covered V1 inside earlier sibling translucent group does not hoist CLEAR before SibG"
        }
    }

    private fun testStatefulCancelThrowDoesNotCrashNextDownGesture() {
        val ctx = Context().apply { resources.displayMetrics.density = 1f }
        var downCount = 0
        var cancelCount = 0
        val hostile = object : View(ctx) {
            override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
                return when (ev.actionMasked) {
                    MotionEvent.ACTION_DOWN -> {
                        downCount++
                        true
                    }
                    MotionEvent.ACTION_CANCEL -> {
                        cancelCount++
                        throw IllegalStateException("hostile_cancel_secret_123")
                    }
                    else -> true
                }
            }
        }
        val container = ExactNativeContainer(ctx).apply {
            logTag = "hostile"
            setSizeForTest(120, 120)
            addView(hostile)
        }
        // Gesture 1: DOWN accepted, then synthetic CANCEL throws; stateful ViewGroup must NOT retain target.
        requireTrue(container.dispatchTouchEvent(MotionEvent.obtain(10L, 10L, MotionEvent.ACTION_DOWN, 20f, 20f, 0))) {
            "first DOWN handled"
        }
        container.cancelActiveTouch()
        requireEquals(1, cancelCount, "first cancel invoked hostile child")

        // Gesture 2: next DOWN must succeed cleanly without re-sending cancel or propagating an uncaught throw.
        requireTrue(container.dispatchTouchEvent(MotionEvent.obtain(20L, 20L, MotionEvent.ACTION_DOWN, 20f, 20f, 0))) {
            "second DOWN succeeds after throwing CANCEL"
        }
        requireEquals(2, downCount, "second DOWN delivered to child")
        requireEquals(1, cancelCount, "no stale-target CANCEL retried on second DOWN")

        // Platform ACTION_CANCEL throws -> third DOWN still succeeds cleanly.
        requireEquals(
            false,
            container.dispatchTouchEvent(MotionEvent.obtain(20L, 25L, MotionEvent.ACTION_CANCEL, 20f, 20f, 0)),
            "platform ACTION_CANCEL throw is sanitized",
        )
        requireEquals(2, cancelCount, "platform cancel invoked hostile child")
        requireTrue(container.dispatchTouchEvent(MotionEvent.obtain(30L, 30L, MotionEvent.ACTION_DOWN, 20f, 20f, 0))) {
            "third DOWN succeeds after throwing platform CANCEL"
        }
        requireEquals(3, downCount, "third DOWN delivered cleanly")
        requireEquals(2, cancelCount, "no stale-target CANCEL retried on third DOWN")
    }

    private fun testHitVirtualAtNativeViewsMatchesHitVirtualNodeParity() {
        val s = SceneState()
        addNode(s, 1, w = 300f, h = 400f, children = intArrayOf(2, 5, 7))
        // Clipped scrollable container with scrolled buttons.
        addNode(s, 2, parentId = 1, x = 10f, y = 10f, w = 120f, h = 100f, flags = FLAG_SCROLLS, children = intArrayOf(3, 4)).apply {
            scrollY = 40f
            contentHeight = 300f
        }
        addNode(s, 3, parentId = 2, kind = KIND_BUTTON, x = 5f, y = 10f, w = 80f, h = 25f, flags = FLAG_PRESSABLE).apply {
            label = "ScrolledOff"
        }
        addNode(s, 4, parentId = 2, kind = KIND_BUTTON, x = 5f, y = 60f, w = 80f, h = 30f, flags = FLAG_PRESSABLE).apply {
            label = "VisibleInScroll"
        }
        // Clip-enabled box + opaque barrier covering an earlier button.
        addNode(s, 5, parentId = 1, kind = KIND_BUTTON, x = 150f, y = 20f, w = 100f, h = 60f, flags = FLAG_PRESSABLE).apply {
            label = "BehindCover"
        }
        addNode(s, 6, parentId = 1, kind = KIND_BOX, x = 150f, y = 20f, w = 50f, h = 60f).apply {
            bgColor = 0xFF000000.toInt()
        }
        addNode(s, 7, parentId = 1, kind = KIND_BOX, x = 10f, y = 140f, w = 100f, h = 100f, children = intArrayOf(8)).apply {
            clipEnabled = true
            clipX = 10f
            clipY = 10f
            clipW = 40f
            clipH = 40f
        }
        addNode(s, 8, parentId = 7, kind = KIND_BUTTON, x = 0f, y = 0f, w = 100f, h = 100f, flags = FLAG_PRESSABLE).apply {
            label = "ClippedBtn"
        }
        s.nodes[1]!!.children = intArrayOf(2, 5, 6, 7)
        // Dialog root for renderRootOverride parity.
        addNode(s, 9, x = 30f, y = 40f, w = 160f, h = 120f, flags = FLAG_DIALOG_ROOT, children = intArrayOf(10))
        addNode(s, 10, parentId = 9, kind = KIND_BUTTON, x = 20f, y = 20f, w = 60f, h = 40f, flags = FLAG_PRESSABLE).apply {
            label = "SheetBtn"
        }
        s.roots = intArrayOf(1, 9)

        val probes = listOf(
            20f to 20f,
            30f to 45f,
            165f to 40f,
            220f to 40f,
            15f to 145f,
            35f to 165f,
            75f to 165f,
            290f to 390f,
            -5f to 10f,
        )
        for ((x, y) in probes) {
            val base = CanvasAccessibility.hitVirtualAt(s, x, y, 300f, 400f, nativeViewsEnabled = false)
            val nv = hitVirtualAtNativeViews(
                scene = s,
                xDp = x,
                yDp = y,
                viewW = 300f,
                viewH = 400f,
                transformFor = { null },
                hiddenReorderRowId = 0,
                renderRootOverride = 0,
                nativeViewsEnabled = false,
                includeSentinels = false,
            )
            requireEquals(base, nv, "P11 hitVirtualAt parity at ($x, $y)")
        }
        for ((x, y) in listOf(30f to 30f, 120f to 90f, 250f to 10f)) {
            val baseDlg = CanvasAccessibility.hitVirtualAt(
                s, x, y, 160f, 120f, renderRootOverride = 9, nativeViewsEnabled = false,
            )
            val nvDlg = hitVirtualAtNativeViews(
                scene = s,
                xDp = x,
                yDp = y,
                viewW = 160f,
                viewH = 120f,
                transformFor = { null },
                hiddenReorderRowId = 0,
                renderRootOverride = 9,
                nativeViewsEnabled = false,
                includeSentinels = false,
            )
            requireEquals(baseDlg, nvDlg, "P11 dialog hitVirtualAt parity at ($x, $y)")
        }
    }

    private fun testRetiredVideoMediaOmitsBackdropClear() {
        val s = SceneState().apply { trackNativeViews = true }
        addNode(s, 1, w = 200f, h = 200f, opacity = 0.5f, children = intArrayOf(2, 3, 4)).apply {
            bgColor = 0xFF00AA00.toInt()
        }
        addNode(s, 2, parentId = 1, kind = KIND_VIDEO, w = 100f, h = 100f).apply {
            bgColor = 0xFF112233.toInt()
        }
        addNode(s, 3, parentId = 1, kind = KIND_NATIVE_VIEW, w = 100f, h = 100f, opacity = 0.5f)
        addNode(s, 4, parentId = 1, kind = KIND_VIDEO, w = 100f, h = 100f).apply {
            bgColor = 0xFF445566.toInt()
        }
        s.roots = intArrayOf(1)

        val livePlan = resolveNativeBackdropPlan(s, 3, isVideoUnderlay = { it == 2 })
        requireTrue(livePlan.layers.any { it.isClear }) {
            "live video underlay emits CLEAR cutout behind translucent native view"
        }
        val cache = OcclusionSyncCache()
        val retiredUncached = resolveNativeBackdropPlan(s, 3, cache = null, isVideoUnderlay = { false })
        val retiredCached = resolveNativeBackdropPlan(s, 3, cache = cache, isVideoUnderlay = { false })
        requireTrue(retiredUncached.layers.none { it.isClear }) {
            "retired video media omits CLEAR cutout"
        }
        requireTrue(retiredUncached.layers.none { it.color == 0xFF112233.toInt() }) {
            "retired earlier KIND_VIDEO with bgColor!=0 emits no phantom backdrop fill"
        }
        requireEquals(0, retiredUncached.finalCutouts.size, "retired later KIND_VIDEO emits no phantom finalCutout")
        requireEquals(0, retiredUncached.canvasPunchExclusions.size, "retired later KIND_VIDEO emits no phantom punch exclusion")
        requireEquals(retiredUncached.layers.size, retiredCached.layers.size, "cached/uncached retired-video layers match")
        requireEquals(retiredUncached.finalCutouts.size, retiredCached.finalCutouts.size, "cached/uncached cutouts match")
    }

    private fun testDeeplyNestedCoverHidesNativeViewFromTalkBackBeyondFourLevels() {
        val s = SceneState().apply { trackNativeViews = true }
        addNode(s, 1, w = 200f, h = 200f, children = intArrayOf(2, 3))
        addNode(s, 2, parentId = 1, kind = KIND_NATIVE_VIEW, w = 100f, h = 100f)
        // Build 6 transparent non-inert wrappers around an opaque cover (node 9).
        var parent = 1
        for (id in 3..8) {
            addNode(s, id, parentId = parent, kind = KIND_BOX, w = 100f, h = 100f, children = intArrayOf(id + 1))
            parent = id
        }
        addNode(s, 9, parentId = 8, kind = KIND_BOX, w = 100f, h = 100f).apply {
            bgColor = 0xFF112233.toInt()
        }
        s.roots = intArrayOf(1)
        val cache = OcclusionSyncCache()
        requireEquals(
            true,
            s.coveredByLaterSibling(2, 0f, 0f, 100f, 100f, forAccessibility = true, cache = cache),
            "6-level nested opaque cover hides native view from TalkBack",
        )
        requireEquals(
            true,
            s.coveredByLaterSibling(2, 0f, 0f, 100f, 100f, strictOpaqueUnrounded = true, cache = cache),
            "6-level nested opaque cover hides native view visually",
        )
    }

    private fun testScheduledModuleCallbacksSanitizeErrorsAndStopOnReentrantPause() {
        val ctx = Context()
        var frameCb: android.view.Choreographer.FrameCallback? = null
        var scheduledCount = 0
        val timers = ArrayList<Runnable>()
        val mc = ExactModuleContext(
            androidContext = ctx,
            scheduleFrameHook = { cb ->
                scheduledCount++
                frameCb = cb
            },
            cancelFrameHook = { frameCb = null },
            postDelayedHook = { _, r -> timers.add(r) },
            removeCallbacksHook = { r -> timers.remove(r) },
            postMainHook = { it() },
        )
        var secondFrameRan = 0
        var timerRan = 0
        val badMsgErr = object : RuntimeException() {
            override val message: String
                get() = throw IllegalStateException("throwing_message_getter_secret")
        }
        mc.frames { throw badMsgErr }
        mc.frames { secondFrameRan++ }
        frameCb!!.doFrame(16_000_000L)
        requireEquals(1, secondFrameRan, "throwing frame callback (even with throwing message getter) sanitized; sibling runs")
        requireEquals(2, scheduledCount, "frame loop rearms after throwing callback")

        // Re-entrant onPause() inside callback 1 stops remaining callbacks in the same snapshot.
        mc.onPause()
        mc.close()

        var pauseStopSecond = 0
        var scheduled2 = 0
        var frameCb2: android.view.Choreographer.FrameCallback? = null
        val mc2 = ExactModuleContext(
            androidContext = ctx,
            scheduleFrameHook = { cb ->
                scheduled2++
                frameCb2 = cb
            },
            cancelFrameHook = { frameCb2 = null },
            postDelayedHook = { _, r -> timers.add(r) },
            removeCallbacksHook = { r -> timers.remove(r) },
            postMainHook = { it() },
        )
        mc2.frames { mc2.onPause() }
        mc2.frames { pauseStopSecond++ }
        val cb2 = frameCb2!!
        frameCb2 = null
        cb2.doFrame(32_000_000L)
        requireEquals(0, pauseStopSecond, "re-entrant onPause stops subsequent callbacks in same frame")
        requireEquals(1, scheduled2, "paused frame loop does not rearm")
        requireEquals(null, frameCb2, "paused frame loop schedules no follow-up frame")

        timers.clear()
        mc2.after(5.0) { throw IllegalStateException("timer_secret_token_77") }
        mc2.after(5.0) { timerRan++ }
        for (r in ArrayList(timers)) r.run()
        requireEquals(1, timerRan, "throwing after() timer sanitized without aborting sibling timer")
        mc2.close()
    }

    private fun testFlushPendingEventsIsolatesOuterBatchFromDeferredSyncReplay() {
        val ctx = Context()
        val mc = ExactModuleContext(ctx, postDelayedHook = { _, _ -> }, removeCallbacksHook = {}, postMainHook = { it() })
        val shared = SharedNativeModuleState(
            moduleFactory = {
                object : ExactModule(it) {
                    override val views: Map<String, ExactNativeFactory> = emptyMap()
                }
            },
            moduleContext = mc,
        )
        // Case 1: deferred sync runs before outer events, while events emitted during replay queue
        // strictly after already-queued outer events (including across nested defer/flush scopes).
        val order = ArrayList<String>()
        shared.deferringEvents = true
        shared.enqueueEvent { order.add("outer") }
        shared.markDeferredSync("owner") {
            order.add("replay")
            shared.enqueueEvent { order.add("replay-direct") }
            shared.deferringEvents = true
            shared.enqueueEvent { order.add("replay-nested") }
            shared.flushPendingEvents()
        }
        shared.flushPendingEvents()
        requireEquals(
            listOf("replay", "outer", "replay-direct", "replay-nested"),
            order,
            "deferred sync runs before outer batch while replay-emitted events preserve FIFO after outer batch",
        )

        // Case 2: if a replayed sync hits a failure path and calls discardPendingEvents(), uncommitted
        // replay events are dropped while already-snapshotted outer events still deliver once.
        order.clear()
        shared.deferringEvents = true
        shared.enqueueEvent { order.add("outer-ack") }
        shared.markDeferredSync("owner") {
            order.add("replay-fail")
            shared.enqueueEvent { order.add("replay-dropped") }
            shared.discardPendingEvents()
        }
        shared.flushPendingEvents()
        requireEquals(
            listOf("replay-fail", "outer-ack"),
            order,
            "discardPendingEvents inside replay drops uncommitted replay events without losing outer batch",
        )
        shared.close()
    }
}

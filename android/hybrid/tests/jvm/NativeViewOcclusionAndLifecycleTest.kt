package exact.android

import android.view.Choreographer
import android.view.View
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.Random

internal object NativeViewOcclusionAndLifecycleTest {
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

    private fun touchMotion(touch: Int): CanvasMotion =
        CanvasMotion(0, 0, touch, 0f, 0f, 1f, timing = null)

    fun runAll() {
        testTraversalAnchorsExposedFilteringAndChaining()
        testScrollableAncestorTouchActionRestrictions()
        testCancelTicketsDuringDecodeFailureReset()
        testSheetLogicalAriaHiddenAndZeroGestureOpacityHitTest()
        testOverflowNativeViewAndColumnBoundsHitTest()
        testBackdropPlanSinglePassAncestorGroupOpacity()
        testBackdropPlanAncestorGeometryMasks()
        testTargetLevelDisabledSemanticsParity()
        testNestedTinyScaleContainerHitTest()
        testZeroWidthAndClippedSplitColumnAccessibilityHitTest()
        testDeferredSyncReplayOnFlushAndDiscard()
        testOcclusionSyncCacheIdentityGestureAndSeededDifferentialParity()
        testZeroHeightSiblingOverflowBlocksPointerAndAccessibility()
        testBackdropPlanTranslucentGroupCutoutsAndLiftedReorder()
        testAncestorCornerRadiusPaintOnlyDeltaBumpsNativeLayoutSeq()
        testHiddenReorderRowUnoccludesNativeViewWithAndWithoutCache()
        testCanvasHitTestTinyScaleAndZeroWidthNativeView()
        testHiddenBindingAccessibilityModeStaysHidden()
    }

    private fun testBackdropPlanSinglePassAncestorGroupOpacity() {
        // 1. Opaque blue child inside 50%-opaque red parent over transparent: no layers needed,
        //    single containerAlpha = 0.5f.
        val s1 = SceneState()
        addNode(s1, 1, w = 200f, h = 200f, opacity = 0.5f, children = intArrayOf(2)).bgColor = 0xFFFF0000.toInt()
        addNode(s1, 2, parentId = 1, kind = KIND_NATIVE_VIEW, w = 100f, h = 100f).bgColor = 0xFF0000FF.toInt()
        s1.roots = intArrayOf(1)
        val p1 = resolveNativeBackdropPlan(s1, 2)
        requireEquals(0, p1.layerColors.size, "opaque child over translucent parent needs zero backdrop layers")
        requireEquals(0.5f, p1.containerAlpha, "parent opacity applied once to container")
        requireEquals(1f, p1.contentAlpha, "no extra content layer needed")

        // 2. Opaque white root > 50% red mid > 50% transparent inner > opaque blue child:
        //    layer0 = (WHITE, 1.0), layer1 = (RED, 0.5), layer2 = (0, 0.5) => 0.25 BLUE + 0.25 RED + 0.50 WHITE.
        val s2 = SceneState()
        addNode(s2, 1, w = 200f, h = 200f, children = intArrayOf(2)).bgColor = 0xFFFFFFFF.toInt()
        addNode(s2, 2, parentId = 1, w = 200f, h = 200f, opacity = 0.5f, children = intArrayOf(3)).bgColor = 0xFFFF0000.toInt()
        addNode(s2, 3, parentId = 2, w = 200f, h = 200f, opacity = 0.5f, children = intArrayOf(4))
        addNode(s2, 4, parentId = 3, kind = KIND_NATIVE_VIEW, w = 100f, h = 100f).bgColor = 0xFF0000FF.toInt()
        s2.roots = intArrayOf(1)
        val p2 = resolveNativeBackdropPlan(s2, 4)
        requireEquals(3, p2.layerColors.size, "three-level nested opacity stack preserves all three layers")
        requireEquals(0xFFFFFFFF.toInt(), p2.layerColors[0], "outer root white preserved")
        requireEquals(1f, p2.layerAlphas[0], "outer root layer alpha folded into containerAlpha")
        requireEquals(0xFFFF0000.toInt(), p2.layerColors[1], "middle translucent red preserved")
        requireEquals(0.5f, p2.layerAlphas[1], "middle translucent red opens 0.5 layer")
        requireEquals(0, p2.layerColors[2], "innermost group color cleared under opaque child")
        requireEquals(0.5f, p2.layerAlphas[2], "innermost group opens 0.5 layer")
        requireEquals(1f, p2.containerAlpha, "root is opaque")

        // 3. Opaque red root > 50% blue mid > 50% green inner > opaque white child:
        //    layer0 = (RED, 1.0), layer1 = (BLUE, 0.5), layer2 = (0, 0.5) => 0.25 WHITE + 0.25 BLUE + 0.50 RED.
        val s3 = SceneState()
        addNode(s3, 1, w = 200f, h = 200f, children = intArrayOf(2)).bgColor = 0xFFFF0000.toInt()
        addNode(s3, 2, parentId = 1, w = 200f, h = 200f, opacity = 0.5f, children = intArrayOf(3)).bgColor = 0xFF0000FF.toInt()
        addNode(s3, 3, parentId = 2, w = 200f, h = 200f, opacity = 0.5f, children = intArrayOf(4)).bgColor = 0xFF00FF00.toInt()
        addNode(s3, 4, parentId = 3, kind = KIND_NATIVE_VIEW, w = 100f, h = 100f).bgColor = 0xFFFFFFFF.toInt()
        s3.roots = intArrayOf(1)
        val p3 = resolveNativeBackdropPlan(s3, 4)
        requireEquals(3, p3.layerColors.size, "three-level colored stack preserves red, blue, and inner opacity boundary")
        requireEquals(0xFFFF0000.toInt(), p3.layerColors[0], "outer red")
        requireEquals(0xFF0000FF.toInt(), p3.layerColors[1], "middle blue")
        requireEquals(0, p3.layerColors[2], "inner green covered by opaque white child")
        requireEquals(0.5f, p3.layerAlphas[1], "middle blue 0.5 group")
        requireEquals(0.5f, p3.layerAlphas[2], "inner 0.5 group")
    }

    private fun testTraversalAnchorsExposedFilteringAndChaining() {
        val s = SceneState()
        addNode(s, 1, w = 300f, h = 400f, children = intArrayOf(2, 3, 4, 5, 6, 7))
        addNode(s, 2, parentId = 1, kind = KIND_TEXT, y = 0f, w = 100f, h = 20f).apply { text = "VisibleBefore" }
        addNode(s, 3, parentId = 1, kind = KIND_TEXT, y = 20f, w = 100f, h = 20f).apply { text = "ClippedOffscreen" }
        addNode(s, 4, parentId = 1, kind = KIND_NATIVE_VIEW, y = 40f, w = 100f, h = 60f)
        addNode(s, 5, parentId = 1, kind = KIND_NATIVE_VIEW, y = 110f, w = 100f, h = 60f, inert = true)
        addNode(s, 6, parentId = 1, kind = KIND_NATIVE_VIEW, y = 180f, w = 100f, h = 60f)
        addNode(s, 7, parentId = 1, kind = KIND_TEXT, y = 250f, w = 100f, h = 20f).apply { text = "VisibleAfter" }
        s.roots = intArrayOf(1)
        val anchors = computeNativeViewTraversalNeighbors(
            scene = s,
            visibleNativeIds = setOf(4, 5, 6),
            exposedCanvasIds = setOf(2, 7),
        )
        requireEquals(
            NativeViewProjection.TraversalAnchor(afterVirtualId = 2, beforeVirtualId = 0, afterNativeId = 0),
            anchors[4],
            "first native view skips unexposed virtual node 3 and anchors after 2",
        )
        requireEquals(
            NativeViewProjection.TraversalAnchor(afterVirtualId = 0, beforeVirtualId = 0, afterNativeId = 0),
            anchors[5],
            "inert native view receives no traversal anchor and never breaks chain",
        )
        requireEquals(
            NativeViewProjection.TraversalAnchor(afterVirtualId = 2, beforeVirtualId = 7, afterNativeId = 4),
            anchors[6],
            "last visible native view in run chains after 4 and before 7",
        )
    }

    private fun testScrollableAncestorTouchActionRestrictions() {
        val s = SceneState()
        val scroller = addNode(s, 1, w = 200f, h = 200f, flags = FLAG_SCROLLS, children = intArrayOf(2))
        scroller.contentWidth = 600f
        scroller.contentHeight = 800f
        val nv = addNode(s, 2, parentId = 1, kind = KIND_NATIVE_VIEW, w = 120f, h = 80f)
        s.roots = intArrayOf(1)
        requireEquals(SCROLL_MASK_X or SCROLL_MASK_Y, scrollableAncestorAxes(s, 2), "unrestricted scroller allows X and Y")
        nv.motion = touchMotion(2) // pan-x
        requireEquals(SCROLL_MASK_X, scrollableAncestorAxes(s, 2), "pan-x on native view blocks Y scroll handoff")
        nv.motion = touchMotion(3) // pan-y
        requireEquals(SCROLL_MASK_Y, scrollableAncestorAxes(s, 2), "pan-y on native view blocks X scroll handoff")
        nv.motion = touchMotion(1) // none
        requireEquals(0, scrollableAncestorAxes(s, 2), "touch-action: none disables ancestor scroll handoff")
        nv.motion = null
        scroller.motion = touchMotion(2) // pan-x on ancestor
        requireEquals(SCROLL_MASK_X, scrollableAncestorAxes(s, 2), "ancestor touch-action intersects scroll handoff axes")
    }

    private fun testCancelTicketsDuringDecodeFailureReset() {
        val activeDelayed = LinkedHashSet<Runnable>()
        val activeFrames = LinkedHashSet<Choreographer.FrameCallback>()
        val mc = ExactModuleContext(
            postDelayedHook = { _, r -> activeDelayed.add(r) },
            removeCallbacksHook = { r -> activeDelayed.remove(r) },
            scheduleFrameHook = { cb -> activeFrames.add(cb) },
            cancelFrameHook = { cb -> activeFrames.remove(cb) },
            postMainHook = { block -> block() },
        )
        val liveDelay = mc.after(0.05) {}
        requireEquals(1, activeDelayed.size, "pre-existing delayed ticket active")
        mc.cancelTicketsDuring {
            mc.after(0.025) {}
            mc.frames { _ -> }
        }
        requireEquals(1, activeDelayed.size, "delayed ticket scheduled inside cancelTicketsDuring cancelled unconditionally")
        requireEquals(0, activeFrames.size, "frame ticket scheduled inside cancelTicketsDuring cancelled unconditionally")
        liveDelay.stop()
        mc.close()
    }

    private fun testSheetLogicalAriaHiddenAndZeroGestureOpacityHitTest() {
        val s = SceneState()
        addNode(s, 1, w = 300f, h = 400f, flags = FLAG_AX_HIDDEN, children = intArrayOf(2))
        addNode(s, 2, parentId = 1, w = 260f, h = 300f, flags = FLAG_DIALOG_ROOT, children = intArrayOf(3))
        val sheetNv = addNode(s, 3, parentId = 2, kind = KIND_NATIVE_VIEW, x = 10f, y = 10f, w = 100f, h = 80f)
        s.roots = intArrayOf(1)
        val proj = ExactNativeViewHost.projectNativeViewGeometry(s, sheetNv, rootOverride = 2)
        requireTrue(proj != null && proj.isAxHidden) { "sheet native view inherits logical aria-hidden above rootOverride" }
        val hiddenMeta = resolveEffectiveHiddenMetadata(s, sheetNv, rootOverride = 2)
        requireEquals(true, hiddenMeta.third, "hidden sheet native view inherits logical aria-hidden")

        val gScene = SceneState().apply { trackNativeViews = true }
        addNode(gScene, 1, w = 300f, h = 300f, children = intArrayOf(2))
        addNode(gScene, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 20f, y = 20f, w = 100f, h = 80f)
        gScene.roots = intArrayOf(1)
        val zeroOp = GestureController.TransformState().apply { opacity = 0f }
        val hit = hitTestScene(
            scene = gScene,
            renderRootOverride = 0,
            transformFor = { if (it == 2) zeroOp else null },
            xDp = 50f,
            yDp = 50f,
            nativeViewsEnabled = true,
        )
        requireEquals(0, hit.nativeViewId, "zero gesture opacity native view must not intercept touch")
        requireEquals(false, hit.hitAny, "zero gesture opacity native view must not claim hitAny")
    }

    private fun testOverflowNativeViewAndColumnBoundsHitTest() {
        val s = SceneState().apply { trackNativeViews = true }
        addNode(s, 1, w = 100f, h = 20f, children = intArrayOf(2))
        addNode(s, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 10f, y = 40f, w = 80f, h = 40f)
        s.roots = intArrayOf(1)
        val hit = hitTestScene(s, 0, { null }, 40f, 55f, nativeViewsEnabled = true)
        requireEquals(2, hit.nativeViewId, "overflowing native view under non-clipping parent is hit")
        requireEquals(true, hit.hitAny, "native view sets hitAny so non-clickable native views block world fallthrough")

        val colScene = SceneState()
        addNode(colScene, 1, w = 300f, h = 200f, children = intArrayOf(2))
        addNode(colScene, 2, parentId = 1, kind = KIND_BUTTON, x = 10f, y = 10f, w = 80f, h = 40f, flags = FLAG_PRESSABLE)
        colScene.roots = intArrayOf(1)
        val entry = SceneEntry(
            visit = 1L,
            nodeId = 1,
            outlet = 0,
            colX = 100f,
            colW = 100f,
            order = 0,
            modalGroup = 0,
            column = 0,
            presentation = 0,
            selected = true,
            backGuarded = false,
            isPlaceholder = false,
        )
        colScene.entries.add(entry)
        colScene.entryByNode[1] = entry
        requireEquals(
            View.NO_ID,
            CanvasAccessibility.hitVirtualAt(colScene, 50f, 25f, 300f, 200f, nativeViewsEnabled = false),
            "plain app rejects point left of split column origin (nx < 0)",
        )
        requireEquals(
            View.NO_ID,
            CanvasAccessibility.hitVirtualAt(colScene, 50f, 25f, 300f, 200f, nativeViewsEnabled = true),
            "point left of column origin (nx < 0) rejected by Explore-by-Touch",
        )
        requireEquals(
            2,
            CanvasAccessibility.hitVirtualAt(colScene, 130f, 25f, 300f, 200f, nativeViewsEnabled = true),
            "point inside column bounds reaches child button",
        )

        // Transformed / clipped native-container bounds math for world touch passthrough.
        requireTrue(
            pointHitsNativeContainerBox(75f, 150f, 100f, 100f, 100f, 100f, scale = 2f, rotationDeg = 0f) { _, _ -> false },
        ) { "2x scaled box at [100..200] covers x=75" }
        requireTrue(
            !pointHitsNativeContainerBox(75f, 150f, 100f, 100f, 100f, 100f, scale = 1f, rotationDeg = 0f) { _, _ -> false },
        ) { "unscaled box at [100..200] excludes x=75" }
        requireTrue(
            !pointHitsNativeContainerBox(150f, 150f, 100f, 100f, 100f, 100f, scale = 1f, rotationDeg = 0f) { lx, _ -> lx >= 40f },
        ) { "clipped-away local region does not swallow world touches" }

        // Semi-transparent painted box lets Canvas buttons beneath remain hittable while still
        // blocking Explore-by-Touch passthrough to native views beneath (and falling back to an
        // enclosing exposable container when present).
        val semiScene = SceneState().apply { trackNativeViews = true }
        addNode(semiScene, 1, w = 300f, h = 200f, children = intArrayOf(2, 3, 4))
        addNode(semiScene, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 100f, h = 100f)
        addNode(semiScene, 3, parentId = 1, kind = KIND_BUTTON, x = 120f, y = 0f, w = 100f, h = 100f, flags = FLAG_PRESSABLE)
        addNode(semiScene, 4, parentId = 1, kind = KIND_BOX, x = 0f, y = 0f, w = 250f, h = 100f).bgColor = 0x40000000
        semiScene.roots = intArrayOf(1)
        requireEquals(
            3,
            CanvasAccessibility.hitVirtualAt(semiScene, 150f, 50f, 300f, 200f, nativeViewsEnabled = true, includeSentinels = true),
            "semi-transparent overlay does not block Canvas button beneath",
        )
        requireEquals(
            CanvasAccessibility.OPAQUE_BARRIER_SENTINEL,
            CanvasAccessibility.hitVirtualAt(semiScene, 50f, 50f, 300f, 200f, nativeViewsEnabled = true, includeSentinels = true),
            "semi-transparent overlay still blocks Explore-by-Touch passthrough to native view beneath",
        )
        semiScene.nodes[1]!!.testId = "wrapper"
        requireEquals(
            1,
            CanvasAccessibility.hitVirtualAt(semiScene, 50f, 50f, 300f, 200f, nativeViewsEnabled = true, includeSentinels = true),
            "semi-transparent overlay over native view falls back to enclosing exposable container",
        )
    }

    private fun testOcclusionSyncCacheIdentityGestureAndSeededDifferentialParity() {
        // 1. Registered identity gesture TransformState on every sibling must stay linear in Y-buckets.
        val idScene = SceneState()
        val kids = IntArray(500) { it + 2 }
        addNode(idScene, 1, w = 200f, h = 25000f, children = kids)
        val identity = GestureController.TransformState()
        for (i in 0 until 500) {
            addNode(idScene, i + 2, parentId = 1, kind = KIND_BOX, x = 0f, y = i * 40f, w = 100f, h = 30f).bgColor =
                0xFF334455.toInt()
        }
        idScene.roots = intArrayOf(1)
        val idCache = OcclusionSyncCache()
        val visits = IntArray(1)
        for (i in 0 until 500) {
            requireTrue(
                !idScene.coveredByLaterSibling(
                    id = i + 2,
                    l = 0f,
                    t = i * 40f,
                    r = 100f,
                    b = i * 40f + 30f,
                    transformFor = { identity },
                    strictOpaqueUnrounded = true,
                    requirePointerOpaque = true,
                    cache = idCache,
                    visitCounter = visits,
                ),
            ) { "disjoint identity-gesture cards do not occlude" }
        }
        requireTrue(visits[0] <= 500 * 14) { "identity gesture transforms must use Y-buckets (visits=${visits[0]})" }

        // 1b. Sub-epsilon gesture transform right across the 256 dp bucket edge must still match
        //     linear scan (exact geometric identity guard, not production hasNonIdentity() epsilon).
        val epsScene = SceneState()
        addNode(epsScene, 1, w = 300f, h = 400f, children = intArrayOf(2, 3))
        addNode(epsScene, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 256.002f, w = 100f, h = 0.001f)
        addNode(epsScene, 3, parentId = 1, kind = KIND_BOX, x = 0f, y = 200f, w = 100f, h = 55.995f).bgColor = 0xFF000000.toInt()
        epsScene.roots = intArrayOf(1)
        val subEps = GestureController.TransformState().apply { ty = 0.009f }
        requireTrue(!subEps.hasNonIdentity()) { "sub-epsilon ty=0.009dp has hasNonIdentity() == false" }
        val expectedEps = epsScene.coveredByLaterSibling(
            2, 0f, 256.002f, 100f, 256.003f,
            transformFor = { if (it == 3) subEps else null },
            strictOpaqueUnrounded = true,
            requirePointerOpaque = true,
            cache = null,
        )
        val actualEps = epsScene.coveredByLaterSibling(
            2, 0f, 256.002f, 100f, 256.003f,
            transformFor = { if (it == 3) subEps else null },
            strictOpaqueUnrounded = true,
            requirePointerOpaque = true,
            cache = OcclusionSyncCache(),
        )
        requireEquals(true, expectedEps, "linear scan sees sub-epsilon ty=0.009dp cover across 256dp edge")
        requireEquals(expectedEps, actualEps, "OcclusionSyncCache matches linear scan on sub-epsilon transform")

        // 2. Seeded deterministic differential oracle: OcclusionSyncCache vs linear scan (cache = null).
        val rng = Random(0x5EED1024L)
        val combos = listOf(
            Triple(false, false, false),
            Triple(true, false, false),
            Triple(false, true, true),
            Triple(false, true, false),
        )
        for (trial in 0 until 24) {
            val sc = SceneState()
            val nSibs = 6 + rng.nextInt(10)
            val sibIds = IntArray(nSibs)
            var nextId = 2
            val transforms = HashMap<Int, GestureController.TransformState>()
            for (i in 0 until nSibs) {
                val sid = nextId++
                sibIds[i] = sid
                val sy = rng.nextInt(420).toFloat()
                val sh = 20f + rng.nextInt(120).toFloat()
                val isScroll = rng.nextInt(5) == 0
                val isClip = !isScroll && rng.nextInt(5) == 0
                val node = addNode(
                    sc, sid, parentId = 1,
                    kind = if (i == 0) KIND_NATIVE_VIEW else KIND_BOX,
                    x = rng.nextInt(40).toFloat(), y = sy, w = 80f + rng.nextInt(120).toFloat(), h = sh,
                    opacity = if (rng.nextInt(6) == 0) 0.5f else 1f,
                    flags = if (isScroll) FLAG_SCROLLS else 0,
                    inert = rng.nextInt(6) == 0,
                )
                if (rng.nextInt(3) != 0) node.bgColor = if (rng.nextInt(4) == 0) 0x80223344.toInt() else 0xFF223344.toInt()
                if (rng.nextInt(5) == 0) node.radiusTL = 8f
                if (rng.nextInt(5) == 0) node.textFlags = 32
                if (isScroll) node.scrollY = rng.nextInt(40).toFloat()
                if (isClip) {
                    node.clipEnabled = true
                    node.clipX = 0f
                    node.clipY = 5f
                    node.clipW = node.width
                    node.clipH = (sh - 10f).coerceAtLeast(10f)
                }
                when (rng.nextInt(8)) {
                    0 -> transforms[sid] = GestureController.TransformState()
                    1 -> transforms[sid] = GestureController.TransformState().apply { ty = (rng.nextInt(61) - 30).toFloat() }
                    2 -> transforms[sid] = GestureController.TransformState().apply { scale = 1.15f }
                }
                if (rng.nextInt(3) == 0) {
                    val cid = nextId++
                    node.children = intArrayOf(cid)
                    val ch = addNode(
                        sc, cid, parentId = sid, kind = KIND_BOX,
                        x = 0f, y = rng.nextInt(30).toFloat(), w = node.width, h = 40f + rng.nextInt(80).toFloat(),
                    )
                    ch.bgColor = if (rng.nextInt(2) == 0) 0xFF112233.toInt() else 0
                }
            }
            addNode(sc, 1, w = 300f, h = 600f, children = sibIds)
            sc.roots = intArrayOf(1)
            val cache = OcclusionSyncCache()
            for ((forAx, strictUnrounded, reqPtr) in combos) {
                for (target in sibIds) {
                    val tn = sc.nodes[target]!!
                    val expected = sc.coveredByLaterSibling(
                        target, tn.x, tn.y, tn.x + tn.width, tn.y + tn.height,
                        transformFor = { transforms[it] },
                        forAccessibility = forAx,
                        strictOpaqueUnrounded = strictUnrounded,
                        requirePointerOpaque = reqPtr,
                        cache = null,
                    )
                    val actual = sc.coveredByLaterSibling(
                        target, tn.x, tn.y, tn.x + tn.width, tn.y + tn.height,
                        transformFor = { transforms[it] },
                        forAccessibility = forAx,
                        strictOpaqueUnrounded = strictUnrounded,
                        requirePointerOpaque = reqPtr,
                        cache = cache,
                    )
                    requireEquals(expected, actual, "trial=$trial target=$target flags=($forAx,$strictUnrounded,$reqPtr)")
                }
            }
        }
    }

    private fun testBackdropPlanAncestorGeometryMasks() {
        // 1. Transparent native view (100x100) overflowing a smaller non-clipping colored ancestor (50x40):
        //    ancestor fill must remain bounded to [0, 0, 50, 40] rather than flooding 100x100.
        val s1 = SceneState()
        addNode(s1, 1, w = 50f, h = 40f, children = intArrayOf(2)).bgColor = 0xFFFF0000.toInt()
        addNode(s1, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 100f, h = 100f)
        s1.roots = intArrayOf(1)
        val p1 = resolveNativeBackdropPlan(s1, 2)
        requireEquals(1, p1.layers.size, "overflowing ancestor keeps one bounded backdrop layer")
        val l1 = p1.layers[0]
        requireTrue(!l1.fullCoverage) { "smaller ancestor must not claim fullCoverage" }
        requireEquals(0xFFFF0000.toInt(), l1.color, "smaller ancestor color preserved")
        requireEquals(0f, l1.leftDp, "partial leftDp")
        requireEquals(0f, l1.topDp, "partial topDp")
        requireEquals(50f, l1.rightDp, "partial rightDp")
        requireEquals(40f, l1.bottomDp, "partial bottomDp")
        requireEquals(null, l1.relMatrix, "axis-aligned ancestor needs no relMatrix")

        // 2. Square transparent native view inside same-size rounded ancestor (radius=20):
        //    ancestor corners do not cover the square child's corners -> fullCoverage=false + radiiDp set.
        val s2 = SceneState()
        val rounded = addNode(s2, 1, w = 100f, h = 100f, children = intArrayOf(2))
        rounded.bgColor = 0xFF00FF00.toInt()
        rounded.radiusTL = 20f
        rounded.radiusTR = 20f
        rounded.radiusBR = 20f
        rounded.radiusBL = 20f
        addNode(s2, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 100f, h = 100f)
        s2.roots = intArrayOf(1)
        val p2 = resolveNativeBackdropPlan(s2, 2)
        requireEquals(1, p2.layers.size, "rounded ancestor yields one bounded backdrop layer")
        requireTrue(!p2.layers[0].fullCoverage) { "rounded ancestor corners leave square child corners uncovered" }
        requireTrue(p2.layers[0].radiiDp != null && p2.layers[0].radiiDp!![0] == 20f) {
            "rounded ancestor radiiDp preserved"
        }

        // 3. Completely disjoint colored ancestor (overflowing child shifted past ancestor) is skipped.
        val s3 = SceneState()
        addNode(s3, 1, w = 40f, h = 40f, children = intArrayOf(2)).bgColor = 0xFF112233.toInt()
        addNode(s3, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 60f, y = 0f, w = 80f, h = 80f)
        s3.roots = intArrayOf(1)
        val p3 = resolveNativeBackdropPlan(s3, 2)
        requireEquals(0, p3.layers.size, "disjoint colored ancestor contributes zero backdrop layers")

        // 4. Translucent partial ancestor inside opaque full root keeps outer full + inner partial layers.
        val s4 = SceneState()
        addNode(s4, 1, w = 200f, h = 200f, children = intArrayOf(2)).bgColor = 0xFFFFFFFF.toInt()
        addNode(s4, 2, parentId = 1, w = 50f, h = 50f, opacity = 0.5f, children = intArrayOf(3)).bgColor = 0xFFFF0000.toInt()
        addNode(s4, 3, parentId = 2, kind = KIND_NATIVE_VIEW, w = 100f, h = 100f)
        s4.roots = intArrayOf(1)
        val p4 = resolveNativeBackdropPlan(s4, 3)
        requireEquals(2, p4.layers.size, "full root + translucent partial parent yields 2 layers")
        requireTrue(p4.layers[0].fullCoverage && p4.layers[0].color == 0xFFFFFFFF.toInt()) { "outer full white layer" }
        requireTrue(!p4.layers[1].fullCoverage && p4.layers[1].alpha == 0.5f && p4.layers[1].rightDp == 50f) {
            "inner translucent partial red layer"
        }

        // 5. Rotated child relative to non-clipping ancestor emits relMatrix.
        val s5 = SceneState()
        addNode(s5, 1, w = 60f, h = 60f, children = intArrayOf(2)).bgColor = 0xFF445566.toInt()
        addNode(s5, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 80f, h = 80f)
        s5.roots = intArrayOf(1)
        val rot = GestureController.TransformState().apply { rotateDeg = 30f }
        val p5 = resolveNativeBackdropPlan(s5, 2) { if (it == 2) rot else null }
        requireEquals(1, p5.layers.size, "rotated partial ancestor yields 1 layer")
        requireTrue(!p5.layers[0].fullCoverage && p5.layers[0].relMatrix != null) {
            "rotated ancestor emits relMatrix for exact oriented backdrop draw"
        }
    }

    private fun testTargetLevelDisabledSemanticsParity() {
        val scene = SceneState().apply { trackNativeViews = true }
        // Disabled (non-inert) parent wrapping an enabled native view: CoreEngine checks target-level
        // disabled only, so the enabled native child remains active.
        addNode(scene, 1, w = 200f, h = 200f, flags = FLAG_DISABLED, children = intArrayOf(2))
        val nv = addNode(scene, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 10f, y = 10f, w = 100f, h = 60f)
        scene.roots = intArrayOf(1)

        val proj = ExactNativeViewHost.projectNativeViewGeometry(scene, nv)!!
        requireTrue(!proj.isDisabled) { "disabled ancestor must not mark enabled native child disabled" }
        requireEquals(false to false, ExactNativeViewHost.resolveEffectiveInertAndDisabled(scene, nv), "hidden metadata matches target-level disabled")
        val hit = hitTestScene(scene, 0, { null }, 50f, 30f, nativeViewsEnabled = true)
        requireEquals(2, hit.nativeViewId, "enabled native view under disabled ancestor stays hittable")

        // Target-level disabled blocks projection/hit-test.
        nv.flags = FLAG_DISABLED
        requireTrue(ExactNativeViewHost.projectNativeViewGeometry(scene, nv)!!.isDisabled) {
            "target-level disabled sets projection.isDisabled"
        }
        val hitDisabled = hitTestScene(scene, 0, { null }, 50f, 30f, nativeViewsEnabled = true)
        requireEquals(0, hitDisabled.nativeViewId, "target-level disabled native view is not hittable")
    }

    private fun testNestedTinyScaleContainerHitTest() {
        // Container centered at (100, 100) with size 200x200 scaled down by 0.1 * 0.1 = 0.01 -> displayed box is 2x2 px
        // spanning [99, 101) x [99, 101). With a 0.05 clamp it would falsely accept 10x10 px [95, 105).
        val noClip: (Float, Float) -> Boolean = { _, _ -> false }
        requireTrue(
            pointHitsNativeContainerBox(100f, 100f, 0f, 0f, 200f, 200f, 0.01f, 0f, noClip),
        ) { "center of 0.01x scaled container hits" }
        requireTrue(
            !pointHitsNativeContainerBox(102f, 100f, 0f, 0f, 200f, 200f, 0.01f, 0f, noClip),
        ) { "point 2 px from center lies outside 2x2 displayed box at scale=0.01" }
        requireTrue(
            !pointHitsNativeContainerBox(100f, 100f, 0f, 0f, 200f, 200f, 0f, 0f, noClip),
        ) { "zero scale never hits" }
        // With 90 deg rotation + clip excluding local x < 100 (right half only -> after 90 deg CW becomes bottom half y >= 100).
        val leftClipped: (Float, Float) -> Boolean = { lx, _ -> lx < 100f }
        requireTrue(
            pointHitsNativeContainerBox(100f, 100.5f, 0f, 0f, 200f, 200f, 0.01f, 90f, leftClipped),
        ) { "rotated + clipped 0.01x inside half hits" }
        requireTrue(
            !pointHitsNativeContainerBox(100f, 99.5f, 0f, 0f, 200f, 200f, 0.01f, 90f, leftClipped),
        ) { "rotated + clipped 0.01x clipped half misses" }
    }

    private fun testZeroWidthAndClippedSplitColumnAccessibilityHitTest() {
        val scene = SceneState()
        val zeroW = addNode(scene, 2, parentId = 1, kind = KIND_BUTTON, x = 0f, y = 0f, w = 0f, h = 40f, flags = FLAG_PRESSABLE)
        zeroW.label = "Zero"
        addNode(scene, 1, w = 200f, h = 200f, children = intArrayOf(2))
        scene.roots = intArrayOf(1)
        requireEquals(
            View.NO_ID,
            CanvasAccessibility.hitVirtualAt(scene, 0f, 10f, 200f, 200f, nativeViewsEnabled = false),
            "zero-width node at nx==0 must not hit",
        )

        // Split column inside a clipped parent (clipH = 80): child positioned at y=95 inside the
        // column must respect the inherited clip bottom (80) rather than full viewport (200).
        val clipScene = SceneState()
        val clipBox = addNode(clipScene, 1, w = 200f, h = 200f, children = intArrayOf(2))
        clipBox.clipEnabled = true
        clipBox.clipX = 0f
        clipBox.clipY = 0f
        clipBox.clipW = 200f
        clipBox.clipH = 80f
        addNode(clipScene, 2, parentId = 1, x = 0f, y = 0f, w = 100f, h = 40f, children = intArrayOf(3))
        val colChild = addNode(clipScene, 3, parentId = 2, kind = KIND_BUTTON, x = 10f, y = 95f, w = 80f, h = 30f, flags = FLAG_PRESSABLE)
        colChild.label = "BelowClip"
        clipScene.roots = intArrayOf(1)
        val colEntry = SceneEntry(
            visit = 1L,
            nodeId = 2,
            outlet = 1,
            colX = 0f,
            colW = 100f,
            order = 0,
            modalGroup = 0,
            column = 0,
            presentation = 0,
            selected = true,
            backGuarded = false,
            isPlaceholder = false,
        )
        clipScene.entries.add(colEntry)
        clipScene.entryByNode[2] = colEntry
        requireEquals(
            View.NO_ID,
            CanvasAccessibility.hitVirtualAt(clipScene, 40f, 105f, 200f, 200f, nativeViewsEnabled = false),
            "split column child below inherited ancestor clip must not hit",
        )
    }

    private fun testDeferredSyncReplayOnFlushAndDiscard() {
        val ctx = ExactModuleContext(
            postDelayedHook = { _, _ -> },
            removeCallbacksHook = {},
            scheduleFrameHook = {},
            cancelFrameHook = {},
            postMainHook = { block -> block() },
        )
        val shared = SharedNativeModuleState(
            moduleFactory = { throw AssertionError("unused") },
            moduleContext = ctx,
        )
        var replays = 0
        val order = ArrayList<String>()
        shared.deferringEvents = true
        shared.enqueueEvent { order.add("event") }
        shared.markDeferredSync("main") {
            replays++
            order.add("sync")
        }
        shared.flushPendingEvents()
        requireEquals(1, replays, "flushPendingEvents replays deferred sync once")
        requireEquals(listOf("sync", "event"), order, "deferred sync runs before flushed events")

        shared.deferringEvents = true
        shared.markDeferredSync("main") { replays++ }
        shared.discardPendingEvents()
        shared.flushPendingEvents()
        requireEquals(1, replays, "discardPendingEvents clears deferred sync without replaying")
    }

    private fun testZeroHeightSiblingOverflowBlocksPointerAndAccessibility() {
        val scene = SceneState().apply { trackNativeViews = true }
        // Root (1) -> [NativeView (2) at 0..100x0..100, zero-height non-clipping wrapper (3) at y=0 h=0]
        // Wrapper (3) -> [overflowing pressable button (4) at 0..50x0..40, overflowing opaque box (5) at 50..100x0..40].
        addNode(scene, 1, w = 200f, h = 200f, children = intArrayOf(2, 3))
        addNode(scene, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 100f, h = 100f)
        addNode(scene, 3, parentId = 1, x = 0f, y = 0f, w = 100f, h = 0f, children = intArrayOf(4, 5))
        val btn = addNode(scene, 4, parentId = 3, kind = KIND_BUTTON, x = 0f, y = 0f, w = 50f, h = 40f, flags = FLAG_PRESSABLE)
        btn.label = "FloatingAction"
        addNode(scene, 5, parentId = 3, x = 50f, y = 0f, w = 50f, h = 40f).bgColor = 0xFF222222.toInt()
        scene.roots = intArrayOf(1)

        val hitBtn = hitTestScene(
            scene, 0, { null }, 25f, 20f,
            nativeViewsEnabled = true,
        )
        requireEquals(4, hitBtn.pressableId, "overflowing button inside zero-height wrapper wins pointer hit")
        requireEquals(0, hitBtn.nativeViewId, "overflowing button suppresses native view pointer hit")

        val hitBox = hitTestScene(
            scene, 0, { null }, 75f, 20f,
            nativeViewsEnabled = true,
        )
        requireEquals(0, hitBox.nativeViewId, "overflowing opaque box suppresses native view pointer hit")
        requireTrue(hitBox.hitAny) { "overflowing opaque box registers canvas hit" }

        val hitNative = hitTestScene(
            scene, 0, { null }, 25f, 70f,
            nativeViewsEnabled = true,
        )
        requireEquals(2, hitNative.nativeViewId, "uncovered native view region below overflow stays hittable")

        requireEquals(
            4,
            CanvasAccessibility.hitVirtualAt(
                scene, 25f, 20f, 200f, 200f,
                nativeViewsEnabled = true,
                includeSentinels = true,
            ),
            "Explore-by-Touch hits overflowing button over native view",
        )
        requireEquals(
            CanvasAccessibility.OPAQUE_BARRIER_SENTINEL,
            CanvasAccessibility.hitVirtualAt(
                scene, 75f, 20f, 200f, 200f,
                nativeViewsEnabled = true,
                includeSentinels = true,
            ),
            "Explore-by-Touch hits overflowing opaque box barrier instead of passing through to native view",
        )
        requireEquals(
            CanvasAccessibility.NATIVE_VIEW_PASSTHROUGH_SENTINEL,
            CanvasAccessibility.hitVirtualAt(
                scene, 25f, 70f, 200f, 200f,
                nativeViewsEnabled = true,
                includeSentinels = true,
            ),
            "Explore-by-Touch passes through on uncovered native view region",
        )
    }

    private fun testBackdropPlanTranslucentGroupCutoutsAndLiftedReorder() {
        // 1. White root -> 50%-opaque parent -> [opaque blue native view (3), opaque red sibling (4) on x=50..100].
        val s1 = SceneState()
        addNode(s1, 1, w = 200f, h = 200f, children = intArrayOf(2)).bgColor = 0xFFFFFFFF.toInt()
        addNode(s1, 2, parentId = 1, w = 200f, h = 200f, opacity = 0.5f, children = intArrayOf(3, 4))
        addNode(s1, 3, parentId = 2, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 100f, h = 100f).bgColor = 0xFF0000FF.toInt()
        addNode(s1, 4, parentId = 2, x = 50f, y = 0f, w = 50f, h = 100f).bgColor = 0xFFFF0000.toInt()
        s1.roots = intArrayOf(1)

        val p1 = resolveNativeBackdropPlan(s1, 3)
        requireEquals(1f, p1.containerAlpha, "white root folds 1.0 containerAlpha")
        requireEquals(2, p1.layers.size, "white root + 0.5 group layer preserved")
        requireEquals(0xFFFFFFFF.toInt(), p1.layers[0].color, "layer 0 is opaque white root")
        requireEquals(0.5f, p1.layers[1].alpha, "layer 1 is 0.5 translucent group")
        requireEquals(true, p1.needsRootSaveLayer, "final cutouts require root saveLayer")
        requireEquals(1, p1.finalCutouts.size, "later opaque sibling registers final cutout")
        requireEquals(1, p1.canvasPunchExclusions.size, "later opaque Canvas sibling registers canvas punch exclusion")
        val c1 = p1.finalCutouts[0]
        requireEquals(50f, c1.leftDp, "cutout left matches overlapping sibling")
        requireEquals(100f, c1.rightDp, "cutout right matches overlapping sibling")

        // Lifted reorder row (hiddenReorderRowId = 4) must NOT register a cutout.
        val p1Lifted = resolveNativeBackdropPlan(s1, 3, hiddenReorderRowId = 4)
        requireEquals(0, p1Lifted.finalCutouts.size, "lifted reorder row produces no cutout")
        requireEquals(0, p1Lifted.canvasPunchExclusions.size, "lifted reorder row produces no canvas exclusion")

        // 2. Transparent root -> 50%-opaque parent -> [opaque blue native view (2), zero-height wrapper (3) -> opaque child (4)].
        val s2 = SceneState()
        addNode(s2, 1, w = 200f, h = 200f, opacity = 0.5f, children = intArrayOf(2, 3))
        addNode(s2, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 100f, h = 100f).bgColor = 0xFF0000FF.toInt()
        addNode(s2, 3, parentId = 1, x = 0f, y = 0f, w = 100f, h = 0f, children = intArrayOf(4))
        addNode(s2, 4, parentId = 3, x = 20f, y = 10f, w = 40f, h = 50f).bgColor = 0xFF00FF00.toInt()
        s2.roots = intArrayOf(1)

        val p2 = resolveNativeBackdropPlan(s2, 2)
        requireEquals(0.5f, p2.containerAlpha, "transparent group folds 0.5 into containerAlpha while finalCutouts runs on rootSave")
        requireEquals(0, p2.layers.size, "transparent group needs no nested backdrop layer")
        requireEquals(true, p2.needsRootSaveLayer, "finalCutouts forces rootSave on container")
        requireEquals(1, p2.finalCutouts.size, "overflowing opaque child inside zero-height wrapper emits final cutout")
        requireEquals(1, p2.canvasPunchExclusions.size, "overflowing opaque Canvas child emits punch exclusion")
        requireEquals(20f, p2.finalCutouts[0].leftDp, "overflow cutout left")
        requireEquals(60f, p2.finalCutouts[0].rightDp, "overflow cutout right")
    }

    private fun testAncestorCornerRadiusPaintOnlyDeltaBumpsNativeLayoutSeq() {
        val scene = SceneState().apply { trackNativeViews = true }
        val anc = addNode(scene, 1, w = 200f, h = 200f, children = intArrayOf(2))
        anc.bgColor = 0xFFFFFFFF.toInt()
        anc.radiusTL = 8f
        anc.radiusTR = 8f
        anc.radiusBR = 8f
        anc.radiusBL = 8f
        addNode(scene, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 100f, h = 100f)
        scene.roots = intArrayOf(1)

        fun applyPaint(rev: Long, bg: Int, rtl: Float, rtr: Float, rbr: Float, rbl: Float) {
            val b = ByteBuffer.allocate(160).order(ByteOrder.LITTLE_ENDIAN)
            b.putLong(rev).putInt(1).put(0).putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
            b.putInt(1).put(MASK_PAINT.toByte())
            b.putInt(bg)
            b.putFloat(0f).putFloat(0f).putFloat(0f).putFloat(0f)
            b.putInt(0).putInt(0).putInt(0).putInt(0)
            b.putFloat(rtl).putFloat(rtr).putFloat(rbr).putFloat(rbl)
            b.putInt(0).putInt(0).putInt(0).putInt(0)
            val bytes = ByteArray(b.position())
            b.flip()
            b.get(bytes)
            scene.applyDelta(bytes)
        }

        val seq0 = scene.nativeViewLayoutSeq
        applyPaint(2L, 0xFFFFFFFF.toInt(), 8f, 8f, 8f, 8f)
        requireEquals(seq0, scene.nativeViewLayoutSeq, "unchanged ancestor paint must not bump nativeViewLayoutSeq")

        applyPaint(3L, 0xFFFFFFFF.toInt(), 24f, 24f, 24f, 24f)
        val seq1 = scene.nativeViewLayoutSeq
        requireTrue(seq1 > seq0) { "positive-to-positive ancestor radius edit (8 -> 24) must bump nativeViewLayoutSeq" }

        applyPaint(4L, 0xFFFFFFFF.toInt(), 24f, 12f, 24f, 24f)
        requireTrue(scene.nativeViewLayoutSeq > seq1) { "asymmetric ancestor corner radius edit must bump nativeViewLayoutSeq" }
    }

    private fun testHiddenReorderRowUnoccludesNativeViewWithAndWithoutCache() {
        val scene = SceneState()
        addNode(scene, 1, w = 200f, h = 200f, children = intArrayOf(2, 3))
        addNode(scene, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 100f, h = 80f)
        addNode(scene, 3, parentId = 1, x = 0f, y = 0f, w = 100f, h = 80f).bgColor = 0xFF112233.toInt()
        scene.roots = intArrayOf(1)

        val cache = OcclusionSyncCache()
        requireTrue(
            scene.coveredByLaterSibling(2, 0f, 0f, 100f, 80f, hiddenReorderRowId = 0, strictOpaqueUnrounded = true, requirePointerOpaque = true, cache = null),
        ) { "uncached: opaque later sibling covers native view when not lifted" }
        requireTrue(
            scene.coveredByLaterSibling(2, 0f, 0f, 100f, 80f, hiddenReorderRowId = 0, strictOpaqueUnrounded = true, requirePointerOpaque = true, cache = cache),
        ) { "cached: opaque later sibling covers native view when not lifted" }

        requireTrue(
            !scene.coveredByLaterSibling(2, 0f, 0f, 100f, 80f, hiddenReorderRowId = 3, strictOpaqueUnrounded = true, requirePointerOpaque = true, cache = null),
        ) { "uncached: lifted reorder row does not occlude underlying native view" }
        requireTrue(
            !scene.coveredByLaterSibling(2, 0f, 0f, 100f, 80f, hiddenReorderRowId = 3, strictOpaqueUnrounded = true, requirePointerOpaque = true, cache = cache),
        ) { "cached: lifted reorder row invalidates cache and does not occlude underlying native view" }

        requireTrue(
            scene.coveredByLaterSibling(2, 0f, 0f, 100f, 80f, hiddenReorderRowId = 0, strictOpaqueUnrounded = true, requirePointerOpaque = true, cache = cache),
        ) { "cached: releasing lifted reorder row restores occlusion" }
    }

    private fun testCanvasHitTestTinyScaleAndZeroWidthNativeView() {
        val scene = SceneState()
        addNode(scene, 1, w = 200f, h = 200f, children = intArrayOf(2, 3))
        // Scaled native view (2): 200x200 at (0,0), center (100,100). At scale=0.01 displayed box is [99,101)x[99,101).
        addNode(scene, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 200f, h = 200f)
        // Zero-width native view (3) at (0,0).
        addNode(scene, 3, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 0f, h = 50f)
        scene.roots = intArrayOf(1)

        val tinyScale = GestureController.TransformState().apply { scale = 0.01f }
        val hitCenter = hitTestScene(scene, 0, { id -> if (id == 2) tinyScale else null }, 100f, 100f, nativeViewsEnabled = true)
        requireEquals(2, hitCenter.nativeViewId, "center of 0.01x scaled native view hits")

        val missOutsideTiny = hitTestScene(scene, 0, { id -> if (id == 2) tinyScale else null }, 102f, 100f, nativeViewsEnabled = true)
        requireEquals(0, missOutsideTiny.nativeViewId, "point 2dp from center misses 0.01x scaled native view (no 0.05 clamp)")

        val zeroScale = GestureController.TransformState().apply { scale = 0f }
        val missZeroScale = hitTestScene(scene, 0, { id -> if (id == 2) zeroScale else null }, 100f, 100f, nativeViewsEnabled = true)
        requireEquals(0, missZeroScale.nativeViewId, "zero-scale native view never hits")

        // Check zero-width native view alone at (0, 25).
        val zeroWScene = SceneState()
        addNode(zeroWScene, 1, w = 200f, h = 200f, children = intArrayOf(2))
        addNode(zeroWScene, 2, parentId = 1, kind = KIND_NATIVE_VIEW, x = 0f, y = 0f, w = 0f, h = 50f)
        zeroWScene.roots = intArrayOf(1)
        val missZeroW = hitTestScene(zeroWScene, 0, { null }, 0f, 25f, nativeViewsEnabled = true)
        requireEquals(0, missZeroW.nativeViewId, "zero-width native view at x==0 must not hit")
    }

    private fun testHiddenBindingAccessibilityModeStaysHidden() {
        val hiddenDisabledBypass = resolveNativeContainerAxMode(
            isHidden = true,
            isInert = false,
            isAxHidden = false,
            isDisabled = true,
            hasBypassedProvider = true,
            hasMountedView = true,
        )
        requireEquals(false, hiddenDisabledBypass.useDisabledProxy, "hidden binding never activates disabled proxy")
        requireEquals(
            View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS,
            hiddenDisabledBypass.containerImportantForAx,
            "hidden binding keeps NO_HIDE_DESCENDANTS even with bypassed provider",
        )
        requireEquals(false, hiddenDisabledBypass.allowExploreHoverWhenDisabled, "hidden binding never allows disabled explore hover")
        requireEquals(true, hiddenDisabledBypass.hideAccessibilityHover, "hidden binding keeps accessibility hover hidden")

        val visibleDisabledBypass = resolveNativeContainerAxMode(
            isHidden = false,
            isInert = false,
            isAxHidden = false,
            isDisabled = true,
            hasBypassedProvider = true,
            hasMountedView = true,
        )
        requireEquals(true, visibleDisabledBypass.useDisabledProxy, "visible disabled bypassed binding activates proxy")
        requireEquals(
            View.IMPORTANT_FOR_ACCESSIBILITY_YES,
            visibleDisabledBypass.containerImportantForAx,
            "visible disabled bypassed binding uses IMPORTANT_FOR_ACCESSIBILITY_YES",
        )
        requireEquals(true, visibleDisabledBypass.allowExploreHoverWhenDisabled, "visible disabled binding allows Explore-by-Touch hover")
        requireEquals(false, visibleDisabledBypass.hideAccessibilityHover, "visible disabled binding exposes hover")

        val visibleEnabled = resolveNativeContainerAxMode(
            isHidden = false,
            isInert = false,
            isAxHidden = false,
            isDisabled = false,
            hasBypassedProvider = false,
            hasMountedView = true,
        )
        requireEquals(false, visibleEnabled.useDisabledProxy, "visible enabled binding does not use proxy")
        requireEquals(View.IMPORTANT_FOR_ACCESSIBILITY_NO, visibleEnabled.containerImportantForAx, "visible enabled container uses NO")
        requireEquals(false, visibleEnabled.hideAccessibilityHover, "visible enabled binding exposes hover")
    }
}

package exact.android

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.PorterDuff
import android.graphics.PorterDuffXfermode
import kotlin.math.abs

private fun requireTrue(cond: Boolean, msg: () -> String) {
    if (!cond) throw AssertionError(msg())
}

private fun requireEquals(expected: Any?, actual: Any?, label: String) {
    if (expected != actual) throw AssertionError("$label: expected <$expected>, got <$actual>")
}

private fun requireClose(expected: Float, actual: Float, tol: Float, label: String) {
    if (abs(expected - actual) > tol) {
        throw AssertionError("$label: expected $expected +/- $tol, got $actual")
    }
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
    bgColor: Int = 0,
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
    n.bgColor = bgColor
    n.opacity = opacity
    n.flags = flags
    n.inert = inert
    n.children = children
    scene.nodes[id] = n
    return n
}

/**
 * Deterministic JVM regression suite for Android Video & Canvas fixes:
 * 1. Authored `inert=true` stays painted (and video-projected) while `FLAG_COVERED` hides covered routes.
 * 2. Translucent ancestor (`saveLayerAlpha`) punches video cutout onto enclosing canvas before
 *    opening the layer, preserving nested overlays and later opaque siblings.
 * 3. Off-center video under ancestor scale, rotation, and nested transforms composes around each
 *    ancestor's actual center pivot (matching `ExactCanvasView`).
 * 4. Video discovery, ancestor calculation, geometry projection, and clipping work at depth 63,
 *    64, 66, and 128+.
 * 5. Scroll-out retirement preserves playback position per `(nodeId, generation, src, bundled)`
 *    across both playing and paused states and clears on `src`/generation/unmount changes.
 * 6. Paint-order video discovery prunes unrelated subtrees using `ancestors`, keeping visited node
 *    count O(1) as unrelated sibling subtrees grow from 50 to 500 to 2000 leaves, while preserving
 *    covered-by-later-sibling occlusion.
 */
object VideoCanvasTest {
    @JvmStatic
    fun main(args: Array<String>) {
        testAuthoredInertVsCoveredPaintAndVideo()
        testTranslucentAncestorVideoCutoutAndSiblings()
        testOffCenterVideoParentScaleRotationAndNested()
        testGestureHeight()
        testDeepVideoDiscoveryGeometryAndClipping()
        testScrollOutPlaybackPositionRetention()
        testPrunedPaintOrderTraversalConstantInUnrelatedSubtreeSize()
        testWholeDeltaPreservesSavedPositionsAndHardResetClears()
        testVideoStackZOrderAndPrivacySafeErrorLogs()
        testLiftedReorderRowExcludedFromVideoOrderAndProjection()
        println("VideoCanvasTest: all 10 suites passed")
    }

    // Authored inert=true must NOT hide video or canvas paint, whereas FLAG_COVERED must.
    private fun testAuthoredInertVsCoveredPaintAndVideo() {
        val scene = SceneState()
        // Root -> [authoredInertCol (inert=true, FLAG_COVERED=0) -> video 3,
        //          coveredRoute (inert=true, FLAG_COVERED set) -> video 5]
        addNode(scene, 1, w = 400f, h = 400f, children = intArrayOf(2, 4))
        addNode(scene, 2, parentId = 1, w = 200f, h = 100f, inert = true, flags = 0, children = intArrayOf(3))
        val vAuthored = addNode(scene, 3, parentId = 2, kind = KIND_VIDEO, x = 10f, y = 10f, w = 120f, h = 60f, inert = true, flags = 0)
        addNode(scene, 4, parentId = 1, w = 200f, h = 100f, inert = true, flags = FLAG_COVERED, children = intArrayOf(5))
        val vCovered = addNode(scene, 5, parentId = 4, kind = KIND_VIDEO, x = 10f, y = 10f, w = 120f, h = 60f, inert = true, flags = FLAG_COVERED)
        scene.roots = intArrayOf(1)

        val videoIds = setOf(3, 5)
        val ancestors = ExactVideoHost.computeVideoAncestors(scene, videoIds)
        val order = ArrayList<Int>()
        ExactVideoHost.collectVideoPaintOrder(scene, videoIds, ancestors, order)
        requireEquals(listOf(3), order, "paint order includes authored-inert video and excludes covered-route video")

        val pAuthored = ExactVideoHost.projectVideoGeometry(scene, vAuthored)
        requireTrue(pAuthored != null) { "authored inert video must still project geometry" }
        requireClose(10f, pAuthored!!.leftDp, 0.01f, "authored inert video leftDp")

        val pCovered = ExactVideoHost.projectVideoGeometry(scene, vCovered)
        requireEquals(null, pCovered, "covered-route video must NOT project geometry")

        // Verify an authored-inert opaque sibling still counts as an occluding visual cover,
        // whereas a covered-route sibling does not.
        val scene2 = SceneState()
        addNode(scene2, 1, w = 300f, h = 300f, children = intArrayOf(2, 3))
        addNode(scene2, 2, parentId = 1, kind = KIND_VIDEO, w = 100f, h = 100f)
        val inertOverlay = addNode(scene2, 3, parentId = 1, w = 100f, h = 100f, bgColor = 0xFF00FF00.toInt(), inert = true, flags = 0)
        scene2.roots = intArrayOf(1)
        requireTrue(scene2.coveredByLaterSibling(2, 0f, 0f, 100f, 100f)) {
            "visible authored-inert opaque overlay must still occlude earlier video"
        }
        inertOverlay.flags = FLAG_COVERED
        requireTrue(!scene2.coveredByLaterSibling(2, 0f, 0f, 100f, 100f)) {
            "covered-route sibling must not occlude active video"
        }
    }

    // Translucent ancestor saveLayerAlpha must punch video hole through red root while
    // keeping internal overlays at ancestor opacity and later siblings above the video.
    private fun testTranslucentAncestorVideoCutoutAndSiblings() {
        val scene = SceneState()
        // Root (200x200 opaque red) -> [
        //   TranslucentCol (opacity=0.5, bg=opaque green, 160x160 at (20,20)) -> [
        //     Video (60x60 at (10,10) => root 30..90),
        //     InnerOverlay (blue, 20x60 at (50,10) => root 70..90, covers right third of video)
        //   ],
        //   LaterSibling (opaque white, 20x20 at (30,30) => root 30..50, covers top-left corner of video)
        // ]
        val root = addNode(scene, 1, w = 200f, h = 200f, bgColor = 0xFFFF0000.toInt(), children = intArrayOf(2, 5))
        addNode(scene, 2, parentId = 1, x = 20f, y = 20f, w = 160f, h = 160f, bgColor = 0xFF00FF00.toInt(), opacity = 0.5f, children = intArrayOf(3, 4))
        addNode(scene, 3, parentId = 2, kind = KIND_VIDEO, x = 10f, y = 10f, w = 60f, h = 60f)
        addNode(scene, 4, parentId = 2, x = 50f, y = 10f, w = 20f, h = 60f, bgColor = 0xFF0000FF.toInt())
        addNode(scene, 5, parentId = 1, x = 30f, y = 30f, w = 20f, h = 20f, bgColor = 0xFFFFFFFF.toInt())
        scene.roots = intArrayOf(1)

        val videoAncestors = ExactVideoHost.computeVideoAncestors(scene, setOf(3))
        val clearPaint = Paint().apply { xfermode = PorterDuffXfermode(PorterDuff.Mode.CLEAR) }
        val fillPaint = Paint()

        fun paintTree(canvas: Canvas, node: SceneNode, punchBeforeAlpha: Boolean) {
            if (node.isCovered || node.opacity <= 0f) return
            val save = canvas.save()
            canvas.translate(node.x, node.y)
            val hasVideoDesc = videoAncestors.contains(node.id)
            val alphaSave = if (node.opacity < 0.999f && node.kind != KIND_VIDEO) {
                if (punchBeforeAlpha && hasVideoDesc) {
                    ExactVideoHost.punchVideoDescendants(
                        canvas = canvas,
                        scene = scene,
                        container = node,
                        wPx = node.width,
                        hPx = node.height,
                        density = 1f,
                        viewHeightPx = 200f,
                        hiddenReorderRowId = 0,
                        transformFor = { null },
                        ancestorCheck = { videoAncestors.contains(it) },
                        punchLeaf = { c, _, w, h -> c.drawRect(0f, 0f, w, h, clearPaint) },
                    )
                }
                canvas.saveLayerAlpha(0f, 0f, node.width, node.height, Math.round(node.opacity * 255f))
            } else {
                -1
            }
            if (node.kind == KIND_VIDEO) {
                canvas.drawRect(0f, 0f, node.width, node.height, clearPaint)
            } else if (node.bgColor != 0) {
                fillPaint.color = node.bgColor
                canvas.drawRect(0f, 0f, node.width, node.height, fillPaint)
            }
            for (cid in node.children) {
                scene.nodes[cid]?.let { paintTree(canvas, it, punchBeforeAlpha) }
            }
            if (alphaSave >= 0) canvas.restoreToCount(alphaSave)
            canvas.restoreToCount(save)
        }

        // Baseline buggy behavior (without pre-layer punch): unoccluded video center (60,60) stays opaque red!
        val buggyBmp = Bitmap.createBitmap(200, 200, Bitmap.Config.ARGB_8888)
        paintTree(Canvas(buggyBmp), root, punchBeforeAlpha = false)
        requireEquals(0xFFFF0000.toInt(), buggyBmp.getPixel(60, 60), "seed control: without fix, red root hides video")

        // Fixed behavior:
        val fixedBmp = Bitmap.createBitmap(200, 200, Bitmap.Config.ARGB_8888)
        paintTree(Canvas(fixedBmp), root, punchBeforeAlpha = true)
        // 1. Unoccluded video center (60, 60) is completely transparent [0,0,0,0] so TextureView (at alpha 0.5) shows through.
        requireEquals(0x00000000, fixedBmp.getPixel(60, 60), "unoccluded video center must be clear")
        // 2. Inner overlay at (80, 60) composites blue at 50% alpha over transparent hole (not red!).
        val innerPx = fixedBmp.getPixel(80, 60)
        val innerA = (innerPx ushr 24) and 0xFF
        val innerR = (innerPx ushr 16) and 0xFF
        val innerB = innerPx and 0xFF
        requireTrue(innerA in 126..129) { "inner overlay alpha should be ~128, got $innerA" }
        requireEquals(0, innerR, "inner overlay over video must not bleed red root")
        requireEquals(255, innerB, "inner overlay blue channel")
        // 3. Later sibling at (40, 40) paints opaque white on top of the video cutout.
        requireEquals(0xFFFFFFFF.toInt(), fixedBmp.getPixel(40, 40), "later sibling must cover video")
        // 4. Outside translucent column at (5, 5) remains opaque red root.
        requireEquals(0xFFFF0000.toInt(), fixedBmp.getPixel(5, 5), "root outside column remains red")
        // 5. Inside translucent column outside video at (25, 25) is 50% green over red.
        val colPx = fixedBmp.getPixel(25, 25)
        val colR = (colPx ushr 16) and 0xFF
        val colG = (colPx ushr 8) and 0xFF
        requireTrue(colR in 126..129 && colG in 126..129) {
            "translucent column background outside video must blend 50% green over red, got 0x${colPx.toUInt().toString(16)}"
        }

        // Nested translucent ancestors (0.5 inside 0.5) must also clear all the way through to root.
        val nestedScene = SceneState()
        val nRoot = addNode(nestedScene, 1, w = 100f, h = 100f, bgColor = 0xFFFF0000.toInt(), children = intArrayOf(2))
        addNode(nestedScene, 2, parentId = 1, w = 100f, h = 100f, opacity = 0.5f, children = intArrayOf(3))
        addNode(nestedScene, 3, parentId = 2, w = 100f, h = 100f, opacity = 0.5f, children = intArrayOf(4))
        addNode(nestedScene, 4, parentId = 3, kind = KIND_VIDEO, x = 20f, y = 20f, w = 40f, h = 40f)
        nestedScene.roots = intArrayOf(1)
        val nestedAnc = ExactVideoHost.computeVideoAncestors(nestedScene, setOf(4))
        fun paintNested(canvas: Canvas, node: SceneNode) {
            val save = canvas.save()
            canvas.translate(node.x, node.y)
            val alphaSave = if (node.opacity < 0.999f && node.kind != KIND_VIDEO) {
                if (nestedAnc.contains(node.id)) {
                    ExactVideoHost.punchVideoDescendants(
                        canvas, nestedScene, node, node.width, node.height, 1f, 100f, 0, { null }, { nestedAnc.contains(it) },
                        { c, _, w, h -> c.drawRect(0f, 0f, w, h, clearPaint) },
                    )
                }
                canvas.saveLayerAlpha(0f, 0f, node.width, node.height, Math.round(node.opacity * 255f))
            } else -1
            if (node.kind == KIND_VIDEO) canvas.drawRect(0f, 0f, node.width, node.height, clearPaint)
            else if (node.bgColor != 0) { fillPaint.color = node.bgColor; canvas.drawRect(0f, 0f, node.width, node.height, fillPaint) }
            for (cid in node.children) nestedScene.nodes[cid]?.let { paintNested(canvas, it) }
            if (alphaSave >= 0) canvas.restoreToCount(alphaSave)
            canvas.restoreToCount(save)
        }
        val nestedBmp = Bitmap.createBitmap(100, 100, Bitmap.Config.ARGB_8888)
        paintNested(Canvas(nestedBmp), nRoot)
        requireEquals(0x00000000, nestedBmp.getPixel(40, 40), "nested translucent ancestors must leave video clear")
    }

    internal fun testGestureHeight() {
        val scene = SceneState()
        val video = addNode(scene, 1, kind = KIND_VIDEO, w = 80f, h = 48f, flags = FLAG_PRESSABLE)
        scene.roots = intArrayOf(video.id)
        val transform = GestureController.TransformState()
        for ((sample, expected) in listOf(0f to 0f, Float.NaN to 48f, -1f to 48f, 16f to 16f)) {
            transform.readSample(doubleArrayOf(0.0, 0.0, 1.0, 0.0, 1.0, sample.toDouble()))
            val hit = hitTestScene(scene, 0, { transform }, 8f, 0f)
            requireEquals(if (expected > 0f) video.id else 0, hit.pressableId, "hit on upper edge at height $sample")
            if (expected > 0f) requireClose(expected, hit.pressableH, 0f, "press bounds")
            val accessible = CanvasAccessibility.hitVirtualAt(scene, 8f, 4f, 160f, 160f, { transform })
            requireTrue((accessible == video.id) == (expected > 0f)) { "accessibility hit at height $sample" }
            val projection = ExactVideoHost.projectVideoGeometry(scene, video) { transform }
            requireEquals(if (expected > 0f) expected else null, projection?.heightDp, "video height")
        }
        video.height = 0f
        requireEquals(16f, ExactVideoHost.projectVideoGeometry(scene, video) { transform }?.heightDp, "reopened video")
    }

    // Off-center video under parent scale, rotation, and nested transforms matches ExactCanvasView.
    private fun testOffCenterVideoParentScaleRotationAndNested() {
        // Case A (exact repro from issue): 20x20 video at x=120, y=40 inside 200x100 parent at (0,0) with scale=2.
        val scene = SceneState()
        addNode(scene, 1, x = 0f, y = 0f, w = 200f, h = 100f, children = intArrayOf(2))
        val video = addNode(scene, 2, parentId = 1, kind = KIND_VIDEO, x = 120f, y = 40f, w = 20f, h = 20f)
        scene.roots = intArrayOf(1)

        val scale2 = GestureController.TransformState().apply { scale = 2f }
        val pScale = ExactVideoHost.projectVideoGeometry(scene, video) { if (it == 1) scale2 else null }!!
        // Parent center = (100, 50). Video center = (130, 50).
        // Under scale=2 about (100, 50): center -> (160, 50), scaled bounds -> [140..180] x [30..70].
        // TextureView has layout size 20x20 and scaleX=scaleY=2 around its own center (10,10),
        // so its leftDp must be 160 - 10 = 150 and topDp = 50 - 10 = 40!
        requireClose(150f, pScale.leftDp, 0.01f, "scaled off-center leftDp")
        requireClose(40f, pScale.topDp, 0.01f, "scaled off-center topDp")
        requireClose(2f, pScale.scale, 0.001f, "scaled off-center scale")
        requireClose(140f, pScale.visLeft, 0.01f, "scaled off-center visLeft")
        requireClose(180f, pScale.visRight, 0.01f, "scaled off-center visRight")
        requireClose(30f, pScale.visTop, 0.01f, "scaled off-center visTop")
        requireClose(70f, pScale.visBottom, 0.01f, "scaled off-center visBottom")

        // Case B: Parent rotation 90° clockwise around parent center (100, 50).
        // Video center relative to parent center is (+30, 0). Rotated +90° -> (0, +30) => root center (100, 80).
        val rot90 = GestureController.TransformState().apply { rotateDeg = 90f }
        val pRot = ExactVideoHost.projectVideoGeometry(scene, video) { if (it == 1) rot90 else null }!!
        requireClose(90f, pRot.leftDp, 0.01f, "rotated 90° off-center leftDp (centerX=100 -> left=90)")
        requireClose(70f, pRot.topDp, 0.01f, "rotated 90° off-center topDp (centerY=80 -> top=70)")
        requireClose(90f, pRot.rotationDeg, 0.01f, "rotated 90° rotationDeg")
        requireClose(1f, pRot.scale, 0.001f, "rotated 90° scale")

        // Case C: Nested ancestor transforms: grandparent translate(10, 20) + scale(2) around (100, 100),
        // parent rotate(90) around (50, 50), child video off-center at (60, 40) size 20x20.
        val nested = SceneState()
        addNode(nested, 1, x = 0f, y = 0f, w = 200f, h = 200f, children = intArrayOf(2))
        addNode(nested, 2, parentId = 1, x = 50f, y = 50f, w = 100f, h = 100f, children = intArrayOf(3))
        val nVid = addNode(nested, 3, parentId = 2, kind = KIND_VIDEO, x = 60f, y = 40f, w = 20f, h = 20f)
        nested.roots = intArrayOf(1)
        val gpTr = GestureController.TransformState().apply { tx = 10f; ty = 20f; scale = 2f }
        val pTr = GestureController.TransformState().apply { rotateDeg = 90f }
        val pNested = ExactVideoHost.projectVideoGeometry(nested, nVid) {
            when (it) {
                1 -> gpTr
                2 -> pTr
                else -> null
            }
        }!!
        // Verify against reference Android Matrix composition (matching ExactCanvasView):
        val ref = android.graphics.Matrix()
        ref.preTranslate(10f, 20f)
        ref.preScale(2f, 2f, 100f, 100f)
        ref.preTranslate(50f, 50f)
        ref.preRotate(90f, 50f, 50f)
        ref.preTranslate(60f, 40f)
        val pt = floatArrayOf(10f, 10f)
        ref.mapPoints(pt)
        requireClose(pt[0] - 10f, pNested.leftDp, 0.01f, "nested transform leftDp matches Matrix")
        requireClose(pt[1] - 10f, pNested.topDp, 0.01f, "nested transform topDp matches Matrix")
        requireClose(2f, pNested.scale, 0.001f, "nested transform scale")
        requireClose(90f, pNested.rotationDeg, 0.01f, "nested transform rotationDeg")
    }

    // Video discovery, geometry, and clipping at depth 63, 64, 66, and 128.
    private fun testDeepVideoDiscoveryGeometryAndClipping() {
        for (depth in listOf(63, 64, 66, 128)) {
            val scene = SceneState()
            // Node 1..depth are nested columns; node (depth + 1) is the video leaf at depth `depth`.
            for (i in 1..depth) {
                val parent = if (i == 1) 0 else i - 1
                val n = addNode(
                    scene,
                    id = i,
                    parentId = parent,
                    x = 1f,
                    y = 0f,
                    w = 250f,
                    h = 150f,
                    children = intArrayOf(i + 1),
                )
                if (i == 1) {
                    // Clip at root so video shifted beyond clip width gets clipped cleanly.
                    n.clipEnabled = true
                    n.clipX = 0f
                    n.clipY = 0f
                    n.clipW = 200f
                    n.clipH = 150f
                }
            }
            val videoId = depth + 1
            val video = addNode(scene, id = videoId, parentId = depth, kind = KIND_VIDEO, x = 0f, y = 10f, w = 120f, h = 60f)
            scene.roots = intArrayOf(1)

            val videoIds = setOf(videoId)
            val ancestors = ExactVideoHost.computeVideoAncestors(scene, videoIds)
            requireEquals(depth, ancestors.size, "depth=$depth ancestor count")

            val order = ArrayList<Int>()
            ExactVideoHost.collectVideoPaintOrder(scene, videoIds, ancestors, order)
            requireEquals(listOf(videoId), order, "depth=$depth must discover video in paint order")

            val proj = ExactVideoHost.projectVideoGeometry(scene, video)
            requireTrue(proj != null) { "depth=$depth video must project non-null geometry" }
            val expectedX = depth.toFloat() // 1dp offset per ancestor
            requireClose(expectedX, proj!!.leftDp, 0.01f, "depth=$depth leftDp")
            requireClose(10f, proj.topDp, 0.01f, "depth=$depth topDp")
            // Root clip is [1..201] in root space (root at x=1, clipW=200).
            val expectedVisRight = minOf(expectedX + 120f, 201f)
            requireClose(expectedVisRight, proj.visRight, 0.01f, "depth=$depth clipped visRight")
            requireClose(expectedVisRight - expectedX, proj.localClipRightDp, 0.01f, "depth=$depth localClipRightDp")
        }
    }

    // Scroll-out retirement saves playback position and restores playing/paused state;
    // changing src, generation, or unmounting discards saved position.
    private fun testScrollOutPlaybackPositionRetention() {
        val store = ExactVideoHost.VideoPositionStore()
        val nodeId = 42
        val gen = 3
        val srcA = "assets/videos/demo-a.mp4"
        val srcB = "assets/videos/demo-b.mp4"

        // 1. Playing video scrolls out at 14,320 ms and scrolls back in with same (node, gen, src).
        store.save(nodeId, gen, srcA, bundled = true, positionMs = 14_320, completed = false)
        val restoredPlay = store.consume(nodeId, gen, srcA, bundled = true)
        requireTrue(restoredPlay != null) { "saved position must survive scroll-out retirement" }
        requireEquals(14_320, restoredPlay!!.positionMs, "restored playing timestamp")
        val playPlan = ExactVideoHost.planPreparedPlayback(
            paused = false,
            loop = false,
            savedPositionMs = restoredPlay.positionMs,
            savedCompleted = restoredPlay.completed,
            durationMs = 30_000,
        )
        requireEquals(14_320, playPlan.seekToMs, "playing restoration must seek to saved position")
        requireTrue(playPlan.shouldStart) { "playing restoration must resume playback" }
        requireTrue(!playPlan.completed) { "playing restoration must not be marked completed" }

        // 2. Paused video scrolls out at 9,875 ms and scrolls back in paused: MUST seek to 9,875 ms (NOT 0!).
        store.save(nodeId, gen, srcA, bundled = true, positionMs = 9_875, completed = false)
        val restoredPaused = store.consume(nodeId, gen, srcA, bundled = true)!!
        val pausedPlan = ExactVideoHost.planPreparedPlayback(
            paused = true,
            loop = false,
            savedPositionMs = restoredPaused.positionMs,
            savedCompleted = restoredPaused.completed,
            durationMs = 30_000,
        )
        requireEquals(9_875, pausedPlan.seekToMs, "paused restoration must seek to saved timestamp, not 0")
        requireTrue(!pausedPlan.shouldStart) { "paused restoration must stay paused" }

        // 3. Fresh paused video with no saved position still seeks to 0 to render the first frame.
        val freshPaused = ExactVideoHost.planPreparedPlayback(
            paused = true,
            loop = false,
            savedPositionMs = null,
            savedCompleted = false,
            durationMs = 30_000,
        )
        requireEquals(0, freshPaused.seekToMs, "fresh paused video seeks to 0")
        requireTrue(!freshPaused.shouldStart) { "fresh paused video stays paused" }

        // 4. Completed non-looping video stays at end without restarting on scroll-back.
        store.save(nodeId, gen, srcA, bundled = true, positionMs = 30_000, completed = true)
        val restoredDone = store.consume(nodeId, gen, srcA, bundled = true)!!
        val donePlan = ExactVideoHost.planPreparedPlayback(
            paused = false,
            loop = false,
            savedPositionMs = restoredDone.positionMs,
            savedCompleted = restoredDone.completed,
            durationMs = 30_000,
        )
        requireTrue(!donePlan.shouldStart) { "completed non-looping video must not restart on scroll-back" }
        requireTrue(donePlan.completed) { "completed flag preserved" }

        // 5. Changing src or generation discards saved position.
        store.save(nodeId, gen, srcA, bundled = true, positionMs = 12_000, completed = false)
        requireEquals(null, store.consume(nodeId, gen, srcB, bundled = true), "src change must invalidate saved position")
        requireEquals(0, store.size(), "invalidated entry removed on src mismatch")

        store.save(nodeId, gen, srcA, bundled = true, positionMs = 12_000, completed = false)
        requireEquals(null, store.consume(nodeId, gen + 1, srcA, bundled = true), "generation change must invalidate saved position")
        requireEquals(0, store.size(), "invalidated entry removed on generation mismatch")

        // 6. Removal/unmount clears saved position.
        store.save(nodeId, gen, srcA, bundled = true, positionMs = 8_000, completed = false)
        store.remove(nodeId)
        requireEquals(null, store.consume(nodeId, gen, srcA, bundled = true), "unmounted node must drop saved position")
    }

    // Paint-order walk must NOT descend into unrelated sibling subtrees; visited count stays O(1).
    private fun testPrunedPaintOrderTraversalConstantInUnrelatedSubtreeSize() {
        for (unrelatedLeaves in listOf(50, 500, 2000)) {
            val scene = SceneState()
            // Root (1) -> [VideoWrapper (2) -> Video (3), UnrelatedBranch (4) -> unrelatedLeaves, LaterOverlay (5)]
            addNode(scene, 1, w = 400f, h = 800f, children = intArrayOf(2, 4, 5))
            addNode(scene, 2, parentId = 1, w = 200f, h = 120f, children = intArrayOf(3))
            addNode(scene, 3, parentId = 2, kind = KIND_VIDEO, w = 200f, h = 120f)
            val leafIds = IntArray(unrelatedLeaves) { idx -> 100 + idx }
            addNode(scene, 4, parentId = 1, y = 200f, w = 400f, h = 500f, children = leafIds)
            for (i in 0 until unrelatedLeaves) {
                addNode(scene, 100 + i, parentId = 4, kind = KIND_TEXT, y = i.toFloat(), w = 200f, h = 20f)
            }
            addNode(scene, 5, parentId = 1, w = 200f, h = 120f, children = intArrayOf(6))
            val panel = addNode(scene, 6, parentId = 5, w = 200f, h = 120f)
            scene.roots = intArrayOf(1)

            val videoIds = setOf(3)
            val ancestors = ExactVideoHost.computeVideoAncestors(scene, videoIds)
            val order = ArrayList<Int>()
            val visited = ExactVideoHost.collectVideoPaintOrder(scene, videoIds, ancestors, order)
            requireEquals(listOf(3), order, "video discovered with $unrelatedLeaves unrelated leaves")

            requireEquals(3, visited, "visited nodes with $unrelatedLeaves unrelated leaves")
            fun covered() = scene.coveredByLaterSibling(3, 0f, 0f, 200f, 120f, transformFor = {
                check(it < 100) { "Transparent leaf requested a transform" }
                null
            })
            requireTrue(!covered()) { "Transparent siblings must not cover the video" }
            panel.bgColor = 0xFF000000.toInt()
            requireTrue(covered()) { "Overlay inherited the previous sibling's translation" }
        }
    }

    // Whole deltas (e.g., Dark Mode toggle) must NOT clear saved playback positions of
    // scrolled-out live videos, while decode-failure hard resets MUST clear them.
    private fun testWholeDeltaPreservesSavedPositionsAndHardResetClears() {
        val scene = SceneState()
        val store = ExactVideoHost.VideoPositionStore()
        var clearCalls = 0
        var resetCalls = 0
        scene.videoClearHook = { hardReset ->
            if (hardReset) {
                resetCalls++
                store.clear()
            } else {
                clearCalls++
            }
        }
        store.save(10, generation = 2, src = "https://cdn.example/clip.mp4?token=secret", bundled = false, positionMs = 42_500, completed = false)

        // Apply a whole delta: videoClearHook receives hardReset=false and saved positions survive.
        val buf = java.nio.ByteBuffer.allocate(128).order(java.nio.ByteOrder.LITTLE_ENDIAN)
        buf.putLong(2L) // revision
        buf.putInt(1) // generation
        buf.put(1.toByte()) // whole = true
        repeat(3) { buf.putInt(0) } // roots, removed nodes, renewed nodes
        buf.putInt(1) // nodes
        val caption = "音声 🎧".toByteArray()
        buf.putInt(1).put((MASK_GEOM or MASK_TEXT_STR).toByte())
        buf.putInt(1).put(KIND_TEXT.toByte()).put(ByteArray(26)) // role, flags, parent, bounds, inert
        buf.putInt(caption.size).put(caption)
        repeat(4) { buf.putInt(0) } // gestures, removed gestures, styles, reorders
        scene.applyDelta(buf.array().copyOf(buf.position()))
        requireEquals("音声 🎧", scene.nodes[1]?.text, "multibyte caption in whole delta")
        requireEquals(1, clearCalls, "whole delta invokes non-destructive video clear")
        requireEquals(0, resetCalls, "whole delta must not invoke hard reset")
        requireEquals(1, store.size(), "saved playback position survives whole delta")

        // Decode failure hard reset invokes hardReset=true and wipes saved positions.
        val modal = SceneEntry(1, 10, 0, 0f, 0f, 0, 1, 0, 0, true, false, false, isBackTop = true)
        scene.entries.add(modal)
        scene.entryByNode[10] = modal
        check(scene.predictiveBackEnabled())
        scene.resetOnDecodeFailure()
        check(!scene.predictiveBackEnabled() && scene.entryByNode.isEmpty())
        requireEquals(1, resetCalls, "decode failure triggers hard reset")
        requireEquals(0, store.size(), "hard reset clears saved playback positions")
    }

    // Z-order assignment keeps all videos strictly behind ExactCanvasView (z < 0) in paint
    // order without detaching TextureViews, and error logs redact URLs and exception messages.
    private fun testVideoStackZOrderAndPrivacySafeErrorLogs() {
        val zPlan = ExactVideoHost.computeVideoStackZ(listOf(10, 20, 30))
        requireEquals(3, zPlan.size, "z-plan covers all 3 videos")
        val z10 = zPlan.getValue(10)
        val z20 = zPlan.getValue(20)
        val z30 = zPlan.getValue(30)
        requireTrue(z10 < z20 && z20 < z30 && z30 < 0f) {
            "expected z10 < z20 < z30 < 0f (behind canvasView z=0f), got $zPlan"
        }
        val reordered = ExactVideoHost.computeVideoStackZ(listOf(30, 10, 20))
        requireTrue(reordered.getValue(30) < reordered.getValue(10) && reordered.getValue(10) < reordered.getValue(20) && reordered.getValue(20) < 0f) {
            "reordered z-plan preserves paint order behind canvasView: $reordered"
        }

        val secretToken = "sig_video_secret_987654"
        val secretUrl = "https://media.example.test/private/clip.mp4?token=$secretToken"
        val playErrLog = ExactVideoHost.formatVideoErrorLog(nodeId = 7, what = 1, extra = -1004, bundled = false)
        requireTrue(!playErrLog.contains(secretToken) && !playErrLog.contains("media.example.test")) {
            "playback error log must never contain URL/query: $playErrLog"
        }
        requireEquals("video playback error node=7 source=remote what=1 extra=-1004", playErrLog, "bounded playback error log")

        val setupErr = IllegalStateException("failed opening $secretUrl (auth=$secretToken)")
        val setupErrLog = ExactVideoHost.formatVideoSetupErrorLog(nodeId = 7, bundled = false, err = setupErr)
        requireTrue(!setupErrLog.contains(secretToken) && !setupErrLog.contains(secretUrl)) {
            "setup error log must never contain raw URL or exception message: $setupErrLog"
        }
        requireEquals("video setup failed node=7 source=remote error=IllegalStateException", setupErrLog, "bounded setup error log")
    }

    // Lifted reorder row is excluded from both collectVideoPaintOrder and projectVideoGeometry.
    private fun testLiftedReorderRowExcludedFromVideoOrderAndProjection() {
        val scene = SceneState()
        addNode(scene, 1, w = 300f, h = 300f, children = intArrayOf(2, 4))
        addNode(scene, 2, parentId = 1, w = 200f, h = 100f, children = intArrayOf(3))
        val vLifted = addNode(scene, 3, parentId = 2, kind = KIND_VIDEO, w = 120f, h = 60f)
        val vKeep = addNode(scene, 4, parentId = 1, kind = KIND_VIDEO, y = 120f, w = 120f, h = 60f)
        scene.roots = intArrayOf(1)

        val videoIds = setOf(3, 4)
        val ancestors = ExactVideoHost.computeVideoAncestors(scene, videoIds)
        val order = ArrayList<Int>()
        ExactVideoHost.collectVideoPaintOrder(scene, videoIds, ancestors, order, hiddenReorderRowId = 2)
        requireEquals(listOf(4), order, "lifted reorder row 2 excludes descendant video 3 from paint order")
        requireEquals(null, ExactVideoHost.projectVideoGeometry(scene, vLifted, hiddenReorderRowId = 2), "lifted ancestor suppresses video projection")
        requireEquals(null, ExactVideoHost.projectVideoGeometry(scene, vKeep, hiddenReorderRowId = 4), "lifted video itself suppresses video projection")
        requireTrue(ExactVideoHost.projectVideoGeometry(scene, vKeep, hiddenReorderRowId = 2) != null) {
            "uninvolved video continues projecting while another row is lifted"
        }

        // Wide scene (> 257 video-bearing sibling branches) never truncates earliest branch.
        val wide = SceneState()
        val count = 300
        val ids = IntArray(count) { it + 2 }
        addNode(wide, 1, w = 400f, h = 400f, children = ids)
        val wideIds = HashSet<Int>(count * 2)
        for (id in ids) {
            addNode(wide, id, parentId = 1, kind = KIND_VIDEO, w = 10f, h = 10f)
            wideIds.add(id)
        }
        wide.roots = intArrayOf(1)
        val wideAnc = ExactVideoHost.computeVideoAncestors(wide, wideIds)
        val wideOrder = ArrayList<Int>(count)
        ExactVideoHost.collectVideoPaintOrder(wide, wideIds, wideAnc, wideOrder)
        requireEquals(count, wideOrder.size, "wide scene preserves all $count video siblings without stack truncation")
        requireEquals(2, wideOrder.first(), "earliest sibling preserved in wide scene")
        requireEquals(count + 1, wideOrder.last(), "latest sibling preserved in wide scene")
    }
}

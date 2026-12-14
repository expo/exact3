package exact.android

import android.view.View
import android.view.accessibility.AccessibilityNodeInfo
import java.nio.ByteBuffer
import java.nio.ByteOrder

internal object Wave3AccessibilityTest {
    fun runAll() {
        testWireValidationAndAxvlDecoding()
        testValuedProgressUpdatesAndGenerationReuse()
        testModalSheetEscapeAndInertOcclusionParity()
        testLiveRegionRolesAndSemantics()
        testLiveRegionTrackerLifecycleAndCadence()
        testInactiveLiveRegionPruneAndGestureOpacity()
        testHiddenAncestryAndScopedLiveSnapshots()
        testTopologyInvalidationAndP1Scaling()
        testDeepTreeAncestryAndCycles()
    }

    private fun testWireValidationAndAxvlDecoding() {
        val scene = SceneState()
        scene.enableAccessibilityTracking()
        val buf = buildLiveRegionFixture()
        scene.applyDelta(buf)

        requireHybridTrue(scene.liveRegionIds.contains(1)) { "polite live region tracked in liveRegionIds" }
        requireHybridTrue(scene.liveRegionIds.contains(4)) { "nested alert tracked in liveRegionIds" }
        requireHybridTrue(!scene.liveRegionIds.contains(5)) { "aria-live=\"off\" child is not in liveRegionIds" }
        requireHybridTrue(LiveRegionTracker.hasNestedLiveBoundary(scene, scene.nodes[1]!!)) {
            "outer live box detects nested live/off boundary"
        }
        val collected = LiveRegionTracker.collectLiveRegionTextWithBoundary(scene, scene.nodes[1]!!)
        requireHybridEquals("Saved", collected.text, "outer live region excludes aria-hidden, nested live, and aria-live=off children")
        requireHybridTrue(collected.trailingNewline) { "trailing newline sentence boundary preserved before trim" }
        requireHybridEquals(
            "Inner alert",
            LiveRegionTracker.collectLiveRegionText(scene, scene.nodes[4]!!),
            "inner live region collects its own text",
        )

        val missingAxvlBuf = ByteBuffer.allocate(128).order(ByteOrder.LITTLE_ENDIAN)
        missingAxvlBuf.putLong(2L).putInt(1).put(0.toByte())
        missingAxvlBuf.putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
        missingAxvlBuf.putInt(99).put(MASK_GEOM.toByte())
        missingAxvlBuf.putInt(1).put(KIND_BOX.toByte()).put(ROLE_PROGRESSBAR.toByte())
        missingAxvlBuf.putInt(FLAG_AX_VALUED).putInt(1)
        missingAxvlBuf.putFloat(0f).putFloat(0f).putFloat(100f).putFloat(8f).put(0.toByte())
        repeat(4) { missingAxvlBuf.putInt(0) }
        requireThrows("missing AXVL tail for valued node") {
            SceneState().applyDelta(missingAxvlBuf.bytes())
        }

        val wrongNodeAxvl = ByteBuffer.allocate(128).order(ByteOrder.LITTLE_ENDIAN)
        wrongNodeAxvl.putLong(2L).putInt(1).put(0.toByte())
        wrongNodeAxvl.putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
        wrongNodeAxvl.putInt(99).put(MASK_GEOM.toByte())
        wrongNodeAxvl.putInt(1).put(KIND_BOX.toByte()).put(ROLE_PROGRESSBAR.toByte())
        wrongNodeAxvl.putInt(FLAG_AX_VALUED).putInt(1)
        wrongNodeAxvl.putFloat(0f).putFloat(0f).putFloat(100f).putFloat(8f).put(0.toByte())
        repeat(4) { wrongNodeAxvl.putInt(0) }
        wrongNodeAxvl.putInt(AX_VALUE_TAIL_MAGIC).putInt(1).putInt(77).putInt(500_000)
        requireThrows("AXVL tail naming wrong node id") {
            SceneState().applyDelta(wrongNodeAxvl.bytes())
        }

        val badRangeBuf = ByteBuffer.allocate(128).order(ByteOrder.LITTLE_ENDIAN)
        badRangeBuf.putLong(2L).putInt(1).put(0.toByte())
        badRangeBuf.putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
        badRangeBuf.putInt(99).put(MASK_GEOM.toByte())
        badRangeBuf.putInt(1).put(KIND_BOX.toByte()).put(ROLE_PROGRESSBAR.toByte())
        badRangeBuf.putInt(FLAG_AX_VALUED).putInt(1)
        badRangeBuf.putFloat(0f).putFloat(0f).putFloat(100f).putFloat(8f).put(0.toByte())
        repeat(4) { badRangeBuf.putInt(0) }
        badRangeBuf.putInt(AX_VALUE_TAIL_MAGIC).putInt(1).putInt(99).putInt(1_000_001)
        requireThrows("out-of-range AXVL value > 1_000_000") {
            SceneState().applyDelta(badRangeBuf.bytes())
        }

        val dupAxvlBuf = ByteBuffer.allocate(160).order(ByteOrder.LITTLE_ENDIAN)
        dupAxvlBuf.putLong(2L).putInt(1).put(0.toByte())
        dupAxvlBuf.putInt(1).putInt(1).putInt(0).putInt(0).putInt(2)
        for (nid in intArrayOf(98, 99)) {
            dupAxvlBuf.putInt(nid).put(MASK_GEOM.toByte())
            dupAxvlBuf.putInt(1).put(KIND_BOX.toByte()).put(ROLE_PROGRESSBAR.toByte())
            dupAxvlBuf.putInt(FLAG_AX_VALUED).putInt(1)
            dupAxvlBuf.putFloat(0f).putFloat(0f).putFloat(100f).putFloat(8f).put(0.toByte())
        }
        repeat(4) { dupAxvlBuf.putInt(0) }
        dupAxvlBuf.putInt(AX_VALUE_TAIL_MAGIC).putInt(2).putInt(98).putInt(100_000).putInt(98).putInt(200_000)
        requireThrows("duplicate AXVL entry") {
            SceneState().applyDelta(dupAxvlBuf.bytes())
        }

        for ((label, secondFlags) in listOf(
            "duplicate node valued then unvalued" to 0,
            "duplicate node valued then valued" to FLAG_AX_VALUED,
        )) {
            val dupNodeBuf = ByteBuffer.allocate(160).order(ByteOrder.LITTLE_ENDIAN)
            dupNodeBuf.putLong(2L).putInt(1).put(0.toByte())
            dupNodeBuf.putInt(1).putInt(1).putInt(0).putInt(0).putInt(2)
            for (flags in intArrayOf(FLAG_AX_VALUED, secondFlags)) {
                dupNodeBuf.putInt(99).put(MASK_GEOM.toByte())
                dupNodeBuf.putInt(1).put(KIND_BOX.toByte()).put(ROLE_PROGRESSBAR.toByte())
                dupNodeBuf.putInt(flags).putInt(1)
                dupNodeBuf.putFloat(0f).putFloat(0f).putFloat(100f).putFloat(8f).put(0.toByte())
            }
            repeat(4) { dupNodeBuf.putInt(0) }
            if (secondFlags != 0) {
                dupNodeBuf.putInt(AX_VALUE_TAIL_MAGIC).putInt(1).putInt(99).putInt(500_000)
            }
            requireThrows(label) { SceneState().applyDelta(dupNodeBuf.bytes()) }
        }
        val emptyAxvlBuf = emptyScene()
        emptyAxvlBuf.putInt(AX_VALUE_TAIL_MAGIC).putInt(0)
        requireThrows("empty AXVL tail count == 0") {
            SceneState().applyDelta(emptyAxvlBuf.bytes())
        }

        val negNodesBuf = ByteBuffer.allocate(64).order(ByteOrder.LITTLE_ENDIAN)
        negNodesBuf.putLong(2L).putInt(1).put(0.toByte())
        negNodesBuf.putInt(0).putInt(0).putInt(0).putInt(-1)
        repeat(4) { negNodesBuf.putInt(0) }
        requireThrows("negative nodeCount") { SceneState().applyDelta(negNodesBuf.bytes()) }

        val negChildrenBuf = ByteBuffer.allocate(128).order(ByteOrder.LITTLE_ENDIAN)
        negChildrenBuf.putLong(2L).putInt(1).put(0.toByte())
        negChildrenBuf.putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
        negChildrenBuf.putInt(1).put((MASK_GEOM or MASK_CHILDREN).toByte())
        negChildrenBuf.putInt(1).put(KIND_BOX.toByte()).put(ROLE_NONE.toByte())
        negChildrenBuf.putInt(0).putInt(0)
        negChildrenBuf.putFloat(0f).putFloat(0f).putFloat(10f).putFloat(10f).put(0.toByte())
        negChildrenBuf.putInt(-1)
        repeat(4) { negChildrenBuf.putInt(0) }
        requireThrows("negative childCount") { SceneState().applyDelta(negChildrenBuf.bytes()) }

        val negUtf8Buf = ByteBuffer.allocate(128).order(ByteOrder.LITTLE_ENDIAN)
        negUtf8Buf.putLong(2L).putInt(1).put(0.toByte())
        negUtf8Buf.putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
        negUtf8Buf.putInt(1).put((MASK_GEOM or MASK_TEXT_STR).toByte())
        negUtf8Buf.putInt(1).put(KIND_TEXT.toByte()).put(ROLE_TEXT.toByte())
        negUtf8Buf.putInt(0).putInt(0)
        negUtf8Buf.putFloat(0f).putFloat(0f).putFloat(10f).putFloat(10f).put(0.toByte())
        negUtf8Buf.putInt(-4)
        repeat(4) { negUtf8Buf.putInt(0) }
        requireThrows("negative UTF-8 length") { SceneState().applyDelta(negUtf8Buf.bytes()) }

        val badUtf8Buf = ByteBuffer.allocate(128).order(ByteOrder.LITTLE_ENDIAN)
        badUtf8Buf.putLong(2L).putInt(1).put(0.toByte())
        badUtf8Buf.putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
        badUtf8Buf.putInt(1).put((MASK_GEOM or MASK_TEXT_STR).toByte())
        badUtf8Buf.putInt(1).put(KIND_TEXT.toByte()).put(ROLE_TEXT.toByte())
        badUtf8Buf.putInt(0).putInt(0)
        badUtf8Buf.putFloat(0f).putFloat(0f).putFloat(10f).putFloat(10f).put(0.toByte())
        badUtf8Buf.putInt(2).put(0xFF.toByte()).put(0xFE.toByte())
        repeat(4) { badUtf8Buf.putInt(0) }
        requireThrows("malformed UTF-8 bytes") { SceneState().applyDelta(badUtf8Buf.bytes()) }

        for ((label, splitLen) in listOf("mid-code-point reorder split" to 1, "oob reorder idLen" to 9)) {
            val badReorder = ByteBuffer.allocate(128).order(ByteOrder.LITTLE_ENDIAN)
            badReorder.putLong(2L).putInt(1).put(1.toByte())
            repeat(7) { badReorder.putInt(0) }
            badReorder.putInt(1)
            badReorder.putInt(1).put(0.toByte()).put(0.toByte())
            badReorder.putInt(0).putInt(0).putInt(1).putInt(splitLen)
            badReorder.putInt(2).put(0xC3.toByte()).put(0xA9.toByte())
            requireThrows(label) { SceneState().applyDelta(badReorder.bytes()) }
        }
    }

    private fun testValuedProgressUpdatesAndGenerationReuse() {
        val scene = SceneState()
        scene.enableAccessibilityTracking()
        val buf = buildLiveRegionFixture()
        scene.applyDelta(buf)

        val seqBefore = scene.axDeltaSeq
        val vbuf = ByteBuffer.allocate(160).order(ByteOrder.LITTLE_ENDIAN)
        vbuf.putLong(2L).putInt(1).put(0.toByte())
        vbuf.putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
        vbuf.putInt(10).put(MASK_GEOM.toByte())
        vbuf.putInt(1).put(KIND_BOX.toByte()).put(ROLE_PROGRESSBAR.toByte())
        vbuf.putInt(FLAG_AX_VALUED or FLAG_AX_INVALID).putInt(1)
        vbuf.putFloat(0f).putFloat(0f).putFloat(100f).putFloat(8f).put(0.toByte())
        repeat(4) { vbuf.putInt(0) }
        vbuf.putInt(AX_VALUE_TAIL_MAGIC).putInt(1).putInt(10).putInt(625_000)
        scene.applyDelta(vbuf.bytes())
        requireHybridEquals(seqBefore + 1L, scene.axDeltaSeq, "applyDelta increments axDeltaSeq")
        val prog = scene.nodes[10]!!
        requireHybridTrue(prog.isAxValued) { "FLAG_AX_VALUED decoded" }
        requireHybridTrue(prog.isAxInvalid) { "FLAG_AX_INVALID decoded" }
        requireHybridEquals(625_000, prog.axValue, "axValue decoded from AXVL tail")
        requireHybridEquals(62.5f, CanvasAccessibility.rangePercentOf(prog), "rangePercentOf uses 0..100 scale")

        val v2buf = ByteBuffer.allocate(160).order(ByteOrder.LITTLE_ENDIAN)
        v2buf.putLong(3L).putInt(1).put(0.toByte())
        v2buf.putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
        v2buf.putInt(10).put(MASK_GEOM.toByte())
        v2buf.putInt(1).put(KIND_BOX.toByte()).put(ROLE_PROGRESSBAR.toByte())
        v2buf.putInt(FLAG_AX_VALUED or FLAG_AX_INVALID).putInt(1)
        v2buf.putFloat(0f).putFloat(0f).putFloat(100f).putFloat(8f).put(0.toByte())
        repeat(4) { v2buf.putInt(0) }
        v2buf.putInt(AX_VALUE_TAIL_MAGIC).putInt(1).putInt(10).putInt(750_000)
        scene.applyDelta(v2buf.bytes())
        requireHybridEquals(750_000, scene.nodes[10]!!.axValue, "incremental AXVL update applied")
        requireHybridTrue(((scene.axStateChanged[10] ?: 0) and AX_CHANGE_VALUE) != 0) {
            "same-generation AXVL change records AX_CHANGE_VALUE"
        }

        val genReuseBuf = ByteBuffer.allocate(160).order(ByteOrder.LITTLE_ENDIAN)
        genReuseBuf.putLong(4L).putInt(1).put(0.toByte())
        genReuseBuf.putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
        genReuseBuf.putInt(10).put(MASK_GEOM.toByte())
        genReuseBuf.putInt(2).put(KIND_BOX.toByte()).put(ROLE_PROGRESSBAR.toByte())
        genReuseBuf.putInt(FLAG_AX_VALUED).putInt(1)
        genReuseBuf.putFloat(0f).putFloat(0f).putFloat(100f).putFloat(8f).put(0.toByte())
        repeat(4) { genReuseBuf.putInt(0) }
        genReuseBuf.putInt(AX_VALUE_TAIL_MAGIC).putInt(1).putInt(10).putInt(100_000)
        scene.applyDelta(genReuseBuf.bytes())
        requireHybridEquals(null, scene.axStateChanged[10], "generation reuse suppresses bogus axStateChanged")
        scene.nodes[10]!!.apply { generation = 1; flags = FLAG_AX_VALUED or FLAG_AX_INVALID; axValue = 625_000 }

        prog.axValue = -1
        requireHybridEquals(100.0f, CanvasAccessibility.rangePercentOf(prog), "rangePercentOf clamps unsigned overflow")
        val resetProbe = SceneNode(11).apply { axValue = 500_000 }
        resetProbe.reset(12)
        requireHybridEquals(0, resetProbe.axValue, "SceneNode.reset clears axValue")

        val ubuf = ByteBuffer.allocate(128).order(ByteOrder.LITTLE_ENDIAN)
        ubuf.putLong(5L).putInt(1).put(0.toByte())
        ubuf.putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
        ubuf.putInt(10).put(MASK_GEOM.toByte())
        ubuf.putInt(1).put(KIND_BOX.toByte()).put(ROLE_PROGRESSBAR.toByte())
        ubuf.putInt(0).putInt(1)
        ubuf.putFloat(0f).putFloat(0f).putFloat(100f).putFloat(8f).put(0.toByte())
        repeat(4) { ubuf.putInt(0) }
        scene.applyDelta(ubuf.bytes())
        requireHybridEquals(0, scene.nodes[10]!!.axValue, "unvalued geom update resets axValue to 0")
        val progDiff = scene.axStateChanged[10] ?: 0
        requireHybridTrue((progDiff and AX_CHANGE_INVALID) != 0) { "clearing FLAG_AX_INVALID records AX_CHANGE_INVALID" }
        requireHybridTrue((progDiff and AX_CHANGE_VALUE) != 0) { "clearing FLAG_AX_VALUED records AX_CHANGE_VALUE" }
        requireHybridTrue((progDiff and AX_CHANGE_STATE) == 0) { "range change stays separate from AX_CHANGE_STATE" }

        val offBuf = ByteBuffer.allocate(128).order(ByteOrder.LITTLE_ENDIAN)
        offBuf.putLong(6L).putInt(1).put(0.toByte())
        offBuf.putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
        offBuf.putInt(4).put(MASK_GEOM.toByte())
        offBuf.putInt(1).put(KIND_TEXT.toByte()).put(ROLE_ALERT.toByte())
        offBuf.putInt(FLAG_AX_LIVE_OFF).putInt(1)
        offBuf.putFloat(0f).putFloat(48f).putFloat(200f).putFloat(24f).put(0.toByte())
        repeat(4) { offBuf.putInt(0) }
        scene.applyDelta(offBuf.bytes())
        requireHybridTrue(!scene.liveRegionIds.contains(4)) { "aria-live=\"off\" removes node from liveRegionIds" }
        requireHybridTrue(scene.axTopologyChanged) { "muting a live region sets axTopologyChanged so tracker prunes it" }

        val opBuf = ByteBuffer.allocate(128).order(ByteOrder.LITTLE_ENDIAN)
        opBuf.putLong(7L).putInt(1).put(0.toByte())
        opBuf.putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
        opBuf.putInt(10).put(MASK_TEXT_STYLE.toByte())
        opBuf.putInt(0).putFloat(14f).putShort(400).putFloat(0f).put(0).put(0).putFloat(0.5f).put(0).putShort(0)
        repeat(4) { opBuf.putInt(0) }
        scene.applyDelta(opBuf.bytes())
        requireHybridTrue(scene.axTopologyChanged) { "opacity crossing 0.99 cover threshold marks axTopologyChanged" }
        requireHybridTrue(scene.axTouchedIds.contains(10)) { "opacity crossing 0.99 adds node to axTouchedIds" }

        val disabledScene = SceneState()
        disabledScene.applyDelta(buf)
        requireHybridEquals(0L, disabledScene.axDeltaSeq, "disabled accessibility leaves axDeltaSeq untouched")
        requireHybridTrue(disabledScene.axTouchedIds.isEmpty()) { "disabled accessibility skips axTouchedIds bookkeeping" }
        requireHybridTrue(disabledScene.axStateChanged.isEmpty()) { "disabled accessibility skips axStateChanged bookkeeping" }
        requireHybridTrue(disabledScene.liveRegionIds.isEmpty()) { "disabled accessibility skips liveRegionIds bookkeeping" }
        disabledScene.nodes[2]!!.renderDirty = false
        val ariaOnlyBuf = ByteBuffer.allocate(128).order(ByteOrder.LITTLE_ENDIAN)
        ariaOnlyBuf.putLong(2L).putInt(1).put(0.toByte())
        ariaOnlyBuf.putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
        ariaOnlyBuf.putInt(2).put(MASK_GEOM.toByte())
        ariaOnlyBuf.putInt(1).put(KIND_TEXT.toByte()).put(ROLE_TEXT.toByte())
        ariaOnlyBuf.putInt(FLAG_AX_CHECKED or FLAG_AX_INVALID).putInt(1)
        ariaOnlyBuf.putFloat(0f).putFloat(0f).putFloat(200f).putFloat(24f).put(0.toByte())
        repeat(4) { ariaOnlyBuf.putInt(0) }
        disabledScene.applyDelta(ariaOnlyBuf.bytes())
        requireHybridTrue(!disabledScene.nodes[2]!!.renderDirty) {
            "pure ARIA flag flip does not dirty HWUI RenderNode"
        }
        requireHybridEquals(0L, disabledScene.axDeltaSeq, "disabled accessibility keeps axDeltaSeq at 0")
        disabledScene.enableAccessibilityTracking()
        requireHybridTrue(disabledScene.liveRegionIds.contains(1) && disabledScene.liveRegionIds.contains(4)) {
            "enableAccessibilityTracking lazily populates liveRegionIds"
        }
    }

    private fun testModalSheetEscapeAndInertOcclusionParity() {
        val sheetScene = SceneState()
        val inertShell = SceneNode(300).apply {
            kind = KIND_BOX; inert = true; width = 300f; height = 400f
            flags = FLAG_PRESSABLE; bgColor = 0xFFFFFFFF.toInt()
            children = intArrayOf(301)
        }
        val sheetBtn = SceneNode(301).apply {
            parentId = 300; kind = KIND_BUTTON; role = ROLE_BUTTON; generation = 1
            flags = FLAG_PRESSABLE; inert = false; x = 20f; y = 20f; width = 120f; height = 44f
        }
        sheetScene.roots = intArrayOf(300)
        sheetScene.nodes[300] = inertShell
        sheetScene.nodes[301] = sheetBtn
        sheetScene.entries.add(
            SceneEntry(
                visit = 1L, nodeId = 301, outlet = 1, colX = 0f, colW = 0f, order = 0,
                modalGroup = 0, column = 0, presentation = PRESENTATION_SHEET,
                selected = true, backGuarded = false, isPlaceholder = false,
            ),
        )
        requireHybridTrue(sheetScene.hasActiveModalEntry()) { "group-0 Presentation::Sheet counts as active modal" }
        val hitSheet = hitTestScene(sheetScene, 0, { null }, 40f, 40f)
        requireHybridEquals(301, hitSheet.pressableId, "hitTestScene reaches sheet button beneath inert ancestor")
        val hitInertBg = hitTestScene(sheetScene, 0, { null }, 250f, 350f)
        requireHybridEquals(0, hitInertBg.pressableId, "inert ancestor does not capture hits outside sheet")
        requireHybridTrue(ExactCanvasView.isRippleTargetLive(sheetScene, 301, 1)) {
            "ripple target on sheet button beneath inert ancestor is live"
        }
        requireHybridTrue(!ExactCanvasView.isRippleTargetLive(sheetScene, 300, 0)) {
            "inert ancestor itself is never a live ripple target"
        }
        requireHybridEquals(
            301,
            CanvasAccessibility.hitVirtualAt(sheetScene, 40f, 40f, 300f, 400f),
            "Explore-by-Touch reaches group-0 sheet beneath inert ancestor",
        )

        // Inert opaque sibling above an active button must neither block Explore-by-Touch nor
        // trigger coveredByLaterSibling, keeping collectAx, getVirtualViewAt, and hitTest in parity.
        val barrierScene = SceneState()
        barrierScene.roots = intArrayOf(1, 2)
        barrierScene.nodes[1] = SceneNode(1).apply {
            kind = KIND_BUTTON; role = ROLE_BUTTON; flags = FLAG_PRESSABLE
            width = 100f; height = 40f
        }
        barrierScene.nodes[2] = SceneNode(2).apply {
            kind = KIND_BOX; inert = true; bgColor = 0xFF000000.toInt()
            width = 100f; height = 40f
        }
        barrierScene.entries.add(SceneEntry(1L, 1, 1, 0f, 100f, 0, 1, 0, 0, true, false, false))
        requireHybridEquals(
            1,
            CanvasAccessibility.hitVirtualAt(barrierScene, 20f, 20f, 200f, 200f),
            "inert opaque sibling does not block Explore-by-Touch under active modal",
        )
        requireHybridTrue(!barrierScene.coveredByLaterSibling(1, 0f, 0f, 100f, 40f, forAccessibility = true)) {
            "inert opaque sibling does not hide active button in coveredByLaterSibling"
        }

        // An active non-inert transparent modal root wrapping an opaque card nested 6 inert
        // wrappers deep DOES cover earlier siblings in coveredByLaterSibling.
        var parentIdCursor = 2
        for (wrapperId in 3..8) {
            barrierScene.nodes[parentIdCursor]!!.children = intArrayOf(wrapperId)
            barrierScene.nodes[wrapperId] = SceneNode(wrapperId).apply {
                parentId = parentIdCursor; kind = KIND_BOX; inert = true
                width = 100f; height = 40f
            }
            parentIdCursor = wrapperId
        }
        val transparentModalRoot = SceneNode(9).apply {
            parentId = parentIdCursor; kind = KIND_BOX; inert = false; bgColor = 0
            width = 100f; height = 40f; children = intArrayOf(10)
        }
        val opaqueModalCard = SceneNode(10).apply {
            parentId = 9; kind = KIND_BOX; inert = false; bgColor = 0xFF0F172A.toInt()
            width = 100f; height = 40f
        }
        barrierScene.nodes[parentIdCursor]!!.children = intArrayOf(9)
        barrierScene.nodes[9] = transparentModalRoot
        barrierScene.nodes[10] = opaqueModalCard
        requireHybridTrue(barrierScene.coveredByLaterSibling(1, 0f, 0f, 100f, 40f, forAccessibility = true)) {
            "transparent modal root wrapping opaque card nested 6 inert wrappers deep covers earlier sibling"
        }
    }

    private fun testLiveRegionRolesAndSemantics() {
        val statusNode = SceneNode(20).apply { role = ROLE_STATUS }
        requireHybridEquals(View.ACCESSIBILITY_LIVE_REGION_POLITE, CanvasAccessibility.liveRegionModeOf(statusNode), "role=status -> polite")
        val alertNode = SceneNode(21).apply { role = ROLE_ALERT }
        requireHybridEquals(View.ACCESSIBILITY_LIVE_REGION_ASSERTIVE, CanvasAccessibility.liveRegionModeOf(alertNode), "role=alert -> assertive")
        val logNode = SceneNode(22).apply { role = ROLE_LOG }
        requireHybridEquals(View.ACCESSIBILITY_LIVE_REGION_POLITE, CanvasAccessibility.liveRegionModeOf(logNode), "role=log -> polite")
        val politeAlert = SceneNode(23).apply { role = ROLE_ALERT; flags = FLAG_AX_LIVE_POLITE }
        requireHybridEquals(View.ACCESSIBILITY_LIVE_REGION_POLITE, CanvasAccessibility.liveRegionModeOf(politeAlert), "explicit polite overrides role=alert")
        val assertiveStatus = SceneNode(24).apply { role = ROLE_STATUS; flags = FLAG_AX_LIVE_ASSERTIVE }
        requireHybridEquals(View.ACCESSIBILITY_LIVE_REGION_ASSERTIVE, CanvasAccessibility.liveRegionModeOf(assertiveStatus), "explicit assertive overrides role=status")
        val mutedAlert = SceneNode(25).apply { role = ROLE_ALERT; flags = FLAG_AX_LIVE_OFF }
        requireHybridEquals(View.ACCESSIBILITY_LIVE_REGION_NONE, CanvasAccessibility.liveRegionModeOf(mutedAlert), "aria-live=\"off\" suppresses role=alert")
        requireHybridTrue(!mutedAlert.isAxLive) { "aria-live=\"off\" clears isAxLive" }

        val expandedBtn = SceneNode(30).apply { role = ROLE_BUTTON; flags = FLAG_PRESSABLE or FLAG_AX_EXPANDED }
        val collapsedBtn = SceneNode(31).apply { role = ROLE_BUTTON; flags = FLAG_PRESSABLE or FLAG_AX_COLLAPSED }
        val comboboxClosed = SceneNode(32).apply { role = ROLE_COMBOBOX; flags = FLAG_PRESSABLE }
        val plainBtn = SceneNode(33).apply { role = ROLE_BUTTON; flags = FLAG_PRESSABLE }
        val disabledExpanded = SceneNode(34).apply { role = ROLE_BUTTON; flags = FLAG_PRESSABLE or FLAG_DISABLED or FLAG_AX_EXPANDED }
        val invalidField = SceneNode(35).apply { kind = KIND_FIELD; flags = FLAG_EDITABLE or FLAG_AX_INVALID }
        val unlabelledLiveBox = SceneNode(36).apply { kind = KIND_BOX; role = ROLE_NONE; flags = FLAG_AX_LIVE_POLITE }
        val unlabelledMutedBox = SceneNode(37).apply { kind = KIND_BOX; role = ROLE_NONE; flags = FLAG_AX_LIVE_OFF }
        val menuBox = SceneNode(38).apply { kind = KIND_BOX; role = ROLE_MENU; label = "Actions" }
        requireHybridEquals(AccessibilityNodeInfo.EXPANDED_STATE_FULL, CanvasAccessibility.expandedStateOf(expandedBtn), "expanded button -> FULL")
        requireHybridEquals(AccessibilityNodeInfo.EXPANDED_STATE_COLLAPSED, CanvasAccessibility.expandedStateOf(collapsedBtn), "aria-expanded=false -> COLLAPSED")
        requireHybridEquals(AccessibilityNodeInfo.EXPANDED_STATE_COLLAPSED, CanvasAccessibility.expandedStateOf(comboboxClosed), "closed combobox -> COLLAPSED")
        requireHybridEquals(AccessibilityNodeInfo.EXPANDED_STATE_UNDEFINED, CanvasAccessibility.expandedStateOf(plainBtn), "plain button -> UNDEFINED")
        requireHybridEquals(AccessibilityNodeInfo.ACTION_COLLAPSE, CanvasAccessibility.expandCollapseActionOf(expandedBtn), "expanded button -> ACTION_COLLAPSE")
        requireHybridEquals(AccessibilityNodeInfo.ACTION_EXPAND, CanvasAccessibility.expandCollapseActionOf(collapsedBtn), "collapsed disclosure -> ACTION_EXPAND")
        requireHybridEquals(AccessibilityNodeInfo.ACTION_EXPAND, CanvasAccessibility.expandCollapseActionOf(comboboxClosed), "closed combobox -> ACTION_EXPAND")
        requireHybridEquals(0, CanvasAccessibility.expandCollapseActionOf(plainBtn), "plain button has no expand/collapse action")
        requireHybridEquals(0, CanvasAccessibility.expandCollapseActionOf(disabledExpanded), "disabled button has no expand/collapse action")
        requireHybridEquals("android.widget.ListView", CanvasAccessibility.classNameOf(menuBox), "ROLE_MENU maps to ListView")
        requireHybridTrue(CanvasAccessibility.isExposableNode(menuBox)) { "ROLE_MENU container is exposable" }
        requireHybridTrue(CanvasAccessibility.isExposableNode(unlabelledLiveBox)) { "unlabelled polite live box is exposable" }
        requireHybridTrue(!CanvasAccessibility.isExposableNode(unlabelledMutedBox)) { "unlabelled aria-live=off box is not exposable" }
        requireHybridTrue(CanvasAccessibility.isExposableNode(logNode)) { "ROLE_LOG box is exposable" }
        requireHybridTrue(!CanvasAccessibility.isExposableNode(invalidField)) { "editable EditText stays excluded from virtual canvas tree" }
    }

    private fun testLiveRegionTrackerLifecycleAndCadence() {
        val (liveScene, liveA, liveB) = buildLiveTrackerScene()
        val emitted = ArrayList<Pair<Int, String>>()
        val tracker = LiveRegionTracker(baselineInitialized = false)

        requireHybridEquals(
            Long.MAX_VALUE,
            tracker.reconcile(liveScene, listOf(101, 102), setOf(101, 102), 1_000L) { id, txt ->
                emitted.add(id to txt); true
            },
            "cold baseline schedules no timer",
        )
        requireHybridEquals(0, emitted.size, "cold baseline emits nothing")

        tracker.reconcile(liveScene, listOf(101, 102, 103, 104), setOf(101, 102, 103, 104), 1_010L) { id, txt ->
            emitted.add(id to txt); true
        }
        tracker.reconcile(liveScene, listOf(101, 102, 103, 104, 105), setOf(101, 102, 103, 104, 105), 1_020L) { id, txt ->
            emitted.add(id to txt); true
        }
        tracker.reconcile(liveScene, listOf(101, 102, 103, 105), setOf(101, 102, 103, 105), 1_030L) { id, txt ->
            emitted.add(id to txt); true
        }
        requireHybridEquals(0, emitted.size, "partial/full viewport clipping of unchanged multi-child live region stays silent")

        val sheetTracker = LiveRegionTracker(baselineInitialized = false).apply {
            enableImmediateAnnouncements()
        }
        val sheetEmitted = ArrayList<Pair<Int, String>>()
        sheetTracker.reconcile(liveScene, listOf(102, 101), setOf(101, 102), 1_000L) { id, txt ->
            sheetEmitted.add(id to txt); true
        }
        requireHybridEquals(listOf(102 to "Idle", 101 to "Initial"), sheetEmitted, "immediate sheet emits in reading order")

        liveA.text = "Step 1"
        val due1 = tracker.reconcile(liveScene, listOf(101, 102), setOf(101, 102), 1_050L) { id, txt ->
            emitted.add(id to txt); true
        }
        requireHybridEquals(1_350L, due1, "rapid polite update schedules 350ms settle flush")
        requireHybridEquals(0, emitted.size, "rapid polite update deferred")

        liveA.flags = FLAG_AX_LIVE_ASSERTIVE
        tracker.reconcile(liveScene, listOf(101, 102), setOf(101, 102), 1_100L) { id, txt ->
            emitted.add(id to txt); true
        }
        requireHybridEquals(listOf(101 to "Step 1"), emitted, "polite->assertive escalation flushes pending text immediately")
        emitted.clear()

        liveA.flags = 0
        liveA.text = "Chunk done\n"
        tracker.reconcile(liveScene, listOf(101, 102), setOf(101, 102), 1_150L) { id, txt ->
            emitted.add(id to txt); true
        }
        requireHybridEquals(listOf(101 to "Chunk done"), emitted, "trailing newline bypasses polite debounce")
        emitted.clear()

        liveA.text = ""
        tracker.reconcile(liveScene, listOf(101, 102), setOf(101, 102), 1_200L) { id, txt ->
            emitted.add(id to txt); true
        }
        requireHybridEquals(0, emitted.size, "empty text emits nothing")
        liveA.text = "Chunk done"
        tracker.reconcile(liveScene, listOf(101, 102), setOf(101, 102), 1_250L) { id, txt ->
            emitted.add(id to txt); true
        }
        requireHybridEquals(listOf(101 to "Chunk done"), emitted, "re-populating after empty announces identical text")
        emitted.clear()

        tracker.reconcile(liveScene, emptyList(), emptySet(), 1_400L) { id, txt ->
            emitted.add(id to txt); true
        }
        liveB.text = "Updated while covered"
        tracker.reconcile(liveScene, listOf(101, 102), setOf(101, 102), 1_650L) { id, txt ->
            emitted.add(id to txt); true
        }
        requireHybridEquals(
            listOf(102 to "Updated while covered"),
            emitted,
            "uncovering unchanged region stays silent while updated region announces",
        )
        emitted.clear()

        liveA.flags = FLAG_AX_HIDDEN
        tracker.reconcile(liveScene, listOf(102), setOf(102), 1_700L) { id, txt ->
            emitted.add(id to txt); true
        }
        liveA.flags = 0
        tracker.reconcile(liveScene, listOf(101, 102), setOf(101, 102), 1_750L) { id, txt ->
            emitted.add(id to txt); true
        }
        requireHybridEquals(listOf(101 to "Chunk done"), emitted, "re-revealing after aria-hidden announces")
        emitted.clear()

        liveB.flags = FLAG_AX_LIVE_ASSERTIVE
        liveB.text = "Retry me."
        val retryDue = tracker.reconcile(liveScene, listOf(101, 102), setOf(101, 102), 2_000L) { _, _ -> false }
        requireHybridEquals(2_350L, retryDue, "rejected emission schedules retryAtMs = now + 350")
        var earlyAttempts = 0
        val stillDue = tracker.flush(liveScene, listOf(101, 102), setOf(101, 102), 2_100L) { _, _ ->
            earlyAttempts++; true
        }
        requireHybridEquals(0, earlyAttempts, "refused assertive entry must not retry before retryAtMs")
        requireHybridEquals(2_350L, stillDue, "early flush preserves retryAtMs deadline")
        tracker.flush(liveScene, listOf(101, 102), setOf(101, 102), 2_350L) { id, txt ->
            emitted.add(id to txt); true
        }
        requireHybridEquals(listOf(102 to "Retry me."), emitted, "retry flush commits once retryAtMs elapses")

        val retryTracker = LiveRegionTracker(baselineInitialized = false)
        val retryEmitted = ArrayList<Pair<Int, String>>()
        liveA.flags = FLAG_AX_LIVE_POLITE; liveA.text = "Init"
        retryTracker.reconcile(liveScene, listOf(101), setOf(101), 0L) { _, _ -> true }
        liveA.text = "Unfinished"
        val politeDue = retryTracker.reconcile(liveScene, listOf(101), setOf(101), 50L) { _, _ -> true }
        requireHybridEquals(350L, politeDue, "unfinished polite text defers to 350ms")
        val retryScheduled = retryTracker.flush(liveScene, listOf(101), setOf(101), 350L) { _, _ -> false }
        requireHybridEquals(700L, retryScheduled, "refused first trailing flush schedules one retry at 700ms")
        requireHybridTrue(retryTracker.hasPending()) { "pending state retained for bounded trailing retry" }
        val afterRetry = retryTracker.flush(liveScene, listOf(101), setOf(101), 700L) { id, txt ->
            retryEmitted.add(id to txt); true
        }
        requireHybridEquals(Long.MAX_VALUE, afterRetry, "succeeded retry clears deadline")
        requireHybridEquals(listOf(101 to "Unfinished"), retryEmitted, "bounded retry delivers trailing announcement")
        retryEmitted.clear()

        liveA.text = "Dropped twice"
        retryTracker.reconcile(liveScene, listOf(101), setOf(101), 750L) { _, _ -> true }
        val r1 = retryTracker.flush(liveScene, listOf(101), setOf(101), 1_050L) { _, _ -> false }
        requireHybridEquals(1_400L, r1, "first refusal schedules retry")
        val r2 = retryTracker.flush(liveScene, listOf(101), setOf(101), 1_400L) { _, _ -> false }
        requireHybridEquals(Long.MAX_VALUE, r2, "second refusal stops timer loop")
        requireHybridTrue(!retryTracker.hasPending()) { "second refusal clears pending state" }

        liveA.flags = FLAG_AX_LIVE_ASSERTIVE; liveA.text = "Urgent 1"
        val u1 = retryTracker.reconcile(liveScene, listOf(101), setOf(101), 2_000L) { _, _ -> false }
        requireHybridEquals(2_350L, u1, "refused assertive schedules retryAtMs")
        liveA.text = "Urgent 2"
        retryTracker.reconcile(liveScene, listOf(101), setOf(101), 2_050L) { id, txt ->
            retryEmitted.add(id to txt); true
        }
        requireHybridEquals(listOf(101 to "Urgent 2"), retryEmitted, "distinct assertive update supersedes retryAtMs")
    }

    private fun testInactiveLiveRegionPruneAndGestureOpacity() {
        val (liveScene, liveA, liveB) = buildLiveTrackerScene()
        val tracker = LiveRegionTracker(baselineInitialized = false)
        val emitted = ArrayList<Pair<Int, String>>()
        tracker.reconcile(liveScene, listOf(101, 102), setOf(101, 102), 1_000L) { _, _ -> true }

        // While covered by a dialog (delivery suspended), liveA becomes aria-hidden while liveB
        // stays merely occluded. Prune clears liveA's baseline while retaining liveB's baseline.
        liveA.flags = FLAG_AX_HIDDEN
        tracker.pruneInactiveLiveRegions(liveScene)
        liveA.flags = 0
        tracker.reconcile(liveScene, listOf(101, 102), setOf(101, 102), 1_500L) { id, txt ->
            emitted.add(id to txt); true
        }
        requireHybridEquals(
            listOf(101 to "Initial"),
            emitted,
            "hidden-then-unhidden region while inactive re-announces identical text while occluded sibling stays silent",
        )

        // Gesture opacity == 0f suppresses descendant text and nested live boundary detection.
        val gestureScene = SceneState()
        val box = SceneNode(600).apply {
            generation = 1; kind = KIND_BOX; flags = FLAG_AX_LIVE_POLITE; children = intArrayOf(601, 602)
        }
        val visibleChild = SceneNode(601).apply {
            generation = 1; parentId = 600; kind = KIND_TEXT; text = "Visible"
        }
        val fadedChild = SceneNode(602).apply {
            generation = 1; parentId = 600; kind = KIND_TEXT; flags = FLAG_AX_LIVE_OFF; text = "Faded"
        }
        gestureScene.roots = intArrayOf(600)
        gestureScene.nodes[600] = box
        gestureScene.nodes[601] = visibleChild
        gestureScene.nodes[602] = fadedChild
        val hideFaded: (Int) -> GestureController.TransformState? = { id ->
            if (id == 602) GestureController.TransformState().apply { opacity = 0f } else null
        }
        val hideVisible: (Int) -> GestureController.TransformState? = { id ->
            if (id == 601) GestureController.TransformState().apply { opacity = 0f } else null
        }
        requireHybridTrue(!LiveRegionTracker.hasNestedLiveBoundary(gestureScene, box, hideFaded)) {
            "gesture opacity 0 excludes child from nested live boundary detection"
        }
        requireHybridEquals(
            "",
            LiveRegionTracker.collectLiveRegionText(gestureScene, box, hideVisible),
            "gesture opacity 0 excludes child from live region text",
        )
        requireHybridTrue(!CanvasAccessibility.validateScopedLiveSnapshot(gestureScene, 600, 1, "Visible", hideVisible)) {
            "gesture opacity 0 invalidates scoped live snapshot"
        }
    }

    private fun testHiddenAncestryAndScopedLiveSnapshots() {
        val coverScene = SceneState()
        val hiddenParent = SceneNode(200).apply { flags = FLAG_AX_HIDDEN; children = intArrayOf(201) }
        val dialogRoot = SceneNode(201).apply { parentId = 200; flags = FLAG_DIALOG_ROOT; children = intArrayOf(202) }
        val dialogLeaf = SceneNode(202).apply { parentId = 201; kind = KIND_TEXT; role = ROLE_STATUS; text = "Hidden dialog" }
        val coveredRoute = SceneNode(210).apply { flags = FLAG_COVERED; inert = true; children = intArrayOf(211, 212) }
        val coveredPlain = SceneNode(211).apply { parentId = 210; kind = KIND_TEXT; role = ROLE_STATUS; text = "Covered live" }
        val coveredHidden = SceneNode(212).apply { parentId = 210; flags = FLAG_AX_HIDDEN; kind = KIND_TEXT; role = ROLE_STATUS; text = "Secret" }
        coverScene.roots = intArrayOf(200, 210)
        for (n in listOf(hiddenParent, dialogRoot, dialogLeaf, coveredRoute, coveredPlain, coveredHidden)) {
            coverScene.nodes[n.id] = n
        }
        requireHybridTrue(coverScene.isEffectivelyAxHidden(201)) { "dialog root inherits aria-hidden from logical ancestor" }
        requireHybridTrue(coverScene.isEffectivelyAxHidden(202)) { "dialog leaf inherits aria-hidden past renderRootOverride" }
        requireHybridTrue(LiveRegionTracker.isExplicitlyHiddenFromAx(coverScene, dialogLeaf)) { "dialog under aria-hidden ancestor is explicitly hidden" }
        requireHybridTrue(!LiveRegionTracker.isExplicitlyHiddenFromAx(coverScene, coveredPlain)) { "plain node inside covered route is occluded, not explicitly hidden" }
        requireHybridTrue(LiveRegionTracker.isExplicitlyHiddenFromAx(coverScene, coveredHidden)) { "aria-hidden node inside covered route remains explicitly hidden" }

        val scopedScene = SceneState()
        val outerLive = SceneNode(400).apply {
            generation = 1; kind = KIND_BOX; flags = FLAG_AX_LIVE_POLITE; children = intArrayOf(401, 402)
        }
        val announcingChild = SceneNode(401).apply {
            generation = 1; parentId = 400; kind = KIND_TEXT; text = "Status synced."
        }
        val mutedChild = SceneNode(402).apply {
            generation = 1; parentId = 400; kind = KIND_TEXT; flags = FLAG_AX_LIVE_OFF; text = "Muted note"
        }
        scopedScene.roots = intArrayOf(400)
        scopedScene.nodes[400] = outerLive
        scopedScene.nodes[401] = announcingChild
        scopedScene.nodes[402] = mutedChild
        requireHybridTrue(CanvasAccessibility.validateScopedLiveSnapshot(scopedScene, 400, 1, "Status synced.")) {
            "scoped snapshot is valid while filtered live text matches"
        }
        announcingChild.flags = FLAG_AX_HIDDEN
        requireHybridTrue(!CanvasAccessibility.validateScopedLiveSnapshot(scopedScene, 400, 1, "Status synced.")) {
            "hiding announcing child invalidates scoped live snapshot"
        }
        announcingChild.flags = 0
        announcingChild.text = ""
        requireHybridTrue(!CanvasAccessibility.validateScopedLiveSnapshot(scopedScene, 400, 1, "Status synced.")) {
            "clearing announcing child text invalidates scoped live snapshot"
        }

        val modalEscapeScene = SceneState()
        val zeroOpParent = SceneNode(500).apply { opacity = 0f; children = intArrayOf(501) }
        val sheetUnderZeroOp = SceneNode(501).apply { parentId = 500; flags = FLAG_DIALOG_ROOT; children = intArrayOf(502) }
        val sheetLive = SceneNode(502).apply { parentId = 501; kind = KIND_TEXT; role = ROLE_STATUS; text = "Hidden sheet live" }
        val inertAnc = SceneNode(510).apply { inert = true; children = intArrayOf(511) }
        val activeModalChild = SceneNode(511).apply { parentId = 510; inert = false; kind = KIND_BUTTON; flags = FLAG_PRESSABLE }
        modalEscapeScene.roots = intArrayOf(500, 510)
        for (n in listOf(zeroOpParent, sheetUnderZeroOp, sheetLive, inertAnc, activeModalChild)) {
            modalEscapeScene.nodes[n.id] = n
        }
        requireHybridTrue(modalEscapeScene.isEffectivelyAxHidden(501)) { "sheet under opacity-0 ancestor is effectively ax-hidden" }
        requireHybridTrue(LiveRegionTracker.isExplicitlyHiddenFromAx(modalEscapeScene, sheetLive)) {
            "LiveRegionTracker agrees sheet live node under opacity-0 ancestor is hidden"
        }
        requireHybridTrue(!modalEscapeScene.isHiddenByCoverOrInert(511)) {
            "active modal child (inert=false) beneath inert ancestor is not hidden by cover/inert"
        }
        requireHybridTrue(modalEscapeScene.isHiddenByCoverOrInert(510)) {
            "inert ancestor itself reports hidden by cover/inert"
        }
    }

    private fun testTopologyInvalidationAndP1Scaling() {
        for (siblingCount in intArrayOf(8, 256)) {
            val scaleScene = SceneState()
            scaleScene.enableAccessibilityTracking()
            val sbuf = ByteBuffer.allocate(16384).order(ByteOrder.LITTLE_ENDIAN)
            sbuf.putLong(1L).putInt(1).put(1.toByte())
            sbuf.putInt(1).putInt(1).putInt(0).putInt(0)
            sbuf.putInt(siblingCount + 2)
            sbuf.putInt(1).put((MASK_GEOM or MASK_CHILDREN).toByte())
            sbuf.putInt(1).put(KIND_BOX.toByte()).put(ROLE_NONE.toByte())
            sbuf.putInt(0).putInt(0)
            sbuf.putFloat(0f).putFloat(0f).putFloat(300f).putFloat(800f).put(0.toByte())
            sbuf.putInt(siblingCount + 1)
            for (k in 2..(siblingCount + 2)) sbuf.putInt(k)
            sbuf.putInt(2).put(MASK_GEOM.toByte())
            sbuf.putInt(1).put(KIND_BUTTON.toByte()).put(ROLE_CHECKBOX.toByte())
            sbuf.putInt(FLAG_PRESSABLE).putInt(1)
            sbuf.putFloat(0f).putFloat(0f).putFloat(100f).putFloat(40f).put(0.toByte())
            for (k in 3..(siblingCount + 2)) {
                sbuf.putInt(k).put(MASK_GEOM.toByte())
                sbuf.putInt(1).put(KIND_TEXT.toByte()).put(ROLE_TEXT.toByte())
                sbuf.putInt(0).putInt(1)
                sbuf.putFloat(0f).putFloat(k * 20f).putFloat(100f).putFloat(20f).put(0.toByte())
            }
            repeat(4) { sbuf.putInt(0) }
            scaleScene.applyDelta(sbuf.bytes())
            val flipBuf = ByteBuffer.allocate(128).order(ByteOrder.LITTLE_ENDIAN)
            flipBuf.putLong(2L).putInt(1).put(0.toByte())
            flipBuf.putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
            flipBuf.putInt(2).put(MASK_GEOM.toByte())
            flipBuf.putInt(1).put(KIND_BUTTON.toByte()).put(ROLE_CHECKBOX.toByte())
            flipBuf.putInt(FLAG_PRESSABLE or FLAG_AX_CHECKED).putInt(1)
            flipBuf.putFloat(0f).putFloat(0f).putFloat(100f).putFloat(40f).put(0.toByte())
            repeat(4) { flipBuf.putInt(0) }
            scaleScene.applyDelta(flipBuf.bytes())
            requireHybridTrue(!scaleScene.axTopologyChanged) {
                "checked toggle across $siblingCount siblings must keep axTopologyChanged == false"
            }
            requireHybridEquals(AX_CHANGE_CHECKED, scaleScene.axStateChanged[2], "records AX_CHANGE_CHECKED")
        }

        val (liveScene, liveA, liveB) = buildLiveTrackerScene()
        val targetTracker = LiveRegionTracker(baselineInitialized = false)
        val tEmitted = ArrayList<Pair<Int, String>>()
        liveA.flags = 0; liveA.text = "A0"
        liveB.flags = 0; liveB.text = "B0"
        targetTracker.reconcile(liveScene, listOf(101, 102), setOf(101, 102), 5_000L) { _, _ -> true }
        liveA.text = "A streaming"
        val dueA = targetTracker.reconcile(
            liveScene,
            listOf(101, 102),
            setOf(101, 102),
            5_050L,
            affectedIds = setOf(101),
        ) { id, txt -> tEmitted.add(id to txt); true }
        requireHybridEquals(5_350L, dueA, "streaming A schedules 5350ms flush")
        liveB.text = "B done."
        val dueAfterB = targetTracker.reconcile(
            liveScene,
            listOf(101, 102),
            setOf(101, 102),
            5_100L,
            affectedIds = setOf(102),
        ) { id, txt -> tEmitted.add(id to txt); true }
        requireHybridEquals(listOf(102 to "B done."), tEmitted, "affectedIds reconciles only B")
        requireHybridEquals(5_350L, dueAfterB, "reconciling B preserves A's pending 5350ms flush deadline")

        val topoScene = SceneState()
        topoScene.enableAccessibilityTracking()
        val w = ByteBuffer.allocate(1024).order(ByteOrder.LITTLE_ENDIAN)
        w.putLong(1L).putInt(1).put(1.toByte())
        w.putInt(2).putInt(1).putInt(2).putInt(0).putInt(0).putInt(3)
        w.putInt(1).put((MASK_GEOM or MASK_SCROLL).toByte())
        w.putInt(1).put(KIND_SCROLL.toByte()).put(ROLE_NONE.toByte())
        w.putInt(FLAG_SCROLLS).putInt(0)
        w.putFloat(0f).putFloat(0f).putFloat(200f).putFloat(200f).put(0.toByte())
        w.putFloat(200f).putFloat(600f).putFloat(0f).putFloat(0f)
        w.putInt(2).put((MASK_GEOM or MASK_TEXT_STYLE or MASK_CHILDREN).toByte())
        w.putInt(1).put(KIND_BOX.toByte()).put(ROLE_NONE.toByte())
        w.putInt(0).putInt(0)
        w.putFloat(0f).putFloat(0f).putFloat(200f).putFloat(200f).put(0.toByte())
        w.putInt(0).putFloat(14f).putShort(400).putFloat(0f).put(0).put(0).putFloat(0.995f).put(0).putShort(0)
        w.putInt(1).putInt(3)
        w.putInt(3).put((MASK_GEOM or MASK_TEXT_STYLE).toByte())
        w.putInt(1).put(KIND_BOX.toByte()).put(ROLE_NONE.toByte())
        w.putInt(0).putInt(2)
        w.putFloat(0f).putFloat(0f).putFloat(200f).putFloat(200f).put(0.toByte())
        w.putInt(0).putFloat(14f).putShort(400).putFloat(0f).put(0).put(0).putFloat(0.991f).put(0).putShort(0)
        repeat(4) { w.putInt(0) }
        w.putInt(ENTRIES_TAIL_MAGIC).putInt(1)
        w.putLong(1L).putInt(1).putInt(1).putFloat(0f).putFloat(200f)
        w.putInt(0).putInt(0).put(0).put(0).put(1).put(0)
        topoScene.applyDelta(w.bytes())

        val mulOp = ByteBuffer.allocate(256).order(ByteOrder.LITTLE_ENDIAN)
        mulOp.putLong(2L).putInt(1).put(0.toByte())
        mulOp.putInt(2).putInt(1).putInt(2).putInt(0).putInt(0).putInt(1)
        mulOp.putInt(3).put(MASK_TEXT_STYLE.toByte())
        mulOp.putInt(0).putFloat(14f).putShort(400).putFloat(0f).put(0).put(0).putFloat(1.0f).put(0).putShort(0)
        repeat(4) { mulOp.putInt(0) }
        mulOp.putInt(ENTRIES_TAIL_MAGIC).putInt(1)
        mulOp.putLong(1L).putInt(1).putInt(1).putFloat(0f).putFloat(200f)
        mulOp.putInt(0).putInt(0).put(0).put(0).put(1).put(0)
        topoScene.applyDelta(mulOp.bytes())
        requireHybridTrue(topoScene.axTopologyChanged) {
            "0.991 -> 1.0 child opacity change under 0.995 parent must set axTopologyChanged"
        }

        topoScene.nodes[1]!!.scrollY = 300f
        val clampScroll = ByteBuffer.allocate(256).order(ByteOrder.LITTLE_ENDIAN)
        clampScroll.putLong(3L).putInt(1).put(0.toByte())
        clampScroll.putInt(2).putInt(1).putInt(2).putInt(0).putInt(0).putInt(1)
        clampScroll.putInt(1).put(MASK_SCROLL.toByte())
        clampScroll.putFloat(200f).putFloat(250f).putFloat(0f).putFloat(0f)
        repeat(4) { clampScroll.putInt(0) }
        clampScroll.putInt(ENTRIES_TAIL_MAGIC).putInt(1)
        clampScroll.putLong(1L).putInt(1).putInt(1).putFloat(0f).putFloat(200f)
        clampScroll.putInt(0).putInt(0).put(0).put(0).put(1).put(0)
        topoScene.applyDelta(clampScroll.bytes())
        requireHybridTrue(topoScene.axTopologyChanged) { "clamping scrollY on shrink must set axTopologyChanged" }
        requireHybridEquals(50f, topoScene.nodes[1]!!.scrollY, "scrollY clamped to new maxScrollY")

        val renewScroll = ByteBuffer.allocate(256).order(ByteOrder.LITTLE_ENDIAN)
        renewScroll.putLong(4L).putInt(1).put(0.toByte())
        renewScroll.putInt(2).putInt(1).putInt(2).putInt(0).putInt(1).putInt(1).putInt(0)
        repeat(4) { renewScroll.putInt(0) }
        renewScroll.putInt(ENTRIES_TAIL_MAGIC).putInt(1)
        renewScroll.putLong(1L).putInt(1).putInt(1).putFloat(0f).putFloat(200f)
        renewScroll.putInt(0).putInt(0).put(0).put(0).put(1).put(0)
        topoScene.applyDelta(renewScroll.bytes())
        requireHybridTrue(topoScene.axTopologyChanged) { "renewedIds resetting non-zero scroll must set axTopologyChanged" }
        requireHybridEquals(0f, topoScene.nodes[1]!!.scrollY, "renewedIds reset scrollY to 0")

        val reorderRoots = ByteBuffer.allocate(256).order(ByteOrder.LITTLE_ENDIAN)
        reorderRoots.putLong(5L).putInt(1).put(0.toByte())
        reorderRoots.putInt(2).putInt(2).putInt(1).putInt(0).putInt(0).putInt(0)
        repeat(4) { reorderRoots.putInt(0) }
        reorderRoots.putInt(ENTRIES_TAIL_MAGIC).putInt(1)
        reorderRoots.putLong(1L).putInt(1).putInt(1).putFloat(0f).putFloat(200f)
        reorderRoots.putInt(0).putInt(0).put(0).put(0).put(1).put(0)
        topoScene.applyDelta(reorderRoots.bytes())
        requireHybridTrue(topoScene.axTopologyChanged) { "reordering roots must set axTopologyChanged" }

        val shiftCol = ByteBuffer.allocate(256).order(ByteOrder.LITTLE_ENDIAN)
        shiftCol.putLong(6L).putInt(1).put(0.toByte())
        shiftCol.putInt(2).putInt(2).putInt(1).putInt(0).putInt(0).putInt(0)
        repeat(4) { shiftCol.putInt(0) }
        shiftCol.putInt(ENTRIES_TAIL_MAGIC).putInt(1)
        shiftCol.putLong(1L).putInt(1).putInt(1).putFloat(120f).putFloat(200f)
        shiftCol.putInt(0).putInt(0).put(0).put(0).put(1).put(0)
        topoScene.applyDelta(shiftCol.bytes())
        requireHybridTrue(topoScene.axTopologyChanged) { "ENTR colX shift must set axTopologyChanged" }

        val badExpandBuf = ByteBuffer.allocate(128).order(ByteOrder.LITTLE_ENDIAN)
        badExpandBuf.putLong(7L).putInt(1).put(0.toByte())
        badExpandBuf.putInt(2).putInt(2).putInt(1).putInt(0).putInt(0).putInt(1)
        badExpandBuf.putInt(3).put(MASK_GEOM.toByte())
        badExpandBuf.putInt(1).put(KIND_BUTTON.toByte()).put(ROLE_BUTTON.toByte())
        badExpandBuf.putInt(FLAG_PRESSABLE or FLAG_AX_EXPANDED or FLAG_AX_COLLAPSED).putInt(2)
        badExpandBuf.putFloat(0f).putFloat(0f).putFloat(100f).putFloat(40f).put(0.toByte())
        repeat(4) { badExpandBuf.putInt(0) }
        requireThrows("contradictory expanded+collapsed bits") { topoScene.applyDelta(badExpandBuf.bytes()) }

        val genScene = SceneState()
        genScene.enableAccessibilityTracking()
        val gInit = ByteBuffer.allocate(256).order(ByteOrder.LITTLE_ENDIAN)
        gInit.putLong(1L).putInt(1).put(1.toByte()).putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
        gInit.putInt(1).put(MASK_GEOM.toByte())
        gInit.putInt(1).put(KIND_BUTTON.toByte()).put(ROLE_COMBOBOX.toByte())
        gInit.putInt(FLAG_PRESSABLE or FLAG_AX_COLLAPSED).putInt(0)
        gInit.putFloat(0f).putFloat(0f).putFloat(100f).putFloat(40f).put(0.toByte())
        repeat(4) { gInit.putInt(0) }
        genScene.applyDelta(gInit.bytes())
        val gCombo = ByteBuffer.allocate(256).order(ByteOrder.LITTLE_ENDIAN)
        gCombo.putLong(2L).putInt(1).put(0.toByte()).putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
        gCombo.putInt(1).put(MASK_GEOM.toByte())
        gCombo.putInt(1).put(KIND_BUTTON.toByte()).put(ROLE_COMBOBOX.toByte())
        gCombo.putInt(FLAG_PRESSABLE).putInt(0)
        gCombo.putFloat(0f).putFloat(0f).putFloat(100f).putFloat(40f).put(0.toByte())
        repeat(4) { gCombo.putInt(0) }
        genScene.applyDelta(gCombo.bytes())
        requireHybridTrue(!genScene.axTopologyChanged) { "same generation combobox flag tweak keeps axTopologyChanged false" }
        requireHybridEquals(0, genScene.axStateChanged[1] ?: 0, "combobox clearing collapsed emits no spurious AX_CHANGE_EXPANDED")
        val gBump = ByteBuffer.allocate(256).order(ByteOrder.LITTLE_ENDIAN)
        gBump.putLong(3L).putInt(1).put(0.toByte()).putInt(1).putInt(1).putInt(0).putInt(0).putInt(1)
        gBump.putInt(1).put(MASK_GEOM.toByte())
        gBump.putInt(2).put(KIND_BUTTON.toByte()).put(ROLE_COMBOBOX.toByte())
        gBump.putInt(FLAG_PRESSABLE).putInt(0)
        gBump.putFloat(0f).putFloat(0f).putFloat(100f).putFloat(40f).put(0.toByte())
        repeat(4) { gBump.putInt(0) }
        genScene.applyDelta(gBump.bytes())
        requireHybridTrue(genScene.axTopologyChanged) { "in-place generation change sets axTopologyChanged" }

        val orderTracker = LiveRegionTracker(baselineInitialized = false)
        val orderEmitted = ArrayList<Pair<Int, String>>()
        val readingOrder = listOf(102, 101)
        val readingRank = mapOf(102 to 0, 101 to 1)
        liveA.flags = FLAG_AX_LIVE_ASSERTIVE; liveA.text = "A init"
        liveB.flags = FLAG_AX_LIVE_ASSERTIVE; liveB.text = "B init"
        orderTracker.reconcile(liveScene, readingOrder, setOf(101, 102), 6_000L, readingRank = readingRank) { _, _ -> true }
        liveA.text = "A updated"
        liveB.text = "B updated"
        orderTracker.reconcile(
            liveScene,
            readingOrder,
            setOf(101, 102),
            6_050L,
            affectedIds = linkedSetOf(101, 102),
            readingRank = readingRank,
        ) { id, txt -> orderEmitted.add(id to txt); true }
        requireHybridEquals(
            listOf(102 to "B updated", 101 to "A updated"),
            orderEmitted,
            "targeted multi-region reconcile emits in reading order",
        )

        for (regionCount in intArrayOf(8, 128)) {
            val manyScene = SceneState()
            val order = ArrayList<Int>(regionCount)
            val ranks = HashMap<Int, Int>(regionCount)
            val rootsArr = IntArray(regionCount) { idx ->
                val id = idx + 1
                order.add(id)
                ranks[id] = idx
                manyScene.nodes[id] = SceneNode(id).apply {
                    generation = 1
                    kind = KIND_TEXT
                    role = ROLE_STATUS
                    flags = FLAG_AX_LIVE_ASSERTIVE
                    text = "Init $id"
                }
                id
            }
            manyScene.roots = rootsArr
            manyScene.enableAccessibilityTracking()
            val manyTracker = LiveRegionTracker(baselineInitialized = false)
            manyTracker.reconcile(manyScene, order, ranks.keys, 7_000L, readingRank = ranks) { _, _ -> true }
            manyScene.nodes[1]!!.text = "Touched 1"
            var calls = 0
            val nextDue = manyTracker.reconcile(
                manyScene,
                order,
                ranks.keys,
                7_050L,
                affectedIds = setOf(1),
                readingRank = ranks,
            ) { _, _ -> calls++; true }
            requireHybridEquals(1, calls, "single affected region out of $regionCount emits once")
            requireHybridEquals(1, manyTracker.lastInspectedCount, "reconcile inspects only the 1 touched region out of $regionCount")
            requireHybridEquals(Long.MAX_VALUE, nextDue, "no pending timers across $regionCount regions")

            manyScene.nodes[1]!!.flags = FLAG_AX_LIVE_POLITE
            manyScene.nodes[1]!!.text = "Streaming 1"
            val flushDue = manyTracker.reconcile(
                manyScene,
                order,
                ranks.keys,
                7_100L,
                affectedIds = setOf(1),
                readingRank = ranks,
            ) { _, _ -> true }
            requireHybridEquals(7_400L, flushDue, "streaming polite schedules trailing flush")
            var flushCalls = 0
            manyTracker.flush(manyScene, order, ranks.keys, 7_400L, readingRank = ranks) { _, _ -> flushCalls++; true }
            requireHybridEquals(1, flushCalls, "flush emits the 1 pending region out of $regionCount")
            requireHybridEquals(1, manyTracker.lastInspectedCount, "flush inspects only 1 pending region out of $regionCount")
        }
    }

    private fun testDeepTreeAncestryAndCycles() {
        val deepScene = SceneState()
        deepScene.roots = intArrayOf(1)
        for (i in 1..265) {
            deepScene.nodes[i] = SceneNode(i).apply {
                generation = 1
                parentId = if (i == 1) 0 else i - 1
                flags = if (i == 1) FLAG_AX_HIDDEN else 0
                children = if (i < 265) intArrayOf(i + 1) else SceneNode.EMPTY_INTS
            }
        }
        val deepEntry = SceneEntry(77L, 1, 1, 0f, 0f, 0, 0, 0, 0, true, false, false)
        deepScene.entries.add(deepEntry)
        deepScene.entryByNode[1] = deepEntry
        val deepLeaf = deepScene.nodes[265]!!
        requireHybridEquals(77L, deepScene.enclosingEntryVisit(265), "enclosingEntryVisit resolves past depth 256")
        requireHybridTrue(ExactCanvasView.isRippleTargetLive(deepScene, 265, 1)) {
            "isRippleTargetLive resolves past depth 256"
        }
        requireHybridTrue(deepScene.isEffectivelyAxHidden(265)) { "265-deep node inherits root aria-hidden" }
        requireHybridTrue(LiveRegionTracker.isExplicitlyHiddenFromAx(deepScene, deepLeaf)) {
            "LiveRegionTracker detects root aria-hidden at depth 265"
        }
        requireHybridTrue(LiveRegionTracker.belongsToSurface(deepScene, deepLeaf, 0)) {
            "belongsToSurface walks past depth 256 to root"
        }
        deepScene.nodes[1]!!.flags = FLAG_COVERED
        requireHybridTrue(deepScene.isHiddenByCoverOrInert(265)) { "265-deep node detects covered root" }
        requireHybridTrue(!ExactCanvasView.isRippleTargetLive(deepScene, 265, 1)) {
            "isRippleTargetLive rejects 265-deep node beneath covered root"
        }
        deepScene.nodes[1]!!.flags = 0
        deepScene.nodes[1]!!.parentId = 265
        requireHybridTrue(deepScene.isEffectivelyAxHidden(265)) { "cycle fails closed in isEffectivelyAxHidden" }
        requireHybridTrue(LiveRegionTracker.isExplicitlyHiddenFromAx(deepScene, deepLeaf)) {
            "cycle fails closed in isExplicitlyHiddenFromAx"
        }
        requireHybridTrue(!LiveRegionTracker.belongsToSurface(deepScene, deepLeaf, 0)) {
            "cycle fails closed in belongsToSurface"
        }
        requireHybridTrue(deepScene.isHiddenByCoverOrInert(265)) { "cycle fails closed in isHiddenByCoverOrInert" }
        requireHybridTrue(!ExactCanvasView.isRippleTargetLive(deepScene, 265, 1)) {
            "cycle fails closed in isRippleTargetLive"
        }

        val deepLiveScene = SceneState()
        deepLiveScene.roots = intArrayOf(1)
        for (i in 1..265) {
            deepLiveScene.nodes[i] = SceneNode(i).apply {
                parentId = if (i == 1) 0 else i - 1
                kind = if (i == 265) KIND_TEXT else KIND_BOX
                flags = if (i == 1) FLAG_AX_LIVE_POLITE else 0
                text = if (i == 265) "Deep status." else ""
                children = if (i < 265) intArrayOf(i + 1) else SceneNode.EMPTY_INTS
            }
        }
        requireHybridEquals(
            "Deep status.",
            LiveRegionTracker.collectLiveRegionText(deepLiveScene, deepLiveScene.nodes[1]!!),
            "iterative descendantText collects text past depth 256",
        )
        requireHybridTrue(!LiveRegionTracker.hasNestedLiveBoundary(deepLiveScene, deepLiveScene.nodes[1]!!)) {
            "deep tree without nested live boundary reports false"
        }
        deepLiveScene.nodes[264]!!.flags = FLAG_AX_LIVE_OFF
        requireHybridTrue(LiveRegionTracker.hasNestedLiveBoundary(deepLiveScene, deepLiveScene.nodes[1]!!)) {
            "iterative hasNestedLiveBoundary detects aria-live=\"off\" at depth 264"
        }
        requireHybridEquals(
            "",
            LiveRegionTracker.collectLiveRegionText(deepLiveScene, deepLiveScene.nodes[1]!!),
            "nested aria-live=\"off\" at depth 264 excludes child at depth 265",
        )
    }

    private fun buildLiveRegionFixture(): ByteArray {
        val buf = ByteBuffer.allocate(512).order(ByteOrder.LITTLE_ENDIAN)
        buf.putLong(1L).putInt(1).put(1.toByte())
        buf.putInt(1).putInt(1).putInt(0).putInt(0).putInt(5)
        buf.putInt(1).put((MASK_GEOM or MASK_CHILDREN).toByte())
        buf.putInt(1).put(KIND_BOX.toByte()).put(ROLE_NONE.toByte())
        buf.putInt(FLAG_AX_LIVE_POLITE).putInt(0)
        buf.putFloat(0f).putFloat(0f).putFloat(300f).putFloat(100f).put(0.toByte())
        buf.putInt(4).putInt(2).putInt(3).putInt(4).putInt(5)
        buf.putInt(2).put((MASK_GEOM or MASK_TEXT_STR).toByte())
        buf.putInt(1).put(KIND_TEXT.toByte()).put(ROLE_TEXT.toByte())
        buf.putInt(0).putInt(1)
        buf.putFloat(0f).putFloat(0f).putFloat(200f).putFloat(24f).put(0.toByte())
        val vis = "Saved\n".toByteArray(Charsets.UTF_8)
        buf.putInt(vis.size).put(vis)
        buf.putInt(3).put((MASK_GEOM or MASK_TEXT_STR).toByte())
        buf.putInt(1).put(KIND_TEXT.toByte()).put(ROLE_TEXT.toByte())
        buf.putInt(FLAG_AX_HIDDEN).putInt(1)
        buf.putFloat(0f).putFloat(24f).putFloat(200f).putFloat(24f).put(0.toByte())
        val hid = "Secret".toByteArray(Charsets.UTF_8)
        buf.putInt(hid.size).put(hid)
        buf.putInt(4).put((MASK_GEOM or MASK_TEXT_STR).toByte())
        buf.putInt(1).put(KIND_TEXT.toByte()).put(ROLE_ALERT.toByte())
        buf.putInt(0).putInt(1)
        buf.putFloat(0f).putFloat(48f).putFloat(200f).putFloat(24f).put(0.toByte())
        val nested = "Inner alert".toByteArray(Charsets.UTF_8)
        buf.putInt(nested.size).put(nested)
        buf.putInt(5).put((MASK_GEOM or MASK_TEXT_STR).toByte())
        buf.putInt(1).put(KIND_TEXT.toByte()).put(ROLE_TEXT.toByte())
        buf.putInt(FLAG_AX_LIVE_OFF).putInt(1)
        buf.putFloat(0f).putFloat(72f).putFloat(200f).putFloat(24f).put(0.toByte())
        val muted = "Muted child".toByteArray(Charsets.UTF_8)
        buf.putInt(muted.size).put(muted)
        repeat(4) { buf.putInt(0) }
        return buf.bytes()
    }

    private fun buildLiveTrackerScene(): Triple<SceneState, SceneNode, SceneNode> {
        val liveScene = SceneState()
        val liveA = SceneNode(101).apply { kind = KIND_TEXT; role = ROLE_STATUS; text = "Initial"; generation = 1 }
        val liveB = SceneNode(102).apply { kind = KIND_TEXT; role = ROLE_STATUS; text = "Idle"; generation = 1 }
        val belowFoldBox = SceneNode(103).apply {
            kind = KIND_BOX
            role = ROLE_STATUS
            children = intArrayOf(104, 105)
            generation = 1
        }
        val belowFoldHead = SceneNode(104).apply { kind = KIND_TEXT; parentId = 103; text = "Heading"; generation = 1 }
        val belowFoldBody = SceneNode(105).apply { kind = KIND_TEXT; parentId = 103; text = "Body"; generation = 1 }
        liveScene.roots = intArrayOf(101, 102, 103)
        liveScene.nodes[101] = liveA
        liveScene.nodes[102] = liveB
        liveScene.nodes[103] = belowFoldBox
        liveScene.nodes[104] = belowFoldHead
        liveScene.nodes[105] = belowFoldBody
        liveScene.enableAccessibilityTracking()
        return Triple(liveScene, liveA, liveB)
    }

    private fun emptyScene(): ByteBuffer {
        val buf = ByteBuffer.allocate(256).order(ByteOrder.LITTLE_ENDIAN)
        buf.putLong(1L).putInt(1).put(1.toByte())
        repeat(4) { buf.putInt(0) }
        repeat(4) { buf.putInt(0) }
        return buf
    }

    private fun ByteBuffer.bytes() = array().copyOf(position())
}

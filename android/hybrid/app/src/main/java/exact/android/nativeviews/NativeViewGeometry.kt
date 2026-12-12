package exact.android

import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sin

internal const val SCROLL_AXIS_X: Int = 1
internal const val SCROLL_AXIS_Y: Int = 2

/**
 * Return whether `(x, y)` lies outside a box `[0, width) x [0, height)` clipped by per-corner
 * circular radii `(rTL, rTR, rBR, rBL)` in the same unit (px or dp).
 */
internal fun pointOutsideRoundedRect(
    x: Float,
    y: Float,
    width: Float,
    height: Float,
    rTL: Float,
    rTR: Float,
    rBR: Float,
    rBL: Float,
): Boolean {
    if (x < 0f || x >= width || y < 0f || y >= height) return true
    if (rTL > 0.5f && x < rTL && y < rTL) {
        val dx = rTL - x
        val dy = rTL - y
        if (dx * dx + dy * dy > rTL * rTL) return true
    }
    if (rTR > 0.5f && x > width - rTR && y < rTR) {
        val dx = x - (width - rTR)
        val dy = rTR - y
        if (dx * dx + dy * dy > rTR * rTR) return true
    }
    if (rBR > 0.5f && x > width - rBR && y > height - rBR) {
        val dx = x - (width - rBR)
        val dy = y - (height - rBR)
        if (dx * dx + dy * dy > rBR * rBR) return true
    }
    if (rBL > 0.5f && x < rBL && y > height - rBL) {
        val dx = rBL - x
        val dy = y - (height - rBL)
        if (dx * dx + dy * dy > rBL * rBL) return true
    }
    return false
}

internal fun pointInClipQuad(x: Float, y: Float, quad: FloatArray): Boolean {
    val n = quad.size / 2
    if (n < 3 || quad.size != n * 2) return true
    var hasPos = false
    var hasNeg = false
    for (i in 0 until n) {
        val j = if (i + 1 == n) 0 else i + 1
        val x0 = quad[i * 2]
        val y0 = quad[i * 2 + 1]
        val x1 = quad[j * 2]
        val y1 = quad[j * 2 + 1]
        val cross = (x1 - x0) * (y - y0) - (y1 - y0) * (x - x0)
        if (cross > 1e-3f) hasPos = true else if (cross < -1e-3f) hasNeg = true
        if (hasPos && hasNeg) return false
    }
    return true
}

/** Clip convex 2D polygon [subject] (packed `x0,y0,...`) against a 4-vertex convex [clipQuad]. */
internal fun clipPolygonAgainstQuad(subject: FloatArray, clipQuad: FloatArray): FloatArray {
    if (subject.size < 6 || clipQuad.size != 8) return FloatArray(0)
    var area2 = 0f
    for (i in 0 until 4) {
        val j = (i + 1) and 3
        area2 += clipQuad[i * 2] * clipQuad[j * 2 + 1] - clipQuad[j * 2] * clipQuad[i * 2 + 1]
    }
    if (abs(area2) < 1e-6f) return FloatArray(0)
    val sign = if (area2 > 0f) 1f else -1f
    var cur = subject
    for (e in 0 until 4) {
        val n = cur.size / 2
        if (n < 3) return FloatArray(0)
        val eNext = (e + 1) and 3
        val ax = clipQuad[e * 2]
        val ay = clipQuad[e * 2 + 1]
        val bx = clipQuad[eNext * 2]
        val by = clipQuad[eNext * 2 + 1]
        val dx = bx - ax
        val dy = by - ay
        val out = FloatArray((n + 4) * 2)
        var outLen = 0
        fun emit(px: Float, py: Float) {
            if (outLen >= 2 && abs(out[outLen - 2] - px) < 1e-4f && abs(out[outLen - 1] - py) < 1e-4f) return
            out[outLen++] = px
            out[outLen++] = py
        }
        var sx = cur[(n - 1) * 2]
        var sy = cur[(n - 1) * 2 + 1]
        var sInside = (dx * (sy - ay) - dy * (sx - ax)) * sign >= -1e-4f
        for (i in 0 until n) {
            val px = cur[i * 2]
            val py = cur[i * 2 + 1]
            val pInside = (dx * (py - ay) - dy * (px - ax)) * sign >= -1e-4f
            if (pInside != sInside) {
                val ex = px - sx
                val ey = py - sy
                val denom = dx * ey - dy * ex
                if (abs(denom) > 1e-8f) {
                    val t = ((ax - sx) * dy - (ay - sy) * dx) / (-denom)
                    emit(sx + t * ex, sy + t * ey)
                }
            }
            if (pInside) emit(px, py)
            sx = px
            sy = py
            sInside = pInside
        }
        if (outLen >= 4 && abs(out[0] - out[outLen - 2]) < 1e-4f && abs(out[1] - out[outLen - 1]) < 1e-4f) {
            outLen -= 2
        }
        if (outLen < 6) return FloatArray(0)
        cur = out.copyOf(outLen)
    }
    return cur
}

internal class NativeAffine2D {
    var a: Float = 1f
    var b: Float = 0f
    var c: Float = 0f
    var d: Float = 1f
    var tx: Float = 0f
    var ty: Float = 0f

    fun preTranslate(dx: Float, dy: Float) {
        tx += a * dx + c * dy
        ty += b * dx + d * dy
    }

    fun preScale(sx: Float, sy: Float, px: Float, py: Float) {
        preTranslate(px, py)
        a *= sx
        b *= sx
        c *= sy
        d *= sy
        preTranslate(-px, -py)
    }

    fun preRotate(deg: Float, px: Float, py: Float) {
        preTranslate(px, py)
        val rad = Math.toRadians(deg.toDouble())
        val cs = cos(rad).toFloat()
        val sn = sin(rad).toFloat()
        val na = a * cs + c * sn
        val nb = b * cs + d * sn
        val nc = -a * sn + c * cs
        val nd = -b * sn + d * cs
        a = na
        b = nb
        c = nc
        d = nd
        preTranslate(-px, -py)
    }

    fun mapX(x: Float, y: Float): Float = a * x + c * y + tx
    fun mapY(x: Float, y: Float): Float = b * x + d * y + ty

    fun mapRectBounds(l: Float, t: Float, r: Float, bt: Float, out: FloatArray) {
        val x0 = mapX(l, t)
        val y0 = mapY(l, t)
        val x1 = mapX(r, t)
        val y1 = mapY(r, t)
        val x2 = mapX(l, bt)
        val y2 = mapY(l, bt)
        val x3 = mapX(r, bt)
        val y3 = mapY(r, bt)
        out[0] = min(min(x0, x1), min(x2, x3))
        out[1] = min(min(y0, y1), min(y2, y3))
        out[2] = max(max(x0, x1), max(x2, x3))
        out[3] = max(max(y0, y1), max(y2, y3))
    }

    fun invertTo(dst: NativeAffine2D): Boolean {
        val det = a * d - b * c
        if (abs(det) < 1e-8f) return false
        val inv = 1f / det
        dst.a = d * inv
        dst.b = -b * inv
        dst.c = -c * inv
        dst.d = a * inv
        dst.tx = -(dst.a * tx + dst.c * ty)
        dst.ty = -(dst.b * tx + dst.d * ty)
        return true
    }
}

/**
 * Resolve effective `(isInert, isDisabled)` for a live node walking up to [rootOverride].
 * Uses `node.inert` directly because `exact_scene::Snapshot::authored_inert(id)` already computes
 * inherited authored inertness while preserving active-modal escape; cover-root `isCovered` and
 * `isDisabled` are walked from ancestors.
 */
internal fun resolveEffectiveInertAndDisabledGeometry(
    scene: SceneState,
    node: SceneNode,
    rootOverride: Int = 0,
): Pair<Boolean, Boolean> {
    var isInert = node.inert || node.isCovered
    var isDisabled = node.isDisabled
    var pid = if (rootOverride != 0 && node.id == rootOverride) 0 else node.parentId
    var depth = 0
    while (pid != 0 && depth < MAX_SCENE_DEPTH) {
        val p = scene.nodes[pid] ?: break
        if (p.isCovered) isInert = true
        if (p.isDisabled) isDisabled = true
        if (rootOverride != 0 && pid == rootOverride) break
        if (p.isDialogRoot) break
        pid = p.parentId
        depth++
    }
    return isInert to isDisabled
}

/** Return the scrollable axes bitmask (`SCROLL_AXIS_X` / `SCROLL_AXIS_Y`) of ancestors of [nodeId]. */
internal fun scrollableAncestorAxes(scene: SceneState, nodeId: Int, rootOverride: Int = 0): Int {
    val node = scene.nodes[nodeId] ?: return 0
    var pid = if (rootOverride != 0 && nodeId == rootOverride) 0 else node.parentId
    var axes = 0
    var depth = 0
    while (pid != 0 && depth < MAX_SCENE_DEPTH) {
        val p = scene.nodes[pid] ?: break
        if (p.canScrollX) axes = axes or SCROLL_AXIS_X
        if (p.canScrollY) axes = axes or SCROLL_AXIS_Y
        if (axes == (SCROLL_AXIS_X or SCROLL_AXIS_Y)) break
        if (rootOverride != 0 && pid == rootOverride) break
        if (p.isDialogRoot) break
        pid = p.parentId
        depth++
    }
    return axes
}

/**
 * Decide whether a drag exceeding [touchSlop] on a native-view child should cancel the child and
 * hand off to an enclosing scrollable Contract container on `ExactCanvasView`. Native views that
 * own drags (maps, sliders, nested scrollers) call `requestDisallowInterceptTouchEvent(true)`.
 */
internal fun shouldHandoffToAncestorScroll(
    axes: Int,
    dxPx: Float,
    dyPx: Float,
    touchSlopPx: Float,
    childDisallowedIntercept: Boolean,
): Boolean {
    if (axes == 0 || childDisallowedIntercept) return false
    val adx = abs(dxPx)
    val ady = abs(dyPx)
    val vert = (axes and SCROLL_AXIS_Y) != 0 && ady > touchSlopPx && ady >= adx
    val horiz = (axes and SCROLL_AXIS_X) != 0 && adx > touchSlopPx && adx >= ady
    return vert || horiz
}

/** Return whether [id] is a live `KIND_NATIVE_VIEW` inside [rootOverride]'s subtree. */
internal fun belongsToRootSubtreeGeometry(scene: SceneState, id: Int, rootOverride: Int = 0): Boolean {
    val node = scene.nodes[id] ?: return false
    if (node.kind != KIND_NATIVE_VIEW) return false
    if (rootOverride != 0 && id == rootOverride) return true
    if (rootOverride == 0 && node.isDialogRoot) return false
    var pid = node.parentId
    var depth = 0
    while (pid != 0 && depth < MAX_SCENE_DEPTH) {
        val p = scene.nodes[pid] ?: return false
        if (rootOverride != 0 && pid == rootOverride) return true
        if (p.isDialogRoot) return false
        pid = p.parentId
        depth++
    }
    return rootOverride == 0
}

internal fun computeNativeViewAncestorsGeometry(scene: SceneState, nativeIds: Set<Int>): Set<Int> {
    if (nativeIds.isEmpty()) return emptySet()
    val out = HashSet<Int>(nativeIds.size * 4)
    for (id in nativeIds) {
        var pid = scene.nodes[id]?.parentId ?: 0
        var depth = 0
        while (pid != 0 && depth < MAX_SCENE_DEPTH) {
            if (!out.add(pid)) break
            pid = scene.nodes[pid]?.parentId ?: 0
            depth++
        }
    }
    return out
}

internal fun collectNativeViewPaintOrderGeometry(
    scene: SceneState,
    nativeIds: Set<Int>,
    ancestors: Set<Int>,
    out: MutableList<Int>,
    rootOverride: Int = 0,
    hiddenReorderRowId: Int = 0,
): Int {
    if (nativeIds.isEmpty()) return 0
    var stackIds = IntArray(64)
    var stackDepths = IntArray(64)
    var sp = 0
    var visited = 0
    fun push(id: Int, depth: Int) {
        if (sp == stackIds.size) {
            stackIds = stackIds.copyOf(stackIds.size * 2)
            stackDepths = stackDepths.copyOf(stackDepths.size * 2)
        }
        stackIds[sp] = id
        stackDepths[sp] = depth
        sp++
    }
    if (rootOverride != 0) {
        push(rootOverride, 0)
    } else {
        for (i in scene.roots.size - 1 downTo 0) {
            push(scene.roots[i], 0)
        }
    }
    while (sp > 0) {
        sp--
        val id = stackIds[sp]
        val depth = stackDepths[sp]
        if (depth > MAX_SCENE_DEPTH) continue
        val n = scene.nodes[id] ?: continue
        val excluded = n.isCovered ||
            (n.isDialogRoot && rootOverride != id) ||
            n.opacity <= 0f ||
            (hiddenReorderRowId != 0 && id == hiddenReorderRowId)
        if (excluded) continue
        visited++
        if (n.kind == KIND_NATIVE_VIEW && nativeIds.contains(id)) {
            out.add(id)
        }
        if (!ancestors.contains(id)) continue
        val kids = n.children
        for (i in kids.size - 1 downTo 0) {
            val cid = kids[i]
            if (nativeIds.contains(cid) || ancestors.contains(cid)) {
                push(cid, depth + 1)
            }
        }
    }
    return visited
}

/**
 * Project a `KIND_NATIVE_VIEW` node through ancestor transforms, center pivots, scroll offsets,
 * and clips matching `ExactCanvasView`. Uses `node.inert` directly from `Snapshot::authored_inert(id)`
 * so active modal sheets escape authored inert ancestors; cover-root `isCovered` returns `null`.
 */
internal fun projectNativeViewGeometryCore(
    scene: SceneState,
    node: SceneNode,
    rootOverride: Int = 0,
    hiddenReorderRowId: Int = 0,
    viewHeightDp: Float = 0f,
    transformFor: (Int) -> GestureController.TransformState? = { null },
): NativeViewProjection? {
    val unprojectable = node.kind != KIND_NATIVE_VIEW ||
        node.isCovered ||
        (node.isDialogRoot && rootOverride != node.id) ||
        (hiddenReorderRowId != 0 && node.id == hiddenReorderRowId) ||
        node.opacity <= 0f ||
        node.width <= 0f ||
        node.height <= 0f
    if (unprojectable) return null

    val gtSelf = transformFor(node.id)
    val effH = if (gtSelf != null && !gtSelf.heightOverride.isNaN() && gtSelf.heightOverride > 0f) {
        gtSelf.heightOverride
    } else {
        node.height
    }
    var effAlpha = node.opacity * (gtSelf?.opacity ?: 1f)
    if (effAlpha <= 0f) return null
    val isInert = node.inert
    var isDisabled = node.isDisabled
    var isAxHidden = node.isAxHidden

    val chain = IntArray(MAX_SCENE_DEPTH)
    var depth = 0
    var matchedOverride = rootOverride == 0 || node.id == rootOverride
    var pid = if (rootOverride != 0 && node.id == rootOverride) 0 else node.parentId
    while (pid != 0 && depth < MAX_SCENE_DEPTH) {
        val p = scene.nodes[pid] ?: return null
        if (p.isCovered || p.opacity <= 0f || (hiddenReorderRowId != 0 && pid == hiddenReorderRowId)) return null
        if (rootOverride != 0 && pid == rootOverride) {
            val pgt = transformFor(pid)
            effAlpha *= p.opacity * (pgt?.opacity ?: 1f)
            if (effAlpha <= 0f) return null
            if (p.isDisabled) isDisabled = true
            if (p.isAxHidden) isAxHidden = true
            chain[depth++] = pid
            matchedOverride = true
            break
        }
        if (p.isDialogRoot) return null
        val pgt = transformFor(pid)
        effAlpha *= p.opacity * (pgt?.opacity ?: 1f)
        if (effAlpha <= 0f) return null
        if (p.isDisabled) isDisabled = true
        if (p.isAxHidden) isAxHidden = true
        chain[depth++] = pid
        pid = p.parentId
    }
    if (!matchedOverride) return null

    val m = NativeAffine2D()
    var anyRotate = abs(gtSelf?.rotateDeg ?: 0f) > 0.01f
    if (!anyRotate) {
        for (i in 0 until depth) {
            if (abs(transformFor(chain[i])?.rotateDeg ?: 0f) > 0.01f) {
                anyRotate = true
                break
            }
        }
    }
    var effRotate = 0f
    var clipLeft = Float.NEGATIVE_INFINITY
    var clipTop = Float.NEGATIVE_INFINITY
    var clipRight = Float.POSITIVE_INFINITY
    var clipBottom = Float.POSITIVE_INFINITY
    val bounds = FloatArray(4)
    val hostClipQuads: ArrayList<FloatArray>? = if (anyRotate) ArrayList(4) else null
    fun addClipRect(l: Float, t: Float, r: Float, bt: Float) {
        if (hostClipQuads != null) {
            hostClipQuads.add(
                floatArrayOf(
                    m.mapX(l, t), m.mapY(l, t),
                    m.mapX(r, t), m.mapY(r, t),
                    m.mapX(r, bt), m.mapY(r, bt),
                    m.mapX(l, bt), m.mapY(l, bt),
                ),
            )
        }
        m.mapRectBounds(l, t, r, bt, bounds)
        clipLeft = max(clipLeft, bounds[0])
        clipRight = min(clipRight, bounds[2])
        clipTop = max(clipTop, bounds[1])
        clipBottom = min(clipBottom, bounds[3])
    }

    for (i in depth - 1 downTo 0) {
        val aid = chain[i]
        val p = scene.nodes[aid] ?: return null
        val pgt = transformFor(aid)
        val col = scene.columnOf(aid)
        val pH = if (pgt != null && !pgt.heightOverride.isNaN() && pgt.heightOverride > 0f) {
            pgt.heightOverride
        } else {
            p.height
        }
        val isOverrideRoot = rootOverride != 0 && aid == rootOverride
        val baseX = if (isOverrideRoot) 0f else p.x + (col?.colX ?: 0f)
        val baseY = if (isOverrideRoot) 0f else p.y
        m.preTranslate(baseX + (pgt?.tx ?: 0f), baseY + (pgt?.ty ?: 0f))
        if (pgt != null && pgt.hasNonIdentity()) {
            if (pgt.rotateDeg != 0f) {
                m.preRotate(pgt.rotateDeg, p.width * 0.5f, pH * 0.5f)
                effRotate += pgt.rotateDeg
            }
            if (pgt.scale != 1f) {
                m.preScale(pgt.scale, pgt.scale, p.width * 0.5f, pH * 0.5f)
            }
        }
        if (!isOverrideRoot && col != null && col.colW > 0f) {
            addClipRect(0f, 0f, col.colW, max(pH, viewHeightDp))
        }
        if (p.isScrollable) {
            addClipRect(0f, 0f, p.width, pH)
            m.preTranslate(-p.scrollX, -p.scrollY)
        } else if (p.clipEnabled) {
            addClipRect(p.clipX, p.clipY, p.clipX + p.clipW, p.clipY + p.clipH)
        }
    }

    val selfCol = scene.columnOf(node.id)
    val selfX = if (rootOverride != 0 && node.id == rootOverride) 0f else node.x + (selfCol?.colX ?: 0f)
    val selfY = if (rootOverride != 0 && node.id == rootOverride) 0f else node.y
    m.preTranslate(selfX + (gtSelf?.tx ?: 0f), selfY + (gtSelf?.ty ?: 0f))
    if (gtSelf != null && gtSelf.hasNonIdentity()) {
        if (gtSelf.rotateDeg != 0f) {
            m.preRotate(gtSelf.rotateDeg, node.width * 0.5f, effH * 0.5f)
            effRotate += gtSelf.rotateDeg
        }
        if (gtSelf.scale != 1f) {
            m.preScale(gtSelf.scale, gtSelf.scale, node.width * 0.5f, effH * 0.5f)
        }
    }
    if (rootOverride == 0 && selfCol != null && selfCol.colW > 0f) {
        addClipRect(0f, 0f, selfCol.colW, max(effH, viewHeightDp))
    }

    val centerX = m.mapX(node.width * 0.5f, effH * 0.5f)
    val centerY = m.mapY(node.width * 0.5f, effH * 0.5f)
    val effScale = hypot(m.a.toDouble(), m.b.toDouble()).toFloat().coerceAtLeast(0.0001f)
    m.mapRectBounds(0f, 0f, node.width, effH, bounds)
    var visLeft = max(bounds[0], clipLeft)
    var visTop = max(bounds[1], clipTop)
    var visRight = min(bounds[2], clipRight)
    var visBottom = min(bounds[3], clipBottom)
    if (visRight <= visLeft || visBottom <= visTop) return null

    val leftDp = centerX - node.width * 0.5f
    val topDp = centerY - effH * 0.5f
    var localClipL = 0f
    var localClipT = 0f
    var localClipR = node.width
    var localClipB = effH
    var localClipQuad: FloatArray? = null
    if (hostClipQuads != null && hostClipQuads.isNotEmpty()) {
        var poly = floatArrayOf(
            m.mapX(0f, 0f), m.mapY(0f, 0f),
            m.mapX(node.width, 0f), m.mapY(node.width, 0f),
            m.mapX(node.width, effH), m.mapY(node.width, effH),
            m.mapX(0f, effH), m.mapY(0f, effH),
        )
        for (q in hostClipQuads) {
            poly = clipPolygonAgainstQuad(poly, q)
            if (poly.size < 6) return null
        }
        var pMinX = Float.POSITIVE_INFINITY
        var pMinY = Float.POSITIVE_INFINITY
        var pMaxX = Float.NEGATIVE_INFINITY
        var pMaxY = Float.NEGATIVE_INFINITY
        var idx = 0
        while (idx < poly.size) {
            val px = poly[idx]
            val py = poly[idx + 1]
            if (px < pMinX) pMinX = px
            if (py < pMinY) pMinY = py
            if (px > pMaxX) pMaxX = px
            if (py > pMaxY) pMaxY = py
            idx += 2
        }
        if (pMaxX <= pMinX || pMaxY <= pMinY) return null
        visLeft = pMinX
        visTop = pMinY
        visRight = pMaxX
        visBottom = pMaxY
        val inv = NativeAffine2D()
        if (m.invertTo(inv)) {
            val localPoly = FloatArray(poly.size)
            var clipped = false
            var li = 0
            while (li < poly.size) {
                val lx = inv.mapX(poly[li], poly[li + 1])
                val ly = inv.mapY(poly[li], poly[li + 1])
                localPoly[li] = lx
                localPoly[li + 1] = ly
                if (lx > 0.01f && lx < node.width - 0.01f || ly > 0.01f && ly < effH - 0.01f) {
                    clipped = true
                }
                li += 2
            }
            if (clipped || poly.size != 8 || pMinX > bounds[0] + 0.01f || pMinY > bounds[1] + 0.01f ||
                pMaxX < bounds[2] - 0.01f || pMaxY < bounds[3] - 0.01f
            ) {
                localClipQuad = localPoly
            }
        }
    } else if (visLeft > bounds[0] + 0.01f || visTop > bounds[1] + 0.01f ||
        visRight < bounds[2] - 0.01f || visBottom < bounds[3] - 0.01f
    ) {
        val inv = NativeAffine2D()
        if (m.invertTo(inv)) {
            val localBounds = FloatArray(4)
            inv.mapRectBounds(visLeft, visTop, visRight, visBottom, localBounds)
            localClipL = localBounds[0].coerceIn(0f, node.width)
            localClipT = localBounds[1].coerceIn(0f, effH)
            localClipR = localBounds[2].coerceIn(localClipL, node.width)
            localClipB = localBounds[3].coerceIn(localClipT, effH)
        }
    }

    return NativeViewProjection(
        leftDp = leftDp,
        topDp = topDp,
        widthDp = node.width,
        heightDp = effH,
        visLeft = visLeft,
        visTop = visTop,
        visRight = visRight,
        visBottom = visBottom,
        localClipLeftDp = localClipL,
        localClipTopDp = localClipT,
        localClipRightDp = localClipR,
        localClipBottomDp = localClipB,
        localClipQuadDp = localClipQuad,
        alpha = effAlpha.coerceIn(0f, 1f),
        scale = effScale,
        rotationDeg = effRotate,
        isInert = isInert,
        isDisabled = isDisabled,
        isAxHidden = isAxHidden,
    )
}

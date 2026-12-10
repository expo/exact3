package exact.android

import android.content.Context
import android.graphics.Matrix
import android.graphics.Outline
import android.graphics.Rect
import android.graphics.SurfaceTexture
import android.media.AudioAttributes
import android.media.MediaPlayer
import android.net.Uri
import android.view.Surface
import android.view.TextureView
import android.view.View
import android.view.ViewOutlineProvider
import android.widget.FrameLayout
import java.nio.ByteBuffer
import java.nio.charset.StandardCharsets
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * Native Android `<video>` host (`TextureView` + `MediaPlayer`) placed behind a hardware-layered
 * transparent-punch-hole `ExactCanvasView` so overlays, scrims, and HUD controls composite cleanly
 * on top while vertical scrolling, clipping, gesture transforms, and rounded corners stay
 * synchronized (`LLP 1042`, `P9`, `P12`).
 */
internal class ExactVideoHost(
    private val context: Context,
    private val rootLayout: FrameLayout,
    private val scene: SceneState,
    private val canvasView: ExactCanvasView,
    private val address: (String) -> String,
) {
    val enabled: Boolean = true

    private data class VideoSpec(
        val flags: Int,
        val fit: Int,
        val src: String,
    ) {
        val paused: Boolean get() = (flags and (1 shl 0)) != 0
        val loop: Boolean get() = (flags and (1 shl 1)) != 0
        val muted: Boolean get() = (flags and (1 shl 2)) != 0
        val bundled: Boolean get() = (flags and (1 shl 4)) != 0
    }

    private class VideoBinding(
        val view: TextureView,
        var generation: Int,
    ) {
        var player: MediaPlayer? = null
        var surface: Surface? = null
        var prepared: Boolean = false
        var completed: Boolean = false
        var videoWidth: Int = 0
        var videoHeight: Int = 0
        var spec: VideoSpec = VideoSpec(1, 0, "")
        var appliedLoop: Boolean = false
        var appliedMuted: Boolean = false
        var appliedPaused: Boolean = true
        var appliedLifecyclePaused: Boolean = false
        var hasAppliedPlayback: Boolean = false
        var leftPx: Int = Int.MIN_VALUE
        var topPx: Int = Int.MIN_VALUE
        var widthPx: Int = -1
        var heightPx: Int = -1
        var radiusPx: Float = -1f
        var alpha: Float = 1f
        var scale: Float = 1f
        var rotation: Float = 0f
        var clipRect: Rect? = null
        var surfaceReady: Boolean = false
    }

    private val specs = HashMap<Int, VideoSpec>(4)
    private val bindings = HashMap<Int, VideoBinding>(4)
    private val ancestors = HashSet<Int>(16)
    private val paintOrder = ArrayList<Int>(4)
    private var pausedByLifecycle = false
    private var destroyed = false
    private var hardwareLayerInstalled = false

    fun clear() {
        for (aid in ancestors) {
            scene.nodes[aid]?.renderDirty = true
        }
        specs.clear()
        ancestors.clear()
    }

    fun isVideoAncestor(nodeId: Int): Boolean = ancestors.contains(nodeId)

    /** Parse optional trailing `EXVD` video delta block emitted by `android/hybrid/src/video.rs`. */
    fun applyTail(buf: ByteBuffer) {
        if (buf.remaining() < 4) {
            rebuildAncestors()
            return
        }
        val pos = buf.position()
        val magic = buf.int
        if (magic != VIDEO_TAIL_MAGIC) {
            buf.position(pos)
            rebuildAncestors()
            return
        }
        check(buf.remaining() >= 9) { "truncated EXVD video tail header" }
        val whole = buf.get().toInt() != 0
        if (whole) clear()
        val remCount = buf.int
        check(remCount >= 0 && remCount.toLong() * 4L <= buf.remaining().toLong()) {
            "invalid EXVD removal count $remCount"
        }
        for (i in 0 until remCount) {
            specs.remove(buf.int)
        }
        check(buf.remaining() >= 4) { "truncated EXVD upsert count" }
        val upsertCount = buf.int
        check(upsertCount >= 0) { "invalid EXVD upsert count $upsertCount" }
        for (i in 0 until upsertCount) {
            check(buf.remaining() >= 13) { "truncated EXVD video row header" }
            val nodeId = buf.int
            val flags = buf.int
            val fit = buf.get().toInt() and 0xFF
            val slen = buf.int
            check(slen >= 0 && slen <= buf.remaining()) { "invalid EXVD src length $slen" }
            val raw = ByteArray(slen)
            buf.get(raw)
            val src = String(raw, StandardCharsets.UTF_8)
            specs[nodeId] = VideoSpec(flags, fit, src)
        }
        rebuildAncestors()
    }

    private fun rebuildAncestors() {
        val next = HashSet<Int>(ancestors.size.coerceAtLeast(8))
        for (vid in specs.keys) {
            var cur = scene.nodes[vid]?.parentId ?: 0
            var depth = 0
            while (cur != 0 && depth < 64) {
                if (!next.add(cur)) break
                cur = scene.nodes[cur]?.parentId ?: 0
                depth++
            }
        }
        // Invalidate RenderNode caches on any ancestor entering or leaving the video ancestor set
        // so previously cached display lists never paint stale frames or skip punch-holes.
        for (aid in ancestors) {
            if (!next.contains(aid)) {
                scene.nodes[aid]?.renderDirty = true
            }
        }
        for (aid in next) {
            if (!ancestors.contains(aid)) {
                scene.nodes[aid]?.renderDirty = true
            }
        }
        ancestors.clear()
        ancestors.addAll(next)
    }

    fun sync() {
        if (destroyed) return
        if (specs.isEmpty() && bindings.isEmpty()) return
        val density = context.resources.displayMetrics.density
        val viewHeightDp = if (density > 0f) canvasView.height / density else 0f
        val live = HashSet<Int>(specs.size)

        paintOrder.clear()
        if (specs.isNotEmpty()) {
            collectVideoPaintOrder()
        }

        for (id in paintOrder) {
            val spec = specs[id] ?: continue
            val node = scene.nodes[id] ?: continue
            if (node.kind != KIND_VIDEO) continue
            if (node.inert || node.opacity <= 0f || node.width <= 0f || node.height <= 0f) continue

            val gtSelf = canvasView.gestureTransform(id)
            val effH = if (gtSelf != null && !gtSelf.heightOverride.isNaN() && gtSelf.heightOverride > 0f) {
                gtSelf.heightOverride
            } else {
                node.height
            }
            var absX = node.x + (scene.columnOf(id)?.colX ?: 0f) + (gtSelf?.tx ?: 0f)
            var absY = node.y + (gtSelf?.ty ?: 0f)
            var effAlpha = node.opacity * (gtSelf?.opacity ?: 1f)
            var effScale = gtSelf?.scale ?: 1f
            var effRotate = gtSelf?.rotateDeg ?: 0f
            if (effAlpha <= 0f) continue

            // Accumulate ancestor offsets and intersected scroll/clip viewport bounds in root dp.
            val chain = IntArray(64)
            var depth = 0
            var pid = node.parentId
            var hidden = false
            while (pid != 0 && depth < 64) {
                val p = scene.nodes[pid]
                if (p == null || p.inert || p.opacity <= 0f) {
                    hidden = true
                    break
                }
                val pgt = canvasView.gestureTransform(pid)
                effAlpha *= p.opacity * (pgt?.opacity ?: 1f)
                if (effAlpha <= 0f) {
                    hidden = true
                    break
                }
                chain[depth++] = pid
                pid = p.parentId
            }
            if (hidden) continue

            var clipLeft = Float.NEGATIVE_INFINITY
            var clipTop = Float.NEGATIVE_INFINITY
            var clipRight = Float.POSITIVE_INFINITY
            var clipBottom = Float.POSITIVE_INFINITY
            var curX = 0f
            var curY = 0f
            for (i in depth - 1 downTo 0) {
                val aid = chain[i]
                val p = scene.nodes[aid] ?: continue
                val pgt = canvasView.gestureTransform(aid)
                val col = scene.columnOf(aid)
                curX += p.x + (col?.colX ?: 0f) + (pgt?.tx ?: 0f)
                curY += p.y + (pgt?.ty ?: 0f)
                if (pgt != null) {
                    effScale *= pgt.scale
                    effRotate += pgt.rotateDeg
                }
                if (col != null && col.colW > 0f) {
                    clipLeft = max(clipLeft, curX)
                    clipRight = min(clipRight, curX + col.colW)
                }
                if (p.isScrollable) {
                    clipLeft = max(clipLeft, curX)
                    clipTop = max(clipTop, curY)
                    clipRight = min(clipRight, curX + p.width)
                    clipBottom = min(clipBottom, curY + p.height)
                    curX -= p.scrollX
                    curY -= p.scrollY
                } else if (p.clipEnabled) {
                    clipLeft = max(clipLeft, curX + p.clipX)
                    clipTop = max(clipTop, curY + p.clipY)
                    clipRight = min(clipRight, curX + p.clipX + p.clipW)
                    clipBottom = min(clipBottom, curY + p.clipY + p.clipH)
                }
            }
            absX += curX
            absY += curY

            val visLeft = max(absX, clipLeft)
            val visTop = max(absY, clipTop)
            val visRight = min(absX + node.width, clipRight)
            val visBottom = min(absY + effH, clipBottom)
            if (visRight <= visLeft || visBottom <= visTop) continue

            if (scene.coveredByLaterSibling(
                    id,
                    visLeft,
                    visTop,
                    visRight,
                    visBottom,
                    canvasView::gestureTransform,
                    viewHeightDp,
                )
            ) {
                continue
            }

            live.add(id)
            ensureHardwareLayer()
            val existing = bindings[id]
            val isNew: Boolean
            val binding = if (existing != null && existing.generation == node.generation) {
                isNew = false
                existing
            } else {
                if (existing != null) {
                    retireBinding(existing)
                    bindings.remove(id)
                }
                isNew = true
                createBinding(id, node.generation).also { bindings[id] = it }
            }
            syncGeometry(
                binding = binding,
                absX = absX,
                absY = absY,
                widthDp = node.width,
                heightDp = effH,
                visLeft = visLeft,
                visTop = visTop,
                visRight = visRight,
                visBottom = visBottom,
                node = node,
                alpha = effAlpha.coerceIn(0f, 1f),
                scale = effScale,
                rotation = effRotate,
                density = density,
            )
            syncPlayback(binding, spec, forceRebuild = isNew)
        }

        val it = bindings.entries.iterator()
        while (it.hasNext()) {
            val entry = it.next()
            if (!live.contains(entry.key)) {
                retireBinding(entry.value)
                it.remove()
            }
        }
        syncStackOrder(live)
        if (bindings.isEmpty() && hardwareLayerInstalled) {
            hardwareLayerInstalled = false
            canvasView.setLayerType(View.LAYER_TYPE_NONE, null)
        }
    }

    private fun collectVideoPaintOrder() {
        for (rootId in scene.roots) {
            val root = scene.nodes[rootId] ?: continue
            collectNodeVideos(root, 0)
        }
    }

    private fun collectNodeVideos(node: SceneNode, depth: Int) {
        if (depth >= 64 || node.inert || node.opacity <= 0f) return
        if (node.kind == KIND_VIDEO && specs.containsKey(node.id)) {
            paintOrder.add(node.id)
        }
        for (cid in node.children) {
            val child = scene.nodes[cid] ?: continue
            collectNodeVideos(child, depth + 1)
        }
    }

    private fun syncStackOrder(live: Set<Int>) {
        if (bindings.size <= 1) return
        var targetIndex = 0
        for (id in paintOrder) {
            if (!live.contains(id)) continue
            val view = bindings[id]?.view ?: continue
            val currentIndex = rootLayout.indexOfChild(view)
            val canvasIndex = rootLayout.indexOfChild(canvasView).coerceAtLeast(0)
            val desired = targetIndex.coerceAtMost((canvasIndex - 1).coerceAtLeast(0))
            if (currentIndex >= 0 && currentIndex != desired) {
                rootLayout.removeViewAt(currentIndex)
                val nextCanvasIndex = rootLayout.indexOfChild(canvasView).coerceAtLeast(0)
                rootLayout.addView(view, desired.coerceAtMost(nextCanvasIndex))
            }
            targetIndex++
        }
    }

    fun onPause() {
        pausedByLifecycle = true
        for (b in bindings.values) {
            b.appliedLifecyclePaused = true
            try {
                if (b.prepared && b.player?.isPlaying == true) b.player?.pause()
            } catch (_: Throwable) {
            }
        }
    }

    fun onResume() {
        pausedByLifecycle = false
        for (b in bindings.values) {
            if (b.appliedLifecyclePaused != pausedByLifecycle) {
                b.appliedLifecyclePaused = false
                applyPlayState(b, explicitResume = false)
            }
        }
    }

    fun onDestroy() {
        destroyed = true
        for (b in bindings.values) {
            retireBinding(b)
        }
        bindings.clear()
        specs.clear()
        ancestors.clear()
    }

    private fun ensureHardwareLayer() {
        if (!hardwareLayerInstalled) {
            hardwareLayerInstalled = true
            // Hardware offscreen layer allows PorterDuff.Mode.CLEAR punch-holes on KIND_VIDEO
            // so overlays painted after the video composite cleanly on top of the TextureView.
            canvasView.setLayerType(View.LAYER_TYPE_HARDWARE, null)
        }
    }

    private fun createBinding(id: Int, generation: Int): VideoBinding {
        val tv = TextureView(context).apply {
            isClickable = false
            isFocusable = false
            isOpaque = false
        }
        val binding = VideoBinding(tv, generation)
        tv.surfaceTextureListener = object : TextureView.SurfaceTextureListener {
            override fun onSurfaceTextureAvailable(st: SurfaceTexture, width: Int, height: Int) {
                binding.surfaceReady = true
                binding.surface?.release()
                binding.surface = Surface(st)
                if (!destroyed && bindings[id] === binding) {
                    rebuildPlayer(binding)
                }
            }

            override fun onSurfaceTextureSizeChanged(st: SurfaceTexture, width: Int, height: Int) {
                updateTransform(binding, width, height)
            }

            override fun onSurfaceTextureDestroyed(st: SurfaceTexture): Boolean {
                binding.surfaceReady = false
                releasePlayer(binding)
                binding.surface?.release()
                binding.surface = null
                return true
            }

            override fun onSurfaceTextureUpdated(st: SurfaceTexture) {}
        }
        // Insert behind canvasView so canvas overlays render above the playing video.
        val canvasIndex = rootLayout.indexOfChild(canvasView).coerceAtLeast(0)
        rootLayout.addView(tv, canvasIndex)
        return binding
    }

    private fun syncGeometry(
        binding: VideoBinding,
        absX: Float,
        absY: Float,
        widthDp: Float,
        heightDp: Float,
        visLeft: Float,
        visTop: Float,
        visRight: Float,
        visBottom: Float,
        node: SceneNode,
        alpha: Float,
        scale: Float,
        rotation: Float,
        density: Float,
    ) {
        val lPx = (absX * density).roundToInt()
        val tPx = (absY * density).roundToInt()
        val wPx = (widthDp * density).roundToInt().coerceAtLeast(1)
        val hPx = (heightDp * density).roundToInt().coerceAtLeast(1)

        if (binding.leftPx != lPx || binding.topPx != tPx || binding.widthPx != wPx || binding.heightPx != hPx) {
            val sizeChanged = binding.widthPx != wPx || binding.heightPx != hPx
            binding.leftPx = lPx
            binding.topPx = tPx
            binding.widthPx = wPx
            binding.heightPx = hPx
            val lp = FrameLayout.LayoutParams(wPx, hPx)
            lp.leftMargin = lPx
            lp.topMargin = tPx
            binding.view.layoutParams = lp
            if (sizeChanged) {
                updateTransform(binding)
            }
        }

        // Clip TextureView to enclosing scroll/clip bounds so it never bleeds past its container.
        val needsClip = visLeft > absX + 0.5f || visTop > absY + 0.5f ||
            visRight < absX + widthDp - 0.5f || visBottom < absY + heightDp - 0.5f
        if (needsClip) {
            val cl = ((visLeft - absX) * density).roundToInt().coerceIn(0, wPx)
            val ct = ((visTop - absY) * density).roundToInt().coerceIn(0, hPx)
            val cr = ((visRight - absX) * density).roundToInt().coerceIn(cl, wPx)
            val cb = ((visBottom - absY) * density).roundToInt().coerceIn(ct, hPx)
            val prev = binding.clipRect
            if (prev == null || prev.left != cl || prev.top != ct || prev.right != cr || prev.bottom != cb) {
                val rect = Rect(cl, ct, cr, cb)
                binding.clipRect = rect
                binding.view.clipBounds = rect
            }
        } else if (binding.clipRect != null) {
            binding.clipRect = null
            binding.view.clipBounds = null
        }

        // Only apply a uniform ViewOutlineProvider when all four corners share the same radius;
        // asymmetric corners are clipped accurately by ExactCanvasView's PorterDuff.Mode.CLEAR path.
        val uniformCorner = abs(node.radiusTL - node.radiusTR) < 0.01f &&
            abs(node.radiusTR - node.radiusBR) < 0.01f &&
            abs(node.radiusBR - node.radiusBL) < 0.01f
        val radiusPx = if (uniformCorner) node.radiusTL * density else 0f
        if (binding.radiusPx != radiusPx) {
            binding.radiusPx = radiusPx
            if (radiusPx > 0.5f) {
                binding.view.outlineProvider = object : ViewOutlineProvider() {
                    override fun getOutline(view: View, outline: Outline) {
                        outline.setRoundRect(0, 0, view.width, view.height, radiusPx)
                    }
                }
                binding.view.clipToOutline = true
            } else {
                binding.view.clipToOutline = false
                binding.view.outlineProvider = ViewOutlineProvider.BACKGROUND
            }
        }

        if (binding.alpha != alpha) {
            binding.alpha = alpha
            binding.view.alpha = alpha
        }
        if (binding.scale != scale) {
            binding.scale = scale
            binding.view.scaleX = scale
            binding.view.scaleY = scale
        }
        if (binding.rotation != rotation) {
            binding.rotation = rotation
            binding.view.rotation = rotation
        }
    }

    private fun syncPlayback(binding: VideoBinding, spec: VideoSpec, forceRebuild: Boolean) {
        val prev = binding.spec
        val srcChanged = prev.src != spec.src || prev.bundled != spec.bundled
        val fitChanged = prev.fit != spec.fit
        val explicitResume = prev.paused && !spec.paused
        binding.spec = spec
        if (fitChanged) {
            updateTransform(binding)
        }
        if (forceRebuild || srcChanged) {
            if (binding.surfaceReady) {
                rebuildPlayer(binding)
            }
            return
        }
        // Do not call MediaPlayer setters while prepareAsync() is in flight (illegal in Preparing).
        if (!binding.prepared) return
        val mp = binding.player ?: return
        val loopChanged = !binding.hasAppliedPlayback || binding.appliedLoop != spec.loop
        val mutedChanged = !binding.hasAppliedPlayback || binding.appliedMuted != spec.muted
        val pausedChanged = !binding.hasAppliedPlayback ||
            binding.appliedPaused != spec.paused ||
            binding.appliedLifecyclePaused != pausedByLifecycle
        if (!loopChanged && !mutedChanged && !pausedChanged) return

        try {
            if (loopChanged) {
                mp.isLooping = spec.loop
                binding.appliedLoop = spec.loop
                if (spec.loop) binding.completed = false
            }
            if (mutedChanged) {
                val vol = if (spec.muted) 0f else 1f
                mp.setVolume(vol, vol)
                binding.appliedMuted = spec.muted
            }
            if (pausedChanged || (loopChanged && spec.loop)) {
                binding.appliedPaused = spec.paused
                binding.appliedLifecyclePaused = pausedByLifecycle
                applyPlayState(binding, explicitResume = explicitResume)
            }
            binding.hasAppliedPlayback = true
        } catch (_: Throwable) {
        }
    }

    private fun applyPlayState(binding: VideoBinding, explicitResume: Boolean) {
        val mp = binding.player ?: return
        if (!binding.prepared) return
        try {
            if (pausedByLifecycle || binding.spec.paused) {
                if (mp.isPlaying) mp.pause()
            } else if (!binding.completed || binding.spec.loop || explicitResume) {
                if (binding.completed) {
                    binding.completed = false
                    mp.seekTo(0)
                }
                if (!mp.isPlaying) mp.start()
            }
        } catch (_: Throwable) {
        }
    }

    private fun rebuildPlayer(binding: VideoBinding) {
        releasePlayer(binding)
        val spec = binding.spec
        val surface = binding.surface ?: return
        if (spec.src.isEmpty()) return

        val mp = MediaPlayer()
        try {
            mp.setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE)
                    .build(),
            )
            if (spec.bundled) {
                val assetPath = normalizeBundledAssetPath(spec.src) ?: run {
                    mp.release()
                    return
                }
                context.assets.openFd(assetPath).use { afd ->
                    mp.setDataSource(afd.fileDescriptor, afd.startOffset, afd.length)
                }
            } else {
                val uri = resolveRemoteUri(spec.src) ?: run {
                    mp.release()
                    return
                }
                mp.setDataSource(context, uri)
            }
            mp.setSurface(surface)
            mp.setOnVideoSizeChangedListener { _, w, h ->
                binding.videoWidth = w
                binding.videoHeight = h
                updateTransform(binding)
            }
            mp.setOnCompletionListener { player ->
                if (binding.player !== player || destroyed) return@setOnCompletionListener
                if (!binding.spec.loop) {
                    binding.completed = true
                }
            }
            mp.setOnPreparedListener { player ->
                if (binding.player !== player || destroyed) return@setOnPreparedListener
                binding.prepared = true
                binding.completed = false
                binding.videoWidth = player.videoWidth
                binding.videoHeight = player.videoHeight
                updateTransform(binding)
                try {
                    val cur = binding.spec
                    player.isLooping = cur.loop
                    val vol = if (cur.muted) 0f else 1f
                    player.setVolume(vol, vol)
                    binding.appliedLoop = cur.loop
                    binding.appliedMuted = cur.muted
                    binding.appliedPaused = cur.paused
                    binding.appliedLifecyclePaused = pausedByLifecycle
                    binding.hasAppliedPlayback = true
                    if (pausedByLifecycle || cur.paused) {
                        // Render the first frame without playing when initially paused.
                        player.seekTo(0)
                    } else {
                        applyPlayState(binding, explicitResume = false)
                    }
                } catch (_: Throwable) {
                }
            }
            mp.setOnErrorListener { player, what, extra ->
                android.util.Log.w("Exact", "video playback error what=$what extra=$extra src=${spec.src}")
                if (binding.player === player) {
                    binding.prepared = false
                }
                true
            }
            binding.player = mp
            mp.prepareAsync()
        } catch (e: Throwable) {
            android.util.Log.w("Exact", "video setup failed src=${spec.src}: ${e.message}")
            try {
                mp.release()
            } catch (_: Throwable) {
            }
        }
    }

    private fun resolveRemoteUri(raw: String): Uri? {
        val rewritten = address(raw).trim()
        if (rewritten.isEmpty()) return null
        val uri = Uri.parse(rewritten)
        val scheme = uri.scheme?.lowercase() ?: return null
        if (scheme != "https" && scheme != "http") return null
        if (uri.host.isNullOrEmpty()) return null
        return uri
    }

    private fun updateTransform(binding: VideoBinding, measuredW: Int = 0, measuredH: Int = 0) {
        val vw = binding.videoWidth.toFloat()
        val vh = binding.videoHeight.toFloat()
        val tw = (if (measuredW > 0) measuredW else binding.view.width.takeIf { it > 0 } ?: binding.widthPx).toFloat()
        val th = (if (measuredH > 0) measuredH else binding.view.height.takeIf { it > 0 } ?: binding.heightPx).toFloat()
        if (vw <= 0f || vh <= 0f || tw <= 0f || th <= 0f) return

        val matrix = Matrix()
        val sx: Float
        val sy: Float
        // Wire fit matches `SceneVideoMedia.fit`: 0 = platform default (contain),
        // 1 = fill, 2 = contain, 3 = cover, 4 = none, 5 = scale-down.
        when (binding.spec.fit) {
            1 -> {
                sx = 1f
                sy = 1f
            }
            3 -> {
                val scale = max(tw / vw, th / vh)
                sx = (vw * scale) / tw
                sy = (vh * scale) / th
            }
            4 -> {
                sx = vw / tw
                sy = vh / th
            }
            5 -> {
                val scale = min(1f, min(tw / vw, th / vh))
                sx = (vw * scale) / tw
                sy = (vh * scale) / th
            }
            else -> {
                val scale = min(tw / vw, th / vh)
                sx = (vw * scale) / tw
                sy = (vh * scale) / th
            }
        }
        matrix.setScale(sx, sy, tw * 0.5f, th * 0.5f)
        binding.view.setTransform(matrix)
    }

    private fun releasePlayer(binding: VideoBinding) {
        binding.prepared = false
        binding.completed = false
        binding.hasAppliedPlayback = false
        val mp = binding.player ?: return
        binding.player = null
        try {
            mp.setOnPreparedListener(null)
            mp.setOnVideoSizeChangedListener(null)
            mp.setOnCompletionListener(null)
            mp.setOnErrorListener(null)
            mp.setSurface(null)
            mp.release()
        } catch (_: Throwable) {
        }
    }

    private fun retireBinding(binding: VideoBinding) {
        releasePlayer(binding)
        binding.view.surfaceTextureListener = null
        binding.surface?.release()
        binding.surface = null
        rootLayout.removeView(binding.view)
    }

    internal companion object {
        const val VIDEO_TAIL_MAGIC: Int = 0x45585644

        fun normalizeBundledAssetPath(raw: String): String? {
            var rel = raw.trim()
            while (rel.startsWith("./")) rel = rel.substring(2)
            while (rel.startsWith("/")) rel = rel.substring(1)
            if (rel.startsWith("assets/")) rel = rel.substring("assets/".length)
            if (rel.isEmpty() || rel.contains('\\')) return null
            val parts = rel.split('/')
            for (seg in parts) {
                if (seg.isEmpty() || seg == "." || seg == ".." || seg.startsWith('.')) return null
            }
            val lower = rel.lowercase()
            if (!lower.endsWith(".mp4") && !lower.endsWith(".m4v")) return null
            return "app_assets/$rel"
        }
    }
}

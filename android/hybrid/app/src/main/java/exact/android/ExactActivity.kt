package exact.android

import android.app.Activity
import android.app.ActivityManager
import android.content.Context
import android.content.Intent
import android.content.res.Configuration
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.widget.FrameLayout
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import exact.android.images.ImageStore
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger
import kotlin.math.roundToInt

/**
 * Android Activity hosting the hybrid HWUI canvas and native platform primitives (LLP 1207 Q2).
 * All native library loading, plan decoding, layout, and network work run off the UI thread (P2).
 */
class ExactActivity : Activity() {
    private data class PreloadKey(
        val method: String,
        val url: String,
        val headers: List<String>,
        val bodyDigest: String,
    )

    private enum class DrainOutcome {
        IDLE,
        WITHHELD,
        DELTA,
    }

    private data class DeferredUiCallback(
        val targetSeq: Long,
        val action: () -> Unit,
    )

    private val owner = OwnerGate("ExactOwner")
    private val deadlineWake = DeadlineWake(owner, { sessionHandle }, { nowMs() }) { drainOwner() }
    private val deferredUiCallbacks = ArrayDeque<DeferredUiCallback>(8)
    private var consecutiveDecodeFailures: Int = 0
    @Volatile private var activityDestroyed: Boolean = false
    private lateinit var httpTransport: HttpTransport
    private lateinit var httpCoordinator: OwnerHttpCoordinator
    private val preloads = ConcurrentHashMap<PreloadKey, CompletableFuture<HttpReply>>()
    private val quietScratch = FloatArray(2)
    private val readyImageUrls = ArrayList<String>(32)

    private lateinit var rootLayout: FrameLayout
    private lateinit var canvasView: ExactCanvasView
    private lateinit var fieldHost: ExactFieldHost
    private lateinit var videoHost: ExactVideoHost
    private lateinit var dialogHost: ExactDialogHost
    private lateinit var measurer: TextMeasurer
    private lateinit var fonts: ExactFontRegistry
    private lateinit var images: ImageStore
    private val scene = SceneState()

    @Volatile private var sessionHandle: Long = 0L
    @Volatile private var appHandle: Long = 0L
    private var windowSessionId: Long = 0L
    private var isPrimaryWindow: Boolean = true
    private var isRootedWindow: Boolean = false
    @Volatile private var foldBridge: ExactFoldBridge? = null
    private val worldHost = ExactWorldHost()
    private val pendingWorldPosts = ArrayDeque<Pair<String, String>>(16)
    private var worldRetryScheduled: Boolean = false
    private var backCallback: OnBackInvokedCallback? = null
    private var backCallbackRegistered: Boolean = false
    private var bootStartMs: Long = 0L
    private var windowBgCleared: Boolean = false
    private var reportedFullyDrawn: Boolean = false
    private var insetTopDp: Float = 0f
    private var insetRightDp: Float = 0f
    private var insetBottomDp: Float = 0f
    private var insetLeftDp: Float = 0f
    private var lastViewportW: Float = 0f
    private var lastViewportH: Float = 0f
    private var lastInsetTop: Float = -1f
    private var lastInsetRight: Float = -1f
    private var lastInsetBottom: Float = -1f
    private var lastInsetLeft: Float = -1f
    private var darkMode = false


    private val flushImagesRunnable = Runnable {
        readyImageUrls.clear()
        images.drainReadyUrls(readyImageUrls)
        var anyDirty = false
        for (i in 0 until readyImageUrls.size) {
            val ids = scene.imageNodesByUrl[readyImageUrls[i]] ?: continue
            for (id in ids) {
                scene.nodes[id]?.let { n ->
                    n.cachedShader = null
                    n.cachedShaderBmp = null
                }
                scene.markEnclosingRowDirty(id)
                anyDirty = true
            }
        }
        if (anyDirty) {
            canvasView.invalidate()
            if (::dialogHost.isInitialized) dialogHost.invalidateCanvases()
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        bootStartMs = SystemClock.uptimeMillis()

        darkMode = isNightMode(resources.configuration)
        scene.tier2.seedConfig(
            resources.configuration.fontScale,
            resources.configuration.locales.toLanguageTags(),
        )
        applyEdgeToEdge(darkMode)

        val dm = resources.displayMetrics
        val density = dm.density
        fonts = ExactFontRegistry(assets)
        scene.tier2.attachFonts(fonts)
        measurer = TextMeasurer(density, fonts, scene.tier2.createShaper())

        // Read initial window bounds and system bar insets immediately so native boot,
        // LaunchSet HTTP preloads, and initial layout overlap with Android window creation.
        val initW: Float
        val initH: Float
        if (Build.VERSION.SDK_INT >= 30) {
            val metrics = windowManager.currentWindowMetrics
            val bounds = metrics.bounds
            val safe = metrics.windowInsets.getInsetsIgnoringVisibility(SAFE_AREA_INSET_TYPES)
            initW = bounds.width() / density
            initH = bounds.height() / density
            insetTopDp = safe.top / density
            insetRightDp = safe.right / density
            insetBottomDp = safe.bottom / density
            insetLeftDp = safe.left / density
        } else {
            initW = dm.widthPixels / density
            initH = dm.heightPixels / density
        }
        lastViewportW = initW
        lastViewportH = initH
        lastInsetTop = insetTopDp
        lastInsetRight = insetRightDp
        lastInsetBottom = insetBottomDp
        lastInsetLeft = insetLeftDp
        val bootTop = insetTopDp
        val bootRight = insetRightDp
        val bootBottom = insetBottomDp
        val bootLeft = insetLeftDp
        val bootDark = darkMode
        val appHost = application as? ExactAppHost
        val launchSpec = resolveLaunchIntent(intent, savedInstanceState, appHost)
        isPrimaryWindow = launchSpec.isPrimary
        isRootedWindow = launchSpec.isRooted
        val initialUrl = launchSpec.initialUrl
        val savedNav = savedInstanceState?.getByteArray("exact_nav")
        if (appHost != null) {
            windowSessionId = appHost.nextSessionId()
            appHost.registerActivity(windowSessionId, this)
        }
        val primaryArg = isPrimaryWindow
        val rootedArg = isRootedWindow
        val sidArg = windowSessionId
        val waker = object : AuthFenceWaker {
            override fun onAuthFenceWake() {
                owner.execute {
                    val h = sessionHandle
                    if (h != 0L && Native.syncAuthFence(h)) {
                        drainOwner()
                    }
                }
            }
        }

        httpTransport = if (appHost != null) {
            HttpTransport({ appHost.sharedHttpBackend() ?: HttpTransport.createBackend(this) }, ownsBackend = false)
        } else {
            HttpTransport({ HttpTransport.createBackend(this) }, ownsBackend = true)
        }
        httpCoordinator = OwnerHttpCoordinator(
            transport = httpTransport,
            logWarn = { msg -> android.util.Log.w("Exact", msg) },
            onComplete = { id, reply ->
                val h = sessionHandle
                val body = reply.body
                if (h == 0L || body == null) {
                    false
                } else {
                    Native.completeHttp(h, id, reply.status, HttpTransport.encodeHeadersFrame(reply.headers), body, nowMs())
                }
            },
            onFail = { id, kind, msg ->
                val h = sessionHandle
                if (h != 0L) {
                    Native.failHttp(h, id, kind, msg, nowMs())
                }
            },
        )

        // Fire route-independent, guard-safe launch requests from baked `assets/launch.exls`
        // BEFORE `Native.ensureLoaded()` runs `System.loadLibrary` (`LLP 1240.002` D3).
        // Decode & dispatch on a background worker so `onCreate()` never blocks UI display on
        // asset I/O or `HttpEngine` initialization.
        val exlsFuture = CompletableFuture<ExlsReader.Manifest?>()
        if (!executeKeptIo {
                val manifest = try {
                    assets.open("launch.exls").use { input ->
                        ExlsReader.decode(input.readBytes(), allowCleartextHttp = originRewrite != null)
                    }
                } catch (_: Throwable) {
                    null
                }
                if (manifest != null) {
                    for (r in manifest.preUrlRows) {
                        val key = preloadKey(r.method, r.url, r.headers, r.body)
                        preloads.computeIfAbsent(key) {
                            val future = CompletableFuture<HttpReply>()
                            httpTransport.execute(
                                id = 0L,
                                method = r.method,
                                url = rewriteOrigin(r.url),
                                headers = r.headers,
                                body = r.body,
                                maxBytes = API_BODY_CEILING_BYTES,
                                priority = HTTP_PRIORITY_NORMAL,
                            ) { reply -> future.complete(reply) }
                            future
                        }
                    }
                }
                exlsFuture.complete(manifest)
            }
        ) {
            exlsFuture.complete(null)
        }

        owner.post {
            if (owner.isClosed()) return@post
            Native.ensureLoaded()
            val plan = assets.open("app.plan").use { it.readBytes() }
            val exlsManifest = try { exlsFuture.get() } catch (_: Throwable) { null }
            if (owner.isClosed()) return@post
            if (exlsManifest == null || exlsManifest.hasRouteDependent) {
                val launchFrame = try {
                    Native.launchRequests(plan, initialUrl)
                } catch (_: UnsatisfiedLinkError) {
                    null
                }
                if (launchFrame != null) {
                    for (r in HttpTransport.decodeRequestsFrame(launchFrame)) {
                        val key = preloadKey(r.method, r.url, r.headers, r.body)
                        preloads.computeIfAbsent(key) {
                            val future = CompletableFuture<HttpReply>()
                            httpTransport.execute(
                                id = 0L,
                                method = r.method,
                                url = rewriteOrigin(r.url),
                                headers = r.headers,
                                body = r.body,
                                maxBytes = API_BODY_CEILING_BYTES,
                                priority = HTTP_PRIORITY_NORMAL,
                            ) { reply -> future.complete(reply) }
                            future
                        }
                    }
                }
            }
            val sharedApp = appHost?.sharedAppHandle(plan) ?: 0L
            appHandle = sharedApp
            val keptBytes = if (primaryArg && !rootedArg) readKeptFile() else null
            val h = if (sharedApp != 0L) {
                try {
                    Native.createInApp(
                        sharedApp,
                        sidArg,
                        primaryArg,
                        rootedArg,
                        initialUrl,
                        savedNav,
                        keptBytes,
                        initW,
                        initH,
                        16f,
                        bootTop,
                        bootRight,
                        bootBottom,
                        bootLeft,
                        measurer,
                        waker,
                    )
                } catch (_: UnsatisfiedLinkError) {
                    0L
                }
            } else {
                0L
            }.let { created ->
                if (created != 0L) created
                else if (keptBytes != null) {
                    try {
                        Native.createWithKept(plan, keptBytes, initW, initH, 16f, bootTop, bootRight, bootBottom, bootLeft, measurer)
                    } catch (_: UnsatisfiedLinkError) {
                        Native.create(plan, initW, initH, 16f, bootTop, bootRight, bootBottom, bootLeft, measurer)
                    }
                } else {
                    Native.create(plan, initW, initH, 16f, bootTop, bootRight, bootBottom, bootLeft, measurer)
                }
            }
            if (h != 0L) {
                if (owner.isClosed()) {
                    Native.destroy(h)
                    return@post
                }
                sized[0] = initW
                sized[1] = initH
                sized[2] = bootTop
                sized[3] = bootRight
                sized[4] = bootBottom
                sized[5] = bootLeft
                // Before the first revision is taken: a plan without cover is laid out in the safe area.
                syncViewportFit(h)
                if (bootDark) {
                    Native.setDark(h, true)
                }
                val initialWorld = worldHost.latestRecord()
                if (initialWorld != null) {
                    try {
                        Native.setSurfaceRecord(h, "world", initialWorld)
                    } catch (_: UnsatisfiedLinkError) {
                    }
                }
                val initialFold = foldBridge?.latestGeometry
                if (initialFold != null && initialFold.dualScreen) {
                    try {
                        Native.setFoldGeometry(
                            h,
                            true,
                            initialFold.horizontal,
                            initialFold.hingeXDp,
                            initialFold.hingeWDp,
                            initialFold.hingeYDp,
                            initialFold.hingeHDp,
                        )
                    } catch (_: UnsatisfiedLinkError) {
                    }
                }
                sessionHandle = h
                drainOwner()
            }
        }

        images = ImageStore(this, assets, httpTransport, ::rewriteOrigin) {
            canvasView.postOnAnimation(flushImagesRunnable)
        }
        val vectors = ExactVectorRenderer(assets).also { it.attach(scene) }

        rootLayout = FrameLayout(this)
        canvasView = ExactCanvasView(
            context = this,
            scene = scene,
            measurer = measurer,
            images = images, vectors = vectors,
            onPress = ::dispatchPressOnOwner,
            onScrollReport = { nodeId, offsetY -> dispatchScrollReportOnOwner(canvasView, nodeId, offsetY) },
            onGestureCommit = { rev, node, gen, wireKind, payload ->
                dispatchGestureCommitOnOwner(canvasView, rev, node, gen, wireKind, payload)
            },
            onLocalScroll = {
                syncNativeFields()
                syncSceneImages()
                if (::videoHost.isInitialized) videoHost.sync()
            },
        )
        canvasView.isDarkMode = darkMode
        fieldHost = createFieldHost(rootLayout, canvasView)
        worldHost.attach(
            this,
            rootLayout,
            canvasView,
            onRecord = { target, json ->
                owner.execute {
                    val h = sessionHandle
                    if (h != 0L) {
                        var changed = false
                        try {
                            changed = Native.setSurfaceRecord(h, target, json)
                        } catch (_: UnsatisfiedLinkError) {
                        }
                        if (changed || pendingWorldPosts.isNotEmpty()) {
                            drainOwner()
                        }
                    }
                }
            },
            onWake = {
                owner.execute {
                    if (sessionHandle != 0L && pendingWorldPosts.isNotEmpty()) {
                        drainOwner()
                    }
                }
            },
        )
        rootLayout.addView(
            canvasView,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT,
            ),
        )
        videoHost = ExactVideoHost(this, rootLayout, scene, canvasView, ::rewriteOrigin)
        scene.videoTailHook = { buf -> videoHost.applyTail(buf) }
        scene.videoClearHook = { hardReset -> if (hardReset) videoHost.resetAll() else videoHost.clear() }
        dialogHost = ExactDialogHost(
            activity = this,
            scene = scene,
            measurer = measurer,
            images = images, vectors = vectors,
            owner = owner,
            handleProvider = { sessionHandle },
            nowMsProvider = ::nowMs,
            onDrainOwner = { drainOwner() },
            onPress = ::dispatchPressOnOwner,
            onScrollReport = ::dispatchScrollReportOnOwner,
            onGestureCommit = ::dispatchGestureCommitOnOwner,
            onCreateSheetFieldHost = ::createFieldHost,
            onSheetLocalScroll = { syncSceneImages() },
        )
        scene.dialogTailHook = { buf -> dialogHost.applyTail(buf) }
        scene.dialogClearHook = { dialogHost.clear() }
        if (videoHost.enabled) {
            canvasView.videoAncestorCheck = { id -> videoHost.isVideoAncestor(id) }
            canvasView.videoPreLayerPunch = videoHost::punchVideoDescendants
        }
        setContentView(rootLayout)
        canvasView.requestFocus()

        if (Build.VERSION.SDK_INT >= 33) {
            backCallback = OnBackInvokedCallback {
                owner.execute {
                    val h = sessionHandle
                    if (h != 0L) {
                        Native.back(h, nowMs())
                        drainOwner()
                    }
                }
            }
        }
        foldBridge = ExactFoldBridge(this) { geom ->
            owner.execute {
                val h = sessionHandle
                if (h != 0L) {
                    try {
                        Native.setFoldGeometry(
                            h,
                            geom.dualScreen,
                            geom.horizontal,
                            geom.hingeXDp,
                            geom.hingeWDp,
                            geom.hingeYDp,
                            geom.hingeHDp,
                        )
                        drainOwner()
                    } catch (_: UnsatisfiedLinkError) {
                    }
                }
            }
        }.also { it.start() }

        rootLayout.setOnApplyWindowInsetsListener { v, insets ->
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                val safe = insets.getInsets(LIVE_INSET_TYPES)
                insetTopDp = safe.top / density
                insetRightDp = safe.right / density
                insetBottomDp = safe.bottom / density
                insetLeftDp = safe.left / density
            } else {
                // API 29: union system window insets (bars + IME) with display cutout safe insets.
                @Suppress("DEPRECATION")
                val sysT = insets.systemWindowInsetTop
                @Suppress("DEPRECATION")
                val sysR = insets.systemWindowInsetRight
                @Suppress("DEPRECATION")
                val sysB = insets.systemWindowInsetBottom
                @Suppress("DEPRECATION")
                val sysL = insets.systemWindowInsetLeft
                val cutout = insets.displayCutout
                insetTopDp = unionInsetPx(sysT, cutout?.safeInsetTop ?: 0) / density
                insetRightDp = unionInsetPx(sysR, cutout?.safeInsetRight ?: 0) / density
                insetBottomDp = unionInsetPx(sysB, cutout?.safeInsetBottom ?: 0) / density
                insetLeftDp = unionInsetPx(sysL, cutout?.safeInsetLeft ?: 0) / density
            }
            if (safeAreaPadded) padSafeArea()
            if (v.width > 0 && v.height > 0) {
                maybeResize(v.width / density, v.height / density)
            }
            insets
        }

        rootLayout.addOnLayoutChangeListener { v, _, _, _, _, _, _, _, _ ->
            if (v.width > 0 && v.height > 0) {
                maybeResize(v.width / density, v.height / density)
            }
        }
        applySystemBarAppearance(darkMode)
    }

    private fun createFieldHost(container: FrameLayout, targetCanvas: ExactCanvasView?): ExactFieldHost =
        ExactFieldHost(
            context = this,
            packageName = packageName,
            rootLayout = container,
            scene = scene,
            canvasView = targetCanvas,
            fonts = fonts,
            onDispatchText = { nodeId, rev, gen, value, secure, onSettled ->
                owner.post {
                    val h = sessionHandle
                    var accepted = false
                    var queued = false
                    var outcome = DrainOutcome.IDLE
                    var waitSeq = 0L
                    if (h != 0L) {
                        accepted = Native.text(h, rev, nodeId, gen, value, secure, nowMs())
                        outcome = drainOwner()
                        if (outcome == DrainOutcome.WITHHELD) {
                            waitSeq = Native.inFlightSeq(h) + 1L
                        }
                        queued = try {
                            Native.fieldEditQueued(h, rev, nodeId, gen)
                        } catch (_: UnsatisfiedLinkError) {
                            false
                        }
                    }
                    runOnUiThread {
                        if (activityDestroyed) return@runOnUiThread
                        if (outcome == DrainOutcome.WITHHELD && waitSeq > 0L) {
                            deferredUiCallbacks.addLast(
                                DeferredUiCallback(waitSeq) { onSettled(gen, accepted, queued) },
                            )
                        } else {
                            onSettled(gen, accepted, queued)
                        }
                    }
                }
            },
            onDispatchSubmit = { nodeId, rev, gen, flushText, secure, onSettled ->
                owner.post {
                    val h = sessionHandle
                    var accepted = false
                    var queued = false
                    var outcome = DrainOutcome.IDLE
                    var waitSeq = 0L
                    if (h != 0L) {
                        val flushOk = if (flushText != null) {
                            Native.text(h, rev, nodeId, gen, flushText, secure, nowMs())
                        } else {
                            true
                        }
                        if (flushOk) {
                            accepted = try {
                                Native.submit(h, rev, nodeId, gen, nowMs())
                            } catch (_: UnsatisfiedLinkError) {
                                false
                            }
                        }
                        outcome = drainOwner()
                        if (outcome == DrainOutcome.WITHHELD) {
                            waitSeq = Native.inFlightSeq(h) + 1L
                        }
                        queued = try {
                            Native.fieldEditQueued(h, rev, nodeId, gen)
                        } catch (_: UnsatisfiedLinkError) {
                            false
                        }
                    }
                    runOnUiThread {
                        if (activityDestroyed) return@runOnUiThread
                        if (outcome == DrainOutcome.WITHHELD && waitSeq > 0L) {
                            deferredUiCallbacks.addLast(
                                DeferredUiCallback(waitSeq) { onSettled(gen, accepted, queued) },
                            )
                        } else {
                            onSettled(gen, accepted, queued)
                        }
                    }
                }
            },
            onDispatchFocus = { nodeId, rev, gen, hasFocus ->
                val wireKind = if (hasFocus) NATIVE_EVENT_FOCUS else NATIVE_EVENT_BLUR
                owner.execute {
                    val h = sessionHandle
                    if (h != 0L) {
                        Native.nativeEvent(h, rev, nodeId, gen, wireKind, "", nowMs())
                        drainOwner()
                    }
                }
            },
        )

    private fun dispatchPressOnOwner(rev: Long, node: Int, gen: Int) {
        owner.execute {
            val h = sessionHandle
            if (h != 0L) {
                Native.press(h, rev, node, gen, nowMs())
                drainOwner()
            }
        }
    }

    private fun dispatchScrollReportOnOwner(targetCanvas: ExactCanvasView, nodeId: Int, offsetY: Float) {
        owner.post {
            val h = sessionHandle
            if (h == 0L) return@post
            Native.scroll(h, nodeId, offsetY, nowMs())
            val outcome = drainOwner()
            val hadDelta = outcome != DrainOutcome.IDLE
            val lo: Float
            val hi: Float
            if (!hadDelta && Native.quietInterval(h, nodeId, quietScratch)) {
                lo = quietScratch[0]
                hi = quietScratch[1]
            } else {
                lo = Float.POSITIVE_INFINITY
                hi = Float.NEGATIVE_INFINITY
            }
            runOnUiThread {
                if (!activityDestroyed) targetCanvas.onScrollReportComplete(nodeId, hadDelta, lo, hi)
            }
        }
    }

    private fun dispatchGestureCommitOnOwner(
        targetCanvas: ExactCanvasView,
        rev: Long,
        node: Int,
        gen: Int,
        wireKind: Int,
        payload: String,
    ) {
        owner.execute {
            val h = sessionHandle
            if (h != 0L) {
                val ok = Native.nativeEvent(h, rev, node, gen, wireKind, payload, nowMs())
                if (wireKind == 17 && !ok) runOnUiThread { targetCanvas.rejectReorderHold() }
                drainOwner()
            }
        }
    }

    override fun onStart() {
        super.onStart()
        worldHost.onStart()
        syncAuthFenceAsync()
    }

    override fun onStop() {
        worldHost.onStop()
        super.onStop()
    }

    override fun onPause() {
        deadlineWake.onPause()
        if (::videoHost.isInitialized) videoHost.onPause()
        worldHost.onPause()
        super.onPause()
    }

    override fun onResume() {
        super.onResume()
        if (::videoHost.isInitialized) videoHost.onResume()
        worldHost.onResume()
        deadlineWake.onResume()
        syncAuthFenceAsync()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        worldHost.onWindowFocusChanged(hasFocus)
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        if (::images.isInitialized) {
            images.onTrimMemory(level)
        }
        worldHost.onTrimMemory(level)
    }

    override fun dispatchKeyEvent(event: android.view.KeyEvent): Boolean {
        return worldHost.dispatchKeyEvent(event) || super.dispatchKeyEvent(event)
    }

    override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
        return worldHost.dispatchGenericMotionEvent(event) || super.dispatchGenericMotionEvent(event)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        val appHost = application as? ExactAppHost
        val url = resolveNewIntentUrl(intent, appHost) ?: return
        deliverReuseUrl(url)
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putBoolean("exact_primary", isPrimaryWindow)
        outState.putBoolean("exact_rooted", isRootedWindow)
        val h = sessionHandle
        if (h != 0L) {
            try {
                val bytes = owner.submitSync<ByteArray?> {
                    val cur = sessionHandle
                    if (cur == 0L) return@submitSync null
                    try {
                        Native.exportNav(cur)
                    } catch (_: UnsatisfiedLinkError) {
                        null
                    }
                }
                if (bytes != null && bytes.isNotEmpty()) {
                    outState.putByteArray("exact_nav", bytes)
                }
            } catch (_: Throwable) {
            }
        }
    }

    fun deliverReuseUrl(url: String) {
        owner.execute {
            val h = sessionHandle
            if (h != 0L) {
                try {
                    Native.open(h, url, nowMs())
                    drainOwner()
                } catch (_: UnsatisfiedLinkError) {
                }
            }
        }
    }

    private fun syncAuthFenceAsync() {
        owner.execute {
            val h = sessionHandle
            if (h != 0L) {
                try {
                    if (Native.syncAuthFence(h)) {
                        drainOwner()
                    }
                } catch (_: UnsatisfiedLinkError) {
                }
            }
        }
    }

    private fun syncBackCallback() {
        if (Build.VERSION.SDK_INT < 33) return
        val cb = backCallback ?: return
        val shouldIntercept = scene.predictiveBackEnabled()
        if (shouldIntercept && !backCallbackRegistered) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                cb,
            )
            backCallbackRegistered = true
        } else if (!shouldIntercept && backCallbackRegistered) {
            onBackInvokedDispatcher.unregisterOnBackInvokedCallback(cb)
            backCallbackRegistered = false
        }
    }

    private fun handleWindowIntents(intents: Array<String>) {
        var i = 0
        while (i + 3 < intents.size) {
            val kind = intents[i]
            val url = intents[i + 1]
            val target = intents[i + 2]
            val flag = intents[i + 3] == "1"
            i += 4
            if (kind == "open" && url.isNotEmpty()) {
                val sharedApp = appHandle
                val appHost = application as? ExactAppHost
                var reused = false
                if (flag && target.isNotEmpty() && sharedApp != 0L && appHost != null) {
                    val existingSid = try {
                        Native.appFindWindowByTarget(sharedApp, target)
                    } catch (_: UnsatisfiedLinkError) {
                        0L
                    }
                    val sibling = if (existingSid != 0L) appHost.findActivity(existingSid) else null
                    if (sibling != null) {
                        reused = true
                        runOnUiThread {
                            raiseTaskToFront(sibling.taskId)
                            sibling.deliverReuseUrl(url)
                        }
                    }
                }
                if (!reused) {
                    runOnUiThread { launchSecondaryWindow(url) }
                }
            } else if (kind == "close" && !isPrimaryWindow) {
                runOnUiThread { finishAndRemoveTask() }
            }
        }
    }

    private fun raiseTaskToFront(targetTaskId: Int) {
        val am = getSystemService(Context.ACTIVITY_SERVICE) as? ActivityManager ?: return
        for (task in am.appTasks) {
            if (task.taskInfo?.taskId == targetTaskId) {
                task.moveToFront()
                return
            }
        }
    }

    private fun launchSecondaryWindow(url: String) {
        val appHost = application as? ExactAppHost ?: return
        val token = appHost.mintInternalLaunchToken() ?: return
        val launch = Intent(this, ExactActivity::class.java).apply {
            putExtra(EXTRA_INTERNAL_TOKEN, token)
            putExtra(EXTRA_EXACT_URL, url)
            putExtra(EXTRA_EXACT_ROOTED, true)
            var flags = Intent.FLAG_ACTIVITY_NEW_DOCUMENT or Intent.FLAG_ACTIVITY_MULTIPLE_TASK
            if (isInMultiWindowMode || resources.configuration.smallestScreenWidthDp >= 600) {
                flags = flags or Intent.FLAG_ACTIVITY_LAUNCH_ADJACENT
            }
            addFlags(flags)
        }
        startActivity(launch)
    }

    private fun isNightMode(config: Configuration): Boolean =
        (config.uiMode and Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES

    @Suppress("DEPRECATION")
    private fun applyEdgeToEdge(dark: Boolean) {
        if (Build.VERSION.SDK_INT >= 30) {
            window.setDecorFitsSystemWindows(false)
        }
        if (Build.VERSION.SDK_INT < 35) {
            window.statusBarColor = Color.TRANSPARENT
            window.navigationBarColor = Color.TRANSPARENT
        }
        if (Build.VERSION.SDK_INT >= 29) {
            window.isNavigationBarContrastEnforced = false
        }
        window.decorView.setBackgroundColor(if (dark) 0xFF0F172A.toInt() else 0xFFF8FAFC.toInt())
    }

    @Suppress("DEPRECATION")
    private fun applySystemBarAppearance(dark: Boolean) {
        if (Build.VERSION.SDK_INT >= 30) {
            val mask = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or
                WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
            window.insetsController?.setSystemBarsAppearance(if (dark) 0 else mask, mask)
        } else {
            val decor = window.decorView
            decor.systemUiVisibility = computeLegacySystemBarVisibility(decor.systemUiVisibility, dark)
        }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        val nextDark = isNightMode(newConfig)
        if (nextDark != darkMode) {
            darkMode = nextDark
            canvasView.isDarkMode = nextDark
            if (::dialogHost.isInitialized) dialogHost.onDarkModeChanged(nextDark)
            applySystemBarAppearance(nextDark)
            if (safeAreaPadded) padSafeArea()
            owner.execute {
                val h = sessionHandle
                if (h != 0L && Native.setDark(h, nextDark)) {
                    drainOwner()
                }
            }
        }
        scene.tier2.onConfigChanged(
            newConfig.fontScale,
            newConfig.locales.toLanguageTags(),
            owner,
            { sessionHandle },
        ) { _ ->
            drainOwner()
        }
    }

    @Deprecated("Back fallback for API < 33")
    @Suppress("DEPRECATION")
    override fun onBackPressed() {
        // Pre-API 33 devices rely on onBackPressed(); only intercept when the active stack can
        // actually pop or dismiss a modal, otherwise delegate to super so users exit cleanly.
        if (!shouldInterceptBack(scene.predictiveBackEnabled())) {
            super.onBackPressed()
            return
        }
        owner.execute {
            val h = sessionHandle
            if (h != 0L) {
                Native.back(h, nowMs())
                drainOwner()
            }
        }
    }

    // A plan without `viewport-fit="cover"` is laid out inside the system bars, as on iOS:
    // the session sees the safe size and no insets (set on the owner thread, which reads it),
    // and the root's padding places the canvas and native fields in the same rectangle.
    // A revision can change the plan's `viewport-fit`, so it is read again after each delta.
    // Owner thread only: whether the session is in the safe area, and the window it was given
    // (width, height, then the top, right, bottom and left insets, in dp).
    private var inSafeArea = false
    private val sized = FloatArray(6)
    private var safeAreaPadded = false

    private fun resizeSession(h: Long) {
        val z = sized
        if (inSafeArea) {
            Native.resize(h, z[0] - z[5] - z[3], z[1] - z[2] - z[4], 16f, 0f, 0f, 0f, 0f, nowMs())
        } else {
            Native.resize(h, z[0], z[1], 16f, z[2], z[3], z[4], z[5], nowMs())
        }
    }

    // Whether the plan moved between cover and the safe area; if so the session is resized
    // and the root padded or unpadded to match, and the caller drains the new revision.
    private fun syncViewportFit(h: Long): Boolean {
        val safe = !Native.viewportCover(h)
        if (safe == inSafeArea) return false
        inSafeArea = safe
        resizeSession(h)
        runOnUiThread { if (safe) padSafeArea() else unpadSafeArea() }
        return true
    }

    private fun padSafeArea() {
        val d = resources.displayMetrics.density
        safeAreaPadded = true
        rootLayout.setBackgroundColor(if (darkMode) Color.BLACK else Color.WHITE)
        rootLayout.setPadding(
            (insetLeftDp * d).roundToInt(),
            (insetTopDp * d).roundToInt(),
            (insetRightDp * d).roundToInt(),
            (insetBottomDp * d).roundToInt(),
        )
    }

    private fun unpadSafeArea() {
        safeAreaPadded = false
        rootLayout.background = null
        rootLayout.setPadding(0, 0, 0, 0)
    }

    private fun maybeResize(widthDp: Float, heightDp: Float) {
        val top = insetTopDp
        val right = insetRightDp
        val bottom = insetBottomDp
        val left = insetLeftDp
        if (widthDp != lastViewportW ||
            heightDp != lastViewportH ||
            top != lastInsetTop ||
            right != lastInsetRight ||
            bottom != lastInsetBottom ||
            left != lastInsetLeft
        ) {
            lastViewportW = widthDp
            lastViewportH = heightDp
            lastInsetTop = top
            lastInsetRight = right
            lastInsetBottom = bottom
            lastInsetLeft = left
            owner.execute {
                sized[0] = widthDp
                sized[1] = heightDp
                sized[2] = top
                sized[3] = right
                sized[4] = bottom
                sized[5] = left
                val h = sessionHandle
                if (h != 0L) {
                    resizeSession(h)
                    drainOwner()
                }
            }
        }
    }

    private fun flushDeferredUiCallbacksThrough(seq: Long) {
        while (deferredUiCallbacks.isNotEmpty() && deferredUiCallbacks.first().targetSeq <= seq) {
            deferredUiCallbacks.removeFirst().action()
        }
    }

    private fun drainOwner(settledFlightSeq: Long = 0L): DrainOutcome {
        val h = sessionHandle
        if (h == 0L) return DrainOutcome.IDLE
        val delta = Native.takeDelta(h)
        val flightSeq = if (delta != null) Native.inFlightSeq(h) else 0L
        val err = Native.lastError(h)
        if (err.isNotEmpty()) {
            android.util.Log.w("Exact", "session error: $err")
        }
        val aborted = try {
            Native.takeAbortedHttp(h)
        } catch (_: UnsatisfiedLinkError) {
            null
        }
        if (aborted != null) {
            val abuf = ByteBuffer.wrap(aborted).order(ByteOrder.LITTLE_ENDIAN)
            if (abuf.remaining() >= 4) {
                val n = abuf.int
                repeat(n.coerceAtMost(abuf.remaining() / 8)) {
                    httpCoordinator.abortOnOwner(abuf.long)
                }
            }
        }
        val reqs = Native.takeHttpRequests(h)
        if (reqs != null) {
            httpCoordinator.tracker.noteInitialHttp()
            for (r in HttpTransport.decodeRequestsFrame(reqs)) dispatchHttp(r.id, r.method, r.url, r.headers, r.body)
        }
        val intents = try {
            Native.takeWindowIntents(h)
        } catch (_: UnsatisfiedLinkError) {
            null
        }
        if (isPrimaryWindow && !isRootedWindow) {
            val kept = try {
                Native.takeKept(h)
            } catch (_: UnsatisfiedLinkError) {
                null
            }
            if (kept != null && kept.isNotEmpty()) {
                writeKeptFileAsync(kept)
            }
        }
        if (intents != null) {
            handleWindowIntents(intents)
        }
        var worldBackpressured = false
        while (pendingWorldPosts.isNotEmpty()) {
            val (target, body) = pendingWorldPosts.first()
            when (worldHost.postMessage(target, body)) {
                ExactWorldHost.POST_ACCEPTED -> pendingWorldPosts.removeFirst()
                ExactWorldHost.POST_FULL -> {
                    worldBackpressured = true
                    break
                }
                ExactWorldHost.POST_OVERSIZED -> {
                    android.util.Log.w("Exact", "world postMessage refused (oversized): target=$target bytes=${body.length}")
                    pendingWorldPosts.removeFirst()
                }
                else -> {
                    android.util.Log.e("Exact", "world postMessage refused (world closed): target=$target")
                    pendingWorldPosts.clear()
                    worldBackpressured = true
                    break
                }
            }
        }
        while (!worldBackpressured) {
            val msg = try {
                Native.takeSurfaceMessage(h)
            } catch (_: UnsatisfiedLinkError) {
                null
            } ?: break
            if (msg.size >= 2) {
                when (worldHost.postMessage(msg[0], msg[1])) {
                    ExactWorldHost.POST_ACCEPTED -> {}
                    ExactWorldHost.POST_FULL -> {
                        if (pendingWorldPosts.size < 16) {
                            pendingWorldPosts.addLast(msg[0] to msg[1])
                        } else {
                            android.util.Log.w("Exact", "world postMessage retry slot full: target=${msg[0]}")
                        }
                        worldBackpressured = true
                    }
                    ExactWorldHost.POST_OVERSIZED -> {
                        android.util.Log.w("Exact", "world postMessage refused (oversized): target=${msg[0]} bytes=${msg[1].length}")
                    }
                    else -> {
                        android.util.Log.e("Exact", "world postMessage refused (world closed): target=${msg[0]}")
                        worldBackpressured = true
                    }
                }
            }
        }
        if (pendingWorldPosts.isNotEmpty() && !worldRetryScheduled) {
            worldRetryScheduled = true
            runOnUiThread {
                if (activityDestroyed || !::canvasView.isInitialized) {
                    owner.execute { worldRetryScheduled = false }
                } else {
                    canvasView.postOnAnimation {
                        owner.execute {
                            worldRetryScheduled = false
                            if (sessionHandle != 0L && pendingWorldPosts.isNotEmpty()) drainOwner()
                        }
                    }
                }
            }
        }
        if (delta != null && syncViewportFit(h)) owner.scheduleDrain { drainOwner() }
        deadlineWake.syncOnOwner(h)
        val settled = httpCoordinator.tracker.isSettled(hasNewRequests = reqs != null)
        if (delta != null) {
            val headerBuf = ByteBuffer.wrap(delta).order(ByteOrder.LITTLE_ENDIAN)
            val rev = if (delta.size >= 13) headerBuf.long else 0L
            val gen = if (delta.size >= 13) headerBuf.int else 0
            val whole = if (delta.size >= 13) headerBuf.get().toInt() != 0 else true
            runOnUiThread {
                if (activityDestroyed) return@runOnUiThread
                val applied = try {
                    scene.applyDelta(delta)
                    true
                } catch (e: Throwable) {
                    android.util.Log.e("Exact", "scene applyDelta failed seq=$flightSeq rev=$rev gen=$gen whole=$whole", e)
                    scene.resetOnDecodeFailure()
                    if (whole || consecutiveDecodeFailures >= 1) {
                        throw e
                    }
                    consecutiveDecodeFailures++
                    false
                }
                if (applied) {
                    consecutiveDecodeFailures = 0
                    syncSceneImages()
                    if (scene.entriesChanged) {
                        scene.entriesChanged = false
                        syncBackCallback()
                    }
                    if (scene.editableChanged || scene.editableIds.isNotEmpty()) {
                        syncNativeFields()
                    }
                    if (::videoHost.isInitialized) {
                        videoHost.sync()
                    }
                    if (::dialogHost.isInitialized) {
                        dialogHost.sync(darkMode)
                    }
                    if (!windowBgCleared && scene.roots.isNotEmpty()) {
                        windowBgCleared = true
                        window.setBackgroundDrawable(null)
                    }
                    canvasView.onSceneUpdated()
                    flushDeferredUiCallbacksThrough(flightSeq)
                    if (!reportedFullyDrawn && settled && scene.roots.isNotEmpty()) {
                        reportedFullyDrawn = true
                        canvasView.postOnAnimation {
                            if (activityDestroyed) return@postOnAnimation
                            try {
                                reportFullyDrawn()
                            } catch (_: Throwable) {
                            }
                        }
                    }
                    owner.post {
                        val cur = sessionHandle
                        if (cur != 0L) {
                            val ok = Native.acknowledgeDelta(cur, flightSeq, rev, gen)
                            check(ok) { "failed to acknowledge live flight $flightSeq rev=$rev gen=$gen" }
                            drainOwner(settledFlightSeq = flightSeq)
                        }
                    }
                } else {
                    owner.post {
                        val cur = sessionHandle
                        if (cur != 0L) {
                            val ok = Native.refuseDelta(cur, flightSeq, rev, gen)
                            check(ok) { "failed to refuse live flight $flightSeq rev=$rev gen=$gen" }
                            drainOwner(settledFlightSeq = flightSeq)
                        }
                    }
                }
            }
            return DrainOutcome.DELTA
        }
        val withheld = Native.hasPendingRevision(h)
        if (!withheld && settledFlightSeq > 0L) {
            val releaseSeq = settledFlightSeq + 1L
            runOnUiThread {
                if (!activityDestroyed) {
                    flushDeferredUiCallbacksThrough(releaseSeq)
                }
            }
        }
        if (!withheld && settled && !reportedFullyDrawn) {
            // Kept commit-0 hydrated scene may match the live refresh identically (no scene delta
            // on refresh); still reportFullyDrawn() once initial HTTP finishes (`LLP 1240.002` D4).
            runOnUiThread {
                if (!activityDestroyed && !reportedFullyDrawn && scene.roots.isNotEmpty()) {
                    reportedFullyDrawn = true
                    canvasView.postOnAnimation {
                        if (activityDestroyed) return@postOnAnimation
                        try {
                            reportFullyDrawn()
                        } catch (_: Throwable) {
                        }
                    }
                }
            }
        }
        return if (withheld) DrainOutcome.WITHHELD else DrainOutcome.IDLE
    }

    // A build given `--origin FROM=TO` carries the asset; other builds read nothing.
    private val originRewrite: Pair<String, String>? by lazy {
        try {
            val lines = assets.open("exact-origin.txt").use { it.readBytes() }.toString(Charsets.UTF_8).lines()
            if (lines.size >= 2 && lines[0].isNotEmpty()) lines[0] to lines[1] else null
        } catch (_: java.io.IOException) {
            null
        }
    }

    private fun rewriteOrigin(url: String): String {
        val rewrite = originRewrite ?: return url
        return if (url.startsWith(rewrite.first)) rewrite.second + url.substring(rewrite.first.length) else url
    }

    private fun syncSceneImages() {
        val density = resources.displayMetrics.density
        val vpW = if (lastViewportW > 0f) lastViewportW else resources.displayMetrics.widthPixels / density
        val vpH = if (lastViewportH > 0f) lastViewportH else resources.displayMetrics.heightPixels / density
        val openCheck: (Int) -> Boolean = if (::dialogHost.isInitialized) dialogHost::isDialogOpen else { _ -> false }
        syncSceneImageDemands(scene, images, density, vpW, vpH, openCheck)
    }

    private fun preloadKey(
        method: String,
        url: String,
        headers: List<Pair<String, String>>,
        body: ByteArray,
    ): PreloadKey = PreloadKey(
        method = method.uppercase(),
        url = url,
        headers = headers.mapNotNull { (k, v) ->
            val lower = k.lowercase()
            if (lower == "if-none-match" || lower == "if-modified-since") null else "$lower:${v.trim()}"
        }.sorted(),
        bodyDigest = if (body.isEmpty()) {
            ""
        } else {
            java.security.MessageDigest.getInstance("SHA-256")
                .digest(body)
                .joinToString("") { "%02x".format(it) }
        },
    )

    private fun dispatchHttp(
        id: Long,
        method: String,
        url: String,
        headers: List<Pair<String, String>>,
        body: ByteArray,
    ) {
        val key = preloadKey(method, url, headers, body)
        val preloaded = preloads.remove(key)
        if (preloaded != null) {
            httpCoordinator.dispatchPreloaded(
                id = id,
                future = preloaded,
                scheduleOwner = { task ->
                    owner.execute {
                        if (sessionHandle == 0L) {
                            httpCoordinator.tracker.clear()
                        } else {
                            task()
                        }
                    }
                },
                onAfterReply = { drainOwner() },
            )
            return
        }
        val priority = if (method.equals("GET", true) || method.equals("HEAD", true)) {
            HTTP_PRIORITY_NORMAL
        } else {
            HTTP_PRIORITY_HIGH
        }
        httpCoordinator.dispatch(
            id = id,
            method = method,
            url = rewriteOrigin(url),
            headers = headers,
            body = body,
            maxBytes = API_BODY_CEILING_BYTES,
            priority = priority,
            scheduleOwner = { task ->
                owner.execute {
                    if (sessionHandle == 0L) {
                        httpCoordinator.tracker.clear()
                    } else {
                        task()
                    }
                }
            },
            onAfterReply = { drainOwner() },
        )
    }

    /**
     * Synchronize only live editable nodes (`O(#editable * depth)`) via `ExactFieldHost`
     * (`LLP 1246.000` D4).
     */
    private fun syncNativeFields() {
        if (::fieldHost.isInitialized) {
            fieldHost.sync(darkMode)
        }
    }

    private val keptWriteSeq = AtomicInteger(0)
    private val keptIoLock = Any()
    private val keptIo = Executors.newSingleThreadExecutor { r ->
        Thread(r, "exact-kept-io").apply { isDaemon = true }
    }

    private fun executeKeptIo(block: () -> Unit): Boolean {
        synchronized(keptIoLock) {
            if (activityDestroyed || keptIo.isShutdown) return false
            return try {
                keptIo.execute(block)
                true
            } catch (_: java.util.concurrent.RejectedExecutionException) {
                false
            }
        }
    }

    private fun readKeptFile(): ByteArray? {
        val file = java.io.File(cacheDir, "exact-kept.bin")
        if (!file.isFile || file.length() <= 0L || file.length() > 512L * 1024L) return null
        return try { file.readBytes() } catch (_: Throwable) { null }
    }

    private fun writeKeptFileAsync(bytes: ByteArray) {
        val seq = keptWriteSeq.incrementAndGet()
        val pid = android.os.Process.myPid()
        val sid = windowSessionId
        val target = java.io.File(cacheDir, "exact-kept.bin")
        executeKeptIo {
            val tmp = java.io.File(cacheDir, "exact-kept.$pid.$sid.$seq.tmp")
            try {
                tmp.writeBytes(bytes)
                if (!tmp.renameTo(target) && (!target.delete() || !tmp.renameTo(target))) tmp.delete()
            } catch (_: Throwable) { tmp.delete() }
        }
    }

    private fun nowMs(): Long = (SystemClock.uptimeMillis() - bootStartMs).coerceAtLeast(0L)

    override fun onDestroy() {
        deadlineWake.onDestroy()
        if (::dialogHost.isInitialized) dialogHost.onDestroy()
        if (::videoHost.isInitialized) videoHost.onDestroy()
        worldHost.onDestroy()
        foldBridge?.stop()
        foldBridge = null
        if (Build.VERSION.SDK_INT >= 33 && backCallbackRegistered) {
            backCallback?.let { onBackInvokedDispatcher.unregisterOnBackInvokedCallback(it) }
            backCallbackRegistered = false
        }
        if (windowSessionId != 0L) {
            (application as? ExactAppHost)?.unregisterActivity(windowSessionId)
        }
        activityDestroyed = true
        canvasView.destroyGestures()
        owner.close {
            if (::httpCoordinator.isInitialized) httpCoordinator.tracker.clear()
            val h = sessionHandle
            sessionHandle = 0L
            if (h != 0L) Native.destroy(h)
        }
        synchronized(keptIoLock) {
            keptIo.shutdown()
        }
        if (::httpTransport.isInitialized) httpTransport.shutdown()
        if (::images.isInitialized) images.shutdown()
        super.onDestroy()
    }

    internal data class LaunchSpec(
        val isPrimary: Boolean,
        val isRooted: Boolean,
        val initialUrl: String,
    )

    internal companion object {
        const val EXTRA_EXACT_URL = "exact_url"
        const val EXTRA_EXACT_ROOTED = "exact_rooted"
        const val EXTRA_INTERNAL_TOKEN = "exact_launch_token"
        const val NATIVE_EVENT_FOCUS = 4
        const val NATIVE_EVENT_BLUR = 5
        val SAFE_AREA_INSET_TYPES: Int
            get() = WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout()
        val LIVE_INSET_TYPES: Int
            get() = SAFE_AREA_INSET_TYPES or WindowInsets.Type.ime()

        fun unionInsetPx(systemPx: Int, cutoutPx: Int): Int = maxOf(systemPx, cutoutPx)

        /**
         * Validate launch Intent extras on an exported Activity (`LLP 1241`).
         *
         * Internal multi-window extras (`exact_url`, `exact_rooted`) are honored ONLY when the
         * Intent carries a single-use random token minted by this process's [ExactAppHost].
         * External callers cannot spoof rooted mode or arbitrary internal extras; they may only
         * supply a sanctioned `ACTION_VIEW` deep-link URI whose path/query is normalized for the
         * app's route table.
         */
        fun resolveLaunchIntent(
            intent: Intent?,
            savedInstanceState: Bundle?,
            appHost: ExactAppHost?,
        ): LaunchSpec {
            val savedPrimary = savedInstanceState != null && savedInstanceState.containsKey("exact_primary")
            val savedRooted = savedInstanceState != null && savedInstanceState.containsKey("exact_rooted")
            val trustedInternal = intent != null &&
                appHost?.consumeInternalLaunchToken(intent.getStringExtra(EXTRA_INTERNAL_TOKEN)) == true
            val rooted = when {
                savedRooted -> savedInstanceState.getBoolean("exact_rooted")
                trustedInternal -> intent.getBooleanExtra(EXTRA_EXACT_ROOTED, false)
                else -> false
            }
            val primary = when {
                savedPrimary -> savedInstanceState.getBoolean("exact_primary")
                else -> !rooted
            }
            val url = when {
                trustedInternal -> sanitizeInternalUrl(intent.getStringExtra(EXTRA_EXACT_URL)) ?: "/"
                else -> extractActionViewRouteUrl(intent) ?: "/"
            }
            return LaunchSpec(isPrimary = primary, isRooted = rooted, initialUrl = url)
        }

        /**
         * Validate `onNewIntent` delivery: accept `exact_url` only with a valid internal launch
         * token, or fall back to an external `ACTION_VIEW` deep-link URI.
         */
        fun resolveNewIntentUrl(intent: Intent?, appHost: ExactAppHost?): String? {
            if (intent == null) return null
            if (appHost?.consumeInternalLaunchToken(intent.getStringExtra(EXTRA_INTERNAL_TOKEN)) == true) {
                return sanitizeInternalUrl(intent.getStringExtra(EXTRA_EXACT_URL))
            }
            return extractActionViewRouteUrl(intent)
        }

        private fun sanitizeInternalUrl(raw: String?): String? {
            if (raw.isNullOrEmpty()) return null
            return if (raw.startsWith('/')) raw else null
        }

        private fun extractActionViewRouteUrl(intent: Intent?): String? {
            if (intent == null || intent.action != Intent.ACTION_VIEW) return null
            val uri = intent.data ?: return null
            val scheme = uri.scheme?.lowercase() ?: return null
            if (scheme != "https" && scheme != "http") return null
            val path = uri.encodedPath?.takeIf { it.startsWith('/') } ?: "/"
            val query = uri.encodedQuery
            return if (query.isNullOrEmpty()) path else "$path?$query"
        }

        fun shouldInterceptBack(predictiveBackEnabled: Boolean): Boolean = predictiveBackEnabled

        fun shouldDispatchFieldEdit(
            composing: Boolean,
            value: String,
            lastDispatched: String?,
        ): Boolean = !composing && value != lastDispatched

        fun shouldSyncFieldText(
            hasFocus: Boolean,
            composing: Boolean,
            currentText: String,
            nodeText: String,
        ): Boolean = !hasFocus && !composing && currentText != nodeText

        @Suppress("DEPRECATION")
        fun computeLegacySystemBarVisibility(currentFlags: Int, dark: Boolean): Int {
            val lightMask = View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR or View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR
            return if (dark) currentFlags and lightMask.inv() else currentFlags or lightMask
        }
    }
}

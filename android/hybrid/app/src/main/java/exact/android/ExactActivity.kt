package exact.android

import android.app.Activity
import android.app.ActivityManager
import android.content.Context
import android.content.Intent
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.text.Editable
import android.text.TextWatcher
import android.text.method.KeyListener
import android.util.TypedValue
import android.view.Gravity
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.inputmethod.BaseInputConnection
import android.widget.EditText
import android.widget.FrameLayout
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import exact.android.images.ImageDemandSpec
import exact.android.images.ImageStore
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.CodingErrorAction
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger
import kotlin.math.ceil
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
        val bodyHash: Int,
    )

    private val owner = Executors.newSingleThreadExecutor { r ->
        Thread(r, "ExactOwner").apply { priority = Thread.NORM_PRIORITY + 1 }
    }
    private lateinit var httpTransport: HttpTransport
    private val preloads = ConcurrentHashMap<PreloadKey, CompletableFuture<HttpReply>>()
    private val pendingHttp = AtomicInteger(0)
    private val quietScratch = FloatArray(2)
    private val readyImageUrls = ArrayList<String>(32)

    private lateinit var rootLayout: FrameLayout
    private lateinit var canvasView: ExactCanvasView
    private lateinit var measurer: TextMeasurer
    private lateinit var images: ImageStore
    private val scene = SceneState()
    private val fieldBindings = HashMap<Int, FieldBinding>(4)

    @Volatile private var sessionHandle: Long = 0L
    @Volatile private var appHandle: Long = 0L
    private var windowSessionId: Long = 0L
    private var isPrimaryWindow: Boolean = true
    private var isRootedWindow: Boolean = false
    private var foldBridge: ExactFoldBridge? = null
    private val worldHost = ExactWorldHost()
    private val pendingWorldPosts = ArrayDeque<Pair<String, String>>(16)
    private var worldRetryScheduled: Boolean = false
    private var backCallback: OnBackInvokedCallback? = null
    private var backCallbackRegistered: Boolean = false
    private var bootStartMs: Long = 0L
    private var windowBgCleared: Boolean = false
    private var reportedFullyDrawn: Boolean = false
    private var sawInitialHttp: Boolean = false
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
    private var suppressFieldWatch = false
    private var darkMode = false

    private class FieldBinding(val view: EditText, val defaultKeyListener: KeyListener?) {
        var leftPx: Int = Int.MIN_VALUE
        var topPx: Int = Int.MIN_VALUE
        var widthPx: Int = -1
        var heightPx: Int = -1
        var bgColor: Int = 0
        var radiusPx: Float = -1f
        var borderPx: Int = -1
        var borderColor: Int = 0
        var fontSize: Float = -1f
        var textColor: Int = 0
        var hint: String = ""
        var contentDesc: String = ""
        var testId: String = ""
        var readOnly: Boolean = false
        var disabled: Boolean = false
        var lastDispatchedText: String? = null
    }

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
        measurer = TextMeasurer(density)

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

        // Fire route-independent, guard-safe launch requests from baked `assets/launch.exls`
        // BEFORE `Native.ensureLoaded()` runs `System.loadLibrary` (`LLP 1240.002` D3).
        // Decode & dispatch on a background worker so `onCreate()` never blocks UI display on
        // asset I/O or `HttpEngine` initialization.
        val exlsFuture = CompletableFuture<ExlsReader.Manifest?>()
        keptIo.execute {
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

        owner.execute {
            Native.ensureLoaded()
            val plan = assets.open("app.plan").use { it.readBytes() }
            val exlsManifest = try { exlsFuture.get() } catch (_: Throwable) { null }
            if (exlsManifest == null || exlsManifest.hasRouteDependent) {
                val launchFrame = try {
                    Native.launchRequests(plan, initialUrl)
                } catch (_: UnsatisfiedLinkError) {
                    null
                }
                if (launchFrame != null) {
                    for (r in decodeHttpRequests(launchFrame)) {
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
                sessionHandle = h
                drainOwner()
            }
        }

        images = ImageStore(this, assets, httpTransport, ::rewriteOrigin) {
            canvasView.postOnAnimation(flushImagesRunnable)
        }

        rootLayout = FrameLayout(this)
        canvasView = ExactCanvasView(
            context = this,
            scene = scene,
            measurer = measurer,
            images = images,
            onPress = { rev, node, gen ->
                owner.execute {
                    val h = sessionHandle
                    if (h != 0L) {
                        Native.press(h, rev, node, gen, nowMs())
                        drainOwner()
                    }
                }
            },
            onScrollReport = { nodeId, offsetY ->
                owner.execute {
                    val h = sessionHandle
                    if (h == 0L) return@execute
                    Native.scroll(h, nodeId, offsetY, nowMs())
                    val hadDelta = drainOwner()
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
                        canvasView.onScrollReportComplete(nodeId, hadDelta, lo, hi)
                    }
                }
            },
            onGestureCommit = { rev, node, gen, wireKind, payload ->
                owner.execute {
                    val h = sessionHandle
                    if (h != 0L) {
                        val ok = Native.nativeEvent(h, rev, node, gen, wireKind, payload, nowMs())
                        if (wireKind == 17 && !ok) {
                            runOnUiThread { canvasView.rejectReorderHold() }
                        }
                        drainOwner()
                    }
                }
            },
            onLocalScroll = {
                syncNativeFields()
                syncSceneImages()
            },
        )
        canvasView.isDarkMode = darkMode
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
        foldBridge = ExactFoldBridge(this) { dual, hx, hw ->
            owner.execute {
                val h = sessionHandle
                if (h != 0L) {
                    try {
                        Native.setFoldGeometry(h, dual, hx, hw)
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
        worldHost.onPause()
        super.onPause()
    }

    override fun onResume() {
        super.onResume()
        worldHost.onResume()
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
                val bytes = owner.submit<ByteArray?> {
                    try {
                        Native.exportNav(h)
                    } catch (_: UnsatisfiedLinkError) {
                        null
                    }
                }.get()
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

    private fun applySystemBarAppearance(dark: Boolean) {
        if (Build.VERSION.SDK_INT >= 30) {
            val mask = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or
                WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
            window.insetsController?.setSystemBarsAppearance(if (dark) 0 else mask, mask)
        }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        val nextDark = isNightMode(newConfig)
        if (nextDark != darkMode) {
            darkMode = nextDark
            canvasView.isDarkMode = nextDark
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

    private fun drainOwner(): Boolean {
        val h = sessionHandle
        if (h == 0L) return false
        val delta = Native.takeDelta(h)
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
                    httpTransport.cancel(abuf.long)
                }
            }
        }
        val reqs = Native.takeHttpRequests(h)
        if (reqs != null) {
            sawInitialHttp = true
            for (r in decodeHttpRequests(reqs)) dispatchHttp(r.id, r.method, r.url, r.headers, r.body)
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
                canvasView.postOnAnimation {
                    owner.execute {
                        worldRetryScheduled = false
                        if (sessionHandle != 0L && pendingWorldPosts.isNotEmpty()) {
                            drainOwner()
                        }
                    }
                }
            }
        }
        if (delta != null && syncViewportFit(h)) owner.execute { drainOwner() }
        val settled = pendingHttp.get() == 0 && (!sawInitialHttp || reqs == null)
        if (delta != null) {
            runOnUiThread {
                scene.applyDelta(delta)
                syncSceneImages()
                if (scene.entriesChanged) {
                    scene.entriesChanged = false
                    syncBackCallback()
                }
                if (scene.editableChanged) {
                    syncNativeFields()
                }
                if (!windowBgCleared && scene.roots.isNotEmpty()) {
                    windowBgCleared = true
                    window.setBackgroundDrawable(null)
                }
                canvasView.onSceneUpdated()
                if (!reportedFullyDrawn && settled && scene.roots.isNotEmpty()) {
                    reportedFullyDrawn = true
                    canvasView.postOnAnimation {
                        try {
                            reportFullyDrawn()
                        } catch (_: Throwable) {
                        }
                    }
                }
            }
            return true
        } else if (settled && !reportedFullyDrawn) {
            // Kept commit-0 hydrated scene may match the live refresh identically (no scene delta
            // on refresh); still reportFullyDrawn() once initial HTTP finishes (`LLP 1240.002` D4).
            runOnUiThread {
                if (!reportedFullyDrawn && scene.roots.isNotEmpty()) {
                    reportedFullyDrawn = true
                    canvasView.postOnAnimation {
                        try {
                            reportFullyDrawn()
                        } catch (_: Throwable) {
                        }
                    }
                }
            }
        }
        return false
    }

    private class DecodedHttpRequest(
        val id: Long,
        val method: String,
        val url: String,
        val headers: List<Pair<String, String>>,
        val body: ByteArray,
    )

    // The frame `encode_http_requests` writes, read whole before any request is sent: a
    // length past what remains or a byte past the last request refuses the frame (P13).
    private fun decodeHttpRequests(frame: ByteArray): List<DecodedHttpRequest> {
        val buf = ByteBuffer.wrap(frame).order(ByteOrder.LITTLE_ENDIAN)
        fun length(): Int {
            check(buf.remaining() >= 4) { "http frame truncated at ${buf.position()}" }
            val n = buf.int
            check(n >= 0 && n <= buf.remaining()) { "http frame length $n past its end at ${buf.position()}" }
            return n
        }
        fun bytes(): ByteArray = ByteArray(length()).also { buf.get(it) }
        fun text(): String = Charsets.UTF_8.newDecoder()
            .onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT)
            .decode(ByteBuffer.wrap(bytes()))
            .toString()
        val out = ArrayList<DecodedHttpRequest>()
        repeat(length()) {
            check(buf.remaining() >= 8) { "http frame truncated at ${buf.position()}" }
            val id = buf.long
            val method = text()
            val url = text()
            val headers = ArrayList<Pair<String, String>>()
            repeat(length()) { headers.add(text() to text()) }
            out.add(DecodedHttpRequest(id, method, url, headers, bytes()))
        }
        check(buf.remaining() == 0) { "http frame has ${buf.remaining()} bytes past its last request" }
        return out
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
        if (scene.imageNodesByUrl.isEmpty()) {
            images.syncSceneNodes(emptyList())
            return
        }
        val density = resources.displayMetrics.density
        val vpW = if (lastViewportW > 0f) lastViewportW else resources.displayMetrics.widthPixels / density
        val vpH = if (lastViewportH > 0f) lastViewportH else resources.displayMetrics.heightPixels / density
        val specs = ArrayList<ImageDemandSpec>(scene.imageNodesByUrl.size)
        for ((url, ids) in scene.imageNodesByUrl) {
            if (url.isEmpty() || url.startsWith("exact-vec:")) continue
            for (id in ids) {
                val n = scene.nodes[id] ?: continue
                if (n.inert || n.width <= 0f || n.height <= 0f) continue
                var absX = n.x + (scene.columnOf(id)?.colX ?: 0f)
                var absY = n.y
                var hidden = false
                var pid = n.parentId
                var depth = 0
                while (pid != 0 && depth < 64) {
                    val p = scene.nodes[pid]
                    if (p == null || p.inert || p.opacity <= 0f) {
                        hidden = true
                        break
                    }
                    absX += p.x + (scene.columnOf(pid)?.colX ?: 0f)
                    absY += p.y - if (p.isScrollable) p.scrollY else 0f
                    pid = p.parentId
                    depth++
                }
                if (hidden) continue
                // Visible viewport (plus 40 dp edge margin) gets HIGH priority; mounted lookahead
                // rows outside the viewport get NORMAL priority (`LLP 1240.003` D2/S3).
                val visible = absX + n.width >= -40f && absX <= vpW + 40f &&
                    absY + n.height >= -40f && absY <= vpH + 40f
                specs.add(
                    ImageDemandSpec(
                        url = url,
                        widthPx = ceil(n.width * density).toInt(),
                        heightPx = ceil(n.height * density).toInt(),
                        fit = n.objectFit,
                        priority = if (visible) HTTP_PRIORITY_HIGH else HTTP_PRIORITY_NORMAL,
                    ),
                )
            }
        }
        images.syncSceneNodes(specs)
    }

    private fun preloadKey(
        method: String,
        url: String,
        headers: List<Pair<String, String>>,
        body: ByteArray,
    ): PreloadKey = PreloadKey(
        method = method.uppercase(),
        url = url,
        headers = headers.map { "${it.first.lowercase()}:${it.second.trim()}" }.sorted(),
        bodyHash = body.contentHashCode(),
    )

    private fun dispatchHttp(
        id: Long,
        method: String,
        url: String,
        headers: List<Pair<String, String>>,
        body: ByteArray,
    ) {
        pendingHttp.incrementAndGet()
        val key = preloadKey(method, url, headers, body)
        val preloaded = preloads.remove(key)
        val deliverReply: (HttpReply) -> Unit = { reply ->
            owner.execute {
                try {
                    val h = sessionHandle
                    if (h == 0L) return@execute
                    if (!reply.ok || reply.body == null) {
                        val msg = reply.failureMessage ?: "network error"
                        android.util.Log.w("Exact", "http fail id=$id url=$url kind=${reply.failureKind} msg=$msg")
                        Native.failHttp(h, id, reply.failureKind, msg, nowMs())
                    } else {
                        val hdrFrame = HttpTransport.encodeHeadersFrame(reply.headers)
                        val ok = Native.completeHttp(h, id, reply.status, hdrFrame, reply.body, nowMs())
                        if (!ok) {
                            android.util.Log.w("Exact", "completeHttp rejected id=$id status=${reply.status} bytes=${reply.body.size}")
                        }
                    }
                } finally {
                    pendingHttp.decrementAndGet()
                }
                drainOwner()
            }
        }
        if (preloaded != null) {
            preloaded.whenComplete { answer, err ->
                val reply = if (err != null || answer == null) {
                    HttpReply(0, emptyList(), null, HTTP_FAIL_NETWORK, err?.message ?: "preload failed")
                } else {
                    answer
                }
                deliverReply(reply)
            }
            return
        }
        val priority = if (method.equals("GET", true) || method.equals("HEAD", true)) {
            HTTP_PRIORITY_NORMAL
        } else {
            HTTP_PRIORITY_HIGH
        }
        httpTransport.execute(
            id = id,
            method = method,
            url = rewriteOrigin(url),
            headers = headers,
            body = body,
            maxBytes = API_BODY_CEILING_BYTES,
            priority = priority,
            onDone = deliverReply,
        )
    }

    /**
     * Synchronize only live editable nodes (`O(#editable * depth)`) and skip View layout/drawable
     * mutations when geometry and visual properties are unchanged.
     */
    private fun syncNativeFields() {
        if (scene.editableIds.isEmpty() && fieldBindings.isEmpty()) return
        val density = resources.displayMetrics.density
        val live = HashSet<Int>(scene.editableIds.size)

        for (id in scene.editableIds) {
            val node = scene.nodes[id] ?: continue
            if (node.inert || node.opacity <= 0f || node.width <= 0f || node.height <= 0f) continue

            var absX = node.x + (scene.columnOf(id)?.colX ?: 0f)
            var absY = node.y
            var hidden = false
            var pid = node.parentId
            var depth = 1
            while (pid != 0 && depth < 64) {
                val p = scene.nodes[pid]
                if (p == null || p.inert || p.opacity <= 0f) {
                    hidden = true
                    break
                }
                absX += p.x + (scene.columnOf(pid)?.colX ?: 0f)
                absY += p.y - if (p.isScrollable) p.scrollY else 0f
                pid = p.parentId
                depth++
            }
            if (hidden || scene.coveredByLaterSibling(id, absX, absY, absX + node.width, absY + node.height, canvasView::gestureTransform, canvasView.height / resources.displayMetrics.density)) continue

            live.add(id)
            val binding = fieldBindings.getOrPut(id) {
                val edit = EditText(this).apply {
                    // The field's one accessibility element carries its test id.
                    accessibilityDelegate = object : android.view.View.AccessibilityDelegate() {
                        override fun onInitializeAccessibilityNodeInfo(
                            host: android.view.View,
                            info: android.view.accessibility.AccessibilityNodeInfo,
                        ) {
                            super.onInitializeAccessibilityNodeInfo(host, info)
                            val testId = fieldBindings[id]?.testId.orEmpty()
                            if (testId.isNotEmpty()) info.viewIdResourceName = "$packageName:id/$testId"
                        }
                    }
                    isSingleLine = true
                    gravity = Gravity.CENTER_VERTICAL
                    setPadding((10 * density).roundToInt(), 0, (10 * density).roundToInt(), 0)
                    setOnFocusChangeListener { view, hasFocus ->
                        val target = scene.nodes[id] ?: return@setOnFocusChangeListener
                        if (target.inert || target.isDisabled) return@setOnFocusChangeListener
                        val bindingNow = fieldBindings[id]
                        if (!hasFocus && bindingNow != null && view is EditText) {
                            val live = view.text?.toString() ?: ""
                            if (!target.isFieldReadonly && live != bindingNow.lastDispatchedText) {
                                bindingNow.lastDispatchedText = live
                                val revNow = scene.revision
                                val genNow = target.generation
                                owner.execute {
                                    val h = sessionHandle
                                    if (h != 0L) {
                                        Native.text(h, revNow, id, genNow, live, nowMs())
                                        drainOwner()
                                    }
                                }
                            }
                        }
                        val shouldSend = !target.hasFieldPolicy ||
                            (if (hasFocus) target.listensFieldFocus else target.listensFieldBlur)
                        if (shouldSend) {
                            val wireKind = if (hasFocus) NATIVE_EVENT_FOCUS else NATIVE_EVENT_BLUR
                            val revNow = scene.revision
                            val genNow = target.generation
                            owner.execute {
                                val h = sessionHandle
                                if (h != 0L) {
                                    Native.nativeEvent(h, revNow, id, genNow, wireKind, "", nowMs())
                                    drainOwner()
                                }
                            }
                        }
                    }
                    addTextChangedListener(object : TextWatcher {
                        override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}
                        override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {}
                        override fun afterTextChanged(s: Editable?) {
                            if (suppressFieldWatch) return
                            val composing = s != null && BaseInputConnection.getComposingSpanStart(s) >= 0
                            val value = s?.toString() ?: ""
                            val target = scene.nodes[id] ?: return
                            if (target.inert || target.isDisabled || target.isFieldReadonly) return
                            val curBinding = fieldBindings[id]
                            if (!shouldDispatchFieldEdit(composing, value, curBinding?.lastDispatchedText)) {
                                return
                            }
                            curBinding?.lastDispatchedText = value
                            val rev = scene.revision
                            val gen = target.generation
                            owner.execute {
                                val h = sessionHandle
                                if (h != 0L) {
                                    Native.text(h, rev, id, gen, value, nowMs())
                                    drainOwner()
                                }
                            }
                        }
                    })
                }
                rootLayout.addView(edit)
                FieldBinding(edit, edit.keyListener)
            }

            val edit = binding.view
            val wPx = (node.width * density).roundToInt().coerceAtLeast(1)
            val hPx = (node.height * density).roundToInt().coerceAtLeast(1)
            val lPx = (absX * density).roundToInt()
            val tPx = (absY * density).roundToInt()
            if (binding.leftPx != lPx || binding.topPx != tPx || binding.widthPx != wPx || binding.heightPx != hPx) {
                binding.leftPx = lPx
                binding.topPx = tPx
                binding.widthPx = wPx
                binding.heightPx = hPx
                val lp = (edit.layoutParams as? FrameLayout.LayoutParams)
                    ?: FrameLayout.LayoutParams(wPx, hPx)
                lp.width = wPx
                lp.height = hPx
                lp.leftMargin = lPx
                lp.topMargin = tPx
                edit.layoutParams = lp
            }

            if (binding.disabled != node.isDisabled) {
                binding.disabled = node.isDisabled
                edit.isEnabled = !node.isDisabled
            }
            if (binding.readOnly != node.isFieldReadonly) {
                binding.readOnly = node.isFieldReadonly
                edit.keyListener = if (node.isFieldReadonly) null else binding.defaultKeyListener
                edit.isCursorVisible = !node.isFieldReadonly
                edit.showSoftInputOnFocus = !node.isFieldReadonly
            }
            if (binding.hint != node.placeholder) {
                binding.hint = node.placeholder
                edit.hint = node.placeholder
            }
            binding.testId = node.testId
            val desc = node.label.ifEmpty { node.testId }
            if (binding.contentDesc != desc) {
                binding.contentDesc = desc
                edit.contentDescription = desc
            }
            val fSize = if (node.fontSize > 0f) node.fontSize else 14f
            if (binding.fontSize != fSize) {
                binding.fontSize = fSize
                edit.setTextSize(TypedValue.COMPLEX_UNIT_DIP, fSize)
            }
            val tColor = if (node.textColor != 0) node.textColor else if (darkMode) 0xFFF8FAFC.toInt() else 0xFF0F172A.toInt()
            if (binding.textColor != tColor) {
                binding.textColor = tColor
                edit.setTextColor(tColor)
                edit.setHintTextColor(if (darkMode) 0xFF94A3B8.toInt() else 0xFF64748B.toInt())
            }
            val bg = if (node.bgColor != 0) node.bgColor else if (darkMode) 0xFF1E293B.toInt() else 0xFFF1F5F9.toInt()
            val rad = node.radiusTL * density
            val bPx = if (node.borderTop > 0f && node.borderColorTop != 0) {
                (node.borderTop * density).roundToInt().coerceAtLeast(1)
            } else {
                0
            }
            val bColor = if (bPx > 0) node.borderColorTop else 0
            if (binding.bgColor != bg || binding.radiusPx != rad || binding.borderPx != bPx || binding.borderColor != bColor) {
                binding.bgColor = bg
                binding.radiusPx = rad
                binding.borderPx = bPx
                binding.borderColor = bColor
                edit.background = GradientDrawable().apply {
                    setColor(bg)
                    cornerRadius = rad
                    if (bPx > 0) setStroke(bPx, bColor)
                }
            }
            val editable = edit.text
            val composing = editable != null && BaseInputConnection.getComposingSpanStart(editable) >= 0
            val currentText = editable?.toString() ?: ""
            if (shouldSyncFieldText(edit.hasFocus(), composing, currentText, node.text)) {
                suppressFieldWatch = true
                binding.lastDispatchedText = node.text
                edit.setText(node.text)
                suppressFieldWatch = false
            }
        }

        val it = fieldBindings.entries.iterator()
        while (it.hasNext()) {
            val entry = it.next()
            if (!live.contains(entry.key)) {
                rootLayout.removeView(entry.value.view)
                it.remove()
            }
        }
    }

    private val keptWriteSeq = AtomicInteger(0)
    private val keptIo = Executors.newSingleThreadExecutor { r ->
        Thread(r, "exact-kept-io").apply { isDaemon = true }
    }

    private fun readKeptFile(): ByteArray? {
        val file = java.io.File(cacheDir, "exact-kept.bin")
        if (!file.isFile || file.length() <= 0L || file.length() > 512L * 1024L) return null
        return try {
            file.readBytes()
        } catch (_: Throwable) {
            null
        }
    }

    private fun writeKeptFileAsync(bytes: ByteArray) {
        val seq = keptWriteSeq.incrementAndGet()
        val pid = android.os.Process.myPid()
        val sid = windowSessionId
        val target = java.io.File(cacheDir, "exact-kept.bin")
        keptIo.execute {
            val tmp = java.io.File(cacheDir, "exact-kept.$pid.$sid.$seq.tmp")
            try {
                tmp.writeBytes(bytes)
                if (!tmp.renameTo(target)) {
                    target.delete()
                    if (!tmp.renameTo(target)) {
                        tmp.delete()
                    }
                }
            } catch (_: Throwable) {
                tmp.delete()
            }
        }
    }

    private fun nowMs(): Long = (SystemClock.uptimeMillis() - bootStartMs).coerceAtLeast(0L)

    override fun onDestroy() {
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
        canvasView.destroyGestures()
        val h = sessionHandle
        sessionHandle = 0L
        if (h != 0L) owner.execute { Native.destroy(h) }
        owner.shutdown()
        keptIo.shutdown()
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
    }
}

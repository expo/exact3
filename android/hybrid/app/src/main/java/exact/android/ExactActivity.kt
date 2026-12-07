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
import android.util.TypedValue
import android.view.Gravity
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.widget.EditText
import android.widget.FrameLayout
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL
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
    private val owner = Executors.newSingleThreadExecutor { r ->
        Thread(r, "ExactOwner").apply { priority = Thread.NORM_PRIORITY + 1 }
    }
    private val httpPool = Executors.newFixedThreadPool(4)
    private val preloads = ConcurrentHashMap<String, CompletableFuture<HttpAnswer>>()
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

    private data class HttpAnswer(val status: Int, val body: ByteArray?)

    private class FieldBinding(val view: EditText) {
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
    }

    private val flushImagesRunnable = Runnable {
        readyImageUrls.clear()
        images.drainReadyUrls(readyImageUrls)
        var anyDirty = false
        for (i in 0 until readyImageUrls.size) {
            val ids = scene.imageNodesByUrl[readyImageUrls[i]] ?: continue
            for (id in ids) {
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
            val bars = metrics.windowInsets.getInsetsIgnoringVisibility(WindowInsets.Type.systemBars())
            initW = bounds.width() / density
            initH = bounds.height() / density
            insetTopDp = bars.top / density
            insetRightDp = bars.right / density
            insetBottomDp = bars.bottom / density
            insetLeftDp = bars.left / density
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
        isPrimaryWindow = savedInstanceState?.getBoolean("exact_primary")
            ?: !intent.getBooleanExtra("exact_rooted", false)
        isRootedWindow = savedInstanceState?.getBoolean("exact_rooted")
            ?: intent.getBooleanExtra("exact_rooted", false)
        val initialUrl = intent.getStringExtra("exact_url") ?: "/"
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

        owner.execute {
            Native.ensureLoaded()
            val plan = assets.open("app.plan").use { it.readBytes() }
            val urls = Native.launchUrls(plan, initialUrl)
            for (url in urls) {
                preloads.computeIfAbsent(url) {
                    CompletableFuture.supplyAsync({ fetchHttp("GET", url) }, httpPool)
                }
            }
            val sharedApp = appHost?.sharedAppHandle(plan) ?: 0L
            appHandle = sharedApp
            val h = if (sharedApp != 0L) {
                try {
                    Native.createInApp(
                        sharedApp,
                        sidArg,
                        primaryArg,
                        rootedArg,
                        initialUrl,
                        savedNav,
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
                else Native.create(plan, initW, initH, 16f, bootTop, bootRight, bootBottom, bootLeft, measurer)
            }
            if (h != 0L) {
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

        images = ImageStore {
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
        )
        canvasView.isDarkMode = darkMode
        worldHost.attach(this, rootLayout, canvasView) { target, json ->
            owner.execute {
                val h = sessionHandle
                if (h != 0L) {
                    try {
                        if (Native.setSurfaceRecord(h, target, json)) {
                            drainOwner()
                        }
                    } catch (_: UnsatisfiedLinkError) {
                    }
                }
            }
        }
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
            val bars = insets.getInsets(WindowInsets.Type.systemBars())
            insetTopDp = bars.top / density
            insetRightDp = bars.right / density
            insetBottomDp = bars.bottom / density
            insetLeftDp = bars.left / density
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
        worldHost.onTrimMemory(level)
    }

    override fun dispatchKeyEvent(event: android.view.KeyEvent): Boolean {
        return worldHost.dispatchKeyEvent(event) || super.dispatchKeyEvent(event)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        val url = intent.getStringExtra("exact_url") ?: return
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
        val launch = Intent(this, ExactActivity::class.java).apply {
            putExtra("exact_url", url)
            putExtra("exact_rooted", true)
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
            owner.execute {
                val h = sessionHandle
                if (h != 0L && Native.setDark(h, nextDark)) {
                    drainOwner()
                }
            }
        }
    }

    @Deprecated("Back fallback for API < 33")
    override fun onBackPressed() {
        owner.execute {
            val h = sessionHandle
            if (h != 0L) {
                Native.back(h, nowMs())
                drainOwner()
            }
        }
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
                val h = sessionHandle
                if (h != 0L) {
                    Native.resize(h, widthDp, heightDp, 16f, top, right, bottom, left, nowMs())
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
        val reqs = Native.takeHttpRequests(h)
        if (reqs != null) {
            sawInitialHttp = true
            var i = 0
            while (i + 2 < reqs.size) {
                val id = reqs[i].toLong()
                val method = reqs[i + 1]
                val url = reqs[i + 2]
                i += 3
                dispatchHttp(id, method, url)
            }
        }
        val intents = try {
            Native.takeWindowIntents(h)
        } catch (_: UnsatisfiedLinkError) {
            null
        }
        if (intents != null) {
            handleWindowIntents(intents)
        }
        while (true) {
            val msg = try {
                Native.takeSurfaceMessage(h)
            } catch (_: UnsatisfiedLinkError) {
                null
            } ?: break
            if (msg.size >= 2) {
                worldHost.postMessage(msg[0], msg[1])
            }
        }
        if (delta != null) {
            val settled = pendingHttp.get() == 0 && (!sawInitialHttp || reqs == null)
            runOnUiThread {
                scene.applyDelta(delta)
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
        }
        return false
    }

    private fun dispatchHttp(id: Long, method: String, url: String) {
        pendingHttp.incrementAndGet()
        val preloaded = if (method.equals("GET", ignoreCase = true)) preloads.remove(url) else null
        val future = preloaded ?: CompletableFuture.supplyAsync({ fetchHttp(method, url) }, httpPool)
        future.whenComplete { answer, err ->
            owner.execute {
                try {
                    val h = sessionHandle
                    if (h == 0L) return@execute
                    if (err != null || answer?.body == null) {
                        android.util.Log.w("Exact", "http fail id=$id url=$url err=$err")
                        Native.failHttp(h, id, nowMs())
                    } else {
                        val ok = Native.completeHttp(h, id, answer.status, answer.body, nowMs())
                        if (!ok) {
                            android.util.Log.w("Exact", "completeHttp rejected id=$id status=${answer.status} bytes=${answer.body.size}")
                        }
                    }
                } finally {
                    pendingHttp.decrementAndGet()
                }
                drainOwner()
            }
        }
    }

    private fun fetchHttp(method: String, url: String): HttpAnswer {
        return try {
            val conn = URL(url).openConnection() as HttpURLConnection
            conn.requestMethod = method
            conn.connectTimeout = 6000
            conn.readTimeout = 6000
            conn.setRequestProperty("Accept", "application/json")
            val code = conn.responseCode
            val stream = if (code in 200..399) conn.inputStream else conn.errorStream
            val bytes = stream?.use { input ->
                val out = ByteArrayOutputStream(32 * 1024)
                val tmp = ByteArray(16 * 1024)
                while (true) {
                    val n = input.read(tmp)
                    if (n <= 0) break
                    out.write(tmp, 0, n)
                }
                out.toByteArray()
            } ?: ByteArray(0)
            conn.disconnect()
            HttpAnswer(code, bytes)
        } catch (t: Throwable) {
            android.util.Log.w("Exact", "fetchHttp exception url=$url: $t")
            HttpAnswer(0, null)
        }
    }

    private fun isOccludedByLaterSibling(
        chain: IntArray,
        depth: Int,
        l: Float,
        t: Float,
        r: Float,
        b: Float,
    ): Boolean {
        var ox = 0f
        var oy = 0f
        for (i in depth - 1 downTo 0) {
            val childId = chain[i]
            val siblings = if (i == depth - 1) scene.roots else (scene.nodes[chain[i + 1]]?.children ?: continue)
            var seen = false
            for (sib in siblings) {
                if (sib == childId) {
                    seen = true
                    continue
                }
                val myEntry = scene.entryByNode[childId]
                val sibEntry = scene.entryByNode[sib]
                if (myEntry != null && sibEntry != null &&
                    myEntry.modalGroup == 0 && sibEntry.modalGroup == 0 &&
                    myEntry.outlet != 0 && myEntry.outlet == sibEntry.outlet &&
                    myEntry.column != sibEntry.column
                ) {
                    continue
                }
                val sibColX = if (sibEntry != null && sibEntry.colW > 0f && sibEntry.modalGroup == 0) sibEntry.colX else 0f
                if (seen && subtreeCovers(sib, ox + sibColX, oy, l, t, r, b, 0)) return true
            }
            val cur = scene.nodes[childId] ?: return false
            val curEntry = scene.entryByNode[childId]
            val curColX = if (curEntry != null && curEntry.colW > 0f && curEntry.modalGroup == 0) curEntry.colX else 0f
            ox += cur.x + curColX
            oy += cur.y - if (cur.isScrollable) cur.scrollY else 0f
        }
        return false
    }

    private fun subtreeCovers(
        id: Int,
        ox: Float,
        oy: Float,
        l: Float,
        t: Float,
        r: Float,
        b: Float,
        depth: Int,
    ): Boolean {
        val n = scene.nodes[id] ?: return false
        if (n.inert || n.opacity <= 0f || n.width <= 0f || n.height <= 0f) return false
        val nl = ox + n.x
        val nt = oy + n.y
        val nr = nl + n.width
        val nb = nt + n.height
        if (nr <= l || nb <= t || nl >= r || nt >= b) return false
        if (((n.bgColor ushr 24) and 0xFF) >= 0xF0 &&
            n.opacity >= 0.99f &&
            nl <= l + 1f &&
            nt <= t + 1f &&
            nr >= r - 1f &&
            nb >= b - 1f
        ) {
            return true
        }
        if (depth >= 4) return false
        val cy = nt - if (n.isScrollable) n.scrollY else 0f
        for (c in n.children) {
            if (subtreeCovers(c, nl, cy, l, t, r, b, depth + 1)) return true
        }
        return false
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

            var absX = node.x
            var absY = node.y
            var hidden = false
            val chain = IntArray(64)
            var depth = 0
            chain[depth++] = id
            var pid = node.parentId
            while (pid != 0 && depth < 64) {
                val p = scene.nodes[pid]
                if (p == null || p.inert || p.opacity <= 0f) {
                    hidden = true
                    break
                }
                val pEntry = scene.entryByNode[pid]
                val pColX = if (pEntry != null && pEntry.colW > 0f && pEntry.modalGroup == 0) pEntry.colX else 0f
                absX += p.x + pColX
                absY += p.y - if (p.isScrollable) p.scrollY else 0f
                chain[depth++] = pid
                pid = p.parentId
            }
            if (!hidden && isOccludedByLaterSibling(chain, depth, absX, absY, absX + node.width, absY + node.height)) {
                hidden = true
            }
            if (hidden) continue

            live.add(id)
            val binding = fieldBindings.getOrPut(id) {
                val edit = EditText(this).apply {
                    isSingleLine = true
                    gravity = Gravity.CENTER_VERTICAL
                    setPadding((10 * density).roundToInt(), 0, (10 * density).roundToInt(), 0)
                    addTextChangedListener(object : TextWatcher {
                        override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}
                        override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {}
                        override fun afterTextChanged(s: Editable?) {
                            if (suppressFieldWatch) return
                            val value = s?.toString() ?: ""
                            val target = scene.nodes[id] ?: return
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
                FieldBinding(edit)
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

            if (binding.hint != node.placeholder) {
                binding.hint = node.placeholder
                edit.hint = node.placeholder
            }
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
            if (!edit.hasFocus() && edit.text.toString() != node.text) {
                suppressFieldWatch = true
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
        httpPool.shutdownNow()
        images.shutdown()
        super.onDestroy()
    }
}

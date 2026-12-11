// Native Android session adapter for `@exact/device`
// (LLP 1172.008 E2/E3/E7/E12, LLP 1209.003 D1).
// Implements the generated `ExactDeviceCoreSlice`; session-scoped with zero process-wide
// mutable state (P12) and deterministic `destroy()`. Network reads follow the shared settle
// rule: the first observation settles the session; before it a read waits up to 500 ms, then
// answers `unknown` with reachability `null`; once settled, a reachable network of unknown
// transport (a VPN or Bluetooth link) stays online. `saveData` is Data Saver
// (`restrictBackgroundStatus`) everywhere it is read.
package exact.modules.exact_device

import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.BatteryManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import exact.runtime.CallContext
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.CancellableContinuation
import kotlinx.coroutines.suspendCancellableCoroutine

data class BatterySnapshot(
    val level: Double,
    val charging: Boolean,
    val lowPowerMode: Boolean,
)

/**
 * Session-scoped Android native adapter for `@exact/device`.
 * Preserves exact battery charging polarity and unregisters its
 * [ConnectivityManager.NetworkCallback] deterministically on [destroy].
 */
class ExactDeviceSession(
    private val context: Context,
) : ExactDeviceCoreSlice, AutoCloseable {
    companion object {
        const val PACKAGE_ID: String = "@exact/device"
        const val SLICE_NAME: String = "core"
        const val NETWORK_SETTLE_BOUND_MS: Long = 500L
        private val UNSETTLED = NetworkState(
            connection = ConnectionKind.UNKNOWN,
            isInternetReachable = null,
            saveData = false,
        )
    }

    private val destroyed = AtomicBoolean(false)
    private val startedAtMs = SystemClock.elapsedRealtime()

    /** Set by the first observation, whatever transport it reports. */
    private val settled = AtomicBoolean(false)
    private val currentNetwork = AtomicReference(UNSETTLED)
    private val listeners = CopyOnWriteArrayList<(NetworkState) -> Unit>()
    private val waiters = ConcurrentHashMap<Long, CancellableContinuation<NetworkState>>()
    private val waiterTimers = ConcurrentHashMap<Long, Runnable>()
    private val nextWaiter = AtomicLong(0)

    /** This session's own timer queue; [destroy] clears only its callbacks. */
    private val timer = Handler(Looper.getMainLooper())
    private val connectivityManager =
        context.applicationContext.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
    private val callbackRegistered = AtomicBoolean(false)

    private val networkCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
            publishNetwork(classify(capabilities))
        }

        override fun onLost(network: Network) {
            publishNetwork(offline())
        }
    }

    init {
        connectivityManager?.let { cm ->
            // Only a default network with readable capabilities is an observation now. No
            // network, or capabilities not yet readable, may be a moment of startup, so the
            // session stays unsettled: the first callback (`onLost` reports offline) or
            // the bound answers waiting reads.
            val active = cm.activeNetwork?.let { cm.getNetworkCapabilities(it) }
            if (active != null) publishNetwork(classify(active))
            cm.registerDefaultNetworkCallback(networkCallback)
            callbackRegistered.set(true)
        }
    }

    override suspend fun getInfo(context: CallContext, args: ExactDevice_GetInfoArgs): DeviceInfo {
        ensureAlive()
        val arch = Build.SUPPORTED_ABIS.firstOrNull().orEmpty().ifEmpty { "unknown" }
        val cpus = Runtime.getRuntime().availableProcessors().coerceAtLeast(1).toLong()
        return DeviceInfo(os = "android", arch = arch, logicalCpus = cpus)
    }

    /** Answers the settled network, or waits for the first observation up to the bound. */
    override suspend fun getNetwork(
        context: CallContext,
        args: ExactDevice_GetNetworkArgs,
    ): NetworkState {
        ensureAlive()
        settledNetwork()?.let { return it }
        return suspendCancellableCoroutine { cont ->
            val id = nextWaiter.incrementAndGet()
            waiters[id] = cont
            cont.invokeOnCancellation {
                waiters.remove(id)
                waiterTimers.remove(id)?.let { timer.removeCallbacks(it) }
            }
            if (destroyed.get()) {
                waiters.remove(id)?.let {
                    if (it.isActive) {
                        it.resumeWithException(IllegalStateException("$PACKAGE_ID session is destroyed"))
                    }
                }
                return@suspendCancellableCoroutine
            }
            // An observation may have settled the session before the waiter was registered.
            val answer = settledNetwork()
            if (answer != null) {
                waiters.remove(id)?.let { if (it.isActive) it.resume(answer) }
            } else {
                val remaining = startedAtMs + NETWORK_SETTLE_BOUND_MS - SystemClock.elapsedRealtime()
                val expireTask = Runnable {
                    waiterTimers.remove(id)
                    waiters.remove(id)?.let { if (it.isActive) it.resume(UNSETTLED) }
                }
                waiterTimers[id] = expireTask
                if (destroyed.get() || !cont.isActive || !waiters.containsKey(id)) {
                    waiterTimers.remove(id)
                } else {
                    timer.postDelayed(expireTask, remaining.coerceAtLeast(0L))
                }
            }
        }
    }

    fun readBattery(): BatterySnapshot {
        ensureAlive()
        val intent = context.applicationContext.registerReceiver(
            null,
            IntentFilter(Intent.ACTION_BATTERY_CHANGED),
        )
        val level = intent?.getIntExtra(BatteryManager.EXTRA_LEVEL, -1) ?: -1
        val scale = intent?.getIntExtra(BatteryManager.EXTRA_SCALE, 100) ?: 100
        val status = intent?.getIntExtra(BatteryManager.EXTRA_STATUS, -1) ?: -1
        val ratio = if (level >= 0 && scale > 0) {
            (level.toDouble() / scale.toDouble()).coerceIn(0.0, 1.0)
        } else {
            0.0
        }
        val charging = status == BatteryManager.BATTERY_STATUS_CHARGING ||
            status == BatteryManager.BATTERY_STATUS_FULL
        val pm = context.applicationContext.getSystemService(Context.POWER_SERVICE) as? PowerManager
        val lowPowerMode = pm?.isPowerSaveMode == true
        return BatterySnapshot(level = ratio, charging = charging, lowPowerMode = lowPowerMode)
    }

    fun subscribeNetworkChanges(listener: (NetworkState) -> Unit) {
        ensureAlive()
        listeners.add(listener)
    }

    override fun destroy(sessionId: Long) {
        if (!destroyed.compareAndSet(false, true)) {
            return
        }
        listeners.clear()
        if (callbackRegistered.compareAndSet(true, false)) {
            connectivityManager?.unregisterNetworkCallback(networkCallback)
        }
        timer.removeCallbacksAndMessages(null)
        waiterTimers.clear()
        for (id in waiters.keys.toList()) {
            waiters.remove(id)?.let {
                if (it.isActive) {
                    it.resumeWithException(
                        IllegalStateException("$PACKAGE_ID session is destroyed"),
                    )
                }
            }
        }
    }

    override fun close() = destroy(0L)

    private fun settledNetwork(): NetworkState? = when {
        settled.get() -> currentNetwork.get()
        SystemClock.elapsedRealtime() - startedAtMs >= NETWORK_SETTLE_BOUND_MS -> UNSETTLED
        else -> null
    }

    private fun publishNetwork(snapshot: NetworkState) {
        if (destroyed.get()) return
        currentNetwork.set(snapshot)
        settled.set(true)
        for (id in waiters.keys.toList()) {
            waiterTimers.remove(id)?.let { timer.removeCallbacks(it) }
            waiters.remove(id)?.let { if (it.isActive) it.resume(snapshot) }
        }
        for (listener in listeners) {
            listener(snapshot)
        }
    }

    /** Data Saver, the one `saveData` reading every network state uses. */
    private fun saveData(): Boolean =
        connectivityManager?.restrictBackgroundStatus ==
            ConnectivityManager.RESTRICT_BACKGROUND_STATUS_ENABLED

    private fun offline(): NetworkState = NetworkState(
        connection = ConnectionKind.NONE,
        isInternetReachable = false,
        saveData = saveData(),
    )

    private fun classify(caps: NetworkCapabilities): NetworkState {
        val kind = when {
            caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> ConnectionKind.WIFI
            caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> ConnectionKind.CELLULAR
            caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> ConnectionKind.ETHERNET
            else -> ConnectionKind.UNKNOWN
        }
        val reachable = caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) &&
            caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)
        return NetworkState(connection = kind, isInternetReachable = reachable, saveData = saveData())
    }

    private fun ensureAlive() {
        check(!destroyed.get()) { "$PACKAGE_ID session is destroyed" }
    }
}

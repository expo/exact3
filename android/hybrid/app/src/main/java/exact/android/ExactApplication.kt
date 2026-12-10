package exact.android

import android.app.Application
import java.lang.ref.WeakReference
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

/**
 * Instance-owned multi-window host contract (`LLP 1209.010` D1, `LLP 1212.003` D3; `P12`).
 *
 * Brownfield hosts may implement [ExactAppHost] on their own [Application] subclass instead
 * of inheriting [ExactApplication]; zero process-global Kotlin `object` singletons are used.
 */
interface ExactAppHost {
    fun sharedAppHandle(planBytes: ByteArray): Long
    fun nextSessionId(): Long
    fun registerActivity(sessionId: Long, activity: ExactActivity)
    fun unregisterActivity(sessionId: Long)
    fun findActivity(sessionId: Long): ExactActivity?
    fun sharedHttpBackend(): HttpBackend? = null
}

/**
 * Default [Application] owning one shared native `ExactApp` handle and live `ExactActivity`
 * session registry per app instance (`LLP 1212.003` D3, `P12`).
 */
open class ExactApplication : Application(), ExactAppHost {
    private val appLock = Any()
    @Volatile
    private var appHandle: Long = 0L
    private val sessionSeq = AtomicLong(1L)
    private val activities = ConcurrentHashMap<Long, WeakReference<ExactActivity>>()
    private val httpLock = Any()
    @Volatile
    private var httpBackend: HttpBackend? = null

    override fun sharedHttpBackend(): HttpBackend {
        val existing = httpBackend
        if (existing != null) return existing
        synchronized(httpLock) {
            val again = httpBackend
            if (again != null) return again
            val created = HttpTransport.createBackend(this)
            httpBackend = created
            return created
        }
    }

    override fun sharedAppHandle(planBytes: ByteArray): Long {
        val existing = appHandle
        if (existing != 0L) return existing
        synchronized(appLock) {
            val again = appHandle
            if (again != 0L) return again
            Native.ensureLoaded()
            val created = try {
                Native.appCreate(planBytes)
            } catch (_: UnsatisfiedLinkError) {
                0L
            }
            appHandle = created
            return created
        }
    }

    override fun nextSessionId(): Long = sessionSeq.getAndIncrement()

    override fun registerActivity(sessionId: Long, activity: ExactActivity) {
        activities[sessionId] = WeakReference(activity)
    }

    override fun unregisterActivity(sessionId: Long) {
        activities.remove(sessionId)
    }

    override fun findActivity(sessionId: Long): ExactActivity? {
        val live = activities[sessionId]?.get()
        if (live == null || live.isFinishing || live.isDestroyed) {
            activities.remove(sessionId)
            return null
        }
        return live
    }

    override fun onTerminate() {
        val handle = synchronized(appLock) {
            val h = appHandle
            appHandle = 0L
            h
        }
        activities.clear()
        val backend = synchronized(httpLock) {
            val b = httpBackend
            httpBackend = null
            b
        }
        backend?.shutdown()
        if (handle != 0L) {
            try {
                Native.appDestroy(handle)
            } catch (_: UnsatisfiedLinkError) {
            }
        }
        super.onTerminate()
    }
}

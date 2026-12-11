package exact.modules.exact_notifications

import android.app.Activity
import android.app.AlarmManager
import android.app.Application
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.OnNewIntentProvider
import androidx.core.util.Consumer
import exact.runtime.CallContext
import java.util.UUID
import java.util.WeakHashMap
import java.util.concurrent.locks.ReentrantReadWriteLock
import kotlin.concurrent.read
import kotlin.concurrent.write

private const val DELIVER_ACTION = "exact.modules.exact_notifications.DELIVER"
private const val DISMISSED_ACTION = "exact.modules.exact_notifications.DISMISSED"
private const val DEFAULT_CHANNEL_ID = "default"
private const val LIVE_ALARMS_PREFS = "exact.modules.exact_notifications.live"
private const val POSTED_PREFS = "exact.modules.exact_notifications.posted"

/**
 * The delivery fence: scoped tag -> token of the alarm that may still post it. It lives in
 * app-private storage rather than process memory because an alarm can fire in a later process,
 * and a reminder cancelled or torn down in an earlier one must not post. Keys are scoped tags
 * (`exact.<session>.<generation>.<id>`), so each session reads and clears only its own.
 *
 * Every post (the receiver's, after its final token check, and an immediate one) and every
 * cancel and sweep run under the monitor of this preferences instance, which
 * `getSharedPreferences` returns once per name per process. So once `cancelLocal` or `destroy()`
 * returns, none of its alarms posts, and no post is half made while a cancel runs.
 */
private fun liveAlarms(context: Context) = context.getSharedPreferences(LIVE_ALARMS_PREFS, Context.MODE_PRIVATE)

/**
 * The posts made and not yet cancelled or dismissed: scoped tag -> the post's number, read and
 * written only under the fence's monitor. A session's summary goes when its last one does. It
 * lives in app-private storage because an alarm posts in whichever process it fires in. The
 * system's list of active notifications cannot stand in for it: the system applies a post and a
 * cancel later, on its own thread, so that list can lack a post just made and still show one
 * just cancelled.
 */
private fun postedTags(context: Context) = context.getSharedPreferences(POSTED_PREFS, Context.MODE_PRIVATE)

/** Session-generation-scoped post counter key in [postedTags]; cleared on teardown (P12). */
private fun postCounterKey(sessionId: Long, generation: Long) = "${groupKey(sessionId, generation)}#posts"

/** The extra on a summary naming the number of the post it was posted after. */
private const val SUMMARY_AFTER = "exact.after"

/** Creates the `"default"` channel every reminder falls back to (API 26+ requires one). */
private fun ensureDefaultChannel(context: Context) {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
        val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        if (manager.getNotificationChannel(DEFAULT_CHANNEL_ID) == null) {
            manager.createNotificationChannel(
                NotificationChannel(DEFAULT_CHANNEL_ID, "Reminders", NotificationManager.IMPORTANCE_DEFAULT),
            )
        }
    }
}

/**
 * [intent], made distinct for slot [slot] of the post tagged [tag]. `PendingIntent` matches
 * intents by `Intent.filterEquals`, which ignores extras, and request codes are hashes that
 * collide (`"Aa"` and `"BB"`): two posts would share one `PendingIntent`, and
 * `FLAG_UPDATE_CURRENT` would give the first the second's extras. The identifier (API 29+) is
 * part of the match.
 */
private fun distinct(intent: Intent, tag: String, slot: String): Intent = intent.setIdentifier("$tag/$slot")

/**
 * The group a session's posts join, which is also its summary's tag: the session's scoped
 * prefix without its last separator, so no reminder's tag equals it.
 */
private fun groupKey(sessionId: Long, generation: Long) = "exact.$sessionId.$generation"

/** Immutable tap intent: a validated URL opens in this app, otherwise the tap Activity. */
private fun tapPendingIntent(
    context: Context,
    tag: String,
    tapUrl: String?,
    tapActivityClassName: String,
    slot: String = "tap",
    requestCode: Int = tag.hashCode(),
    fill: Intent.() -> Unit,
): PendingIntent {
    val intent = if (tapUrl != null) {
        Intent(Intent.ACTION_VIEW, Uri.parse(tapUrl)).setPackage(context.packageName)
    } else {
        Intent().setClassName(context, tapActivityClassName)
    }
    intent.addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
    intent.fill()
    return PendingIntent.getActivity(
        context,
        requestCode,
        distinct(intent, tag, slot),
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )
}

/**
 * Posts [child] under [tag] in the session's group, then the group's summary, which the app
 * owns. Android bundles four or more of an app's ungrouped posts under a summary of its own; in
 * a group the app summarizes, each post keeps its own tap. The summary never alerts
 * (`GROUP_ALERT_CHILDREN`), so each child alerts and re-posting the summary for a later child
 * adds no second alert. The child's delete intent reaches [receiver] when the user dismisses it.
 * The caller holds the fence's monitor.
 */
private fun postGrouped(
    context: Context,
    tag: String,
    child: NotificationCompat.Builder,
    sessionId: Long,
    generation: Long,
    channelId: String,
    tapActivityClassName: String,
    receiver: Class<out BroadcastReceiver>,
    tapUrl: String? = null,
    notificationId: String? = null,
) {
    val group = groupKey(sessionId, generation)
    val notifications = NotificationManagerCompat.from(context)
    val posted = postedTags(context)
    settleSummary(context, sessionId, generation, retire = false)
    val counterKey = postCounterKey(sessionId, generation)
    val post = posted.getLong(counterKey, 0L) + 1
    if (notificationId != null) {
        val tap = tapPendingIntent(
            context,
            tag,
            tapUrl,
            tapActivityClassName,
            slot = "tap.$post",
            requestCode = (tag.hashCode() * 31) xor post.toInt(),
        ) {
            putExtra("exact.notificationId", notificationId)
            putExtra("exact.scopedId", tag)
            putExtra("exact.post", post)
            putExtra("exact.sessionId", sessionId)
            putExtra("exact.generation", generation)
        }
        child.setContentIntent(tap)
    }
    val dismissed = Intent(context, receiver).apply {
        action = DISMISSED_ACTION
        putExtra("exact.scopedId", tag)
        putExtra("exact.post", post)
        putExtra("exact.sessionId", sessionId)
        putExtra("exact.generation", generation)
    }
    val onDismiss = PendingIntent.getBroadcast(
        context,
        (tag.hashCode() * 31) xor post.toInt(),
        distinct(dismissed, tag, "dismissed.$post"),
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )
    notifications.notify(tag, tag.hashCode(), child.setGroup(group).setDeleteIntent(onDismiss).build())
    posted.edit().putLong(counterKey, post).putLong(tag, post).commit()
    val open = tapPendingIntent(context, group, null, tapActivityClassName) {
        putExtra("exact.sessionId", sessionId)
        putExtra("exact.generation", generation)
    }
    val summary = NotificationCompat.Builder(context, channelId)
        .setSmallIcon(android.R.drawable.ic_dialog_info)
        .setGroup(group)
        .setGroupSummary(true)
        .setGroupAlertBehavior(NotificationCompat.GROUP_ALERT_CHILDREN)
        .setAutoCancel(true)
        .setContentIntent(open)
        .addExtras(android.os.Bundle().apply { putLong(SUMMARY_AFTER, post) })
        .build()
    notifications.notify(group, group.hashCode(), summary)
}

/**
 * Forgets the session's recorded posts the system shows are gone, then cancels the session's
 * summary once none is left (when [retire] is true). The system applies an app's posts in order,
 * so while the summary posted after a post is active, that post is gone if it is not active: the
 * user dismissed it or a tap auto-cancelled it. A post the system has not yet applied is kept.
 * The caller holds the fence's monitor.
 */
private fun settleSummary(
    context: Context,
    sessionId: Long,
    generation: Long,
    retire: Boolean = true,
) {
    val group = groupKey(sessionId, generation)
    val posted = postedTags(context)
    val recorded = posted.all.filterKeys { it.startsWith("$group.") }
    val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
    val active = manager.activeNotifications
    val applied = active.firstOrNull { it.tag == group }?.notification?.extras?.getLong(SUMMARY_AFTER, 0L) ?: 0L
    val shown = active.mapTo(HashSet()) { it.tag }
    val gone = recorded.filter { (tag, post) -> tag !in shown && post is Long && post <= applied }.keys
    if (gone.isNotEmpty()) posted.edit().apply { gone.forEach { remove(it) } }.commit()
    if (recorded.keys == gone) {
        if (!retire) return
        NotificationManagerCompat.from(context).cancel(group, group.hashCode())
    }
}

/**
 * Posts a reminder when its alarm fires, only while the alarm's token is still live. The
 * package's `AndroidManifest.xml` declares it with `android:exported="false"`; only this
 * package's immutable alarm `PendingIntent` reaches it, and the tap URL it carries was validated
 * against the session allowlist when scheduled.
 */
open class ExactNotificationDeliveryReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == DISMISSED_ACTION) return onDismissed(context, intent)
        if (intent.action != DELIVER_ACTION) return
        val tag = intent.getStringExtra("exact.scopedId") ?: return
        val token = intent.getStringExtra("exact.token") ?: return
        val tapActivity = intent.getStringExtra("exact.tapActivity") ?: return
        val fence = liveAlarms(context)
        if (fence.getString(tag, null) != token) return
        ensureDefaultChannel(context)
        val sessionId = intent.getLongExtra("exact.sessionId", -1L)
        val generation = intent.getLongExtra("exact.generation", -1L)
        val channelId = intent.getStringExtra("exact.channelId") ?: DEFAULT_CHANNEL_ID
        val notificationId = intent.getStringExtra("exact.id")
        val tapUrl = intent.getStringExtra("exact.tapUrl")
        val notification = NotificationCompat.Builder(context, channelId)
            .setSmallIcon(android.R.drawable.ic_dialog_info)
            .setContentTitle(intent.getStringExtra("exact.title"))
            .setContentText(intent.getStringExtra("exact.body"))
            .setAutoCancel(true)
        synchronized(fence) {
            if (fence.getString(tag, null) != token) return
            postGrouped(
                context, tag, notification, sessionId, generation, channelId, tapActivity, javaClass,
                tapUrl = tapUrl,
                notificationId = notificationId,
            )
        }
    }

    /**
     * Forgets a post the user dismissed, unless it was posted again since, and settles its
     * session's summary.
     */
    private fun onDismissed(context: Context, intent: Intent) {
        val tag = intent.getStringExtra("exact.scopedId") ?: return
        val post = intent.getLongExtra("exact.post", -1L)
        val fence = liveAlarms(context)
        synchronized(fence) {
            val posted = postedTags(context)
            if (posted.all[tag] == post) posted.edit().remove(tag).commit()
            settleSummary(context, intent.getLongExtra("exact.sessionId", -1L), intent.getLongExtra("exact.generation", -1L))
        }
    }
}

/**
 * Local reminder request for `@exact/notifications` (`local` Beta slice, LLP 1209.003 D1/D2).
 */
data class ExactLocalReminder(
    val id: String,
    val channelId: String = DEFAULT_CHANNEL_ID,
    val title: String,
    val body: String = "",
    val delayMs: Long? = null,
    val repeats: Boolean = false,
    val tapUrl: String? = null,
)

/**
 * Session-scoped Android local notifications adapter conforming directly to the
 * schema-generated `ExactNotificationsLocalSlice` interface.
 *
 * Uses `NotificationManagerCompat`, inexact `AlarmManager` scheduling (requiring no
 * `SCHEDULE_EXACT_ALARM` permission), immutable `PendingIntent` tap-to-URL routing,
 * and `ReentrantReadWriteLock` so live operations never race with `destroy()` (P12).
 */
class ExactNotificationsSession(
    private val context: Context,
    private val sessionId: Long,
    private val generation: Long,
    allowedSchemes: Set<String>,
    allowedHosts: Set<String>,
    private val tapActivityClass: Class<out Activity>,
    private val alarmReceiverClass: Class<out BroadcastReceiver> = ExactNotificationDeliveryReceiver::class.java,
) : ExactNotificationsLocalSlice {
    private val rwLock = ReentrantReadWriteLock()
    private val stateMonitor = Any()
    private val schemes = allowedSchemes.map { it.lowercase() }.toSet()
    private val hosts = allowedHosts.map { it.lowercase() }.toSet()
    private val scheduledAlarms = LinkedHashMap<String, PendingIntent>()
    private val newIntentListeners = WeakHashMap<OnNewIntentProvider, Consumer<Intent>>()
    private var destroyed = false
    private val lifecycleCallbacks: Application.ActivityLifecycleCallbacks?

    private fun attachNewIntentListener(activity: Activity) {
        if (activity.javaClass.name != tapActivityClass.name) return
        val provider = activity as? OnNewIntentProvider ?: return
        synchronized(stateMonitor) {
            if (destroyed || newIntentListeners.containsKey(provider)) return
            val listener = Consumer<Intent> { incoming ->
                rwLock.read {
                    if (destroyed) return@read
                    onNotificationTapped(context, incoming)
                }
            }
            provider.addOnNewIntentListener(listener)
            newIntentListeners[provider] = listener
        }
    }

    private fun unwrapActivity(ctx: Context): Activity? {
        var current: Context? = ctx
        while (current is ContextWrapper) {
            if (current is Activity) return current
            current = current.baseContext
        }
        return current as? Activity
    }

    init {
        ensureDefaultChannel(context)
        unwrapActivity(context)?.let { attachNewIntentListener(it) }
        val app = context.applicationContext as? Application
        if (app != null) {
            val cb = object : Application.ActivityLifecycleCallbacks {
                override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) {
                    if (activity.javaClass.name != tapActivityClass.name) return
                    attachNewIntentListener(activity)
                    rwLock.read {
                        if (destroyed) return
                        activity.intent?.let { onNotificationTapped(context, it) }
                    }
                }
                override fun onActivityStarted(activity: Activity) {
                    attachNewIntentListener(activity)
                }
                override fun onActivityResumed(activity: Activity) {
                    if (activity.javaClass.name != tapActivityClass.name) return
                    attachNewIntentListener(activity)
                    rwLock.read {
                        if (destroyed) return
                        activity.intent?.let { onNotificationTapped(context, it) }
                        synchronized(liveAlarms(context)) {
                            settleSummary(context, sessionId, generation)
                        }
                    }
                }
                override fun onActivityPaused(activity: Activity) {
                    attachNewIntentListener(activity)
                }
                override fun onActivityStopped(activity: Activity) {
                    attachNewIntentListener(activity)
                }
                override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) {}
                override fun onActivityDestroyed(activity: Activity) {
                    val provider = activity as? OnNewIntentProvider ?: return
                    val listener = synchronized(stateMonitor) { newIntentListeners.remove(provider) }
                    if (listener != null) provider.removeOnNewIntentListener(listener)
                }
            }
            app.registerActivityLifecycleCallbacks(cb)
            lifecycleCallbacks = cb
        } else {
            lifecycleCallbacks = null
        }
    }

    fun scopedId(id: String): String = "exact.$sessionId.$generation.$id"

    /** Matches the Rust `validate_tap_url` rules; raw characters are checked before parsing. */
    fun validateTapUrl(raw: String): Uri {
        val trimmed = raw.trim()
        require(trimmed.isNotEmpty() && trimmed.toByteArray(Charsets.UTF_8).size <= 2048) {
            "tapUrl must be 1..=2048 bytes"
        }
        require(trimmed.none { it.code < 0x20 || it.code == 0x7f || it == '\\' || it.isWhitespace() }) {
            "tapUrl contains whitespace, backslashes, or control characters"
        }
        val schemeSep = trimmed.indexOf("://")
        if (schemeSep >= 0) {
            val afterScheme = trimmed.substring(schemeSep + 3)
            val pathStart = afterScheme.indexOfFirst { it == '/' || it == '?' || it == '#' }
            if (pathStart >= 0 && afterScheme[pathStart] == '/') {
                val rawPath = afterScheme.substring(pathStart).substringBefore('?').substringBefore('#')
                require(!hasDotSegmentTraversal(rawPath)) {
                    "tapUrl must not contain traversal segments"
                }
            }
        }
        val uri = Uri.parse(trimmed)
        val scheme = uri.scheme?.lowercase()
            ?: throw IllegalArgumentException("tapUrl requires an explicit scheme")
        require(scheme !in setOf("javascript", "data", "file", "vbscript", "content")) {
            "tapUrl scheme $scheme is forbidden"
        }
        require(scheme in schemes) {
            "tapUrl scheme $scheme is not in session allowlist"
        }
        require(
            uri.userInfo.isNullOrEmpty() &&
                uri.encodedUserInfo.isNullOrEmpty() &&
                uri.encodedAuthority?.contains('@') != true,
        ) {
            "tapUrl authority must be a bare host without credentials"
        }
        val host = uri.host?.lowercase()
        require(!host.isNullOrBlank()) { "tapUrl requires a non-empty host" }
        require(hosts.isEmpty() || host in hosts) {
            "tapUrl host $host is outside session allowlist"
        }
        require(
            !uri.pathSegments.contains("..") &&
                !uri.pathSegments.contains(".") &&
                !hasDotSegmentTraversal(uri.encodedPath.orEmpty()),
        ) {
            "tapUrl must not contain traversal segments"
        }
        return uri
    }

    private fun hasDotSegmentTraversal(path: String): Boolean {
        for (rawSeg in path.split('/')) {
            if (rawSeg == "." || rawSeg == "..") return true
            val decoded = try {
                Uri.decode(rawSeg)
            } catch (_: Throwable) {
                return true
            }
            if (decoded == "." || decoded == ".." || decoded.contains('/') || decoded.contains('\\')) {
                return true
            }
        }
        return false
    }

    fun ensureChannel(channelId: String, name: String, importance: Int) {
        rwLock.read {
            check(!destroyed) { "ExactNotificationsSession($sessionId) is destroyed" }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
                val channel = NotificationChannel(channelId, name, importance)
                manager.createNotificationChannel(channel)
            }
        }
    }

    override suspend fun scheduleLocal(
        context: CallContext,
        args: ExactNotifications_ScheduleLocalArgs,
    ) {
        args.validate()
        check(context.sessionId == sessionId && context.generation == generation) {
            "stale lease for notifications session $sessionId"
        }
        scheduleLocal(ExactLocalReminder(id = args.id, title = args.title))
    }

    fun scheduleLocal(reminder: ExactLocalReminder) {
        require(reminder.id.isNotBlank() && reminder.id.length <= 128) {
            "reminder id must be 1..=128 characters"
        }
        val delayMsArg = reminder.delayMs
        if (delayMsArg != null) {
            require(delayMsArg >= 0L) {
                "delayMs must be non-negative"
            }
        }
        if (reminder.repeats && (delayMsArg ?: 0L) < 60_000L) {
            throw IllegalArgumentException("repeating triggers require delayMs >= 60000")
        }
        val tapUri = reminder.tapUrl?.let { validateTapUrl(it) }
        val tag = scopedId(reminder.id)

        rwLock.read {
            check(!destroyed) { "ExactNotificationsSession($sessionId) is destroyed" }
            requireDeliverable(reminder.channelId)

            val tapPending = tapPendingIntent(context, tag, tapUri?.toString(), tapActivityClass.name) {
                putExtra("exact.notificationId", reminder.id)
                putExtra("exact.sessionId", sessionId)
                putExtra("exact.generation", generation)
            }

            val delayMs = reminder.delayMs
            if (delayMs != null && delayMs > 0L) {
                val nowMs = System.currentTimeMillis()
                require(delayMs <= Long.MAX_VALUE - nowMs) {
                    "delayMs overflows trigger timestamp"
                }
                val token = UUID.randomUUID().toString()
                liveAlarms(context).edit().putString(tag, token).commit()
                val alarmIntent = Intent(context, alarmReceiverClass).apply {
                    action = DELIVER_ACTION
                    putExtra("exact.scopedId", tag)
                    putExtra("exact.token", token)
                    putExtra("exact.tapActivity", tapActivityClass.name)
                    putExtra("exact.sessionId", sessionId)
                    putExtra("exact.generation", generation)
                    putExtra("exact.id", reminder.id)
                    putExtra("exact.channelId", reminder.channelId)
                    putExtra("exact.title", reminder.title)
                    putExtra("exact.body", reminder.body)
                    if (tapUri != null) {
                        putExtra("exact.tapUrl", tapUri.toString())
                    }
                }
                val alarmPending = PendingIntent.getBroadcast(
                    context,
                    tag.hashCode(),
                    distinct(alarmIntent, tag, "alarm"),
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                )
                val alarmManager = context.getSystemService(Context.ALARM_SERVICE) as AlarmManager
                val triggerAt = nowMs + delayMs
                if (reminder.repeats) {
                    alarmManager.setInexactRepeating(
                        AlarmManager.RTC_WAKEUP,
                        triggerAt,
                        delayMs,
                        alarmPending,
                    )
                } else {
                    alarmManager.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, triggerAt, alarmPending)
                }
                synchronized(stateMonitor) {
                    scheduledAlarms[tag] = alarmPending
                }
            } else {
                val priorAlarm = synchronized(stateMonitor) { scheduledAlarms.remove(tag) }
                val notification = NotificationCompat.Builder(context, reminder.channelId)
                    .setSmallIcon(android.R.drawable.ic_dialog_info)
                    .setContentTitle(reminder.title)
                    .setContentText(reminder.body)
                    .setAutoCancel(true)
                    .setContentIntent(tapPending)
                synchronized(liveAlarms(context)) {
                    postGrouped(
                        context, tag, notification, sessionId, generation, reminder.channelId, tapActivityClass.name, alarmReceiverClass,
                        tapUrl = tapUri?.toString(),
                        notificationId = reminder.id,
                    )
                    liveAlarms(context).edit().remove(tag).commit()
                }
                if (priorAlarm != null) {
                    val alarmManager = context.getSystemService(Context.ALARM_SERVICE) as AlarmManager
                    alarmManager.cancel(priorAlarm)
                    priorAlarm.cancel()
                }
            }
        }
    }

    /**
     * Refuses before anything is stored or posted when the OS would drop the reminder: Android
     * discards a post while the app's notifications are off (on API 33+, until
     * `POST_NOTIFICATIONS` is granted), when the channel is missing or blocked, or when the
     * channel's group is blocked, and reports nothing.
     */
    private fun requireDeliverable(channelId: String) {
        check(NotificationManagerCompat.from(context).areNotificationsEnabled()) {
            "PermissionDenied: notifications are off for this app; request " +
                "android.permission.POST_NOTIFICATIONS (API 33+) or enable them in Settings"
        }
        val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val channel = manager.getNotificationChannel(channelId)
            ?: throw IllegalArgumentException("InvalidChannel: notification channel $channelId does not exist")
        check(channel.importance != NotificationManager.IMPORTANCE_NONE) {
            "PermissionDenied: notification channel $channelId is blocked; enable it in Settings"
        }
        val groupId = channel.group
        if (groupId != null) {
            check(manager.getNotificationChannelGroup(groupId)?.isBlocked != true) {
                "PermissionDenied: notification channel group $groupId for channel $channelId is blocked; enable it in Settings"
            }
        }
    }

    fun cancelLocal(id: String) {
        val tag = scopedId(id)
        rwLock.read {
            check(!destroyed) { "ExactNotificationsSession($sessionId) is destroyed" }
            val pending = synchronized(stateMonitor) { scheduledAlarms.remove(tag) }
            val fence = liveAlarms(context)
            synchronized(fence) {
                fence.edit().remove(tag).commit()
                val notifications = NotificationManagerCompat.from(context)
                notifications.cancel(tag, tag.hashCode())
                postedTags(context).edit().remove(tag).commit()
                settleSummary(context, sessionId, generation)
            }
            if (pending != null) {
                val alarmManager = context.getSystemService(Context.ALARM_SERVICE) as AlarmManager
                alarmManager.cancel(pending)
                pending.cancel()
            }
        }
    }

    override fun destroy(sessionId: Long) {
        if (sessionId != this.sessionId) return
        destroy()
    }

    fun destroy() {
        rwLock.write {
            if (destroyed) return
            destroyed = true
            lifecycleCallbacks?.let { cb ->
                (context.applicationContext as? Application)?.unregisterActivityLifecycleCallbacks(cb)
            }
            val listenersToRemove = synchronized(stateMonitor) {
                val entries = newIntentListeners.entries.map { it.key to it.value }
                newIntentListeners.clear()
                entries
            }
            for ((activity, listener) in listenersToRemove) {
                activity.removeOnNewIntentListener(listener)
            }
            val alarmsToCancel = synchronized(stateMonitor) {
                val alarms = scheduledAlarms.values.toList()
                scheduledAlarms.clear()
                alarms
            }
            // Fence and sweep under the fence's monitor: an alarm already in flight, or set by an
            // earlier process for this session, either posted (and recorded its post) before the
            // sweep or finds its token gone and posts nothing.
            val prefs = liveAlarms(context)
            val sessionPrefix = scopedId("")
            synchronized(prefs) {
                val fenced = prefs.all.keys.filter { it.startsWith(sessionPrefix) }
                prefs.edit().apply { fenced.forEach { remove(it) } }.commit()
                val posted = postedTags(context)
                val shown = posted.all.keys.filter { it.startsWith(sessionPrefix) }
                val counterKey = postCounterKey(sessionId, generation)
                posted.edit().apply {
                    shown.forEach { remove(it) }
                    remove(counterKey)
                }.commit()
                val notifications = NotificationManagerCompat.from(context)
                for (tag in fenced + shown + groupKey(sessionId, generation)) {
                    notifications.cancel(tag, tag.hashCode())
                }
            }
            val alarmManager = context.getSystemService(Context.ALARM_SERVICE) as AlarmManager
            for (pending in alarmsToCancel) {
                alarmManager.cancel(pending)
                pending.cancel()
            }
        }
    }

    companion object {
        /**
         * Retires the tapped child's recorded post and settles its session summary when the host
         * activity handles a notification tap intent. Safe if the child was re-posted since.
         */
        fun onNotificationTapped(context: Context, intent: Intent) {
            val tag = intent.getStringExtra("exact.scopedId") ?: return
            val post = intent.getLongExtra("exact.post", -1L)
            val sessionId = intent.getLongExtra("exact.sessionId", -1L)
            val generation = intent.getLongExtra("exact.generation", -1L)
            if (post <= 0L || sessionId < 0L || generation < 0L) return
            val fence = liveAlarms(context)
            synchronized(fence) {
                val posted = postedTags(context)
                if (posted.all[tag] == post) posted.edit().remove(tag).commit()
                settleSummary(context, sessionId, generation)
            }
        }
    }
}

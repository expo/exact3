package exact.modules.exact_notifications

import android.app.Activity
import android.app.AlarmManager
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import exact.runtime.CallContext
import java.util.UUID
import java.util.concurrent.locks.ReentrantReadWriteLock
import kotlin.concurrent.read
import kotlin.concurrent.write

private const val DELIVER_ACTION = "exact.modules.exact_notifications.DELIVER"
private const val DEFAULT_CHANNEL_ID = "default"
private const val LIVE_ALARMS_PREFS = "exact.modules.exact_notifications.live"

/**
 * The delivery fence: scoped tag -> token of the alarm that may still post it. It lives in
 * app-private storage rather than process memory because an alarm can fire in a later process,
 * and a reminder cancelled or torn down in an earlier one must not post. Keys are scoped tags
 * (`exact.<session>.<generation>.<id>`), so each session reads and clears only its own.
 *
 * The receiver's final token check and its post, and a session's token removal and sweep, run
 * under the monitor of this preferences instance, which `getSharedPreferences` returns once per
 * name per process. So once `cancelLocal` or `destroy()` returns, none of its alarms posts.
 */
private fun liveAlarms(context: Context) = context.getSharedPreferences(LIVE_ALARMS_PREFS, Context.MODE_PRIVATE)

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

/** Immutable tap intent: a validated URL opens in this app, otherwise the tap Activity. */
private fun tapPendingIntent(
    context: Context,
    requestCode: Int,
    tapUrl: String?,
    tapActivityClassName: String,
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
        intent,
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )
}

/**
 * Posts a reminder when its alarm fires, only while the alarm's token is still live. The
 * package's `AndroidManifest.xml` declares it with `android:exported="false"`; only this
 * package's immutable alarm `PendingIntent` reaches it, and the tap URL it carries was validated
 * against the session allowlist when scheduled.
 */
open class ExactNotificationDeliveryReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != DELIVER_ACTION) return
        val tag = intent.getStringExtra("exact.scopedId") ?: return
        val token = intent.getStringExtra("exact.token") ?: return
        val tapActivity = intent.getStringExtra("exact.tapActivity") ?: return
        val fence = liveAlarms(context)
        if (fence.getString(tag, null) != token) return
        ensureDefaultChannel(context)
        val requestCode = tag.hashCode()
        val tap = tapPendingIntent(context, requestCode, intent.getStringExtra("exact.tapUrl"), tapActivity) {
            putExtra("exact.notificationId", intent.getStringExtra("exact.id"))
            putExtra("exact.sessionId", intent.getLongExtra("exact.sessionId", -1L))
            putExtra("exact.generation", intent.getLongExtra("exact.generation", -1L))
        }
        val notification = NotificationCompat.Builder(
            context,
            intent.getStringExtra("exact.channelId") ?: DEFAULT_CHANNEL_ID,
        )
            .setSmallIcon(android.R.drawable.ic_dialog_info)
            .setContentTitle(intent.getStringExtra("exact.title"))
            .setContentText(intent.getStringExtra("exact.body"))
            .setAutoCancel(true)
            .setContentIntent(tap)
            .build()
        synchronized(fence) {
            if (fence.getString(tag, null) != token) return
            NotificationManagerCompat.from(context).notify(tag, requestCode, notification)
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
    private val deliveredTags = LinkedHashSet<String>()
    private var destroyed = false

    init {
        ensureDefaultChannel(context)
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
        require(!uri.pathSegments.contains("..")) {
            "tapUrl must not contain traversal segments"
        }
        return uri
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
        if (reminder.repeats && (reminder.delayMs ?: 0L) < 60_000L) {
            throw IllegalArgumentException("repeating triggers require delayMs >= 60000")
        }
        val tapUri = reminder.tapUrl?.let { validateTapUrl(it) }
        val tag = scopedId(reminder.id)
        val requestCode = tag.hashCode()

        rwLock.read {
            check(!destroyed) { "ExactNotificationsSession($sessionId) is destroyed" }
            requireDeliverable(reminder.channelId)

            val tapPending = tapPendingIntent(context, requestCode, tapUri?.toString(), tapActivityClass.name) {
                putExtra("exact.notificationId", reminder.id)
                putExtra("exact.sessionId", sessionId)
                putExtra("exact.generation", generation)
            }

            val delayMs = reminder.delayMs
            if (delayMs != null && delayMs > 0L) {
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
                    requestCode,
                    alarmIntent,
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                )
                val alarmManager = context.getSystemService(Context.ALARM_SERVICE) as AlarmManager
                val triggerAt = System.currentTimeMillis() + delayMs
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
                val notification = NotificationCompat.Builder(context, reminder.channelId)
                    .setSmallIcon(android.R.drawable.ic_dialog_info)
                    .setContentTitle(reminder.title)
                    .setContentText(reminder.body)
                    .setAutoCancel(true)
                    .setContentIntent(tapPending)
                    .build()
                NotificationManagerCompat.from(context).notify(tag, requestCode, notification)
                synchronized(stateMonitor) {
                    deliveredTags.add(tag)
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
            val pending = synchronized(stateMonitor) {
                deliveredTags.remove(tag)
                scheduledAlarms.remove(tag)
            }
            val fence = liveAlarms(context)
            synchronized(fence) {
                fence.edit().remove(tag).commit()
                NotificationManagerCompat.from(context).cancel(tag, tag.hashCode())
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
            val (alarmsToCancel, tagsToCancel) = synchronized(stateMonitor) {
                val alarms = scheduledAlarms.values.toList()
                val tags = scheduledAlarms.keys + deliveredTags
                scheduledAlarms.clear()
                deliveredTags.clear()
                alarms to tags
            }
            // Fence and sweep under the fence's monitor: an alarm already in flight, or set by an
            // earlier process for this session, either posted before the sweep or finds its
            // token gone and posts nothing.
            val prefs = liveAlarms(context)
            val sessionPrefix = scopedId("")
            synchronized(prefs) {
                val fenced = prefs.all.keys.filter { it.startsWith(sessionPrefix) }
                prefs.edit().apply { fenced.forEach { remove(it) } }.commit()
                val notifications = NotificationManagerCompat.from(context)
                for (tag in tagsToCancel + fenced) {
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
}

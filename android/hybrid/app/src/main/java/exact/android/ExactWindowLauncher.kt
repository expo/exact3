package exact.android

import android.app.ActivityManager
import android.content.Context
import android.content.Intent
import android.os.Bundle

/**
 * Multi-window intent routing for [ExactActivity] (`LLP 1212.003` D3): reuses existing
 * target windows when present, launches adjacent secondary tasks with minted internal
 * tokens, and closes non-primary windows on demand.
 */
internal fun dispatchWindowIntents(
    activity: ExactActivity,
    intents: Array<String>,
    appHandle: Long,
    isPrimaryWindow: Boolean,
) {
    var i = 0
    while (i + 3 < intents.size) {
        val kind = intents[i]
        val url = intents[i + 1]
        val target = intents[i + 2]
        val flag = intents[i + 3] == "1"
        i += 4
        if (kind == "open" && url.isNotEmpty()) {
            val appHost = activity.application as? ExactAppHost
            var reused = false
            if (flag && target.isNotEmpty() && appHandle != 0L && appHost != null) {
                val existingSid = try {
                    Native.appFindWindowByTarget(appHandle, target)
                } catch (_: UnsatisfiedLinkError) {
                    0L
                }
                val sibling = if (existingSid != 0L) appHost.findActivity(existingSid) else null
                if (sibling != null) {
                    reused = true
                    activity.postOwnerResult {
                        raiseTaskToFront(activity, sibling.taskId)
                        sibling.deliverReuseUrl(url)
                    }
                }
            }
            if (!reused) {
                activity.postOwnerResult { launchSecondaryWindow(activity, url) }
            }
        } else if (kind == "close" && !isPrimaryWindow) {
            activity.postOwnerResult { activity.finishAndRemoveTask() }
        }
    }
}

private fun raiseTaskToFront(activity: ExactActivity, targetTaskId: Int) {
    val am = activity.getSystemService(Context.ACTIVITY_SERVICE) as? ActivityManager ?: return
    for (task in am.appTasks) {
        if (task.taskInfo?.taskId == targetTaskId) {
            task.moveToFront()
            return
        }
    }
}

private fun launchSecondaryWindow(activity: ExactActivity, url: String) {
    val appHost = activity.application as? ExactAppHost ?: return
    val token = appHost.mintInternalLaunchToken() ?: return
    val launch = Intent(activity, ExactActivity::class.java).apply {
        putExtra(ExactActivity.EXTRA_INTERNAL_TOKEN, token)
        putExtra(ExactActivity.EXTRA_EXACT_URL, url)
        putExtra(ExactActivity.EXTRA_EXACT_ROOTED, true)
        var flags = Intent.FLAG_ACTIVITY_NEW_DOCUMENT or Intent.FLAG_ACTIVITY_MULTIPLE_TASK
        if (activity.isInMultiWindowMode || activity.resources.configuration.smallestScreenWidthDp >= 600) {
            flags = flags or Intent.FLAG_ACTIVITY_LAUNCH_ADJACENT
        }
        addFlags(flags)
    }
    activity.startActivity(launch)
}

internal data class LaunchSpec(
    val isPrimary: Boolean,
    val isRooted: Boolean,
    val initialUrl: String,
)

/**
 * Validate launch Intent extras on an exported Activity (`LLP 1241`).
 *
 * Internal multi-window extras (`exact_url`, `exact_rooted`) are honored ONLY when the
 * Intent carries a single-use random token minted by this process's [ExactAppHost].
 * External callers can only supply an ACTION_VIEW link to the app's route table.
 */
internal fun resolveLaunchIntent(
    intent: Intent?,
    savedInstanceState: Bundle?,
    appHost: ExactAppHost?,
): LaunchSpec {
    val savedPrimary = savedInstanceState != null && savedInstanceState.containsKey("exact_primary")
    val savedRooted = savedInstanceState != null && savedInstanceState.containsKey("exact_rooted")
    val trustedInternal = intent != null &&
        appHost?.consumeInternalLaunchToken(intent.getStringExtra(ExactActivity.EXTRA_INTERNAL_TOKEN)) == true
    val rooted = when {
        savedRooted -> savedInstanceState.getBoolean("exact_rooted")
        trustedInternal -> intent.getBooleanExtra(ExactActivity.EXTRA_EXACT_ROOTED, false)
        else -> false
    }
    val primary = when {
        savedPrimary -> savedInstanceState.getBoolean("exact_primary")
        else -> !rooted
    }
    val url = when {
        trustedInternal -> sanitizeInternalUrl(intent.getStringExtra(ExactActivity.EXTRA_EXACT_URL)) ?: "/"
        else -> extractActionViewRouteUrl(intent, restored = savedInstanceState != null) ?: "/"
    }
    return LaunchSpec(isPrimary = primary, isRooted = rooted, initialUrl = url)
}

/**
 * Validate `onNewIntent` delivery: accept `exact_url` only with a valid internal launch
 * token, or fall back to an external `ACTION_VIEW` deep-link URI.
 */
internal fun resolveNewIntentUrl(intent: Intent?, appHost: ExactAppHost?): String? {
    if (intent == null) return null
    if (appHost?.consumeInternalLaunchToken(intent.getStringExtra(ExactActivity.EXTRA_INTERNAL_TOKEN)) == true) {
        return sanitizeInternalUrl(intent.getStringExtra(ExactActivity.EXTRA_EXACT_URL))
    }
    return extractActionViewRouteUrl(intent)
}

private fun sanitizeInternalUrl(raw: String?): String? {
    if (raw.isNullOrEmpty()) return null
    return if (raw.startsWith('/')) raw else null
}

private fun extractActionViewRouteUrl(intent: Intent?, restored: Boolean = false): String? {
    if (intent == null || intent.action != Intent.ACTION_VIEW) return null
    val uri = intent.data ?: return null
    val scheme = uri.scheme?.lowercase() ?: return null
    if (scheme != "https" && scheme != "http") {
        return exactProtocolRoute(uri.toString(), exactProtocolTemplate(scheme), restored)
    }
    val path = uri.encodedPath?.takeIf { it.startsWith('/') } ?: "/"
    val query = uri.encodedQuery
    return if (query.isNullOrEmpty()) path else "$path?$query"
}

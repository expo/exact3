package exact.android

import android.app.Activity
import android.app.ActivityManager
import android.content.Context
import android.content.Intent
import android.os.Bundle

/**
 * Launch intent, secondary-window launch, and `onNewIntent` routing helpers extracted from
 * [ExactActivity] to preserve per-file line caps.
 */
internal object ExactIntentRouting {
    fun raiseTaskToFront(activity: Activity, targetTaskId: Int) {
        val am = activity.getSystemService(Context.ACTIVITY_SERVICE) as? ActivityManager ?: return
        for (task in am.appTasks) {
            if (task.taskInfo?.taskId == targetTaskId) {
                task.moveToFront()
                return
            }
        }
    }

    fun launchSecondaryWindow(activity: Activity, url: String) {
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

    fun resolveLaunchIntent(
        intent: Intent?,
        savedInstanceState: Bundle?,
        appHost: ExactAppHost?,
    ): ExactActivity.LaunchSpec {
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
            else -> extractActionViewRouteUrl(intent) ?: "/"
        }
        return ExactActivity.LaunchSpec(isPrimary = primary, isRooted = rooted, initialUrl = url)
    }

    fun resolveNewIntentUrl(intent: Intent?, appHost: ExactAppHost?): String? {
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

    private fun extractActionViewRouteUrl(intent: Intent?): String? {
        if (intent == null || intent.action != Intent.ACTION_VIEW) return null
        val uri = intent.data ?: return null
        val scheme = uri.scheme?.lowercase() ?: return null
        if (scheme != "https" && scheme != "http") return null
        val path = uri.encodedPath?.takeIf { it.startsWith('/') } ?: "/"
        val query = uri.encodedQuery
        return if (query.isNullOrEmpty()) path else "$path?$query"
    }
}

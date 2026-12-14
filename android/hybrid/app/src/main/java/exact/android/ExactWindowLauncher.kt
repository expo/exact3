package exact.android

import android.app.ActivityManager
import android.content.Context
import android.content.Intent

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

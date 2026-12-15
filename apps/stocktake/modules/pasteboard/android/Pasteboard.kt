package exact.local.pasteboard

import android.content.ClipData
import android.content.ClipboardManager
import exact.android.ExactModuleContext

suspend fun copyLabel(context: ExactModuleContext, text: String): Boolean {
    val clipboard = context.androidContext?.getSystemService(ClipboardManager::class.java)
        ?: return false
    clipboard.setPrimaryClip(ClipData.newPlainText("Product code", text))
    return true
}

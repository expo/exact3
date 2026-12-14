package exact.modules.exact_clipboard

import android.content.ClipData
import android.content.ClipboardManager

/** The Android pasteboard edge shared by the package and the Contract text-only product. */
internal fun writeClipboardText(manager: ClipboardManager, text: String) {
    manager.setPrimaryClip(ClipData.newPlainText("exact-clipboard", text))
}

package exact.local.item_code

import exact.android.ExactModuleContext

suspend fun normalize(context: ExactModuleContext, value: String): String =
    buildString {
        for (ch in value.trim()) append(if (ch in 'a'..'z') ch.uppercaseChar() else ch)
    }

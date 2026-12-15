package exact.local.other

import exact.android.ExactModuleContext

suspend fun read(context: ExactModuleContext, label: String): String = "TS " + label

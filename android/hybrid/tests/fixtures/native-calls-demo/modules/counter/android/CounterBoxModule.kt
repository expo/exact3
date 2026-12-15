package exact.local.counter

import exact.android.ExactModuleContext

suspend fun read(context: ExactModuleContext, label: String): String = "Hello $label"

suspend fun samples(context: ExactModuleContext, emit: suspend (String) -> Unit): String {
    emit("First")
    emit("Second")
    return "Finished"
}

suspend fun openPicker(context: ExactModuleContext): String {
    val request = android.content.Intent(android.content.Intent.ACTION_OPEN_DOCUMENT).apply {
        type = "image/*"
        addCategory(android.content.Intent.CATEGORY_OPENABLE)
    }
    val result = context.present(request)
    return if (result.resultCode == android.app.Activity.RESULT_OK) "Selected" else "Cancelled"
}

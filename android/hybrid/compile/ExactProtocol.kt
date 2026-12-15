package exact.android

// Compile the host against this signature. Only the app's generated ExactProtocolKt
// is linked into the APK, so each app supplies its own declared routes.
@Suppress("UNUSED_PARAMETER")
internal fun exactProtocolTemplate(scheme: String): String? = error("Missing protocol routes")

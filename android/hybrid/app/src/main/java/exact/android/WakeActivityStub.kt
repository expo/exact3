package exact.android.power

import exact.android.Native
import exact.android.orientation.ScreenActivity

// The ordinary activity calls Native.takeDelta directly, preserving its compiled code.
internal const val SCREEN_WAKE = false

typealias WakeActivity = ScreenActivity

internal fun WakeActivity.takeWakeDelta(handle: Long): ByteArray? = Native.takeDelta(handle)

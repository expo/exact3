package exact.local.stock

import android.content.Context
import exact.android.ExactModuleContext

suspend fun tally(context: ExactModuleContext, code: String, change: String): Count {
    val prefs = checkNotNull(context.androidContext)
        .getSharedPreferences("stock-v1", Context.MODE_PRIVATE)
    require(change == "list" || code.matches(Regex("[a-zA-Z0-9._-]{1,48}")))
    return synchronized(prefs) {
        val counts = prefs.all.mapValues { it.value as Int }.toSortedMap()
        val before = counts[code] ?: 0
        val after = when (change) {
            "add" -> Math.addExact(before, 1)
            "remove" -> maxOf(before - 1, 0)
            "list" -> 0
            else -> error("Unknown stock change")
        }
        if (before != after) {
            if (after == 0) {
                counts.remove(code)
                prefs.edit().remove(code).apply()
            } else {
                counts[code] = after
                prefs.edit().putInt(code, after).apply()
            }
        }
        Count(
            code = code,
            quantity = after.toString(),
            total = counts.values.sumOf { it.toLong() }.toString(),
            summary = counts.entries.joinToString("\n") { "${it.key}  ·  ${it.value}" },
        )
    }
}

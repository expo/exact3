package exact.android

import java.net.URLEncoder

internal fun exactProtocolRoute(raw: String, template: String?, restored: Boolean): String? {
    if (restored || template == null) return null
    // Match encodeURIComponent, including its unescaped punctuation.
    val encoded = URLEncoder.encode(raw, "UTF-8")
        .replace("+", "%20")
        .replace("%21", "!")
        .replace("%27", "'")
        .replace("%28", "(")
        .replace("%29", ")")
        .replace("%7E", "~")
    return template.replace("%s", encoded)
}

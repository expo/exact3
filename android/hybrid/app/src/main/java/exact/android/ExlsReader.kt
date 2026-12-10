package exact.android

import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.CodingErrorAction

/**
 * Pure-Kotlin fail-closed `EXLS` v1 launch manifest reader (`LLP 1240.002` D3, `P13`, `P18`).
 *
 * Allows `ExactActivity.onCreate()` to fire route-independent, guard-safe launch requests
 * BEFORE `Native.ensureLoaded()` runs `System.loadLibrary("exact_android")`, overlapping
 * DNS + TCP + TLS + first HTTP RTT with JNI loading and Activity creation.
 */
object ExlsReader {
    private const val MAX_BYTES = 65_536
    private const val MAX_ROWS = 8
    private const val MAX_HEADERS = 16
    private const val MAX_BODY_BYTES = 32_768
    private const val FLAG_HAS_ROUTE_GUARDS = 1
    private const val FLAG_HAS_ROUTE_DEPENDENT = 2

    data class Row(
        val method: String,
        val url: String,
        val headers: List<Pair<String, String>>,
        val body: ByteArray,
    )

    data class Manifest(
        val flags: Int,
        val planSha256Prefix: ByteArray,
        val preUrlRows: List<Row>,
    ) {
        val hasRouteGuards: Boolean get() = (flags and FLAG_HAS_ROUTE_GUARDS) != 0
        val hasRouteDependent: Boolean get() = (flags and FLAG_HAS_ROUTE_DEPENDENT) != 0
    }

    fun decode(bytes: ByteArray, allowCleartextHttp: Boolean): Manifest? {
        if (bytes.size < 17 || bytes.size > MAX_BYTES) return null
        if (bytes[0] != 'E'.code.toByte() || bytes[1] != 'X'.code.toByte() ||
            bytes[2] != 'L'.code.toByte() || bytes[3] != 'S'.code.toByte()
        ) {
            return null
        }
        val buf = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
        buf.position(4)
        val version = buf.short.toInt() and 0xFFFF
        if (version != 1) return null
        val flags = buf.short.toInt() and 0xFFFF
        if ((flags and (FLAG_HAS_ROUTE_GUARDS or FLAG_HAS_ROUTE_DEPENDENT).inv()) != 0) return null
        val prefix = ByteArray(8)
        buf.get(prefix)
        val count = buf.get().toInt() and 0xFF
        if (count > MAX_ROWS) return null

        fun readStr(): String? {
            if (buf.remaining() < 2) return null
            val len = buf.short.toInt() and 0xFFFF
            if (len > buf.remaining()) return null
            val raw = ByteArray(len)
            buf.get(raw)
            return try {
                Charsets.UTF_8.newDecoder()
                    .onMalformedInput(CodingErrorAction.REPORT)
                    .onUnmappableCharacter(CodingErrorAction.REPORT)
                    .decode(ByteBuffer.wrap(raw))
                    .toString()
            } catch (_: Throwable) {
                null
            }
        }

        val rows = ArrayList<Row>(count)
        repeat(count) {
            val method = readStr() ?: return null
            if (method != "GET" && method != "POST") return null
            val url = readStr() ?: return null
            if (!isAllowedUrl(url, allowCleartextHttp)) return null
            if (buf.remaining() < 1) return null
            val hcount = buf.get().toInt() and 0xFF
            if (hcount > MAX_HEADERS) return null
            val headers = ArrayList<Pair<String, String>>(hcount)
            repeat(hcount) {
                val k = readStr() ?: return null
                val v = readStr() ?: return null
                if (!isValidHeader(k, v)) return null
                headers.add(k to v)
            }
            if (buf.remaining() < 4) return null
            val blen = buf.int
            if (blen < 0 || blen > MAX_BODY_BYTES || blen > buf.remaining()) return null
            val body = ByteArray(blen)
            if (blen > 0) buf.get(body)
            rows.add(Row(method, url, headers, body))
        }
        if (buf.remaining() != 0) return null
        return Manifest(flags, prefix, rows)
    }

    internal fun isAllowedUrl(url: String, allowCleartextHttp: Boolean): Boolean {
        if (url.isEmpty()) return false
        for (ch in url) {
            val c = ch.code
            if (c < 0x21 || c == 0x7F || ch == '\\') return false
        }
        val schemeEnd = url.indexOf("://")
        if (schemeEnd <= 0) return false
        val scheme = url.substring(0, schemeEnd).lowercase()
        if (scheme != "https" && scheme != "http") return false
        val afterScheme = url.substring(schemeEnd + 3)
        var authEnd = afterScheme.length
        for (i in afterScheme.indices) {
            val ch = afterScheme[i]
            if (ch == '/' || ch == '?' || ch == '#') {
                authEnd = i
                break
            }
        }
        val authority = afterScheme.substring(0, authEnd)
        if (authority.isEmpty() || authority.indexOf('@') >= 0) return false
        val host = if (authority.startsWith("[")) {
            val close = authority.indexOf(']')
            if (close <= 1) return false
            val ipv6 = authority.substring(1, close)
            val rest = authority.substring(close + 1)
            if (rest.isNotEmpty()) {
                if (!rest.startsWith(":") || !isValidPort(rest.substring(1))) return false
            }
            ipv6
        } else {
            if (authority.indexOf('[') >= 0 || authority.indexOf(']') >= 0) return false
            val colon = authority.indexOf(':')
            if (colon >= 0) {
                if (!isValidPort(authority.substring(colon + 1))) return false
                authority.substring(0, colon)
            } else {
                authority
            }
        }
        if (host.isEmpty()) return false
        val uri = try {
            java.net.URI(url)
        } catch (_: Throwable) {
            return false
        }
        val parsedScheme = uri.scheme?.lowercase() ?: return false
        val parsedHost = uri.host ?: return false
        if (uri.rawUserInfo != null || parsedScheme != scheme) return false
        val normalizedHost = parsedHost.removeSurrounding("[", "]").trimEnd('.').lowercase()
        val expectedHost = host.trimEnd('.').lowercase()
        if (normalizedHost.isEmpty() || normalizedHost != expectedHost) return false
        if (parsedScheme == "https") return true
        if (allowCleartextHttp) return true
        return normalizedHost == "localhost" || normalizedHost == "127.0.0.1" || normalizedHost == "::1"
    }

    private fun isValidPort(port: String): Boolean {
        if (port.isEmpty() || port.length > 5) return false
        for (ch in port) {
            if (ch !in '0'..'9') return false
        }
        val value = port.toIntOrNull() ?: return false
        return value in 0..65535
    }

    private fun isValidHeader(name: String, value: String): Boolean {
        if (name.isEmpty()) return false
        for (ch in name) {
            val ok = ch in 'a'..'z' || ch in 'A'..'Z' || ch in '0'..'9' ||
                ch in "!#$%&'*+-.^_`|~"
            if (!ok) return false
        }
        for (ch in value) {
            if (ch == '\u0000' || ch == '\r' || ch == '\n') return false
        }
        val lower = name.lowercase()
        if (lower.startsWith("proxy-") || lower.startsWith("sec-")) return false
        return lower !in setOf(
            "connection", "content-length", "cookie", "host", "keep-alive",
            "origin", "referer", "set-cookie", "te", "trailer",
            "transfer-encoding", "upgrade", "via",
        )
    }
}

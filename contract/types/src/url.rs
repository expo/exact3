//! Cross-host URL-scheme admission table (LLP 1191 D2.4, LLP 1172.013 E6).
//!
//! Shared by static web publication, live emitted web guards (`routeHref`, `$href`,
//! `$image`, `safeHref`), and native host sinks so URL policy never disagrees across
//! targets.

/// Strict base64 raster `data:` URL prefixes admitted on [`UrlSink::ImageSrc`].
pub const RASTER_DATA_IMAGE_PREFIXES: &[&str] = &[
    "data:image/png;base64,",
    "data:image/jpeg;base64,",
    "data:image/webp;base64,",
    "data:image/gif;base64,",
];

/// JS regex alternation matching [`RASTER_DATA_IMAGE_PREFIXES`] (case-insensitive).
pub const RASTER_DATA_IMAGE_PATTERN: &str = r"data:image\/(?:png|jpeg|webp|gif);base64,";

/// The HTML/SVG attribute or host sink receiving a URL string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UrlSink {
    /// HTML anchor/link `href` or navigation target.
    Href,
    /// Raster image `src` sink.
    ImageSrc,
    /// HTML `<video>` / `<audio>` `src` sink.
    MediaSrc,
    /// SVG `<use href>` or `<image href>` sink.
    SvgHref,
}

/// Named reason why a URL value was refused by [`admit_url_scheme`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UrlRefusal {
    /// Scheme is unconditionally forbidden (`javascript`, `vbscript`) even if
    /// listed as a declared custom scheme.
    ForbiddenScheme(&'static str),
    /// A `data:` URL was passed to a non-raster sink or with a non-allow-listed MIME type.
    DisallowedDataUrl,
    /// A scheme-relative URL (`//`, `/\`, `\/`, `\\`) was refused.
    SchemeRelative,
    /// The URL uses a scheme outside the sink's built-in and declared custom allow-list.
    UndeclaredScheme(String),
    /// The raw URL contains an ASCII or Unicode control character.
    ControlCharacter,
}

/// Validates RFC 3986 scheme syntax (`ALPHA *( ALPHA / DIGIT / "+" / "-" / "." )`).
fn valid_scheme_ident(s: &str) -> bool {
    let mut bytes = s.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

/// Returns the normalized, deduplicated list of admitted schemes for `sink` plus
/// validated `declared_custom_schemes`, unconditionally excluding `javascript`,
/// `vbscript`, and `data`.
pub fn allowed_schemes(sink: UrlSink, declared_custom_schemes: &[&str]) -> Vec<String> {
    let mut allowed: Vec<String> = match sink {
        UrlSink::ImageSrc | UrlSink::MediaSrc => vec!["http".into(), "https".into()],
        UrlSink::Href | UrlSink::SvgHref => {
            vec!["http".into(), "https".into(), "mailto".into(), "tel".into()]
        }
    };
    for &scheme in declared_custom_schemes {
        let lower = scheme.to_ascii_lowercase();
        if valid_scheme_ident(&lower)
            && !matches!(lower.as_str(), "javascript" | "vbscript" | "data")
            && !allowed.contains(&lower)
        {
            allowed.push(lower);
        }
    }
    allowed
}

/// Escapes RFC 3986 scheme characters that are JS RegExp metacharacters (`+`, `.`)
/// so a declared custom scheme such as `java+script` or `a.b` matches only literally.
fn escape_scheme_regex(scheme: &str) -> String {
    let mut out = String::with_capacity(scheme.len());
    for c in scheme.chars() {
        if matches!(
            c,
            '+' | '.' | '*' | '?' | '^' | '$' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '\\'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Formats [`allowed_schemes`] as a compact case-insensitive JS alternation
/// (e.g., `https?|mailto|tel` or `https?`) for runtime URL guards.
pub fn allowed_schemes_pattern(sink: UrlSink, declared_custom_schemes: &[&str]) -> String {
    let schemes = allowed_schemes(sink, declared_custom_schemes);
    if schemes.len() >= 2 && schemes[0] == "http" && schemes[1] == "https" {
        let mut parts = vec!["https?".to_owned()];
        parts.extend(schemes.into_iter().skip(2).map(|s| escape_scheme_regex(&s)));
        parts.join("|")
    } else {
        schemes
            .into_iter()
            .map(|s| escape_scheme_regex(&s))
            .collect::<Vec<_>>()
            .join("|")
    }
}

/// Checks URL-scheme admission after rejecting control characters, trimming
/// leading/trailing ASCII whitespace, and ASCII-case-folding the scheme.
///
/// - Unconditionally refuses scheme-relative URLs (`//`, `/\`, `\/`, `\\`) after
///   mapping `\` to `/` per WHATWG special-URL parsing.
/// - Allows relative paths (`/foo`, `./`, `../`, `?`, `#`).
/// - Allows `http`, `https`, `mailto`, `tel` on `Href`/`SvgHref` or `http`, `https`
///   on `ImageSrc`, plus explicitly declared custom schemes.
/// - Unconditionally refuses `javascript:` and `vbscript:` even if declared as
///   custom schemes.
/// - Rejects `data:` on `Href` and `SvgHref`; on `ImageSrc`, allows only non-SVG
///   raster image data URLs (`png`, `jpeg`, `webp`, `gif`).
pub fn admit_url_scheme(
    raw: &str,
    sink: UrlSink,
    declared_custom_schemes: &[&str],
) -> Result<(), UrlRefusal> {
    if raw.chars().any(|c| c.is_control()) {
        return Err(UrlRefusal::ControlCharacter);
    }
    let trimmed = raw.trim_matches(' ');
    if trimmed.is_empty() {
        return Ok(());
    }
    let first_two: Vec<char> = trimmed
        .chars()
        .take(2)
        .map(|c| if c == '\\' { '/' } else { c })
        .collect();
    if first_two.len() == 2 && first_two[0] == '/' && first_two[1] == '/' {
        return Err(UrlRefusal::SchemeRelative);
    }
    if first_two.first() == Some(&'/') || trimmed.starts_with('?') || trimmed.starts_with('#') {
        return Ok(());
    }
    let scheme_end = trimmed.find([':', '/', '\\', '?', '#']);
    let Some(colon) = scheme_end.filter(|&i| trimmed.as_bytes()[i] == b':') else {
        return Ok(());
    };
    let scheme = trimmed[..colon].to_ascii_lowercase();
    match scheme.as_str() {
        "javascript" => Err(UrlRefusal::ForbiddenScheme("javascript")),
        "vbscript" => Err(UrlRefusal::ForbiddenScheme("vbscript")),
        "data" => {
            if sink == UrlSink::ImageSrc {
                let lower = trimmed.to_ascii_lowercase();
                if RASTER_DATA_IMAGE_PREFIXES
                    .iter()
                    .any(|prefix| lower.starts_with(prefix))
                {
                    return Ok(());
                }
            }
            Err(UrlRefusal::DisallowedDataUrl)
        }
        "http" | "https" => Ok(()),
        "mailto" | "tel" if !matches!(sink, UrlSink::ImageSrc | UrlSink::MediaSrc) => Ok(()),
        other => {
            if declared_custom_schemes
                .iter()
                .any(|s| valid_scheme_ident(s) && s.eq_ignore_ascii_case(other))
            {
                return Ok(());
            }
            Err(UrlRefusal::UndeclaredScheme(scheme))
        }
    }
}

/// Generates the emitted JS runtime `safeHref` helper from the same policy as
/// [`admit_url_scheme`], including validated declared custom schemes while
/// unconditionally refusing `javascript:`, `vbscript:`, `data:`, control chars,
/// and scheme-relative (`//`, `/\`, `\/`, `\\`) URLs. Returns `null` on refusal
/// and the ASCII-space-trimmed URL (including `""` for blank relative URLs) on admission.
pub fn runtime_safe_href_js(declared_custom_schemes: &[&str]) -> String {
    let list = allowed_schemes(UrlSink::Href, declared_custom_schemes)
        .iter()
        .map(|s| format!("'{s}'"))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "function safeHref(raw){{if(typeof raw!=='string'||/\\p{{Cc}}/u.test(raw))return null;const s=raw.replace(/^ +| +$/g,'');if(!s)return '';const n=s.replace(/\\\\/g,'/');if(n.startsWith('//'))return null;if(n[0]==='/'||s[0]==='?'||s[0]==='#')return s;const m=/^([^/?#\\\\:]*):/.exec(s);if(!m)return s;if(!/^[A-Za-z][A-Za-z0-9+.-]*$/.test(m[1]))return null;const sc=m[1].replace(/[A-Z]/g,c=>String.fromCharCode(c.charCodeAt(0)+32));return [{list}].includes(sc)?s:null;}}"
    )
}

/// Extract and normalize `scheme://host[:port]` (lowercased, default `:80`/`:443`
/// stripped) from the literal head of `url` before any `{...}` interpolation, or
/// explain why the head names no valid HTTP(S) origin (`LLP 1223.002` D4).
pub fn normalize_http_origin(url: &str) -> Result<String, String> {
    let head = &url[..url.find('{').unwrap_or(url.len())];
    let (scheme, rest) = head
        .split_once("://")
        .ok_or("the URL is absolute: `https://host/path`")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return Err(format!(
            "the URL's scheme is `https` or `http`, not `{scheme}`"
        ));
    }
    // The authority ends at a path, a query or a fragment, or at the end of
    // a URL with no `{…}` at all (`https://api.example.com`).
    let end = match rest.find(['/', '?', '#']) {
        Some(end) => end,
        None if head.len() == url.len() => rest.len(),
        None => {
            return Err(
                "the URL's origin is written out, before any `{…}`: `https://host/{id}`, not `https://{host}/…`"
                    .into(),
            )
        }
    };
    let authority = &rest[..end];
    if authority.is_empty() {
        return Err("the URL names no host".into());
    }
    if authority.contains('@') {
        return Err("the URL has no user or password".into());
    }
    if authority.contains(char::is_whitespace) || authority.contains('\\') {
        return Err("the URL's host has a space or `\\`".into());
    }
    let authority = authority.to_ascii_lowercase();
    let authority = match (scheme.as_str(), authority.rsplit_once(':')) {
        ("https", Some((host, "443"))) | ("http", Some((host, "80"))) => host.to_string(),
        _ => authority,
    };
    Ok(format!("{scheme}://{authority}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_table_refuses_javascript_custom_bypass_and_scheme_relative() {
        let custom = &["javascript", "vbscript", "data", "myapp"];
        for bad in [
            "javascript:alert(1)",
            " JAVASCRIPT:alert(1)",
            "\tJaVaScRiPt:alert(1)",
            "java\tscript:alert(1)",
            "vbscript:msgbox(1)",
            "data:text/html,<script>alert(1)</script>",
            "data:image/svg+xml,<svg onload=alert(1)>",
            "//evil.example/phish",
            "/\\evil.example/phish",
            "\\/evil.example/phish",
            "\\\\evil.example/phish",
            "  //evil.example",
        ] {
            assert!(
                admit_url_scheme(bad, UrlSink::Href, custom).is_err(),
                "{bad}"
            );
            assert!(
                admit_url_scheme(bad, UrlSink::SvgHref, custom).is_err(),
                "{bad}"
            );
        }
        assert!(admit_url_scheme("myapp://open/1", UrlSink::Href, custom).is_ok());
        assert_eq!(
            allowed_schemes_pattern(UrlSink::Href, &[]),
            "https?|mailto|tel"
        );
        assert_eq!(
            allowed_schemes_pattern(UrlSink::Href, custom),
            "https?|mailto|tel|myapp"
        );
        assert_eq!(
            allowed_schemes_pattern(UrlSink::Href, &["java+script", "vb+script", "a.b"]),
            r"https?|mailto|tel|java\+script|vb\+script|a\.b"
        );
        assert_eq!(allowed_schemes_pattern(UrlSink::ImageSrc, &[]), "https?");
        assert!(admit_url_scheme("data:image/png;base64,AA==", UrlSink::ImageSrc, &[]).is_ok());
        assert!(admit_url_scheme("data:image/png,raw", UrlSink::ImageSrc, &[]).is_err());
        assert!(
            admit_url_scheme("data:image/svg+xml;base64,AA==", UrlSink::ImageSrc, &[]).is_err()
        );
    }
}

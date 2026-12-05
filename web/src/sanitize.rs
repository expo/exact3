//! Single web escaper and cross-host URL-scheme admission re-export (LLP 1191 D2.4).
//!
//! Delegates URL-scheme admission to `contract_types::url` (the shared cross-host
//! admission table) and guards static HTML/SVG/script/style raw-text sinks plus
//! live emitted `routeHref`, `$href`, and `$image` updaters from one module.

pub use contract_types::url::{
    admit_url_scheme, allowed_schemes, allowed_schemes_pattern, runtime_safe_href_js, UrlRefusal,
    UrlSink, RASTER_DATA_IMAGE_PATTERN,
};

/// Escapes HTML text and attribute values (`&`, `<`, `>`, `"`, `'`).
pub fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Escapes a double-quoted HTML attribute value (`&`, `<`, `>`, `"`), keeping `'` unescaped
/// so CSP single-quoted source expressions (`'self'`, `'sha256-...'`) stay compact and readable.
pub fn escape_html_attr(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Escapes `<` in CSS embedded inside a `<style>` element using the CSS hex escape `\3c `.
pub fn escape_css_lt(css: &str) -> std::borrow::Cow<'_, str> {
    if css.contains('<') {
        css.replace('<', "\\3c ").into()
    } else {
        css.into()
    }
}

/// Escapes a double-quoted CSS string body (`\`, `"`, `<`) safely for `<style>` emission.
pub fn escape_css_string(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('<', "\\3c ")
}

/// Escapes inline `<script>` data safely against `</script>`, `<script`, `<!--`, `-->`,
/// and JavaScript line terminators (`\u{2028}`, `\u{2029}`).
pub fn escape_inline_script(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'<' => {
                out.push_str("\\u003c");
                i += 1;
            }
            b'-' if bytes.get(i..i + 3) == Some(b"-->") => {
                out.push_str("--\\u003e");
                i += 3;
            }
            _ => {
                let ch = raw[i..].chars().next().unwrap();
                match ch {
                    '\u{2028}' => out.push_str("\\u2028"),
                    '\u{2029}' => out.push_str("\\u2029"),
                    _ => out.push(ch),
                }
                i += ch.len_utf8();
            }
        }
    }
    out
}

/// Escapes HTML raw-text terminators inside `<style>` (`</style`, `<!--`)
/// without mutating valid CSS syntax such as child combinators (`div > p`).
pub fn escape_inline_style(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if bytes
                .get(i..i + 7)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"</style"))
            {
                out.push_str("<\\2f style");
                i += 7;
                continue;
            }
            if bytes.get(i..i + 4) == Some(b"<!--") {
                out.push_str("\\3c !--");
                i += 4;
                continue;
            }
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Emits the live `$image` guard from the shared cross-host scheme table.
pub fn image_runtime_js() -> String {
    let schemes = allowed_schemes_pattern(UrlSink::ImageSrc, &[]);
    let data = RASTER_DATA_IMAGE_PATTERN;
    format!(
        r#"function $image(s){{if(typeof s!='string'||/\p{{Cc}}|^ *[/\\]{{2}}/u.test(s)||/^ *[^/?#\\:]*:/.test(s)&&!/^ *(?:(?:{schemes}):|{data})/i.test(s))throw Error('imageSource needs http, https or a relative browser URL; symbols need licensed web art');return s;}}"#
    )
}

/// Emits the live `$href` guard from the shared cross-host scheme table.
pub fn href_runtime_js(declared_custom_schemes: &[&str]) -> String {
    let schemes = allowed_schemes_pattern(UrlSink::Href, declared_custom_schemes);
    format!(
        r#"function $href(s){{if(typeof s!='string'||/\p{{Cc}}|^ *[/\\]{{2}}/u.test(s)||/^ *[^/?#\\:]*:/.test(s)&&!/^ *(?:{schemes}):/i.test(s))throw Error('href needs http, https, mailto, tel or a relative browser URL');return s;}}"#
    )
}

/// Emits the live `routeHref` guard from the shared cross-host scheme table.
pub fn route_href_runtime_js(declared_custom_schemes: &[&str]) -> String {
    let schemes = allowed_schemes_pattern(UrlSink::Href, declared_custom_schemes);
    format!(
        r#"function routeHref(r){{if(typeof r!='string'||/\p{{Cc}}/u.test(r)||(r=r.replace(/^ +| +$/g,''),/^[/\\]{{2}}|^(?!(?:{schemes}):)[^/?#\\:]*:/i.test(r)))throw Error('Unsafe href');return /^[/\\]/.test(r)?routeURL(r.replace(/^[^?]*/,p=>p.replace(/\\/g,'/'))).url:r;}}"#
    )
}

/// Wraps a `routeHref` helper to preserve URL fragments while guarding the base URL and `\p{Cc}`.
pub(crate) fn wrap_fragment_href(source: &str) -> Result<String, String> {
    let base = crate::active::events::replace_once(
        source,
        "function routeHref(",
        "function routeHrefBase(",
    )?;
    Ok(format!(
        r#"{base}function routeHref(r){{let i;if(typeof r!=='string'||/\p{{Cc}}/u.test(r)||(i=r.indexOf('#'))<=0)return routeHrefBase(r);return routeHrefBase(r.slice(0,i))+r.slice(i);}}"#
    ))
}

/// Emits the fragment-preserving `routeHref` wrapper over `route_href_runtime_js`.
pub fn fragment_href_runtime_js(declared_custom_schemes: &[&str]) -> String {
    wrap_fragment_href(&route_href_runtime_js(declared_custom_schemes))
        .expect("route_href_runtime_js defines function routeHref(")
}

#[cfg(test)]
#[path = "sanitize_tests.rs"]
mod tests;

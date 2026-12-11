//! Single web escaper and cross-host URL-scheme admission re-export (LLP 1191 D2.4).
//!
//! Delegates URL-scheme admission to `contract_types::url` (the shared cross-host
//! admission table) and guards static HTML/SVG/script/style raw-text sinks plus
//! live emitted `routeHref`, `$href`, and `$image` updaters from one module.

pub use contract_types::url::{
    admit_url_scheme, allowed_schemes, allowed_schemes_pattern, runtime_safe_href_js, UrlRefusal,
    UrlSink, RASTER_DATA_IMAGE_PATTERN,
};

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

/// Emits the live `$media` guard from the shared cross-host scheme table.
pub fn media_runtime_js() -> String {
    let schemes = allowed_schemes_pattern(UrlSink::MediaSrc, &[]);
    format!(
        r#"function $media(s){{if(typeof s!='string'||/\p{{Cc}}|^ *[/\\]{{2}}/u.test(s)||/^ *[^/?#\\:]*:/.test(s)&&!/^ *(?:{schemes}):/i.test(s))throw Error('media src needs http, https or a relative browser URL');return s;}}"#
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

/// Refusal reasons for runtime dynamic SVG, CSS custom-property, and MathML Core sinks
/// (`LLP 1210.000` S0.4, D6.2, D6.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DynamicSanitizeRefusal {
    ForbiddenTag,
    NestedSvg,
    ForbiddenAttribute,
    UnsafeReference,
    InvalidLocalId,
    UnsafeCssValue,
}

/// 11 core dynamic SVG tags (`svg` allowed only at `depth == 0`).
pub const DYNAMIC_SVG_CORE_TAGS: &[&str] = &[
    "svg", "g", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon", "text", "tspan",
];

/// Local `<defs>` tags permitted inside dynamic chart/vector SVG subtrees.
pub const DYNAMIC_SVG_LOCAL_DEFS_TAGS: &[&str] = &[
    "defs",
    "linearGradient",
    "radialGradient",
    "stop",
    "clipPath",
];

/// Closed MathML Core presentation tags (explicitly excluding `annotation-xml`, `maction`, `mglyph`).
pub const MATHML_CORE_TAGS: &[&str] = &[
    "math",
    "mrow",
    "mi",
    "mn",
    "mo",
    "ms",
    "mtext",
    "mspace",
    "mfrac",
    "msqrt",
    "mroot",
    "msub",
    "msup",
    "msubsup",
    "munder",
    "mover",
    "munderover",
    "mmultiscripts",
    "mprescripts",
    "mtable",
    "mtr",
    "mtd",
    "mpadded",
    "mphantom",
    "mstyle",
];

const MATHML_CORE_ATTRS: &[&str] = &[
    "display",
    "mathvariant",
    "mathsize",
    "linethickness",
    "stretchy",
    "symmetric",
    "maxsize",
    "minsize",
    "lspace",
    "rspace",
    "width",
    "height",
    "depth",
    "columnalign",
    "rowalign",
    "columnspacing",
    "rowspacing",
    "columnlines",
    "rowlines",
    "frame",
    "accent",
    "accentunder",
    "dir",
    "fence",
    "separator",
    "largeop",
    "movablelimits",
    "form",
    "scriptlevel",
    "displaystyle",
];

/// Admits a dynamic SVG element tag at `depth` (`0` = root `<svg>`).
pub fn admit_dynamic_svg_tag(tag: &str, depth: usize) -> Result<(), DynamicSanitizeRefusal> {
    if tag == "svg" {
        return if depth == 0 {
            Ok(())
        } else {
            Err(DynamicSanitizeRefusal::NestedSvg)
        };
    }
    if DYNAMIC_SVG_CORE_TAGS.contains(&tag) || DYNAMIC_SVG_LOCAL_DEFS_TAGS.contains(&tag) {
        Ok(())
    } else {
        Err(DynamicSanitizeRefusal::ForbiddenTag)
    }
}

fn is_valid_local_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Namespaces a `<defs>` element ID by `SubArenaId` to prevent cross-widget ID collisions.
pub fn namespace_svg_def_id(
    sub_arena_id: u32,
    raw_id: &str,
) -> Result<String, DynamicSanitizeRefusal> {
    if !is_valid_local_id(raw_id) {
        return Err(DynamicSanitizeRefusal::InvalidLocalId);
    }
    Ok(format!("x3a-{sub_arena_id}-{raw_id}"))
}

/// Produces a namespaced local `url(#...)` paint/clip reference bound to `sub_arena_id`.
pub fn svg_local_ref(sub_arena_id: u32, raw_id: &str) -> Result<String, DynamicSanitizeRefusal> {
    Ok(format!(
        "url(#{})",
        namespace_svg_def_id(sub_arena_id, raw_id)?
    ))
}

/// Admits a dynamic SVG attribute name and value, blocking event handlers, `href`,
/// `xlink:href`, `data-symbol`, `style`, `filter`, `mask`, and non-local `url(...)` refs.
pub fn admit_dynamic_svg_attr(attr: &str, value: &str) -> Result<(), DynamicSanitizeRefusal> {
    let lower = attr.to_ascii_lowercase();
    if lower.starts_with("on")
        || matches!(
            lower.as_str(),
            "href" | "xlink:href" | "data-symbol" | "style" | "filter" | "mask" | "src"
        )
    {
        return Err(DynamicSanitizeRefusal::ForbiddenAttribute);
    }
    if value.chars().any(char::is_control) {
        return Err(DynamicSanitizeRefusal::UnsafeReference);
    }
    let compact: String = value
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if compact.contains('\\') || compact.contains("javascript:") || compact.contains("data:") {
        return Err(DynamicSanitizeRefusal::UnsafeReference);
    }
    if compact.contains("url(") {
        let trimmed = value.trim();
        let inner = trimmed
            .strip_prefix("url(#")
            .and_then(|s| s.strip_suffix(')'))
            .ok_or(DynamicSanitizeRefusal::UnsafeReference)?;
        if !is_valid_local_id(inner) {
            return Err(DynamicSanitizeRefusal::UnsafeReference);
        }
    }
    Ok(())
}

/// Refuses dynamic CSS custom-property / declaration values capable of exfiltration or breakout
/// (`url(`, `image-set(`, `@import`, `expression(`, escapes, control chars, block delimiters).
pub fn admit_dynamic_css_value(value: &str) -> Result<(), DynamicSanitizeRefusal> {
    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return Err(DynamicSanitizeRefusal::UnsafeCssValue);
    }
    if value
        .bytes()
        .any(|b| matches!(b, b'\\' | b';' | b'{' | b'}' | b'<' | b'>'))
    {
        return Err(DynamicSanitizeRefusal::UnsafeCssValue);
    }
    let compact: String = value
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    for forbidden in [
        "url(",
        "image-set(",
        "@import",
        "expression(",
        "javascript:",
        "data:",
        "/*",
    ] {
        if compact.contains(forbidden) {
            return Err(DynamicSanitizeRefusal::UnsafeCssValue);
        }
    }
    Ok(())
}

/// Admits a MathML Core presentation element and optional attribute against the closed
/// allow-list (`LLP 1210.000` D6.3: bans `annotation-xml`, `maction`, `href`, `xlink:href`).
pub fn admit_mathml_tag_and_attr(
    tag: &str,
    attr: Option<(&str, &str)>,
) -> Result<(), DynamicSanitizeRefusal> {
    if !MATHML_CORE_TAGS.contains(&tag) {
        return Err(DynamicSanitizeRefusal::ForbiddenTag);
    }
    if let Some((name, val)) = attr {
        if !MATHML_CORE_ATTRS.contains(&name) {
            return Err(DynamicSanitizeRefusal::ForbiddenAttribute);
        }
        admit_dynamic_css_value(val)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "sanitize_tests.rs"]
mod tests;

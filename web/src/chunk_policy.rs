//! Digests and per-document CSP for a static publication.
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// A chunk's SHA-256 in unpadded base64url: its file name, and after `sha256-` its import
/// map `integrity`, so each map entry repeats text the document already holds.
pub fn digest(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(bytes))
}

/// The SHA-256 of an inline script in standard base64, as the policy names it.
pub fn inline_digest(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(Sha256::digest(bytes))
}

/// The bodies of a finished document's inline scripts the browser runs or reads as its import
/// map, in order. Comments and the text of raw-text elements are passed whole and attribute
/// values are read quoted, so no markup inside them is taken for a tag.
pub(super) fn inline_scripts(html: &str) -> Result<Vec<&str>, String> {
    const RAW: [&str; 8] = [
        "script", "style", "textarea", "title", "noscript", "iframe", "xmp", "noembed",
    ];
    let lower = html.to_ascii_lowercase();
    let (mut scripts, mut at) = (Vec::new(), 0);
    while let Some(open) = lower[at..].find('<').map(|i| at + i + 1) {
        let rest = &lower[open..];
        if rest.starts_with("!--") {
            at = open + rest.find("-->").ok_or("A comment is not closed")? + 3;
            continue;
        }
        at = open;
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!') {
            continue;
        }
        let mut quote = None;
        let tag = &rest[..rest
            .find(|c: char| match quote {
                Some(q) => {
                    quote = quote.filter(|_| c != q);
                    false
                }
                None if c == '"' || c == '\'' => {
                    quote = Some(c);
                    false
                }
                None => c == '>',
            })
            .ok_or("A tag is not closed")?];
        let (name, attributes) = tag.split_at(tag.find(char::is_whitespace).unwrap_or(tag.len()));
        at = open + tag.len() + 1;
        if !RAW.contains(&name) {
            continue;
        }
        let close = at
            + lower[at..]
                .find(&format!("</{name}"))
                .ok_or("An element is not closed")?;
        let mut read = attributes
            .split_whitespace()
            .map(|a| a.split_once('=').unwrap_or((a, "")));
        let src = read.clone().any(|(key, _)| key == "src");
        let kind = read
            .find(|(key, _)| *key == "type")
            .map(|(_, v)| v.trim_matches(['"', '\'']));
        if name == "script"
            && !src
            && matches!(
                kind,
                None | Some("module" | "importmap" | "text/javascript")
            )
        {
            scripts.push(&html[at..close]);
        }
        at = close;
    }
    Ok(scripts)
}

/// Each import map's exact range and digest in its document.
pub(crate) type ImportMap = BTreeMap<String, (std::ops::Range<usize>, String)>;

/// Each scripted document's policy names its inline scripts and shared map.
pub(crate) fn policies(
    documents: &[String],
    files: &BTreeMap<String, Vec<u8>>,
    map: &ImportMap,
    verified_template_modules: bool,
) -> Result<serde_json::Value, String> {
    let mut policies = serde_json::Map::new();
    for file in documents {
        let html = &files[file];
        let mut digests = Vec::new();
        let read = |digests: &mut Vec<String>, bytes: &[u8]| -> Result<(), String> {
            let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
            digests.extend(
                inline_scripts(text)?
                    .into_iter()
                    .map(|script| inline_digest(script.as_bytes())),
            );
            Ok(())
        };
        if let Some((range, digest)) = map.get(file) {
            read(&mut digests, &html[..range.start])?;
            digests.push(digest.clone());
            read(&mut digests, &html[range.end..])?;
        } else {
            read(&mut digests, html)?;
        }
        let digests: Vec<_> = digests.iter().map(String::as_str).collect();
        let policy = document_csp(
            &digests,
            ChunkCapabilities::default(),
            verified_template_modules,
        )
        .map_err(|e| format!("The policy of {file}: {e:?}"))?;
        policies.insert(file.clone(), policy.into());
    }
    Ok(policies.into())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChunkCapabilities {
    pub links_wasm: bool,
    pub links_verified_workers: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CspError {
    InvalidDigest,
    InvalidFrameOrigin,
}

/// Complete per-document Content-Security-Policy configuration (`LLP 1210.000` S0.4, D5.3).
///
/// Supports 0-script static pages (`script-src 'none'`), strict hash-only streaming pages
/// (importmap + external module scripts with SRI), hashed `<style>` blocks, and optional
/// strict-HTTPS `frame-src` origins for out-of-process Tier 2b artifact sandboxes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DocumentCspPolicy<'a> {
    pub inline_script_digests: &'a [&'a str],
    pub allow_self_scripts: bool,
    pub inline_style_digests: &'a [&'a str],
    pub frame_origins: &'a [&'a str],
    pub caps: ChunkCapabilities,
}

fn is_strict_sha256_base64(s: &str) -> bool {
    let bytes = s.as_bytes();
    // Standard RFC 4648 base64 of a 32-byte SHA-256 digest is always 44 ASCII chars
    // ending with one `=`, and the 43rd sextet carries 4 data bits + 2 zero padding bits.
    if bytes.len() != 44 || bytes[43] != b'=' {
        return false;
    }
    let sextet = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    for &b in &bytes[..42] {
        if sextet(b).is_none() {
            return false;
        }
    }
    sextet(bytes[42]).is_some_and(|v| (v & 0b11) == 0)
}

/// Builds the exact per-document Content-Security-Policy header (LLP 1191 D2.3,
/// LLP 1177.023 §5.6), validating that each inline digest is a strict canonical
/// 32-byte SHA-256 standard base64 digest so directive injection is impossible:
/// - `script-src 'self' 'sha256-<boot>' 'sha256-<import map>'`, with `'wasm-unsafe-eval'`
///   for Wasm. A blocked import map is silently ignored, so its digest is as necessary as
///   the boot's.
/// - `worker-src blob:` emitted ONLY when pre-verified self-contained workers are linked.
pub fn build_document_csp(
    inline_sha256_b64: &[&str],
    caps: ChunkCapabilities,
) -> Result<String, CspError> {
    document_csp(inline_sha256_b64, caps, false)
}

/// Validates a strict single-origin `connect-src` token (no wildcards, whitespace, quotes,
/// semicolons, paths, or unsafe schemes; `LLP 1209.001` D2).
fn is_strict_connect_origin(origin: &str) -> bool {
    let Some(rest) = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
        .or_else(|| origin.strip_prefix("wss://"))
        .or_else(|| origin.strip_prefix("ws://"))
    else {
        return false;
    };
    !rest.is_empty()
        && !rest.bytes().any(|b| {
            b.is_ascii_whitespace()
                || matches!(b, b'*' | b';' | b'\'' | b'"' | b'/' | b'?' | b'#' | b'\\')
                || b.is_ascii_control()
        })
}

/// Builds the full document Content-Security-Policy including grant-derived `connect-src`
/// (`LLP 1209.001` D2). Rejects wildcards, unsafe schemes, paths, or directive injection.
pub fn build_document_csp_with_connect(
    inline_sha256_b64: &[&str],
    caps: ChunkCapabilities,
    connect_origins: &[&str],
) -> Result<String, CspError> {
    let base = build_document_csp(inline_sha256_b64, caps)?;
    let mut connect = String::from("; connect-src 'self'");
    let mut seen = BTreeSet::new();
    for &origin in connect_origins {
        if !is_strict_connect_origin(origin) {
            return Err(CspError::InvalidDigest);
        }
        if seen.insert(origin) {
            connect.push(' ');
            connect.push_str(origin);
        }
    }
    Ok(format!("{base}{connect}"))
}

/// The publication's policy, which adds `blob:` when the shared URL module verifies the
/// template modules.
fn document_csp(
    inline_sha256_b64: &[&str],
    caps: ChunkCapabilities,
    verified_template_modules: bool,
) -> Result<String, CspError> {
    if inline_sha256_b64.is_empty()
        || !inline_sha256_b64
            .iter()
            .all(|digest| is_strict_sha256_base64(digest))
    {
        return Err(CspError::InvalidDigest);
    }
    let mut script_src = "script-src 'self'".to_owned();
    for digest in inline_sha256_b64 {
        script_src.push_str(&format!(" 'sha256-{digest}'"));
    }
    if verified_template_modules {
        script_src.push_str(" blob:");
    }
    if caps.links_wasm {
        script_src.push_str(" 'wasm-unsafe-eval'");
    }
    if caps.links_verified_workers {
        Ok(format!("{script_src}; worker-src blob:"))
    } else {
        Ok(format!("{script_src}; worker-src 'none'"))
    }
}

fn is_strict_https_origin(origin: &str) -> bool {
    let Some(authority) = origin.strip_prefix("https://") else {
        return false;
    };
    if authority.is_empty() || authority.len() > 255 {
        return false;
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return false;
    }
    if let Some(p) = port {
        if p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        if p.parse::<u16>().is_err() {
            return false;
        }
    }
    true
}

/// Builds a strict cross-browser CSP header covering `script-src`, `style-src`, `frame-src`,
/// `worker-src`, `object-src 'none'`, and `base-uri 'none'` (`LLP 1210.000` S0.4).
pub fn build_document_csp_v2(policy: &DocumentCspPolicy<'_>) -> Result<String, CspError> {
    if !policy
        .inline_script_digests
        .iter()
        .all(|d| is_strict_sha256_base64(d))
        || !policy
            .inline_style_digests
            .iter()
            .all(|d| is_strict_sha256_base64(d))
    {
        return Err(CspError::InvalidDigest);
    }
    if !policy
        .frame_origins
        .iter()
        .all(|o| is_strict_https_origin(o))
    {
        return Err(CspError::InvalidFrameOrigin);
    }
    let mut script_src = String::from("script-src");
    if !policy.allow_self_scripts
        && policy.inline_script_digests.is_empty()
        && !policy.caps.links_wasm
    {
        script_src.push_str(" 'none'");
    } else {
        if policy.allow_self_scripts {
            script_src.push_str(" 'self'");
        }
        for digest in policy.inline_script_digests {
            script_src.push_str(&format!(" 'sha256-{digest}'"));
        }
        if policy.caps.links_wasm {
            script_src.push_str(" 'wasm-unsafe-eval'");
        }
    }
    let mut style_src = String::from("style-src 'self'");
    for digest in policy.inline_style_digests {
        style_src.push_str(&format!(" 'sha256-{digest}'"));
    }
    let frame_src = if policy.frame_origins.is_empty() {
        String::from("frame-src 'none'")
    } else {
        format!("frame-src {}", policy.frame_origins.join(" "))
    };
    let worker_src = if policy.caps.links_verified_workers {
        "worker-src blob:"
    } else {
        "worker-src 'none'"
    };
    Ok(format!(
        "{script_src}; {style_src}; {frame_src}; {worker_src}; object-src 'none'; base-uri 'none'"
    ))
}

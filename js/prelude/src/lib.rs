//! Forbidden-global build admission for native JS bundles (LLP 1198 D3).
#![forbid(unsafe_code)]

use exact_js_api::RuntimeFault;

/// Browser globals intentionally omitted on native runtimes (LLP 1198 D3; LLP 1172.005 E17).
pub const FORBIDDEN_GLOBALS: [&str; 4] = ["window", "navigator", "document", "self"];

/// Static build-time check for unguarded forbidden browser globals.
/// Accepts guarded feature checks (`typeof window !== "undefined"`) and refuses unguarded
/// reads by name.
pub fn check_forbidden_globals(source: &str) -> Result<(), RuntimeFault> {
    let bytes = source.as_bytes();
    for name in FORBIDDEN_GLOBALS {
        let mut search_from = 0;
        while let Some(rel) = source[search_from..].find(name) {
            let start = search_from + rel;
            let end = start + name.len();
            search_from = end;
            if (start > 0 && is_ident_char(bytes[start - 1]))
                || (end < bytes.len() && is_ident_char(bytes[end]))
            {
                continue;
            }
            let prev_non_ws = bytes[..start]
                .iter()
                .rposition(|b| !b.is_ascii_whitespace());
            if prev_non_ws.is_some_and(|i| bytes[i] == b'.') {
                continue;
            }
            let next_non_ws = bytes[end..].iter().position(|b| !b.is_ascii_whitespace());
            if next_non_ws.is_some_and(|i| bytes[end + i] == b':') {
                continue;
            }
            let prefix = source[..start].trim_end();
            if prefix.ends_with("typeof")
                && prefix
                    .len()
                    .checked_sub(6)
                    .is_none_or(|i| i == 0 || !is_ident_char(bytes[i - 1]))
            {
                continue;
            }
            let line_start = source[..start].rfind('\n').map_or(0, |i| i + 1);
            let line_prefix = &source[line_start..start];
            if line_prefix.contains("//")
                || line_prefix.bytes().filter(|&b| b == b'"').count() % 2 == 1
                || line_prefix.bytes().filter(|&b| b == b'\'').count() % 2 == 1
            {
                continue;
            }
            return Err(RuntimeFault::ForbiddenGlobal { name: name.into() });
        }
    }
    Ok(())
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

//! Pure door and capability helpers shared by capability hosts (LLP 1210.000 D1).

/// Maximum bytes in one portable host-work request or outcome.
pub const MAX_HOST_WORK_BYTES: usize = 16 << 20;

/// The path of the web's auth callback page, on the app's own origin.
pub const WEB_CALLBACK_PATH: &str = "/.exact/auth/callback";

/// The most captured origin points one turn admits as one edit.
pub const MAX_ORIGIN_POINTS: usize = 8;

/// Failure code of a collection whose stored rows this session no longer knows.
pub const COLLECTION_RECOVERY: &str = "collection-recovery";

/// One field of a captured origin row, of the kind its declaration names.
#[derive(Clone, Debug, PartialEq)]
pub enum CapturedField {
    Text(String),
    Number(f64),
    Bool(bool),
}

/// One captured origin point, in execution order, checked against the row's declared fields.
#[derive(Clone, Debug, PartialEq)]
pub enum CapturedPoint {
    Add(Vec<CapturedField>),
    Put(Vec<CapturedField>),
    Set {
        key: String,
        fields: Vec<(u32, CapturedField)>,
    },
    Remove(String),
}

/// Standard base64 (with padding) for portable request or reply bodies.
pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = ((chunk[0] as u32) << 16)
            | ((chunk.get(1).copied().unwrap_or(0) as u32) << 8)
            | chunk.get(2).copied().unwrap_or(0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// The inverse of [`base64`]; `None` for anything that is not valid standard base64.
pub fn unbase64(text: &str) -> Option<Vec<u8>> {
    let text = text.trim_end_matches('=');
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for b in text.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Auth callback URLs listed in a grants specification.
pub fn auth_callbacks(grants: &str) -> Vec<String> {
    grants
        .lines()
        .filter_map(|l| l.trim().strip_prefix("auth.callback "))
        .map(|c| c.trim().to_string())
        .collect()
}

/// Whether a URL carries a valid scheme without an authority (`scheme:path`).
fn is_scheme_without_authority(text: &str) -> bool {
    let Some(colon) = text.find(':') else {
        return false;
    };
    let scheme = &text[..colon];
    let mut chars = scheme.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        || text.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return false;
    }
    !text[colon + 1..].starts_with("//")
}

/// This carrier's auth callback URL: on the web `<origin>/.exact/auth/callback`;
/// natively the first private-use scheme granted, else the first non-web https callback.
pub fn carrier_callback(grants: &str, web_origin: Option<&str>) -> Option<String> {
    if let Some(origin) = web_origin {
        return Some(format!(
            "{}{WEB_CALLBACK_PATH}",
            origin.trim_end_matches('/')
        ));
    }
    let all = auth_callbacks(grants);
    all.iter()
        .find(|c| is_scheme_without_authority(c))
        .or_else(|| {
            all.iter()
                .find(|c| !c.ends_with(WEB_CALLBACK_PATH) && !c.starts_with("http:"))
        })
        .cloned()
}

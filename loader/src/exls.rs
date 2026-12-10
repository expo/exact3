//! Fail-closed `EXLS` v1 launch manifest encoder/decoder (`LLP 1240.002` D3, `P13`, `P18`).
//!
//! Bakes pre-derived launch-set rows into a compact binary asset (`launch.exls`, <= 64 KiB,
//! <= 8 rows) bound to the exact `app.plan` bytes via an 8-byte SHA-256 prefix so native hosts
//! can fire route-independent, guard-safe requests before decoding the full `.plan` or loading JNI.
//! `#![no_std]` + `alloc` only (zero external crypto dep: pure-Rust SHA-256 over 64-byte blocks).
use crate::launch::{guard_safe_pre_url, resolve};
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_plan::launch_set::{LaunchSet, LAUNCH_ROWS};
use exact_plan::Plan;

pub const EXLS_MAGIC: &[u8; 4] = b"EXLS";
pub const EXLS_VERSION: u16 = 1;
pub const EXLS_MAX_BYTES: usize = 65_536;
pub const EXLS_MAX_HEADERS: usize = 16;
pub const EXLS_MAX_BODY_BYTES: usize = 32_768;
pub const EXLS_FLAG_HAS_ROUTE_GUARDS: u16 = 1 << 0;
pub const EXLS_FLAG_HAS_ROUTE_DEPENDENT: u16 = 1 << 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExlsRow {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExlsManifest {
    pub flags: u16,
    pub plan_sha256_prefix: [u8; 8],
    pub pre_url_rows: Vec<ExlsRow>,
}

impl ExlsManifest {
    pub fn has_route_guards(&self) -> bool {
        self.flags & EXLS_FLAG_HAS_ROUTE_GUARDS != 0
    }

    pub fn has_route_dependent(&self) -> bool {
        self.flags & EXLS_FLAG_HAS_ROUTE_DEPENDENT != 0
    }
}

/// Derive and encode an `EXLS` v1 binary manifest for `plan_bytes`, returning `None` when the
/// plan has zero launch rows (`P9`: zero-launch apps like `hello` emit no `launch.exls`).
pub fn encode_for_plan(plan_bytes: &[u8]) -> Option<Vec<u8>> {
    let plan = Plan::decode(plan_bytes).ok()?;
    let set: LaunchSet<String> = LaunchSet::derive(&plan);
    if set.rows.is_empty() {
        return None;
    }
    let mut flags: u16 = 0;
    if !plan.route_guards.is_empty() {
        flags |= EXLS_FLAG_HAS_ROUTE_GUARDS;
    }
    let mut pre_url_rows = Vec::new();
    for row in &set.rows {
        if guard_safe_pre_url(&plan, row) {
            if let Some(req) = resolve(&plan, row, "/") {
                if (req.method == "GET" || req.method == "POST")
                    && req.headers.len() <= EXLS_MAX_HEADERS
                    && req.body.len() <= EXLS_MAX_BODY_BYTES
                {
                    pre_url_rows.push(ExlsRow {
                        method: req.method,
                        url: req.url,
                        headers: req.headers,
                        body: req.body,
                    });
                }
            }
        } else {
            flags |= EXLS_FLAG_HAS_ROUTE_DEPENDENT;
        }
    }
    let manifest = ExlsManifest {
        flags,
        plan_sha256_prefix: sha256_prefix_8(plan_bytes),
        pre_url_rows,
    };
    encode(&manifest).ok()
}

/// Encode an [`ExlsManifest`] into the canonical `EXLS` v1 wire format.
pub fn encode(manifest: &ExlsManifest) -> Result<Vec<u8>, String> {
    if manifest.pre_url_rows.len() > LAUNCH_ROWS {
        return Err(format!(
            "exls.rows: {} exceeds cap {LAUNCH_ROWS}",
            manifest.pre_url_rows.len()
        ));
    }
    let mut out = Vec::new();
    out.extend_from_slice(EXLS_MAGIC);
    out.extend_from_slice(&EXLS_VERSION.to_le_bytes());
    out.extend_from_slice(&manifest.flags.to_le_bytes());
    out.extend_from_slice(&manifest.plan_sha256_prefix);
    out.push(manifest.pre_url_rows.len() as u8);
    for row in &manifest.pre_url_rows {
        validate_row(row, true)?;
        push_str(&mut out, &row.method)?;
        push_str(&mut out, &row.url)?;
        out.push(row.headers.len() as u8);
        for (name, val) in &row.headers {
            push_str(&mut out, name)?;
            push_str(&mut out, val)?;
        }
        let blen = u32::try_from(row.body.len()).map_err(|_| "exls.body: length overflow")?;
        out.extend_from_slice(&blen.to_le_bytes());
        out.extend_from_slice(&row.body);
    }
    if out.len() > EXLS_MAX_BYTES {
        return Err(format!(
            "exls.size: {} bytes exceeds cap {EXLS_MAX_BYTES}",
            out.len()
        ));
    }
    Ok(out)
}

/// Fail-closed decode of an `EXLS` v1 binary manifest (`P13`).
/// When `expected_plan_bytes` is `Some`, refuses any manifest whose `plan_sha256_prefix`
/// does not match the active plan bytes (preventing stale OTA mismatches!).
pub fn decode(
    bytes: &[u8],
    expected_plan_bytes: Option<&[u8]>,
    allow_cleartext_http: bool,
) -> Result<ExlsManifest, String> {
    if bytes.len() < 17 {
        return Err("exls.header: manifest shorter than 17-byte header".into());
    }
    if bytes.len() > EXLS_MAX_BYTES {
        return Err(format!(
            "exls.size: {} bytes exceeds cap {EXLS_MAX_BYTES}",
            bytes.len()
        ));
    }
    if &bytes[0..4] != EXLS_MAGIC {
        return Err("exls.magic: invalid magic header (expected EXLS)".into());
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != EXLS_VERSION {
        return Err(format!("exls.version: unsupported version {version}"));
    }
    let flags = u16::from_le_bytes([bytes[6], bytes[7]]);
    if flags & !(EXLS_FLAG_HAS_ROUTE_GUARDS | EXLS_FLAG_HAS_ROUTE_DEPENDENT) != 0 {
        return Err(format!("exls.flags: unknown flag bits 0x{flags:04x}"));
    }
    let mut plan_sha256_prefix = [0u8; 8];
    plan_sha256_prefix.copy_from_slice(&bytes[8..16]);
    if let Some(plan) = expected_plan_bytes {
        let want = sha256_prefix_8(plan);
        if plan_sha256_prefix != want {
            return Err("exls.plan-digest: manifest does not match active plan".into());
        }
    }
    let count = bytes[16] as usize;
    if count > LAUNCH_ROWS {
        return Err(format!("exls.rows: {count} exceeds cap {LAUNCH_ROWS}"));
    }
    let mut pos = 17usize;
    let mut pre_url_rows = Vec::with_capacity(count);
    for _ in 0..count {
        let method = read_str(bytes, &mut pos)?;
        let url = read_str(bytes, &mut pos)?;
        let hcount = *bytes
            .get(pos)
            .ok_or_else(|| "exls.headers: truncated count".to_owned())?
            as usize;
        pos += 1;
        if hcount > EXLS_MAX_HEADERS {
            return Err(format!(
                "exls.headers: count {hcount} exceeds cap {EXLS_MAX_HEADERS}"
            ));
        }
        let mut headers = Vec::with_capacity(hcount);
        for _ in 0..hcount {
            let name = read_str(bytes, &mut pos)?;
            let val = read_str(bytes, &mut pos)?;
            headers.push((name, val));
        }
        let blen_slice = bytes
            .get(pos..pos + 4)
            .ok_or_else(|| "exls.body: truncated length".to_owned())?;
        pos += 4;
        let blen = u32::from_le_bytes(blen_slice.try_into().unwrap()) as usize;
        if blen > EXLS_MAX_BODY_BYTES {
            return Err(format!(
                "exls.body: {blen} bytes exceeds cap {EXLS_MAX_BODY_BYTES}"
            ));
        }
        let body = bytes
            .get(pos..pos + blen)
            .ok_or_else(|| "exls.body: truncated payload".to_owned())?
            .to_vec();
        pos += blen;
        let row = ExlsRow {
            method,
            url,
            headers,
            body,
        };
        validate_row(&row, allow_cleartext_http)?;
        pre_url_rows.push(row);
    }
    if pos != bytes.len() {
        return Err(format!(
            "exls.trailing: {} unexpected trailing bytes",
            bytes.len() - pos
        ));
    }
    Ok(ExlsManifest {
        flags,
        plan_sha256_prefix,
        pre_url_rows,
    })
}

fn validate_row(row: &ExlsRow, allow_cleartext_http: bool) -> Result<(), String> {
    if row.method != "GET" && row.method != "POST" {
        return Err(format!("exls.method: unsupported method {:?}", row.method));
    }
    if !is_allowed_url(&row.url, allow_cleartext_http) {
        return Err(format!("exls.url: refused url {:?}", row.url));
    }
    if row.headers.len() > EXLS_MAX_HEADERS {
        return Err(format!(
            "exls.headers: {} exceeds cap {EXLS_MAX_HEADERS}",
            row.headers.len()
        ));
    }
    for (name, val) in &row.headers {
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        {
            return Err(format!("exls.header-name: invalid token {:?}", name));
        }
        if val.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n') {
            return Err(format!(
                "exls.header-value: CR/LF/NUL refused in header {:?}",
                name
            ));
        }
        if is_forbidden_header(name) {
            return Err(format!("exls.header-forbidden: {:?}", name));
        }
    }
    if row.body.len() > EXLS_MAX_BODY_BYTES {
        return Err(format!(
            "exls.body: {} bytes exceeds cap {EXLS_MAX_BODY_BYTES}",
            row.body.len()
        ));
    }
    Ok(())
}

/// Validate an absolute HTTP/HTTPS URL against the `EXLS` admission policy (`LLP 1240.002` D3).
/// Parses the authority cleanly instead of prefix-matching so non-loopback hosts like
/// `http://127.0.0.1.evil.example/` or `http://localhost@evil.example/` are refused.
pub(crate) fn is_allowed_url(url: &str, allow_cleartext_http: bool) -> bool {
    if url.is_empty()
        || url
            .bytes()
            .any(|b| b < 0x21 || b == 0x7F || b == b'\\' || b == b'\r' || b == b'\n')
    {
        return false;
    }
    let Some((scheme_raw, after_scheme)) = url.split_once("://") else {
        return false;
    };
    let is_https = scheme_raw.eq_ignore_ascii_case("https");
    let is_http = scheme_raw.eq_ignore_ascii_case("http");
    if !(is_https || is_http) {
        return false;
    }
    let auth_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..auth_end];
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = if let Some(rest) = authority.strip_prefix('[') {
        let Some((ipv6, after_bracket)) = rest.split_once(']') else {
            return false;
        };
        if ipv6.is_empty() {
            return false;
        }
        if let Some(port) = after_bracket.strip_prefix(':') {
            if !is_valid_port(port) {
                return false;
            }
        } else if !after_bracket.is_empty() {
            return false;
        }
        ipv6
    } else {
        if authority.contains('[') || authority.contains(']') {
            return false;
        }
        let (h, port_opt) = match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        };
        if h.is_empty() {
            return false;
        }
        if let Some(port) = port_opt {
            if !is_valid_port(port) {
                return false;
            }
        }
        h
    };
    if is_https {
        return true;
    }
    if allow_cleartext_http {
        return true;
    }
    let normalized = host.trim_end_matches('.').to_ascii_lowercase();
    matches!(normalized.as_str(), "localhost" | "127.0.0.1" | "::1")
}

fn is_valid_port(port: &str) -> bool {
    !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok()
}

fn is_forbidden_header(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("proxy-")
        || lower.starts_with("sec-")
        || matches!(
            lower.as_str(),
            "connection"
                | "content-length"
                | "cookie"
                | "host"
                | "keep-alive"
                | "origin"
                | "referer"
                | "set-cookie"
                | "te"
                | "trailer"
                | "transfer-encoding"
                | "upgrade"
                | "via"
        )
}

fn push_str(out: &mut Vec<u8>, s: &str) -> Result<(), String> {
    let len = u16::try_from(s.len()).map_err(|_| "exls.str: string length exceeds u16")?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(s.as_bytes());
    Ok(())
}

fn read_str(bytes: &[u8], pos: &mut usize) -> Result<String, String> {
    let lslice = bytes
        .get(*pos..*pos + 2)
        .ok_or_else(|| "exls.str: truncated length".to_owned())?;
    *pos += 2;
    let len = u16::from_le_bytes([lslice[0], lslice[1]]) as usize;
    let slice = bytes
        .get(*pos..*pos + len)
        .ok_or_else(|| "exls.str: truncated string".to_owned())?;
    *pos += len;
    core::str::from_utf8(slice)
        .map(str::to_owned)
        .map_err(|_| "exls.str: invalid UTF-8".to_owned())
}

/// First 8 bytes of FIPS 180-4 SHA-256 (`#![no_std]` pure Rust, zero extra crate deps).
pub fn sha256_prefix_8(data: &[u8]) -> [u8; 8] {
    let digest = sha256_bytes(data);
    let mut out = [0u8; 8];
    out.copy_from_slice(&digest[..8]);
    out
}

/// Pure-Rust `#![no_std]` FIPS 180-4 SHA-256.
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let compress = |h: &mut [u32; 8], block: &[u8; 64]| {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    };

    let mut chunks = data.chunks_exact(64);
    for chunk in &mut chunks {
        compress(&mut h, chunk.try_into().unwrap());
    }
    let rem = chunks.remainder();
    let mut last = [0u8; 64];
    last[..rem.len()].copy_from_slice(rem);
    last[rem.len()] = 0x80;
    let bit_len = (data.len() as u64).wrapping_mul(8);
    if rem.len() >= 56 {
        compress(&mut h, &last);
        last = [0u8; 64];
    }
    last[56..64].copy_from_slice(&bit_len.to_be_bytes());
    compress(&mut h, &last);

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_abc_vector() {
        let d = sha256_bytes(b"abc");
        let hex: String = d.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn exls_encodes_apps_shop_and_notes_and_omits_hello() {
        let hello =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello/app.contract");
        let hello_bytes = contract::compile_path(&hello).unwrap().encode();
        assert!(
            encode_for_plan(&hello_bytes).is_none(),
            "hello emits 0 B EXLS"
        );

        let shop =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/shop/app.contract");
        let shop_bytes = contract::compile_path(&shop).unwrap().encode();
        let exls = encode_for_plan(&shop_bytes).expect("shop emits EXLS");
        assert!(exls.len() < 1024, "compact EXLS: {} B", exls.len());
        let decoded = decode(&exls, Some(&shop_bytes), false).unwrap();
        assert_eq!(decoded.pre_url_rows.len(), 1);
        assert_eq!(decoded.pre_url_rows[0].method, "POST");
        assert_eq!(decoded.pre_url_rows[0].url, "https://shop.example/api");
        assert!(!decoded.has_route_dependent());

        let notes =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes/app.contract");
        let notes_bytes = contract::compile_path(&notes).unwrap().encode();
        let notes_exls = encode_for_plan(&notes_bytes).expect("notes emits EXLS");
        let decoded_notes = decode(&notes_exls, Some(&notes_bytes), false).unwrap();
        assert_eq!(decoded_notes.pre_url_rows.len(), 1);
        assert_eq!(
            decoded_notes.pre_url_rows[0].url,
            "https://notes.example/notes"
        );
        assert!(
            decoded_notes.has_route_dependent(),
            "notes detail row is route-dependent"
        );
    }

    #[test]
    fn seeded_exls_refuses_tampered_digest_crlf_headers_http_scheme_and_trailing_bytes() {
        let shop =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/shop/app.contract");
        let shop_bytes = contract::compile_path(&shop).unwrap().encode();
        let exls = encode_for_plan(&shop_bytes).unwrap();
        // Plan digest mismatch refused (stale OTA EXLS).
        assert!(decode(&exls, Some(b"different plan"), false)
            .unwrap_err()
            .contains("exls.plan-digest"));
        // Trailing bytes refused.
        let mut with_tail = exls.clone();
        with_tail.push(0);
        assert!(decode(&with_tail, Some(&shop_bytes), false)
            .unwrap_err()
            .contains("exls.trailing"));
        // Bad magic refused.
        let mut bad_magic = exls.clone();
        bad_magic[0] = b'X';
        assert!(decode(&bad_magic, None, false)
            .unwrap_err()
            .contains("exls.magic"));
        // Cleartext non-loopback HTTP refused unless explicitly permitted.
        let http_manifest = ExlsManifest {
            flags: 0,
            plan_sha256_prefix: [0; 8],
            pre_url_rows: vec![ExlsRow {
                method: "GET".into(),
                url: "http://insecure.example/api".into(),
                headers: vec![],
                body: vec![],
            }],
        };
        let encoded_http = encode(&http_manifest).unwrap();
        assert!(decode(&encoded_http, None, false)
            .unwrap_err()
            .contains("exls.url"));
        assert!(decode(&encoded_http, None, true).is_ok());
        // CRLF header injection refused at encode.
        let crlf = ExlsManifest {
            flags: 0,
            plan_sha256_prefix: [0; 8],
            pre_url_rows: vec![ExlsRow {
                method: "GET".into(),
                url: "https://ok.example/api".into(),
                headers: vec![("X-Test".into(), "ok\r\nInjected: 1".into())],
                body: vec![],
            }],
        };
        assert!(encode(&crlf).unwrap_err().contains("exls.header-value"));
    }

    #[test]
    fn exls_url_admission_parses_authority_and_refuses_loopback_prefix_bypasses() {
        let allowed_strict = [
            "https://api.example/items",
            "HTTPS://API.EXAMPLE:443/items",
            "http://127.0.0.1/a",
            "http://127.0.0.1:8080/a",
            "http://localhost/a",
            "http://LOCALHOST:3000/a",
            "http://localhost./a",
            "http://[::1]/a",
            "http://[::1]:8080/a",
            "http://127.0.0.1?q=1",
        ];
        for url in allowed_strict {
            assert!(
                is_allowed_url(url, false),
                "expected strict EXLS admission for {url}"
            );
            let encoded = encode(&ExlsManifest {
                flags: 0,
                plan_sha256_prefix: [0; 8],
                pre_url_rows: vec![ExlsRow {
                    method: "GET".into(),
                    url: url.into(),
                    headers: vec![],
                    body: vec![],
                }],
            })
            .expect("encode allowed URL");
            assert!(
                decode(&encoded, None, false).is_ok(),
                "decode should admit {url}"
            );
        }

        // Adversarial loopback prefix bypasses and non-loopback HTTP must be refused when
        // allow_cleartext_http == false.
        let refused_strict = [
            "http://127.0.0.1.evil.example/a",
            "http://localhost.evil.example/a",
            "http://localhost@evil.example/a",
            "http://127.0.0.1@evil.example/a",
            "http://[::1].evil.example/a",
            "http://[::1]@evil.example/a",
            "http://localhost:8080@evil.example/a",
            "http://127.0.0.1\\@evil.example/a",
            "http://api.example/a",
            "http://203.0.113.10:8080/a",
            "http://[::1]:99999/a",
            "http://localhost:abc/a",
            "http:///a",
            "https://user:pass@api.example/a",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://api.example/a b",
        ];
        for url in refused_strict {
            assert!(
                !is_allowed_url(url, false),
                "expected strict EXLS refusal for {url}"
            );
        }

        // With allow_cleartext_http == true, well-formed non-loopback HTTP is admitted,
        // while malformed authorities, userinfo, backslashes, and non-HTTP schemes stay refused.
        assert!(is_allowed_url("http://api.example/a", true));
        assert!(is_allowed_url("http://127.0.0.1.evil.example/a", true));
        for always_refused in [
            "http://localhost@evil.example/a",
            "http://127.0.0.1\\@evil.example/a",
            "http://[::1].evil.example/a",
            "http://[::1]:99999/a",
            "http:///a",
            "https://user@api.example/a",
            "ftp://api.example/a",
        ] {
            assert!(
                !is_allowed_url(always_refused, true),
                "expected unconditional EXLS refusal for {always_refused}"
            );
        }
    }
}

//! Compile-time compaction of generated scalar WGSL; function names stay intact.
const NAMES: &[&str] = &[
    "dimensions",
    "start_phase",
    "quotient",
    "phase_borrow",
    "velocity",
    "fraction",
];
const fn word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}
/// Compacts generated tokens; refuses an output buffer smaller than the result.
pub const fn compact<const N: usize>(source: &str, shorten: bool) -> ([u8; N], usize) {
    let bytes = source.as_bytes();
    let (mut out, mut at, mut len) = ([0; N], 0, 0);
    while at < bytes.len() {
        if bytes[at].is_ascii_whitespace() {
            let before = if len == 0 { 0 } else { out[len - 1] };
            while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            let after = if at == bytes.len() { 0 } else { bytes[at] };
            if (word(before) && word(after))
                || (before == after
                    && matches!(before, b'+' | b'-' | b'/' | b'<' | b'>' | b'&' | b'|'))
            {
                out[len] = b' ';
                len += 1;
            }
            continue;
        }
        let start = at;
        at += 1;
        if word(bytes[start]) {
            while at < bytes.len() && word(bytes[at]) {
                at += 1;
            }
        }
        let mut replacement = None;
        let mut n = 0;
        while shorten && n < NAMES.len() {
            let name = NAMES[n].as_bytes();
            let mut i = 0;
            while i < name.len() && start + i < at && name[i] == bytes[start + i] {
                i += 1;
            }
            if i == name.len() && i == at - start {
                replacement = Some(n);
            }
            n += 1;
        }
        if let Some(n) = replacement {
            out[len] = b'_';
            out[len + 1] = b'a' + n as u8;
            len += 2;
        } else {
            let mut i = start;
            while i < at {
                out[len] = bytes[i];
                len += 1;
                i += 1;
            }
        }
    }
    (out, len)
}

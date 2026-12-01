//! The floor's strings are WTF-8: UTF-8, with a lone surrogate code unit
//! written as the three bytes UTF-8 would give its code point (`ED A0..BF
//! 80..BF`). A surrogate pair is always written as the four bytes of the
//! code point it encodes, so equal code units are equal bytes; `canonical`
//! merges a pair that a concatenation put side by side.

/// Whether the bytes hold a lone surrogate.
pub fn has_surrogate(b: &[u8]) -> bool {
    b.windows(2).any(|w| w[0] == 0xed && w[1] >= 0xa0)
}

/// The UTF-16 code units of WTF-8 bytes.
pub fn units(b: &[u8]) -> Vec<u16> {
    if b.is_ascii() {
        // A byte a unit.
        return b.iter().map(|&c| c as u16).collect();
    }
    if !has_surrogate(b) {
        return match std::str::from_utf8(b) {
            Ok(s) => s.encode_utf16().collect(),
            Err(_) => String::from_utf8_lossy(b).encode_utf16().collect(),
        };
    }
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let (cp, n) = if c < 0x80 {
            (c as u32, 1)
        } else if c >> 5 == 0b110 && i + 1 < b.len() {
            ((c as u32 & 0x1f) << 6 | (b[i + 1] as u32 & 0x3f), 2)
        } else if c >> 4 == 0b1110 && i + 2 < b.len() {
            (
                (c as u32 & 0x0f) << 12 | (b[i + 1] as u32 & 0x3f) << 6 | (b[i + 2] as u32 & 0x3f),
                3,
            )
        } else if c >> 3 == 0b11110 && i + 3 < b.len() {
            (
                (c as u32 & 0x07) << 18
                    | (b[i + 1] as u32 & 0x3f) << 12
                    | (b[i + 2] as u32 & 0x3f) << 6
                    | (b[i + 3] as u32 & 0x3f),
                4,
            )
        } else {
            (0xfffd, 1)
        };
        if cp >= 0x10000 {
            let v = cp - 0x10000;
            out.push(0xd800 | (v >> 10) as u16);
            out.push(0xdc00 | (v & 0x3ff) as u16);
        } else {
            out.push(cp as u16);
        }
        i += n;
    }
    out
}

/// How many code units the bytes hold.
pub fn unit_count(b: &[u8]) -> usize {
    b.iter()
        .map(|&c| match c {
            0x80..=0xbf => 0,
            0xf0..=0xff => 2,
            _ => 1,
        })
        .sum()
}

fn push_code_point(out: &mut Vec<u8>, cp: u32) {
    if cp < 0x80 {
        out.push(cp as u8);
    } else if cp < 0x800 {
        out.extend([0xc0 | (cp >> 6) as u8, 0x80 | (cp & 0x3f) as u8]);
    } else if cp < 0x10000 {
        out.extend([
            0xe0 | (cp >> 12) as u8,
            0x80 | (cp >> 6 & 0x3f) as u8,
            0x80 | (cp & 0x3f) as u8,
        ]);
    } else {
        out.extend([
            0xf0 | (cp >> 18) as u8,
            0x80 | (cp >> 12 & 0x3f) as u8,
            0x80 | (cp >> 6 & 0x3f) as u8,
            0x80 | (cp & 0x3f) as u8,
        ]);
    }
}

/// WTF-8 bytes for code units: a pair as its code point, a lone
/// surrogate as its own three bytes.
pub fn from_units(units: &[u16]) -> Vec<u8> {
    if units.iter().all(|&u| u < 0x80) {
        // A unit a byte.
        return units.iter().map(|&u| u as u8).collect();
    }
    let mut out = Vec::with_capacity(units.len());
    let mut i = 0;
    while i < units.len() {
        let u = units[i] as u32;
        if (0xd800..0xdc00).contains(&u) && i + 1 < units.len() {
            let v = units[i + 1] as u32;
            if (0xdc00..0xe000).contains(&v) {
                push_code_point(&mut out, 0x10000 + ((u - 0xd800) << 10) + (v - 0xdc00));
                i += 2;
                continue;
            }
        }
        push_code_point(&mut out, u);
        i += 1;
    }
    out
}

/// The bytes with every high surrogate that a low one follows written as
/// the pair's code point: what a concatenation must answer.
pub fn canonical(b: &[u8]) -> Option<Vec<u8>> {
    let mut i = 0;
    let mut merged = false;
    while i + 5 < b.len() {
        if b[i] == 0xed && (0xa0..0xb0).contains(&b[i + 1]) && b[i + 3] == 0xed && b[i + 4] >= 0xb0
        {
            merged = true;
            break;
        }
        i += 1;
    }
    if !merged {
        return None;
    }
    Some(from_units(&units(b)))
}

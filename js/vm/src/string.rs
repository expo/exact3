//! WTF-8 permits isolated surrogates. An index entry's high bit denotes the
//! trailing UTF-16 unit of a scalar straddling a block boundary.
use crate::wire::{invalid, require, Checked};
fn scalar(b: &[u8]) -> Option<(u32, usize)> {
    let first = *b.first()?;
    let (mut cp, n, min) = match first {
        0..=127 => return Some((first as u32, 1)),
        0xc2..=0xdf => (first as u32 & 31, 2, 128),
        0xe0..=0xef => (first as u32 & 15, 3, 2048),
        0xf0..=0xf4 => (first as u32 & 7, 4, 65536),
        _ => return None,
    };
    for &c in b.get(1..n)? {
        if c & 192 != 128 {
            return None;
        }
        cp = (cp << 6) | (c as u32 & 63)
    }
    (cp >= min && cp <= 0x10ffff).then_some((cp, n))
}
#[derive(Clone, Default)]
pub(crate) struct Index {
    pub len: u32,
    pub offsets: Vec<u32>,
}
impl Index {
    fn walk(bytes: &[u8], mut block: impl FnMut(u32)) -> Checked<u32> {
        require(bytes.len() < 1 << 31, "string too long")?;
        if bytes.is_ascii() {
            return Ok(bytes.len() as u32);
        }
        let mut at = 0;
        let mut len = 0;

        let mut high = false;
        while at < bytes.len() {
            let (cp, width) = scalar(&bytes[at..]).ok_or_else(|| invalid("invalid WTF-8"))?;
            require(
                !(high && (0xdc00..=0xdfff).contains(&cp)),
                "noncanonical surrogate pair",
            )?;
            high = (0xd800..=0xdbff).contains(&cp);
            if len % 64 == 0 {
                block(at as u32)
            }
            if cp > 65535 && len % 64 == 63 {
                block(at as u32 | 1 << 31)
            }
            len += 1 + (cp > 65535) as u32;
            at += width;
        }
        Ok(len)
    }
    pub fn measure(bytes: &[u8]) -> Checked<usize> {
        let mut count = 0;
        Self::walk(bytes, |_| count += 1)?;
        Ok(count)
    }
    pub fn build(bytes: &[u8], count: usize) -> Checked<Self> {
        if count == 0 {
            return Ok(Self {
                len: bytes.len() as u32,
                offsets: Vec::new(),
            });
        }
        let mut offsets = Vec::with_capacity(count);
        let len = Self::walk(bytes, |at| offsets.push(at))?;
        Ok(Self { len, offsets })
    }
    pub fn units<'a>(&self, b: &'a [u8], start: u32) -> impl Iterator<Item = u16> + 'a {
        let (offset, skip) = if self.offsets.is_empty() {
            (start as usize, 0)
        } else if start >= self.len {
            (b.len(), 0)
        } else {
            let entry = self.offsets[(start / 64) as usize];
            (
                (entry & 0x7fffffff) as usize,
                (start % 64 + (entry >> 31)) as usize,
            )
        };
        let mut bytes = b.get(offset..).unwrap_or_default();
        std::iter::from_fn(move || {
            let (cp, n) = scalar(bytes)?;
            bytes = &bytes[n..];
            Some(if cp > 65535 {
                [
                    Some((0xd800 + ((cp - 65536) >> 10)) as u16),
                    Some((0xdc00 + (cp & 1023)) as u16),
                ]
            } else {
                [Some(cp as u16), None]
            })
        })
        .flatten()
        .flatten()
        .skip(skip)
    }
}
pub(crate) fn encode(units: impl Iterator<Item = u16>) -> Vec<u8> {
    let mut out = Vec::new();
    for c in char::decode_utf16(units) {
        match c {
            Ok(c) => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            Err(e) => {
                let u = e.unpaired_surrogate();
                out.extend([0xed, 0x80 | ((u >> 6) & 63) as u8, 0x80 | (u & 63) as u8])
            }
        }
    }
    out
}

//! Development site table reader for `hello.sites` (format `XST\x01`).
//! Validates plan digest and table checksum without linking the compiler.
use exact_engine_api::{Site, Source};
use std::collections::BTreeMap;

pub(super) struct DevelopmentSites {
    entries: BTreeMap<(u8, u64), (String, [u32; 2])>,
    files: Vec<String>,
}

impl DevelopmentSites {
    pub(super) fn read(bytes: &[u8], plan: &[u8]) -> Result<Self, String> {
        let invalid = "development sites: corrupt table; rebuild the development bundle";
        if bytes.len() < 68 || &bytes[..4] != b"XST\x01" {
            return Err(invalid.into());
        }
        if bytes[4..36] != sha256(plan) {
            return Err(
                "development sites: plan digest mismatch; rebuild the development bundle".into(),
            );
        }
        let (mut input, checksum) = bytes.split_at(bytes.len() - 32);
        if sha256(input) != *checksum {
            return Err(invalid.into());
        }
        input = &input[36..];
        let mut entries = BTreeMap::new();
        while let Some(&kind) = input.first() {
            if kind == 9 {
                if input.len() != 33 {
                    return Err(invalid.into());
                }
                break;
            }
            let (key, value) = read_entry(&mut input).ok_or(invalid)?;
            if entries.insert(key, value).is_some() {
                return Err(invalid.into());
            }
        }
        Ok(Self {
            entries,
            files: Vec::new(),
        })
    }

    pub(super) fn sources(&self) -> Vec<String> {
        self.files.clone()
    }

    pub(super) fn node_site(&mut self, declaration: u32) -> Option<Site> {
        let (path, range) = self.entries.get(&(0, u64::from(declaration)))?;
        let index = self
            .files
            .iter()
            .position(|file| file == path)
            .unwrap_or_else(|| {
                let index = self.files.len();
                self.files.push(path.clone());
                index
            });
        Some(Site {
            declaration: Some(declaration),
            source: Source {
                file: index as u32,
                start: range[0],
                end: range[1],
            },
            tokens: Vec::new(),
            contract_revision: None,
            instance: None,
        })
    }
}

fn take<'a>(input: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let out = input.get(..n)?;
    *input = &input[n..];
    Some(out)
}

fn public_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.split('/').any(|part| part.is_empty() || part == "..")
}

fn read_entry(input: &mut &[u8]) -> Option<((u8, u64), (String, [u32; 2]))> {
    let kind = take(input, 1)?[0];
    let id = u64::from_le_bytes(take(input, 8)?.try_into().ok()?);
    let len = u32::from_le_bytes(take(input, 4)?.try_into().ok()?) as usize;
    let path = core::str::from_utf8(take(input, len)?).ok()?.to_owned();
    let mut n = [0u32; 6];
    for value in &mut n {
        *value = u32::from_le_bytes(take(input, 4)?.try_into().ok()?);
    }
    if kind > 8
        || !public_path(&path)
        || n[0] > n[1]
        || n[2..].contains(&0)
        || (n[2], n[3]) > (n[4], n[5])
    {
        return None;
    }
    Some(((kind, id), (path, [n[0], n[1]])))
}

fn sha256(data: &[u8]) -> [u8; 32] {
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
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes(word.try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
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
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    let mut out = [0u8; 32];
    for (dst, word) in out.chunks_exact_mut(4).zip(h) {
        dst.copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::sha256;

    #[test]
    fn sha256_matches_standard_vector() {
        let digest = sha256(b"abc");
        let expected = [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ];
        assert_eq!(digest, expected);
    }
}

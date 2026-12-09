//! Pure cryptographic primitives shared by `exact-data` and `exact-js-ibex`
//! (LLP 1069.005 D1, D2b, D5) without pulling `exact-runner`, `exact-fs`, or `exact-kernel`.
#![forbid(unsafe_code)]

/// The agent's repeatable random stream (LLP 1069.005 D2b): the ChaCha20
/// keystream (RFC 8439 §2.3, 20 rounds) under a key that is the launch seed
/// as eight little-endian bytes followed by 24 zero bytes, with the
/// executor's label (`typescript`, `rust`) as the nonce, zero-padded to 12
/// bytes, and the block counter from 0. Each draw takes the next bytes, in
/// order; none is reused.
#[derive(Clone, Debug)]
pub struct AgentStream {
    state: [u32; 16],
    block: [u8; 64],
    used: usize,
}

impl AgentStream {
    /// The stream for `seed` (the integer `exactTime().seed` shows) and
    /// the executor `label`, at its start. A label longer than 12 bytes is
    /// cut to 12.
    pub fn new(seed: u64, label: &str) -> AgentStream {
        let mut key = [0u8; 32];
        key[..8].copy_from_slice(&seed.to_le_bytes());
        let mut nonce = [0u8; 12];
        let label = label.as_bytes();
        let n = label.len().min(12);
        nonce[..n].copy_from_slice(&label[..n]);
        AgentStream::keyed(key, nonce, 0)
    }

    fn keyed(key: [u8; 32], nonce: [u8; 12], counter: u32) -> AgentStream {
        let word = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let mut state = [0u32; 16];
        state[..4].copy_from_slice(&[0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574]);
        for i in 0..8 {
            state[4 + i] = word(&key[i * 4..]);
        }
        state[12] = counter;
        for i in 0..3 {
            state[13 + i] = word(&nonce[i * 4..]);
        }
        AgentStream {
            state,
            block: [0; 64],
            used: 64,
        }
    }

    fn next_block(&mut self) {
        let mut x = self.state;
        fn quarter(x: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
            x[a] = x[a].wrapping_add(x[b]);
            x[d] = (x[d] ^ x[a]).rotate_left(16);
            x[c] = x[c].wrapping_add(x[d]);
            x[b] = (x[b] ^ x[c]).rotate_left(12);
            x[a] = x[a].wrapping_add(x[b]);
            x[d] = (x[d] ^ x[a]).rotate_left(8);
            x[c] = x[c].wrapping_add(x[d]);
            x[b] = (x[b] ^ x[c]).rotate_left(7);
        }
        for _ in 0..10 {
            quarter(&mut x, 0, 4, 8, 12);
            quarter(&mut x, 1, 5, 9, 13);
            quarter(&mut x, 2, 6, 10, 14);
            quarter(&mut x, 3, 7, 11, 15);
            quarter(&mut x, 0, 5, 10, 15);
            quarter(&mut x, 1, 6, 11, 12);
            quarter(&mut x, 2, 7, 8, 13);
            quarter(&mut x, 3, 4, 9, 14);
        }
        for (i, word) in x.iter().enumerate() {
            let out = word.wrapping_add(self.state[i]).to_le_bytes();
            self.block[i * 4..i * 4 + 4].copy_from_slice(&out);
        }
        self.state[12] = self.state[12].wrapping_add(1);
        self.used = 0;
    }

    /// Fill `out` with the stream's next bytes.
    pub fn fill(&mut self, out: &mut [u8]) {
        for byte in out {
            if self.used == 64 {
                self.next_block();
            }
            *byte = self.block[self.used];
            self.used += 1;
        }
    }
}

/// A SHA-2 size for [`digest`] (LLP 1069.005 D1's three).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sha {
    /// SHA-256: 32 bytes.
    Sha256,
    /// SHA-384: 48 bytes.
    Sha384,
    /// SHA-512: 64 bytes.
    Sha512,
}

/// The digest of `data`: pure, so no read and allowed anywhere, as
/// `crypto.subtle.digest` is on every executor (LLP 1069.005 D1, D5).
pub fn digest(sha: Sha, data: &[u8]) -> Vec<u8> {
    use sha2::Digest;
    match sha {
        Sha::Sha256 => sha2::Sha256::digest(data).to_vec(),
        Sha::Sha384 => sha2::Sha384::digest(data).to_vec(),
        Sha::Sha512 => sha2::Sha512::digest(data).to_vec(),
    }
}

/// The most one draw fills, as WebCrypto's `getRandomValues` allows.
pub const MAX_RANDOM_BYTES: usize = 65_536;

/// A lowercase UUID v4 from 16 bytes: only the version and variant bits
/// are set, as `crypto.randomUUID()` forms one on every executor.
pub fn format_uuid(mut bytes: [u8; 16]) -> String {
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut text = String::with_capacity(36);
    for (i, byte) in bytes.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            text.push('-');
        }
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    const TYPESCRIPT_SEED_1_FIRST_UUID: &str = "deb201fb-035c-4c32-bbbf-3da08991a485";

    #[test]
    fn the_block_function_is_rfc_8439s() {
        let key: [u8; 32] = std::array::from_fn(|i| i as u8);
        let nonce = [0, 0, 0, 9, 0, 0, 0, 0x4a, 0, 0, 0, 0];
        let mut stream = AgentStream::keyed(key, nonce, 1);
        let mut block = [0u8; 64];
        stream.fill(&mut block);
        assert_eq!(
            hex(&block),
            "10f1e7e4d13b5915500fdd1fa32071c4c7d1f4c733c068030422aa9ac3d46c4e\
             d2826446079faa0914c2d705d98b02a2b5129cd1de164eb9cbd083e8a2503c4e"
        );
    }

    #[test]
    fn a_seed_and_a_label_name_one_stream_drawn_in_order() {
        let mut a = AgentStream::new(1, "typescript");
        let mut whole = [0u8; 80];
        a.fill(&mut whole);
        let mut b = AgentStream::new(1, "typescript");
        let (mut first, mut second) = ([0u8; 60], [0u8; 20]);
        b.fill(&mut first);
        b.fill(&mut second);
        assert_eq!(&whole[..60], &first);
        assert_eq!(&whole[60..], &second);
        assert_eq!(
            format_uuid(whole[..16].try_into().unwrap()),
            TYPESCRIPT_SEED_1_FIRST_UUID
        );
        let mut rust = [0u8; 16];
        AgentStream::new(1, "rust").fill(&mut rust);
        let mut other = [0u8; 16];
        AgentStream::new(2, "typescript").fill(&mut other);
        assert!(rust != whole[..16] && other != whole[..16]);
    }

    #[test]
    fn digests_are_the_sha2_vectors() {
        assert_eq!(
            hex(&digest(Sha::Sha256, b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&digest(Sha::Sha384, b"abc")),
            "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed\
             8086072ba1e7cc2358baeca134c825a7"
        );
        assert_eq!(
            hex(&digest(Sha::Sha512, b"")),
            "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce\
             47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e"
        );
    }

    #[test]
    fn uuid_sets_only_version_and_variant_bits() {
        assert_eq!(format_uuid([0; 16]), "00000000-0000-4000-8000-000000000000");
        assert_eq!(
            format_uuid(std::array::from_fn(|i| i as u8)),
            "00010203-0405-4607-8809-0a0b0c0d0e0f"
        );
    }
}

//! Fingerprints: 128 bits of a value in one pass, and `Shared`, a value shared between worlds
//! that carries its own fingerprint, computed once when it is made or edited.

use std::hash::{Hash, Hasher};
use std::rc::Rc;

/// A 128-bit fingerprint in one pass: two independent multiply-xorshift lanes over every word
/// written, each finished with MurmurHash3's avalanche. States are not chosen by an adversary,
/// and at 2^-100 or so a collision among a few tens of millions of states is not a concern.
struct Print {
    a: u64,
    b: u64,
}

impl Print {
    #[inline]
    fn word(&mut self, w: u64) {
        self.a = (self.a ^ w).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.a ^= self.a >> 32;
        self.b = (self.b ^ w.rotate_left(23)).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
        self.b ^= self.b >> 29;
    }
}

fn fmix(mut k: u64) -> u64 {
    k ^= k >> 33;
    k = k.wrapping_mul(0xff51_afd7_ed55_8ccd);
    k ^= k >> 33;
    k = k.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    k ^ (k >> 33)
}

impl Hasher for Print {
    fn write(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.chunks_exact(8);
        for c in &mut chunks {
            self.word(u64::from_le_bytes(c.try_into().unwrap()));
        }
        let rest = chunks.remainder();
        let mut last = [0u8; 8];
        last[..rest.len()].copy_from_slice(rest);
        self.word(u64::from_le_bytes(last) ^ ((rest.len() as u64) << 59));
    }
    fn write_u8(&mut self, i: u8) {
        self.word(i as u64 | 1 << 62);
    }
    fn write_u16(&mut self, i: u16) {
        self.word(i as u64 | 2 << 61);
    }
    fn write_u32(&mut self, i: u32) {
        self.word(i as u64 | 3 << 61);
    }
    fn write_u64(&mut self, i: u64) {
        self.word(i);
    }
    fn write_usize(&mut self, i: usize) {
        self.word(i as u64 ^ 0x5bd1_e995);
    }
    fn finish(&self) -> u64 {
        fmix(self.a)
    }
}

pub fn fingerprint<T: Hash>(t: &T) -> u128 {
    let mut h = Print {
        a: 0x243F_6A88_85A3_08D3,
        b: 0x1319_8A2E_0370_7344,
    };
    t.hash(&mut h);
    ((fmix(h.a) as u128) << 64) | fmix(h.b ^ h.a.rotate_left(7)) as u128
}

/// A value shared by the worlds that hold it, hashed as its fingerprint.
#[derive(Debug)]
pub struct Shared<T>(Rc<(T, u128)>);

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Shared(self.0.clone())
    }
}

impl<T: Hash + Clone> Shared<T> {
    pub fn new(t: T) -> Self {
        let p = fingerprint(&t);
        Shared(Rc::new((t, p)))
    }
    /// A change to the value; its fingerprint is made again when the change ends.
    pub fn edit(&mut self) -> Editing<'_, T> {
        Editing(self)
    }
}

impl<T> std::ops::Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0 .0
    }
}

impl<T> Hash for Shared<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.0 .1 as u64);
        state.write_u64((self.0 .1 >> 64) as u64);
    }
}

impl<T: PartialEq> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0) || (self.0 .1 == other.0 .1 && self.0 .0 == other.0 .0)
    }
}

impl<T: Eq> Eq for Shared<T> {}

pub struct Editing<'a, T: Hash + Clone>(&'a mut Shared<T>);

impl<T: Hash + Clone> std::ops::Deref for Editing<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0 .0 .0
    }
}

impl<T: Hash + Clone> std::ops::DerefMut for Editing<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut Rc::make_mut(&mut self.0 .0).0
    }
}

impl<T: Hash + Clone> Drop for Editing<'_, T> {
    fn drop(&mut self) {
        let inner = Rc::make_mut(&mut self.0 .0);
        inner.1 = fingerprint(&inner.0);
    }
}

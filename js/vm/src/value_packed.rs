//! The value word as one integer: a double is its own bits, and every other
//! value is a tag in the bits a double leaves unused (a quiet NaN's payload)
//! over a 32-bit payload or a handle's kind and index.
use super::{HandleKind, HANDLE, NAN, NATIVE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct JsValue(u64);
impl JsValue {
    pub(crate) const HOLE: Self = Self(0x7fff000000000000);
    pub const UNDEFINED: Self = Self(0x7ff9_0000_0000_0000);
    pub const NULL: Self = Self(0x7ffa_0000_0000_0000);
    pub fn bool(b: bool) -> Self {
        Self(0x7ffb_0000_0000_0000 | b as u64)
    }
    pub const fn int(n: i32) -> Self {
        Self(0x7ffc_0000_0000_0000 | n as u32 as u64)
    }
    pub fn number(n: f64) -> Self {
        Self(if n.is_nan() { NAN } else { n.to_bits() })
    }
    pub(crate) fn core_method(id: u16) -> Self {
        Self(NATIVE + u64::from(id))
    }
    pub(crate) fn core_id(self) -> Option<u16> {
        self.0.checked_sub(NATIVE)?.try_into().ok()
    }
    pub fn typed_method(id: u16) -> Self {
        Self(NATIVE + 0x10000 + u64::from(id))
    }
    pub(crate) fn typed_id(self) -> Option<u16> {
        self.0.checked_sub(NATIVE + 0x10000)?.try_into().ok()
    }
    pub(crate) fn intl_method(id: u16) -> Self {
        Self(NATIVE + 0x20000 + u64::from(id))
    }
    pub(crate) fn intl_id(self) -> Option<u16> {
        self.0.checked_sub(NATIVE + 0x20000)?.try_into().ok()
    }
    pub fn bits(self) -> u64 {
        self.0
    }
    pub(crate) fn word(n: u64) -> Self {
        Self(n)
    }
    pub fn handle(kind: HandleKind, id: u32) -> Self {
        Self(HANDLE | (kind as u64) << 32 | id as u64)
    }
    pub fn reference(self) -> Option<(HandleKind, u32)> {
        if self.0 >> 40 != HANDLE >> 40 {
            return None;
        }
        Some((HandleKind::decode((self.0 >> 32) as u8)?, self.0 as u32))
    }
    pub(crate) fn handle_id(self, kind: HandleKind) -> Option<u32> {
        (self.0 >> 32 == (HANDLE >> 32 | kind as u64)).then_some(self.0 as u32)
    }
    pub fn as_number(self) -> Option<f64> {
        if self.0 >> 32 == 0x7ffc_0000 {
            return Some(self.0 as i32 as f64);
        }
        let n = f64::from_bits(self.0);
        (!n.is_nan() || self.0 == NAN).then_some(n)
    }
    pub fn as_bool(self) -> Option<bool> {
        // The two booleans differ only in the lowest bit.
        (self.0 | 1 == Self::bool(true).0).then_some(self.0 & 1 == 1)
    }
}

super::derived!();

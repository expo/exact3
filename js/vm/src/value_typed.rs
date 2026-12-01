//! The value word as two fields, a head and a payload: a reference's kind
//! is in its head and its index is its payload, read as a field and never
//! cut out of an integer. The 64 bits are the packed word's, so a record's
//! words and an image's bytes are the same under either.
use super::{HandleKind, HANDLE, NAN, NATIVE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C, align(8))]
pub struct JsValue {
    /// The low half: an integer, a boolean, a built-in's identity or a
    /// handle's index; a double's low bits.
    payload: u32,
    /// The high half: the tag, with a handle's kind in its low byte; a
    /// double's high bits.
    head: u32,
}
const BOOL: u32 = 0x7ffb_0000;
const INT: u32 = 0x7ffc_0000;
const REFERENCE: u32 = (HANDLE >> 32) as u32;
const BUILTIN: u32 = (NATIVE >> 32) as u32;
impl JsValue {
    pub(crate) const HOLE: Self = Self::word(0x7fff000000000000);
    pub const UNDEFINED: Self = Self::word(0x7ff9_0000_0000_0000);
    pub const NULL: Self = Self::word(0x7ffa_0000_0000_0000);
    pub fn bool(b: bool) -> Self {
        Self {
            payload: b as u32,
            head: BOOL,
        }
    }
    pub const fn int(n: i32) -> Self {
        Self {
            payload: n as u32,
            head: INT,
        }
    }
    pub fn number(n: f64) -> Self {
        Self::word(if n.is_nan() { NAN } else { n.to_bits() })
    }
    /// The built-in whose identity is `id` in the range from `base`.
    fn identity(self, base: u32) -> Option<u16> {
        if self.head != BUILTIN {
            return None;
        }
        self.payload.checked_sub(base)?.try_into().ok()
    }
    pub(crate) fn core_method(id: u16) -> Self {
        Self {
            payload: id.into(),
            head: BUILTIN,
        }
    }
    pub(crate) fn core_id(self) -> Option<u16> {
        self.identity(0)
    }
    pub fn typed_method(id: u16) -> Self {
        Self {
            payload: 0x10000 + u32::from(id),
            head: BUILTIN,
        }
    }
    pub(crate) fn typed_id(self) -> Option<u16> {
        self.identity(0x10000)
    }
    pub(crate) fn intl_method(id: u16) -> Self {
        Self {
            payload: 0x20000 + u32::from(id),
            head: BUILTIN,
        }
    }
    pub(crate) fn intl_id(self) -> Option<u16> {
        self.identity(0x20000)
    }
    pub fn bits(self) -> u64 {
        u64::from(self.head) << 32 | u64::from(self.payload)
    }
    pub(crate) const fn word(n: u64) -> Self {
        Self {
            payload: n as u32,
            head: (n >> 32) as u32,
        }
    }
    pub fn handle(kind: HandleKind, id: u32) -> Self {
        Self {
            payload: id,
            head: REFERENCE | kind as u32,
        }
    }
    pub fn reference(self) -> Option<(HandleKind, u32)> {
        if self.head >> 8 != REFERENCE >> 8 {
            return None;
        }
        Some((HandleKind::decode(self.head as u8)?, self.payload))
    }
    pub(crate) fn handle_id(self, kind: HandleKind) -> Option<u32> {
        (self.head == REFERENCE | kind as u32).then_some(self.payload)
    }
    pub fn as_number(self) -> Option<f64> {
        if self.head == INT {
            return Some(self.payload as i32 as f64);
        }
        let n = f64::from_bits(self.bits());
        (!n.is_nan() || self.bits() == NAN).then_some(n)
    }
    pub fn as_bool(self) -> Option<bool> {
        (self.head == BOOL && self.payload | 1 == 1).then_some(self.payload & 1 == 1)
    }
}

super::derived!();

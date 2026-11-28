use std::fmt;

const TAG_MASK: u64 = 0xffff_0000_0000_0000;
const INT: u64 = 0xfff9_0000_0000_0000;
const REF: u64 = 0xfffa_0000_0000_0000;
const BOOL: u64 = 0xfffb_0000_0000_0000;
const UNDEFINED: u64 = 0xfffc_0000_0000_0000;
const HOLE: u64 = 0xfffd_0000_0000_0000;
const CANONICAL_NAN: u64 = 0x7ff8_0000_0000_0000;

/// A boxed 64-bit word. Heap references are stable 32-bit indices, not pointers.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
#[repr(transparent)]
pub struct Value(u64);

impl Value {
    pub const UNDEFINED: Self = Self(UNDEFINED);
    pub const HOLE: Self = Self(HOLE);

    pub fn int(n: i32) -> Self {
        Self(INT | u64::from(n as u32))
    }

    pub fn number(n: f64) -> Self {
        if n.is_nan() {
            Self(CANONICAL_NAN)
        } else if n.fract() == 0.0 && n >= i32::MIN as f64 && n <= i32::MAX as f64 {
            Self::int(n as i32)
        } else {
            Self(n.to_bits())
        }
    }

    pub fn reference(index: u32) -> Self {
        Self(REF | u64::from(index))
    }

    pub fn boolean(value: bool) -> Self {
        Self(BOOL | u64::from(value))
    }

    pub fn as_i32(self) -> Option<i32> {
        (self.0 & TAG_MASK == INT).then(|| self.0 as u32 as i32)
    }

    pub fn as_number(self) -> Option<f64> {
        if let Some(n) = self.as_i32() {
            Some(f64::from(n))
        } else if !matches!(self.0 & TAG_MASK, REF | BOOL | UNDEFINED | HOLE) {
            Some(f64::from_bits(self.0))
        } else {
            None
        }
    }

    pub fn as_ref(self) -> Option<u32> {
        (self.0 & TAG_MASK == REF).then(|| self.0 as u32)
    }

    pub fn as_bool(self) -> Option<bool> {
        (self.0 & TAG_MASK == BOOL).then(|| self.0 & 1 != 0)
    }

    pub fn is_truthy(self) -> bool {
        match self.0 & TAG_MASK {
            BOOL => self.0 & 1 != 0,
            UNDEFINED | HOLE => false,
            _ => self.as_number().is_none_or(|n| n != 0.0 && !n.is_nan()),
        }
    }

    pub fn bits(self) -> u64 {
        self.0
    }

    pub fn from_bits(bits: u64) -> Self {
        Self(bits)
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(n) = self.as_i32() {
            write!(f, "{n}")
        } else if let Some(n) = self.as_number() {
            write!(f, "{n:?}")
        } else if let Some(r) = self.as_ref() {
            write!(f, "@{r}")
        } else if let Some(b) = self.as_bool() {
            write!(f, "{b}")
        } else if *self == Self::UNDEFINED {
            write!(f, "undefined")
        } else {
            write!(f, "<hole>")
        }
    }
}

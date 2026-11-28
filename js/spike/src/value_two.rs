use std::fmt;

const TAG_MASK: u64 = 0xffff_0000_0000_0000;
const INT: u64 = 0xfff9_0000_0000_0000;
const REF: u64 = 0xfffa_0000_0000_0000;
const BOOL: u64 = 0xfffb_0000_0000_0000;
const UNDEFINED: u64 = 0xfffc_0000_0000_0000;
const HOLE: u64 = 0xfffd_0000_0000_0000;
const CANONICAL_NAN: u64 = 0x7ff8_0000_0000_0000;

/// The alternative two-word enum, retained only for the spike reading.
#[derive(Clone, Copy, Debug)]
pub enum Value {
    Number(f64),
    Integer(i32),
    Reference(u32),
    Boolean(bool),
    Undefined,
    Hole,
}

impl Value {
    pub const UNDEFINED: Self = Self::Undefined;
    pub const HOLE: Self = Self::Hole;

    pub fn int(n: i32) -> Self {
        Self::Integer(n)
    }

    pub fn number(n: f64) -> Self {
        if n.is_nan() {
            Self::Number(f64::from_bits(CANONICAL_NAN))
        } else if n.fract() == 0.0 && n >= i32::MIN as f64 && n <= i32::MAX as f64 {
            Self::Integer(n as i32)
        } else {
            Self::Number(n)
        }
    }

    pub fn reference(index: u32) -> Self {
        Self::Reference(index)
    }

    pub fn boolean(value: bool) -> Self {
        Self::Boolean(value)
    }

    pub fn as_i32(self) -> Option<i32> {
        match self {
            Self::Integer(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_number(self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(value),
            Self::Integer(value) => Some(f64::from(value)),
            _ => None,
        }
    }

    pub fn as_ref(self) -> Option<u32> {
        match self {
            Self::Reference(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_bool(self) -> Option<bool> {
        match self {
            Self::Boolean(value) => Some(value),
            _ => None,
        }
    }

    pub fn is_truthy(self) -> bool {
        match self {
            Self::Boolean(value) => value,
            Self::Undefined | Self::Hole => false,
            Self::Number(value) => value != 0.0 && !value.is_nan(),
            Self::Integer(value) => value != 0,
            Self::Reference(_) => true,
        }
    }

    pub fn bits(self) -> u64 {
        match self {
            Self::Number(value) => value.to_bits(),
            Self::Integer(value) => INT | u64::from(value as u32),
            Self::Reference(value) => REF | u64::from(value),
            Self::Boolean(value) => BOOL | u64::from(value),
            Self::Undefined => UNDEFINED,
            Self::Hole => HOLE,
        }
    }

    pub fn from_bits(bits: u64) -> Self {
        match bits & TAG_MASK {
            INT => Self::Integer(bits as u32 as i32),
            REF => Self::Reference(bits as u32),
            BOOL => Self::Boolean(bits & 1 != 0),
            UNDEFINED => Self::Undefined,
            HOLE => Self::Hole,
            _ => Self::Number(f64::from_bits(bits)),
        }
    }
}

impl Default for Value {
    fn default() -> Self {
        Self::Number(0.0)
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        self.bits() == other.bits()
    }
}

impl Eq for Value {}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

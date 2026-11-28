//! A value. The default is one 64-bit word: an IEEE double, its every NaN
//! canonical, or a tag in the quiet-NaN space above it. `enum-values` makes
//! it a two-word enum instead; the image encodes both as the word.

/// Canonical quiet NaN.
pub const CANON_NAN: u64 = 0x7ff8_0000_0000_0000;
/// Words at or above this are not numbers.
const NUM_LIMIT: u64 = 0xfff9 << 48;
const TAG_OBJ: u64 = 0xfffa << 48;
const TAG_SPECIAL: u64 = 0xfffb << 48;
const TAG_MASK: u64 = 0xffff << 48;
const UNDEF: u64 = TAG_SPECIAL;
const NULL: u64 = TAG_SPECIAL | 1;
const FALSE: u64 = TAG_SPECIAL | 2;
const TRUE: u64 = TAG_SPECIAL | 3;

#[inline(always)]
fn canon(f: f64) -> u64 {
    if f.is_nan() {
        CANON_NAN
    } else {
        f.to_bits()
    }
}

#[cfg(not(feature = "enum-values"))]
mod repr {
    use super::*;
    /// One word.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    #[repr(transparent)]
    pub struct Value(u64);

    impl Value {
        pub const UNDEFINED: Value = Value(UNDEF);
        pub const NULL: Value = Value(NULL);
        pub const FALSE: Value = Value(FALSE);
        pub const TRUE: Value = Value(TRUE);
        #[inline(always)]
        pub fn num(f: f64) -> Value {
            Value(canon(f))
        }
        #[inline(always)]
        pub fn obj(h: u32) -> Value {
            Value(TAG_OBJ | h as u64)
        }
        #[inline(always)]
        pub fn raw(w: u64) -> Value {
            Value(w)
        }
        #[inline(always)]
        pub fn bits(self) -> u64 {
            self.0
        }
        #[inline(always)]
        pub fn from_bits(w: u64) -> Value {
            Value(w)
        }
        #[inline(always)]
        pub fn as_raw(self) -> u64 {
            self.0
        }
        #[inline(always)]
        pub fn is_num(self) -> bool {
            self.0 < NUM_LIMIT
        }
        #[inline(always)]
        pub fn as_num(self) -> Option<f64> {
            if self.is_num() {
                Some(f64::from_bits(self.0))
            } else {
                None
            }
        }
        /// The number, for a value already known to be one.
        #[inline(always)]
        pub fn num_unchecked(self) -> f64 {
            f64::from_bits(self.0)
        }
        #[inline(always)]
        pub fn as_obj(self) -> Option<u32> {
            if self.0 & TAG_MASK == TAG_OBJ {
                Some(self.0 as u32)
            } else {
                None
            }
        }
        #[inline(always)]
        pub fn as_bool(self) -> Option<bool> {
            match self.0 {
                TRUE => Some(true),
                FALSE => Some(false),
                _ => None,
            }
        }
        #[inline(always)]
        pub fn bool(b: bool) -> Value {
            Value(if b { TRUE } else { FALSE })
        }
    }
}

#[cfg(feature = "enum-values")]
mod repr {
    use super::*;
    /// Two words.
    #[derive(Clone, Copy, Debug)]
    pub enum Value {
        Num(f64),
        Obj(u32),
        Undef,
        Null,
        Bool(bool),
        Raw(u64),
    }
    impl PartialEq for Value {
        fn eq(&self, o: &Value) -> bool {
            self.bits() == o.bits()
        }
    }
    impl Eq for Value {}

    impl Value {
        pub const UNDEFINED: Value = Value::Undef;
        pub const NULL: Value = Value::Null;
        pub const FALSE: Value = Value::Bool(false);
        pub const TRUE: Value = Value::Bool(true);
        #[inline(always)]
        pub fn num(f: f64) -> Value {
            Value::Num(f64::from_bits(canon(f)))
        }
        #[inline(always)]
        pub fn obj(h: u32) -> Value {
            Value::Obj(h)
        }
        #[inline(always)]
        pub fn raw(w: u64) -> Value {
            Value::Raw(w)
        }
        #[inline(always)]
        pub fn as_raw(self) -> u64 {
            match self {
                Value::Raw(w) => w,
                v => v.bits(),
            }
        }
        pub fn bits(self) -> u64 {
            match self {
                Value::Num(f) => f.to_bits(),
                Value::Obj(h) => TAG_OBJ | h as u64,
                Value::Undef => UNDEF,
                Value::Null => NULL,
                Value::Bool(b) => {
                    if b {
                        TRUE
                    } else {
                        FALSE
                    }
                }
                Value::Raw(w) => w,
            }
        }
        pub fn from_bits(w: u64) -> Value {
            if w < NUM_LIMIT {
                Value::Num(f64::from_bits(w))
            } else if w & TAG_MASK == TAG_OBJ {
                Value::Obj(w as u32)
            } else {
                match w {
                    UNDEF => Value::Undef,
                    NULL => Value::Null,
                    TRUE => Value::Bool(true),
                    FALSE => Value::Bool(false),
                    _ => Value::Raw(w),
                }
            }
        }
        #[inline(always)]
        pub fn is_num(self) -> bool {
            matches!(self, Value::Num(_))
        }
        #[inline(always)]
        pub fn as_num(self) -> Option<f64> {
            match self {
                Value::Num(f) => Some(f),
                _ => None,
            }
        }
        #[inline(always)]
        pub fn num_unchecked(self) -> f64 {
            match self {
                Value::Num(f) => f,
                _ => f64::NAN,
            }
        }
        #[inline(always)]
        pub fn as_obj(self) -> Option<u32> {
            match self {
                Value::Obj(h) => Some(h),
                _ => None,
            }
        }
        #[inline(always)]
        pub fn as_bool(self) -> Option<bool> {
            match self {
                Value::Bool(b) => Some(b),
                _ => None,
            }
        }
        #[inline(always)]
        pub fn bool(b: bool) -> Value {
            Value::Bool(b)
        }
    }
}

pub use repr::Value;

impl Value {
    /// ECMAScript ToNumber for the primitives the spike holds; an object
    /// answers `None` (the spike refuses it rather than guess).
    pub fn to_number(self) -> Option<f64> {
        if let Some(n) = self.as_num() {
            return Some(n);
        }
        if let Some(b) = self.as_bool() {
            return Some(if b { 1. } else { 0. });
        }
        if self == Value::UNDEFINED {
            return Some(f64::NAN);
        }
        if self == Value::NULL {
            return Some(0.);
        }
        None
    }

    /// ToBoolean for the primitives and objects the spike holds.
    pub fn truthy(self) -> bool {
        if let Some(n) = self.as_num() {
            return !(n == 0. || n.is_nan());
        }
        if let Some(b) = self.as_bool() {
            return b;
        }
        self.as_obj().is_some()
    }

    /// IsStrictlyEqual.
    pub fn strict_eq(self, o: Value) -> bool {
        match (self.as_num(), o.as_num()) {
            (Some(a), Some(b)) => a == b,
            (None, None) => self == o,
            _ => false,
        }
    }
}

/// ECMAScript ToInt32 of a number.
#[inline(always)]
pub fn to_int32(d: f64) -> i32 {
    if d.abs() < 2147483648.0 {
        return d as i32;
    }
    if !d.is_finite() {
        return 0;
    }
    let m = d.trunc().rem_euclid(4294967296.0);
    m as u32 as i32
}

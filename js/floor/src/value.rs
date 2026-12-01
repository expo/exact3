//! One-word values. A double is its own bits; the hardware's default NaN
//! (`0xfff8…`) and the canonical one stay doubles, and the seven patterns
//! above them are tags. An integer has a tag so that counters, indices and
//! bit operations stay out of floating point.
pub type V = u64;

pub const T_INT: u64 = 0xfff9 << 48;
pub const T_BOOL: u64 = 0xfffa << 48;
pub const UNDEF: V = 0xfffb << 48;
pub const NULL: V = 0xfffc << 48;
/// An array hole, and the empty answer of an internal lookup.
pub const HOLE: V = 0xfffd << 48;
/// Strings and symbols.
pub const T_STR: u64 = 0xfffe << 48;
pub const T_OBJ: u64 = 0xffff << 48;
pub const FALSE: V = T_BOOL;
pub const TRUE: V = T_BOOL | 1;

#[inline(always)]
pub fn is_int(v: V) -> bool {
    v >> 32 == T_INT >> 32
}
#[inline(always)]
pub fn both_int(a: V, b: V) -> bool {
    ((a ^ T_INT) | (b ^ T_INT)) >> 32 == 0
}
#[inline(always)]
pub fn int(i: i32) -> V {
    T_INT | i as u32 as u64
}
#[inline(always)]
pub fn as_int(v: V) -> i32 {
    v as i32
}
#[inline(always)]
pub fn is_dbl(v: V) -> bool {
    v < T_INT
}
#[inline(always)]
pub fn is_num(v: V) -> bool {
    v < T_BOOL
}
#[inline(always)]
pub fn dbl(f: f64) -> V {
    f.to_bits()
}
/// A number in its preferred form: an integer when it is one.
#[inline]
pub fn num(f: f64) -> V {
    let i = f as i32;
    if i as f64 == f && (i != 0 || f.to_bits() == 0) {
        int(i)
    } else if f.is_nan() {
        0x7ff8 << 48
    } else {
        f.to_bits()
    }
}
#[inline(always)]
pub fn to_f64(v: V) -> f64 {
    if is_int(v) {
        as_int(v) as f64
    } else {
        f64::from_bits(v)
    }
}
#[inline(always)]
pub fn boolean(b: bool) -> V {
    T_BOOL | b as u64
}
#[inline(always)]
pub fn is_obj(v: V) -> bool {
    v >= T_OBJ
}
#[inline(always)]
pub fn is_str(v: V) -> bool {
    v >> 48 == T_STR >> 48
}
#[inline(always)]
pub fn is_heap(v: V) -> bool {
    v >= T_STR
}

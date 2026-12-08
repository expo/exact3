//! Checked `i53` integer arithmetic, finite `+0.0`-canonical floating-point helpers,
//! IEEE-754 exact half-away-from-zero rounding, and explicit Unicode scalar / strict
//! UTF-16 string operations (`LLP 1229.001` D3).
//!
//! Pure `#![no_std]` + `alloc` with zero `libm` dependency so `apps/hello` and
//! every runtime share one canonical implementation.

use alloc::string::String;

/// Maximum exact Slate `int` (`2^53 - 1 = 9_007_199_254_740_991`).
pub const I53_MAX: i64 = (1i64 << 53) - 1;
/// Minimum exact Slate `int` (`-(2^53 - 1) = -9_007_199_254_740_991`).
pub const I53_MIN: i64 = -I53_MAX;

/// IEEE-754 threshold `2^52`: every finite `f64` with `|x| >= 2^52` is already integral.
const TWO_POW_52: f64 = 4_503_599_627_370_496.0;

/// Rounding mode operand for `Opcode::FloatToInt(u8)`.
pub const FLOAT_TO_INT_TRUNC: u8 = 0;
/// Rounding mode operand for `Opcode::FloatToInt(u8)`: exact half-away-from-zero.
pub const FLOAT_TO_INT_ROUND: u8 = 1;
/// Rounding mode operand for `Opcode::FloatToInt(u8)`: floor toward `-∞`.
pub const FLOAT_TO_INT_FLOOR: u8 = 2;

/// Whether `n` lies in the exact Slate `i53` range `[I53_MIN, I53_MAX]`.
#[inline]
pub const fn is_i53(n: i64) -> bool {
    n >= I53_MIN && n <= I53_MAX
}

/// Canonicalize a finite float, normalizing `-0.0` to `+0.0` and refusing `NaN`/`±∞`.
#[inline]
pub fn canonical_f64(x: f64) -> Option<f64> {
    if !x.is_finite() {
        return None;
    }
    Some(if x == 0.0 { 0.0 } else { x })
}

/// Checked `i53` addition (`a + b`); returns `None` when `|result| > I53_MAX`.
#[inline]
pub fn i53_add(a: i64, b: i64) -> Option<i64> {
    let r = (a as i128).checked_add(b as i128)?;
    if r >= I53_MIN as i128 && r <= I53_MAX as i128 {
        Some(r as i64)
    } else {
        None
    }
}

/// Checked `i53` subtraction (`a - b`); returns `None` when `|result| > I53_MAX`.
#[inline]
pub fn i53_sub(a: i64, b: i64) -> Option<i64> {
    let r = (a as i128).checked_sub(b as i128)?;
    if r >= I53_MIN as i128 && r <= I53_MAX as i128 {
        Some(r as i64)
    } else {
        None
    }
}

/// Checked `i53` multiplication (`a * b`); returns `None` when `|result| > I53_MAX`.
#[inline]
pub fn i53_mul(a: i64, b: i64) -> Option<i64> {
    let r = (a as i128).checked_mul(b as i128)?;
    if r >= I53_MIN as i128 && r <= I53_MAX as i128 {
        Some(r as i64)
    } else {
        None
    }
}

/// Checked `i53` division truncating toward zero (`a / b`); returns `None` when `b == 0`.
#[inline]
pub fn i53_div(a: i64, b: i64) -> Option<i64> {
    if b == 0 || !is_i53(a) || !is_i53(b) {
        return None;
    }
    let r = a / b;
    is_i53(r).then_some(r)
}

/// Checked `i53` remainder truncating toward zero (`-7 rem 2 == -1`); returns `None` when `b == 0`.
#[inline]
pub fn i53_rem(a: i64, b: i64) -> Option<i64> {
    if b == 0 || !is_i53(a) || !is_i53(b) {
        return None;
    }
    let r = a % b;
    is_i53(r).then_some(r)
}

/// Checked `i53` negation (`-a`); returns `None` when `|result| > I53_MAX`.
#[inline]
pub fn i53_neg(a: i64) -> Option<i64> {
    let r = (a as i128).checked_neg()?;
    if r >= I53_MIN as i128 && r <= I53_MAX as i128 {
        Some(r as i64)
    } else {
        None
    }
}

/// Exact `#![no_std]` IEEE-754 truncation toward zero, normalizing `-0.0` to `+0.0`.
#[inline]
pub fn trunc_f64(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    if x == 0.0 {
        return 0.0;
    }
    let neg = x < 0.0;
    let a = if neg { -x } else { x };
    if a >= TWO_POW_52 {
        return x;
    }
    let t = (a as u64) as f64;
    if t == 0.0 {
        0.0
    } else if neg {
        -t
    } else {
        t
    }
}

/// Exact `#![no_std]` IEEE-754 floor toward `-∞`, normalizing `-0.0` to `+0.0`.
#[inline]
pub fn floor_f64(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    if x == 0.0 {
        return 0.0;
    }
    let neg = x < 0.0;
    let a = if neg { -x } else { x };
    if a >= TWO_POW_52 {
        return x;
    }
    let t = (a as u64) as f64;
    let r = if neg && a > t {
        -(t + 1.0)
    } else if neg {
        -t
    } else {
        t
    };
    if r == 0.0 {
        0.0
    } else {
        r
    }
}

/// Exact `#![no_std]` IEEE-754 half-away-from-zero rounding (`LLP 1229.001` D3.2).
///
/// Matches Rust `f64::round` on every finite value while normalizing `-0.0` to `+0.0`:
/// - `round_half_away_from_zero(-2.5) == -3.0`
/// - `round_half_away_from_zero(0.49999999999999994) == 0.0`
/// - `round_half_away_from_zero(4503599627370497.0) == 4503599627370497.0`
/// - `round_half_away_from_zero(-0.0).to_bits() == 0.0f64.to_bits()`
#[inline]
pub fn round_half_away_from_zero(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    if x == 0.0 {
        return 0.0;
    }
    let neg = x < 0.0;
    let a = if neg { -x } else { x };
    if a >= TWO_POW_52 {
        return x;
    }
    let t = (a as u64) as f64;
    let r = if (a - t) >= 0.5 { t + 1.0 } else { t };
    if r == 0.0 {
        0.0
    } else if neg {
        -r
    } else {
        r
    }
}

/// Convert a finite float to a checked `i53` integer under `mode`
/// (`0 = trunc`, `1 = round half-away-from-zero`, `2 = floor`).
/// Returns `None` on non-finite inputs, unknown mode, or out-of-`i53` results.
#[inline]
pub fn float_to_int(x: f64, mode: u8) -> Option<i64> {
    if !x.is_finite() {
        return None;
    }
    let r = match mode {
        FLOAT_TO_INT_TRUNC => trunc_f64(x),
        FLOAT_TO_INT_ROUND => round_half_away_from_zero(x),
        FLOAT_TO_INT_FLOOR => floor_f64(x),
        _ => return None,
    };
    if !r.is_finite() || r < (I53_MIN as f64) || r > (I53_MAX as f64) {
        return None;
    }
    let i = r as i64;
    ((i as f64) == r && is_i53(i)).then_some(i)
}

/// Error returned when decoding UTF-16 containing a lone surrogate (`LLP 1229.001` D3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Utf16Error {
    /// Code-unit index of the offending unpaired surrogate.
    pub index: usize,
    /// Offending UTF-16 code unit.
    pub unit: u16,
}

/// Strictly decode UTF-16 code units into UTF-8, rejecting lone surrogates fail-closed
/// without replacing them with `U+FFFD` (`LLP 1229.001` D3.1).
pub fn decode_utf16_strict(units: &[u16]) -> Result<String, Utf16Error> {
    let mut out = String::with_capacity(units.len());
    let mut i = 0usize;
    while i < units.len() {
        let u = units[i];
        if (0xD800..=0xDBFF).contains(&u) {
            if i + 1 >= units.len() {
                return Err(Utf16Error { index: i, unit: u });
            }
            let low = units[i + 1];
            if !(0xDC00..=0xDFFF).contains(&low) {
                return Err(Utf16Error { index: i, unit: u });
            }
            let cp = 0x10000 + (((u as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
            let ch = char::from_u32(cp).ok_or(Utf16Error { index: i, unit: u })?;
            out.push(ch);
            i += 2;
        } else if (0xDC00..=0xDFFF).contains(&u) {
            return Err(Utf16Error { index: i, unit: u });
        } else {
            let ch = char::from_u32(u as u32).ok_or(Utf16Error { index: i, unit: u })?;
            out.push(ch);
            i += 1;
        }
    }
    Ok(out)
}

/// Count Unicode scalar values (`O(1)` ASCII fast path).
#[inline]
pub fn string_scalars(s: &str) -> i64 {
    if s.is_ascii() {
        s.len() as i64
    } else {
        s.chars().count() as i64
    }
}

/// Count UTF-16 code units (`O(1)` ASCII fast path).
#[inline]
pub fn string_utf16_len(s: &str) -> i64 {
    if s.is_ascii() {
        s.len() as i64
    } else {
        s.encode_utf16().count() as i64
    }
}

/// Count UTF-8 bytes (`O(1)`).
#[inline]
pub fn string_utf8_bytes(s: &str) -> i64 {
    s.len() as i64
}

/// Convert a Unicode scalar index (clamped to `0..=scalars`) into a UTF-16 code-unit offset.
pub fn scalar_to_utf16(s: &str, scalar_idx: i64) -> i64 {
    if scalar_idx <= 0 {
        return 0;
    }
    if s.is_ascii() {
        return scalar_idx.min(s.len() as i64);
    }
    let mut u16_off = 0i64;
    for (seen, ch) in s.chars().enumerate() {
        if (seen as i64) >= scalar_idx {
            break;
        }
        u16_off += ch.len_utf16() as i64;
    }
    u16_off
}

/// Convert a UTF-16 code-unit offset (clamped to `0..=utf16Length`) into a Unicode scalar index.
/// If `utf16_idx` falls inside a surrogate pair, rounds down to the start of that scalar.
pub fn utf16_to_scalar(s: &str, utf16_idx: i64) -> i64 {
    if utf16_idx <= 0 {
        return 0;
    }
    if s.is_ascii() {
        return utf16_idx.min(s.len() as i64);
    }
    let mut u16_off = 0i64;
    let mut scalars = 0i64;
    for ch in s.chars() {
        let next = u16_off + ch.len_utf16() as i64;
        if next > utf16_idx {
            break;
        }
        u16_off = next;
        scalars += 1;
    }
    scalars
}

/// Slice `s` by Unicode scalar indices `[start, end)` with negative-from-end clamping.
pub fn slice_scalars(s: &str, start: i64, end: i64) -> &str {
    let total = string_scalars(s);
    let norm = |idx: i64| -> usize {
        let clamped = if idx < 0 {
            (total + idx).max(0)
        } else {
            idx.min(total)
        };
        clamped as usize
    };
    let a = norm(start);
    let b = norm(end);
    if a >= b {
        return "";
    }
    if s.is_ascii() {
        return &s[a..b];
    }
    let mut start_byte = s.len();
    let mut end_byte = s.len();
    for (i, (byte_idx, _)) in s.char_indices().enumerate() {
        if i == a {
            start_byte = byte_idx;
        }
        if i == b {
            end_byte = byte_idx;
            break;
        }
    }
    &s[start_byte..end_byte]
}

/// Exact integer-millisecond next beat strictly after `now_ms` (`LLP 1229.002` D2.4):
/// `((now_ms / interval_ms) + 1) * interval_ms` (e.g. `beat_after_ms(1000, 500) == Some(1500)`).
pub const fn beat_after_ms(now_ms: u64, interval_ms: u64) -> Option<u64> {
    if interval_ms == 0 {
        return None;
    }
    match (now_ms / interval_ms).checked_add(1) {
        Some(k) => k.checked_mul(interval_ms),
        None => None,
    }
}

/// First beat `nominal + k * period` (`k >= 1`) strictly after `cutoff` (`LLP 1229.002` D2.4).
/// Uses exact integer arithmetic when `nominal`, `period`, and `cutoff` are non-negative
/// `i53` integer milliseconds so timers and polls never drift; falls back cleanly for
/// fractional sub-millisecond periods.
pub fn beat_after_phase(nominal: f64, period: f64, cutoff: f64) -> f64 {
    if !nominal.is_finite() || !period.is_finite() || !cutoff.is_finite() || period <= 0.0 {
        return f64::INFINITY;
    }
    let is_u53 = |v: f64| v >= 0.0 && v <= I53_MAX as f64 && trunc_f64(v) == v;
    if is_u53(nominal) && is_u53(period) && is_u53(cutoff) {
        let nom = nominal as u64;
        let per = period as u64;
        let cut = cutoff as u64;
        if per == 0 {
            return f64::INFINITY;
        }
        let next = if cut < nom {
            nom.checked_add(per)
        } else {
            ((cut - nom) / per)
                .checked_add(1)
                .and_then(|k| k.checked_mul(per))
                .and_then(|delta| nom.checked_add(delta))
        };
        return match next {
            Some(v) if v <= I53_MAX as u64 => v as f64,
            _ => f64::INFINITY,
        };
    }
    let mut k = (floor_f64((cutoff - nominal) / period) + 1.0).max(1.0);
    while k > 1.0 && nominal + (k - 1.0) * period > cutoff {
        k -= 1.0;
    }
    while nominal + k * period <= cutoff {
        k += 1.0;
    }
    nominal + k * period
}

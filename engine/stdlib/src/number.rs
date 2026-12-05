//! `Math.round`, `Math.max`, `Math.min` and the strict numeral `parseNumber` reads.
use alloc::{string::String, vec::Vec};

/// `Math.round` (ECMA-262): the integer nearest `x`, a tie toward +∞, and -0
/// for a negative `x` that rounds to zero; NaN and the infinities are their
/// own. `x - floor(x)` is exact for a finite double (below 2^52 the two share
/// the grid; above it `x` is already an integer), so the tie test is too.
/// Not `f64::round`, which breaks a tie away from zero. @ref LLP 1102 §3.2
#[inline]
pub fn js_round(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    #[cfg(not(exact_core_no_std))]
    let f = x.floor();
    #[cfg(exact_core_no_std)]
    let f = libm::floor(x);
    let r = if x - f >= 0.5 { f + 1.0 } else { f };
    if r == 0.0 && x.is_sign_negative() {
        -0.0
    } else {
        r
    }
}

/// `Math.max` of two numbers (ECMA-262 §21.3.2.24): NaN when either is NaN,
/// and +0 above -0. Not `f64::max`, which returns the other operand of a NaN.
#[inline]
pub fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a > b || a == b && a.is_sign_positive() {
        // Equal and nonzero, they are the same double; of two zeros, +0.
        a
    } else {
        b
    }
}

/// `Math.min` of two numbers (ECMA-262 §21.3.2.25): NaN when either is NaN,
/// and -0 below +0. Not `f64::min`, which returns the other operand of a NaN.
#[inline]
pub fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a < b || a == b && a.is_sign_negative() {
        a
    } else {
        b
    }
}

/// `parseNumber(text)` (LLP 1102 §3.1): `trim`'s whitespace around an
/// optional sign, digits with an optional fraction or a fraction alone, and
/// an optional decimal exponent; the correctly rounded double (`exact_num`,
/// as `Number()` reads it), or `None` for any other text, for a result past
/// the largest finite, and for a nonzero numeral that rounds to zero.
pub fn parse_number(text: &str) -> Option<f64> {
    let t = crate::text::trim(text);
    let b = t.as_bytes();
    let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let digits = |i: &mut usize| {
        let start = *i;
        while b.get(*i).is_some_and(u8::is_ascii_digit) {
            *i += 1;
        }
        *i - start
    };
    let whole = digits(&mut i);
    let mut fraction = 0;
    if b.get(i) == Some(&b'.') {
        i += 1;
        fraction = digits(&mut i);
    }
    if whole + fraction == 0 {
        return None;
    }
    let mantissa_end = i;
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return None;
        }
    }
    if i != b.len() {
        return None;
    }
    // `exact_num` stops an exponent at 65,536 as std does, which a numeral
    // of more digits than that can outrun (`0.`, 65,535 zeros, `1e655360`
    // is past the largest finite), so a long one is read short first.
    let n = if whole + fraction <= SHORT_DIGITS {
        exact_num::parse_f64(t).ok()?
    } else {
        exact_num::parse_f64(&short_numeral(b, mantissa_end)).ok()?
    };
    let nonzero = b[..mantissa_end].iter().any(|c| (b'1'..=b'9').contains(c));
    (n.is_finite() && (n != 0.0 || !nonzero)).then_some(n)
}

/// More significant digits than a halfway point between two doubles has
/// (767): the rest only break a tie, as one sticky digit does.
const SHORT_DIGITS: usize = 800;

/// A numeral `parse_number` admitted, of the same value to the double it
/// rounds to: its first `SHORT_DIGITS` significant digits, a `1` after them
/// for any nonzero rest, and the exponent that keeps their place; past
/// `10^±400`, `1e±400`, which overflows or underflows as the numeral does.
fn short_numeral(b: &[u8], mantissa_end: usize) -> String {
    let (sign, mantissa) = match b.first() {
        Some(&c @ (b'+' | b'-')) => (c == b'-', &b[1..mantissa_end]),
        _ => (false, &b[..mantissa_end]),
    };
    let point = mantissa
        .iter()
        .position(|&c| c == b'.')
        .unwrap_or(mantissa.len());
    let digits: Vec<u8> = mantissa
        .iter()
        .copied()
        .filter(u8::is_ascii_digit)
        .collect();
    let mut out = String::from(if sign { "-" } else { "" });
    let (Some(lead), Some(last)) = (
        digits.iter().position(|&c| c != b'0'),
        digits.iter().rposition(|&c| c != b'0'),
    ) else {
        out.push('0');
        return out;
    };
    let rest = &b[(mantissa_end + 1).min(b.len())..];
    let (negative, rest) = match rest.first() {
        Some(&c @ (b'+' | b'-')) => (c == b'-', &rest[1..]),
        _ => (false, rest),
    };
    // Saturated far past any reach a numeral within `MAX_STRING` has.
    let exponent = rest
        .iter()
        .fold(0i64, |e, &c| (e * 10 + i64::from(c - b'0')).min(1 << 50));
    let exponent = if negative { -exponent } else { exponent };
    // The value is `0.D × 10^place`, `D` the significant digits.
    let place = point as i64 - lead as i64 + exponent;
    if !(-400..=400).contains(&place) {
        out.push_str(if place > 0 { "1e400" } else { "1e-400" });
        return out;
    }
    let significant = &digits[lead..=last];
    let kept = &significant[..significant.len().min(SHORT_DIGITS)];
    out.extend(kept.iter().map(|&c| char::from(c)));
    let mut written = kept.len() as i64;
    if kept.len() < significant.len() {
        out.push('1');
        written += 1;
    }
    out.push('e');
    exact_num::push_js((place - written) as f64, &mut out);
    out
}

/// `Array.prototype.at`'s index into `len` items (LLP 1006 §3): the index as
/// ToIntegerOrInfinity makes it (NaN is 0, fractions truncate toward zero), a negative
/// one counted from the end, and `None` where JavaScript answers undefined.
#[inline]
pub fn at_index(len: usize, index: f64) -> Option<usize> {
    #[cfg(not(exact_core_no_std))]
    let i = if index.is_nan() { 0.0 } else { index.trunc() };
    #[cfg(exact_core_no_std)]
    let i = if index.is_nan() {
        0.0
    } else {
        libm::trunc(index)
    };
    let len = len as f64;
    let at = if i < 0.0 { len + i } else { i };
    (0.0..len).contains(&at).then_some(at as usize)
}

/// `range(n)`'s count (LLP 1017.003): `n` a whole number at least 0, or `Err` saying
/// whether `n` is not finite.
#[inline]
pub fn range_count(n: f64) -> Result<usize, bool> {
    #[cfg(not(exact_core_no_std))]
    let is_whole = n.is_finite() && n.fract() == 0.0 && n >= 0.0;
    #[cfg(exact_core_no_std)]
    let is_whole = n.is_finite() && libm::trunc(n) == n && n >= 0.0;
    if is_whole {
        // A count past `usize` saturates.
        Ok(n as usize)
    } else {
        Err(!n.is_finite())
    }
}

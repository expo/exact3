//! `parseNumber` by the runner's rule (`runner/src/stdlib.rs`): a numeral of
//! more significant digits than a double can need is read short first,
//! because `exact_num` stops accumulating an exponent at 65,536.
pub fn parse_number(text: &str) -> Option<f64> {
    let t = text.trim_matches(super::calls::js_space);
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
    out.push_str(&(place - written).to_string());
    out
}

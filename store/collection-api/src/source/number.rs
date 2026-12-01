use crate::wire::canonical;
use crate::{Scalar, Value};
use std::fmt::{self, Write};

pub(super) fn convert(raw: &str, scalar: Scalar) -> Option<Value> {
    let (negative, unsigned) = raw.strip_prefix('-').map_or((false, raw), |s| (true, s));
    // Rust's integer parsers accept leading zeros and a leading plus.
    match unsigned.as_bytes() {
        [b'0', b'0'..=b'9', ..] => return None,
        [b'0'..=b'9', ..] => {}
        _ => return None,
    }
    match scalar {
        Scalar::Unsigned => {
            if let Ok(value) = raw.parse() {
                return Some(Value::Unsigned(value));
            }
            let decimal = Decimal::read(unsigned, negative)?;
            (!decimal.negative)
                .then(|| decimal.magnitude())
                .flatten()
                .map(Value::Unsigned)
        }
        Scalar::Signed => {
            if let Ok(value) = raw.parse() {
                return Some(Value::Signed(value));
            }
            let decimal = Decimal::read(unsigned, negative)?;
            let magnitude = i128::from(decimal.magnitude()?);
            i64::try_from(if decimal.negative {
                -magnitude
            } else {
                magnitude
            })
            .ok()
            .map(Value::Signed)
        }
        Scalar::Number => binary64(raw, unsigned, negative).map(Value::Number),
        _ => None,
    }
}

fn binary64(raw: &str, unsigned: &str, negative: bool) -> Option<f64> {
    if let Ok(magnitude) = raw.parse::<u64>() {
        return exact_as_float(magnitude, false);
    }
    let decimal = Decimal::read(unsigned, negative)?;
    if let Some(magnitude) = decimal.magnitude() {
        return exact_as_float(magnitude, decimal.negative);
    }

    let width = decimal.width();
    if width > 309 {
        return None;
    }
    if width <= -324 {
        return Some(0.0);
    }
    let value = if raw.len() <= 1_024 {
        raw.parse().ok()?
    } else {
        decimal.rounded()?
    };
    let value = canonical(value).ok()?;
    if decimal.scale >= 0 {
        let mut exact = Buffer::new();
        write!(exact, "{:.0}", value.abs()).ok()?;
        let integer = decimal
            .digits()
            .chain(std::iter::repeat(b'0').take(decimal.scale as usize));
        if !integer.eq(exact.bytes().iter().copied()) {
            return None;
        }
    }
    Some(value)
}

fn exact_as_float(magnitude: u64, negative: bool) -> Option<f64> {
    let value = magnitude as f64;
    (value as u128 == u128::from(magnitude)).then_some(if negative { -value } else { value })
}

/// The significant digits, possibly with an embedded dot, times 10^scale.
/// Trimming trailing zeros makes a nonzero value integral exactly when scale >= 0.
struct Decimal<'a> {
    negative: bool,
    significant: &'a [u8],
    digits: usize,
    scale: i128,
}

impl<'a> Decimal<'a> {
    fn read(unsigned: &'a str, negative: bool) -> Option<Self> {
        let (mantissa, exponent) = unsigned.split_once(['e', 'E']).unwrap_or((unsigned, "0"));
        let bytes = mantissa.as_bytes();
        let dot = match mantissa.split_once('.') {
            Some((integer, fraction)) if !fraction.is_empty() && digits(fraction.as_bytes()) => {
                integer.len()
            }
            Some(_) => return None,
            None => bytes.len(),
        };
        if !digits(&bytes[..dot]) {
            return None;
        }
        let exponent = exponent_value(exponent)?;
        let nonzero_digit = |&byte: &u8| byte != b'0' && byte != b'.';
        let Some(first) = bytes.iter().position(nonzero_digit) else {
            return Some(Self {
                negative: false,
                significant: &[],
                digits: 0,
                scale: 0,
            });
        };
        let last = bytes.iter().rposition(nonzero_digit)?;
        let significant = &bytes[first..=last];
        let digits = significant.len() - usize::from(first < dot && dot < last);
        let adjustment = dot as i128 - last as i128 - i128::from(last < dot);
        let scale = exponent.saturating_add(adjustment);
        Some(Self {
            negative,
            significant,
            digits,
            scale,
        })
    }

    fn digits(&self) -> impl Iterator<Item = u8> + '_ {
        self.significant
            .iter()
            .copied()
            .filter(|&byte| byte != b'.')
    }

    fn width(&self) -> i128 {
        self.scale.saturating_add(self.digits as i128)
    }

    fn magnitude(&self) -> Option<u64> {
        if self.scale < 0 || self.width() > 20 {
            return None;
        }
        self.digits()
            .chain(std::iter::repeat(b'0').take(self.scale as usize))
            .try_fold(0u64, |value, byte| {
                value.checked_mul(10)?.checked_add(u64::from(digit(byte)?))
            })
    }

    fn rounded(&self) -> Option<f64> {
        // Every binary64 rounding midpoint has at most 768 significant decimal
        // digits. Its binary significand is at most 54 bits and its denominator
        // is at most 2^1075. One extra digit records a nonzero discarded tail.
        const KEEP: usize = 768;
        let mut buffer = Buffer::new();
        if self.negative {
            buffer.write_char('-').ok()?;
        }
        for byte in self.digits().take(KEEP) {
            buffer.write_char(char::from(byte)).ok()?;
        }
        let mut digits = self.digits.min(KEEP);
        if self.digits > KEEP {
            buffer.write_char('1').ok()?;
            digits += 1;
        }
        write!(buffer, "e{}", self.width() - digits as i128).ok()?;
        std::str::from_utf8(buffer.bytes()).ok()?.parse().ok()
    }
}

fn digits(bytes: &[u8]) -> bool {
    bytes.iter().all(u8::is_ascii_digit)
}

fn digit(byte: u8) -> Option<u8> {
    byte.checked_sub(b'0').filter(|&n| n <= 9)
}

fn exponent_value(raw: &str) -> Option<i128> {
    let negative = raw.starts_with('-');
    let raw = raw.strip_prefix(['+', '-']).unwrap_or(raw);
    if raw.is_empty() {
        return None;
    }
    raw.bytes().try_fold(0i128, |exponent, byte| {
        let digit = i128::from(digit(byte)?);
        let scaled = exponent.saturating_mul(10);
        Some(if negative {
            scaled.saturating_sub(digit)
        } else {
            scaled.saturating_add(digit)
        })
    })
}

struct Buffer {
    bytes: [u8; 780],
    len: usize,
}

impl Buffer {
    fn new() -> Self {
        Self {
            bytes: [0; 780],
            len: 0,
        }
    }

    fn bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

impl Write for Buffer {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let end = self.len.checked_add(text.len()).ok_or(fmt::Error)?;
        self.bytes
            .get_mut(self.len..end)
            .ok_or(fmt::Error)?
            .copy_from_slice(text.as_bytes());
        self.len = end;
        Ok(())
    }
}

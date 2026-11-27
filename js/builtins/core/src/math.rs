use super::Operation as Op;
pub fn math(name: Op, args: &[f64]) -> Option<f64> {
    let x = args.first().copied().unwrap_or(f64::NAN);
    let y = args.get(1).copied().unwrap_or(f64::NAN);
    let u = |x: f64| (x.trunc() % 4294967296.) as i64 as u32;
    Some(match name {
        Op::Abs => x.abs(),
        Op::Floor => libm::floor(x),
        Op::Ceil => libm::ceil(x),
        Op::Trunc => libm::trunc(x),
        Op::Sqrt => libm::sqrt(x),
        Op::Pow => {
            if x.abs() == 1. && !y.is_finite() {
                f64::NAN
            } else {
                libm::pow(x, y)
            }
        }
        Op::Round => {
            let lo = x.floor();
            if (-0.5..0.).contains(&x) {
                -0.
            } else if x - lo >= 0.5 {
                lo + 1.
            } else {
                lo
            }
        }
        Op::Sin => libm::sin(x),
        Op::Cos => libm::cos(x),
        Op::Tan => libm::tan(x),
        Op::Atan2 => libm::atan2(x, y),
        Op::Acos => libm::acos(x),
        Op::Asin => libm::asin(x),
        Op::Atan => libm::atan(x),
        Op::Acosh => libm::acosh(x),
        Op::Asinh => libm::asinh(x),
        Op::Atanh => libm::atanh(x),
        Op::Cbrt => libm::cbrt(x),
        Op::Cosh => libm::cosh(x),
        Op::Expm1 => libm::expm1(x),
        Op::Fround => f64::from(x as f32),
        Op::F16Round => super::binary16::decode(super::binary16::encode(x)),
        Op::Log1p => libm::log1p(x),
        Op::Sinh => libm::sinh(x),
        Op::Tanh => libm::tanh(x),
        Op::Log => libm::log(x),
        Op::Log2 => libm::log2(x),
        Op::Log10 => libm::log10(x),
        Op::Exp => libm::exp(x),
        Op::Min | Op::Max => {
            let min = name == Op::Min;
            let mut v = if min {
                f64::INFINITY
            } else {
                f64::NEG_INFINITY
            };
            for &x in args {
                if x.is_nan() {
                    return Some(x);
                }
                if (if min { x < v } else { x > v })
                    || (x == 0. && v == 0. && x.is_sign_negative() == min)
                {
                    v = x
                }
            }
            v
        }
        Op::Sign => {
            if x == 0. || x.is_nan() {
                x
            } else {
                x.signum()
            }
        }
        Op::Clz32 => u(x).leading_zeros() as f64,
        Op::Imul => u(x).wrapping_mul(u(y)) as i32 as f64,
        Op::Hypot => args.iter().copied().fold(0., libm::hypot),
        _ => return None,
    })
}
fn whitespace(c: char) -> bool {
    matches!(c as u32,9..=13|32|0xa0|0x1680|0x2000..=0x200a|0x2028|0x2029|0x202f|0x205f|0x3000|0xfeff)
}
pub fn string_number(s: &str) -> f64 {
    let s = s.trim_matches(whitespace);
    if s.is_empty() {
        return 0.;
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0b", 2),
        ("0B", 2),
        ("0o", 8),
        ("0O", 8),
    ] {
        if let Some(digits) = s.strip_prefix(prefix) {
            if digits.is_empty() {
                return f64::NAN;
            }
            return digits
                .chars()
                .try_fold(0., |n, c| {
                    Some(n * f64::from(radix) + f64::from(c.to_digit(radix)?))
                })
                .unwrap_or(f64::NAN);
        }
    }
    if s.trim_start_matches(['+', '-'])
        .starts_with(|c: char| c.is_ascii_alphabetic())
    {
        return match s {
            "Infinity" | "+Infinity" => f64::INFINITY,
            "-Infinity" => f64::NEG_INFINITY,
            _ => f64::NAN,
        };
    }
    exact_num::parse_f64(s).unwrap_or(f64::NAN)
}
pub fn parse_int(s: &str, radix: i32) -> f64 {
    let s = s.trim_start_matches(whitespace);
    let sign = if s.starts_with('-') { -1. } else { 1. };
    let mut s = s.strip_prefix(['-', '+']).unwrap_or(s);
    let hex = s.starts_with("0x") || s.starts_with("0X");
    let radix = if radix == 0 {
        if hex {
            16
        } else {
            10
        }
    } else {
        radix
    };
    if !(2..=36).contains(&radix) {
        return f64::NAN;
    }
    if radix == 16 && hex {
        s = &s[2..]
    }
    let mut digits = s.chars().map_while(|c| c.to_digit(radix as u32)).peekable();
    if digits.peek().is_none() {
        return f64::NAN;
    }
    sign * digits.fold(0., |v, d| v * radix as f64 + d as f64)
}
pub fn parse_float(s: &str) -> f64 {
    let s = s.trim_start_matches(whitespace);
    let bytes = s.as_bytes();
    let mut i = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    if s[i..].starts_with("Infinity") {
        return if s.starts_with('-') {
            -f64::INFINITY
        } else {
            f64::INFINITY
        };
    }
    while bytes.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1
        }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        let end = i;
        i += 1;
        i += usize::from(matches!(bytes.get(i), Some(b'+' | b'-')));
        let start = i;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1
        }
        if i == start {
            i = end
        }
    }
    exact_num::parse_f64(&s[..i]).unwrap_or(f64::NAN)
}
// The stream position is a count of 64-bit draws. The nonce is zero.
pub fn random(seed: &[u8; 32], position: u64) -> f64 {
    fn quarter(x: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
        x[a] = x[a].wrapping_add(x[b]);
        x[d] = (x[d] ^ x[a]).rotate_left(16);
        x[c] = x[c].wrapping_add(x[d]);
        x[b] = (x[b] ^ x[c]).rotate_left(12);
        x[a] = x[a].wrapping_add(x[b]);
        x[d] = (x[d] ^ x[a]).rotate_left(8);
        x[c] = x[c].wrapping_add(x[d]);
        x[b] = (x[b] ^ x[c]).rotate_left(7);
    }
    let block = position / 8;
    let mut state = [0; 16];
    for (v, bytes) in state.iter_mut().zip(
        b"expand 32-byte k"
            .chunks_exact(4)
            .chain(seed.chunks_exact(4)),
    ) {
        *v = u32::from_le_bytes(bytes.try_into().unwrap())
    }
    state[12] = block as u32;
    state[13] = (block >> 32) as u32;
    let mut x = state;
    for _ in 0..10 {
        for i in 0..4 {
            quarter(&mut x, i, 4 + i, 8 + i, 12 + i)
        }
        for i in 0..4 {
            quarter(
                &mut x,
                i,
                4 + (i + 1) % 4,
                8 + (i + 2) % 4,
                12 + (i + 3) % 4,
            )
        }
    }
    let i = (position % 8) as usize * 2;
    let word = u64::from(x[i].wrapping_add(state[i]))
        | u64::from(x[i + 1].wrapping_add(state[i + 1])) << 32;
    (word >> 11) as f64 / (1u64 << 53) as f64
}
#[cfg(test)]
mod tests {
    #[test]
    fn seeded_chacha_zero_key() {
        let first = u64::from_le_bytes([0x76, 0xb8, 0xe0, 0xad, 0xa0, 0xf1, 0x3d, 0x90]);
        assert_eq!(
            super::random(&[0; 32], 0),
            (first >> 11) as f64 / (1u64 << 53) as f64
        );
    }
}

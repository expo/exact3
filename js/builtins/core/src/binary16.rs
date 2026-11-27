//! Binary16 conversion rounds directly from a double.
pub fn encode(value: f64) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 48) as u16) & 0x8000;
    if value.is_nan() {
        return 0x7e00;
    }
    let exponent = ((bits >> 52) & 0x7ff) as i32 - 1023;
    if exponent > 15 {
        return sign | 0x7c00;
    }
    if exponent < -25 {
        return sign;
    }
    let significand = (bits & ((1 << 52) - 1)) | (1 << 52);
    let shift = 42 + (-14 - exponent).max(0);
    let fraction = significand >> shift;
    let remainder = significand & ((1 << shift) - 1);
    let half = 1 << (shift - 1);
    let rounded = fraction + u64::from(remainder > half || remainder == half && fraction & 1 != 0);
    let biased = ((exponent + 14).max(0) as u16) << 10;
    sign | (biased + rounded as u16)
}

pub fn decode(bits: u16) -> f64 {
    let exponent = (bits >> 10) & 31;
    let fraction = bits & 1023;
    let positive = if exponent == 0 {
        f64::from(fraction) / 16_777_216.
    } else if exponent == 31 {
        if fraction == 0 {
            f64::INFINITY
        } else {
            return f64::NAN;
        }
    } else {
        let bits = (u32::from(exponent + 112) << 23) | (u32::from(fraction) << 13);
        f64::from(f32::from_bits(bits))
    };
    if bits & 0x8000 == 0 {
        positive
    } else {
        -positive
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_every_binary16_bits_round_trips_to_its_canonical_encoding() {
        for bits in 0..=u16::MAX {
            let expected = if bits & 0x7c00 == 0x7c00 && bits & 0x03ff != 0 {
                0x7e00
            } else {
                bits
            };
            assert_eq!(encode(decode(bits)), expected);
        }
        let halfway = 1. + 2_f64.powi(-11);
        assert_eq!(encode(halfway), 0x3c00);
        assert_eq!(encode(halfway.next_up()), 0x3c01);
        assert_eq!(encode(2_f64.powi(-25)), 0);
        assert_eq!(encode(2_f64.powi(-25).next_up()), 1);
    }
}

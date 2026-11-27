use std::cmp::Ordering;

// A binary64 can use 2098 bits in units of the smallest subnormal. The
// maximum accepted input count adds at most 53 bits before cancellation.
const WORDS: usize = 34;
const FRACTION: u64 = (1 << 52) - 1;

pub struct PreciseSum {
    positive: [u64; WORDS],
    negative: [u64; WORDS],
    input: u8,
    only_negative_zero: bool,
}

impl Default for PreciseSum {
    fn default() -> Self {
        Self {
            positive: [0; WORDS],
            negative: [0; WORDS],
            input: 0,
            only_negative_zero: true,
        }
    }
}

impl PreciseSum {
    pub const ITEM_WORK: usize = 2 * WORDS;

    pub fn add(&mut self, number: f64) {
        if number.is_nan() {
            self.input |= 4;
            return;
        }
        let sign = number.is_sign_negative();
        if number.is_infinite() {
            self.input |= if sign { 2 } else { 1 };
            return;
        }
        self.only_negative_zero &= number == 0. && sign;
        let bits = number.to_bits();
        let exponent = ((bits >> 52) & 0x7ff) as usize;
        let significand = (bits & FRACTION) | if exponent == 0 { 0 } else { 1 << 52 };
        let shift = exponent.saturating_sub(1);
        let target = if sign {
            &mut self.negative
        } else {
            &mut self.positive
        };
        let (word, bits) = (shift / 64, shift % 64);
        add_words(target, word, significand << bits);
        if bits != 0 {
            add_words(target, word + 1, significand >> (64 - bits));
        }
    }

    pub fn finish(mut self) -> f64 {
        match self.input {
            0 => {}
            1 => return f64::INFINITY,
            2 => return f64::NEG_INFINITY,
            _ => return f64::NAN,
        }
        let (magnitude, other, sign) =
            match self.positive.iter().rev().cmp(self.negative.iter().rev()) {
                Ordering::Equal => return if self.only_negative_zero { -0. } else { 0. },
                Ordering::Less => (&mut self.negative, &self.positive, 1 << 63),
                Ordering::Greater => (&mut self.positive, &self.negative, 0),
            };
        let mut borrow = false;
        for (word, &term) in magnitude.iter_mut().zip(other) {
            let (value, term_borrow) = word.overflowing_sub(term);
            let (value, carry_borrow) = value.overflowing_sub(u64::from(borrow));
            *word = value;
            borrow = term_borrow || carry_borrow;
        }
        let high = magnitude.iter().rposition(|&word| word != 0).unwrap();
        let bits = high * 64 + 64 - magnitude[high].leading_zeros() as usize;
        if bits <= 52 {
            return f64::from_bits(sign | magnitude[0]);
        }
        let mut shift = bits - 53;
        let mut significand = above(magnitude, shift);
        if let Some(round_bit) = shift.checked_sub(1) {
            let half = above(magnitude, round_bit) & 1 != 0;
            let sticky = magnitude[..round_bit / 64].iter().any(|&word| word != 0)
                || magnitude[round_bit / 64] & ((1 << (round_bit % 64)) - 1) != 0;
            significand += u64::from(half && (sticky || significand & 1 != 0));
            if significand == 1 << 53 {
                significand >>= 1;
                shift += 1;
            }
        }
        let exponent = (shift + 1).min(2047) as u64;
        let fraction = if exponent == 2047 {
            0
        } else {
            significand & FRACTION
        };
        f64::from_bits(sign | exponent << 52 | fraction)
    }
}

fn add_words(words: &mut [u64; WORDS], offset: usize, mut value: u64) {
    for word in &mut words[offset..] {
        if value == 0 {
            break;
        }
        let (sum, carry) = word.overflowing_add(value);
        *word = sum;
        value = u64::from(carry);
    }
}

fn above(words: &[u64; WORDS], shift: usize) -> u64 {
    let (word, bits) = (shift / 64, shift % 64);
    let low = words[word] >> bits;
    if bits == 0 {
        low
    } else {
        low | (words.get(word + 1).copied().unwrap_or(0) << (64 - bits))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_precise_sum_cancels_overflow_and_rounds_once() {
        let sum = |values: &[f64]| {
            let mut result = PreciseSum::default();
            for &value in values {
                result.add(value);
            }
            result.finish()
        };
        let smallest = f64::from_bits(1);
        let large = f64::MAX;
        for count in [8, 64] {
            let mut values = vec![large; count];
            values.push(smallest);
            values.extend(std::iter::repeat_n(-large, count));
            let naive: f64 = values.iter().sum();
            assert_eq!(sum(&values), smallest);
            assert_ne!(naive, smallest);
        }
        assert_eq!(sum(&[1., 2_f64.powi(-53)]), 1.);
        assert_eq!(sum(&[1., 2_f64.powi(-53), smallest]), 1_f64.next_up());
        assert_eq!(sum(&[large, large]), f64::INFINITY);
        assert_eq!(sum(&[-0., -0.]).to_bits(), (-0_f64).to_bits());
        assert_eq!(sum(&[-0., 0.]).to_bits(), 0);
    }
}

pub fn fixed(n: f64, places: usize) -> String {
    let bits = n.abs().to_bits();
    let exponent = (bits >> 52) as i32;
    let significand = (bits & ((1 << 52) - 1)) | (u64::from(exponent != 0) << 52);
    let power = exponent.max(1) - 1023 - 52;
    // The decimal halfway cases are exactly the dyadic products with one
    // remaining factor of two in the denominator.
    if significand == 0 || power + significand.trailing_zeros() as i32 + places as i32 != -1 {
        return exact_num::Fixed(if n == 0. { 0. } else { n }, places).to_string();
    }
    let mut digits = exact_num::Fixed(n.abs(), places + 1)
        .to_string()
        .into_bytes();
    digits.pop();
    if places == 0 {
        digits.pop();
    }
    let mut carry = true;
    for d in digits.iter_mut().rev() {
        if *d == b'.' {
            continue;
        }
        if *d < b'9' {
            *d += 1;
            carry = false;
            break;
        }
        *d = b'0'
    }
    if carry {
        digits.insert(0, b'1')
    }
    if n < 0. {
        digits.insert(0, b'-')
    }
    String::from_utf8(digits).expect("decimal digits")
}

pub fn radix_string(n: f64, radix: u32) -> String {
    if !n.is_finite() || n == 0. {
        return exact_num::js(n);
    }
    let x = n.abs();
    let base = f64::from(radix);
    let mut bits = x.trunc().to_bits();
    let exponent = (bits >> 52) as i32 - 1023;
    bits = (bits & ((1 << 52) - 1)) | (1 << 52);
    let mut digits = vec![0u32];
    for i in (0..=exponent).rev() {
        let offset = 52 + i - exponent;
        let mut carry = if offset >= 0 {
            ((bits >> offset) & 1) as u32
        } else {
            0
        };
        for d in &mut digits {
            let v = *d * 2 + carry;
            *d = v % radix;
            carry = v / radix
        }
        if carry != 0 {
            digits.push(carry)
        }
    }
    let mut fraction = x.fract();
    let mut tail = Vec::new();
    let mut delta = ((x.next_up() - x) * 0.5).max(f64::from_bits(1));
    while fraction > 0. {
        fraction *= base;
        delta *= base;
        let digit = fraction.floor() as u32;
        fraction -= f64::from(digit);
        tail.push(digit);
        if fraction >= 0.5 && fraction + delta >= 1. {
            let mut carry = true;
            for d in tail.iter_mut().rev().chain(digits.iter_mut()) {
                *d += 1;
                if *d < radix {
                    carry = false;
                    break;
                }
                *d = 0
            }
            if carry {
                digits.push(1)
            }
            break;
        }
        if fraction < delta {
            break;
        }
    }
    while tail.last() == Some(&0) {
        tail.pop();
    }
    let digit = |d| char::from_digit(d, radix).expect("radix digit");
    let mut out = String::new();
    if n < 0. {
        out.push('-')
    }
    out.extend(digits.into_iter().rev().map(digit));
    if !tail.is_empty() {
        out.push('.');
        out.extend(tail.into_iter().map(digit))
    }
    out
}

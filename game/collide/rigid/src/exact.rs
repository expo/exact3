//! Exact arithmetic on binary32 numbers: what decides a facet's plane and
//! whether a surface folds over an edge, from the coordinates handed over.

use std::cmp::Ordering;

/// `m * 2^e`, exactly, with `m` odd or zero. An operation whose result does
/// not fit 128 bits gives none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Dyadic {
    m: i128,
    e: i32,
}

impl Dyadic {
    fn new(m: i128, e: i32) -> Dyadic {
        match m {
            0 => Dyadic { m: 0, e: 0 },
            _ => Dyadic {
                m: m >> m.trailing_zeros(),
                e: e + m.trailing_zeros() as i32,
            },
        }
    }

    /// A finite binary32 number.
    pub(crate) fn of(v: f32) -> Dyadic {
        let bits = v.to_bits();
        let (exponent, fraction) = ((bits >> 23 & 0xff) as i32, i128::from(bits & 0x7f_ffff));
        let (m, e) = match exponent {
            0 => (fraction, -149),
            _ => (fraction | 1 << 23, exponent - 150),
        };
        Dyadic::new(if bits >> 31 == 0 { m } else { -m }, e)
    }

    pub(crate) fn minus(self, o: Dyadic) -> Option<Dyadic> {
        if o.m == 0 {
            return Some(self);
        }
        if self.m == 0 {
            return Some(Dyadic { m: -o.m, e: o.e });
        }
        let e = self.e.min(o.e);
        let at = |d: Dyadic| {
            let shift = u32::try_from(d.e - e).ok().filter(|s| *s < 127)?;
            d.m.checked_mul(1 << shift)
        };
        Some(Dyadic::new(at(self)?.checked_sub(at(o)?)?, e))
    }

    pub(crate) fn times(self, o: Dyadic) -> Option<Dyadic> {
        Some(Dyadic::new(self.m.checked_mul(o.m)?, self.e + o.e))
    }

    /// The quotient where it is a dyadic number; none where it is not, or
    /// the divisor is zero.
    pub(crate) fn over(self, o: Dyadic) -> Option<Dyadic> {
        let whole = o.m != 0 && self.m % o.m == 0;
        whole.then(|| Dyadic::new(self.m / o.m, self.e - o.e))
    }

    /// How it orders against another, whatever their sizes.
    pub(crate) fn order(self, o: Dyadic) -> Ordering {
        let sign = self.m.signum().cmp(&o.m.signum());
        if sign != Ordering::Equal || self.m == 0 {
            return sign;
        }
        // Of one sign: by the place of the highest bit, then bit for bit.
        let top = |d: Dyadic| i64::from(d.e) + i64::from(128 - d.m.unsigned_abs().leading_zeros());
        let e = self.e.min(o.e);
        let size = top(self).cmp(&top(o)).then_with(|| {
            let at = |d: Dyadic| d.m.unsigned_abs() << (d.e - e);
            at(self).cmp(&at(o))
        });
        match self.m > 0 {
            true => size,
            false => size.reverse(),
        }
    }

    /// The same number in binary32, with one zero; none where it is not one.
    pub(crate) fn narrow(self) -> Option<f32> {
        if self.m == 0 {
            return Some(0.);
        }
        let top = 127 - self.m.unsigned_abs().leading_zeros() as i32;
        if top >= 24 || self.e < -149 || self.e + top > 127 {
            return None;
        }
        let scale = f64::from_bits(((self.e + 1023) as u64) << 52);
        Some((self.m as f64 * scale) as f32)
    }
}

/// Whether `(a[1] - a[0]) * (b[1] - b[0])` is less than `(c[1] - c[0]) *
/// (d[1] - d[0])`, exactly; none where a term does not fit 128 bits.
pub(crate) fn less(a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]) -> Option<bool> {
    let step = |v: [f32; 2]| Dyadic::of(v[1]).minus(Dyadic::of(v[0]));
    let (left, right) = (step(a)?.times(step(b)?)?, step(c)?.times(step(d)?)?);
    Some(left.order(right) == Ordering::Less)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dyadic_number_narrows_only_where_binary32_holds_it() {
        for v in [
            0.,
            1.,
            -0.375,
            f32::MAX,
            f32::MIN_POSITIVE,
            1e-45,
            16_777_215.,
        ] {
            assert_eq!(Dyadic::of(v).narrow(), Some(v), "{v}");
        }
        let one = Dyadic::of(1.);
        let wide = Dyadic::of(16_777_216.).minus(Dyadic::of(-1.)).unwrap();
        assert_eq!(wide.narrow(), None, "2^24 + 1 is not a binary32 number");
        assert_eq!(
            Dyadic::of(1e30).minus(Dyadic::of(1e-30)),
            None,
            "the difference leaves 128 bits"
        );
        assert_eq!(one.times(Dyadic::of(3.)).unwrap().narrow(), Some(3.));
        let zero = Dyadic::of(0.);
        assert_eq!(one.minus(zero).unwrap().narrow(), Some(1.));
        assert_eq!(zero.minus(one).unwrap().narrow(), Some(-1.));
        assert_eq!(zero.minus(zero).unwrap().narrow(), Some(0.));
        let third = one.over(Dyadic::of(3.));
        assert_eq!(third, None, "a third is no dyadic number");
        let half = Dyadic::of(3.).over(Dyadic::of(6.)).unwrap();
        assert_eq!(half.narrow(), Some(0.5));
        assert_eq!(one.over(zero), None);
    }

    #[test]
    fn numbers_order_whatever_their_sizes() {
        let values = [
            -f32::MAX,
            -3.,
            -1e-45,
            0.,
            1e-45,
            0.75,
            1.,
            1.000_000_1,
            f32::MAX,
        ];
        for (i, a) in values.iter().enumerate() {
            for (j, b) in values.iter().enumerate() {
                let order = Dyadic::of(*a).order(Dyadic::of(*b));
                assert_eq!(order, i.cmp(&j), "{a} against {b}");
            }
        }
        // Steps are compared where binary64 would round the two alike.
        let unit = [0., 1.];
        assert_eq!(less([0., 1e20], unit, [-1., 1e20], unit), Some(true));
        assert_eq!(less([-1., 1e20], unit, [0., 1e20], unit), Some(false));
        assert_eq!(less([0., 3.], [1., 2.], [0., 1.], [2., 5.]), Some(false));
        assert_eq!(less([0., -3.], [1., 2.], [0., 1.], [2., 5.]), Some(true));
        assert_eq!(less([1e30, 1e-30], unit, unit, unit), None);
    }
}

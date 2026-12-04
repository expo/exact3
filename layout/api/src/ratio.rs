#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_layout_unit::{LayoutUnit, UnitDiagnostic};

/// A preferred width-to-height ratio, preserving the authored components.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AspectRatio {
    width: f32,
    height: f32,
}

impl AspectRatio {
    pub fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }

    pub fn preferred(value: Option<Self>) -> Result<Option<Self>, UnitDiagnostic> {
        let Some(ratio) = value else { return Ok(None) };
        let values = [ratio.width, ratio.height];
        if values.into_iter().any(f32::is_nan) {
            return Err(UnitDiagnostic::NanInput);
        }
        if values.into_iter().any(f32::is_infinite) {
            return Err(UnitDiagnostic::Saturated);
        }
        Ok(values.into_iter().all(|v| v > 0.).then_some(ratio))
    }

    /// Transfer from the other physical axis and truncate once in raw units.
    pub fn transfer(self, from: LayoutUnit, to_width: bool) -> LayoutUnit {
        debug_assert!(Self::preferred(Some(self)).is_ok_and(|r| r.is_some()));
        let (num, den) = if to_width {
            (self.width, self.height)
        } else {
            (self.height, self.width)
        };
        let (num, num_power) = binary_parts(num);
        let (den, den_power) = binary_parts(den);
        let power = num_power - den_power;
        let raw = i128::from(from.raw());
        // Component significands have at most 24 bits and the input has 32.
        if raw == 0 || power <= -64 {
            return LayoutUnit::ZERO;
        }
        if power >= 64 {
            return if raw > 0 {
                LayoutUnit::MAX
            } else {
                LayoutUnit::MIN
            };
        }
        let numerator = (raw * num) << power.max(0);
        let denominator = den << (-power).max(0);
        let quotient = numerator / denominator;
        LayoutUnit::from_raw(quotient.clamp(i32::MIN.into(), i32::MAX.into()) as i32)
    }
}

// The supplied f32 represents its significand times an exact power of two.
fn binary_parts(value: f32) -> (i128, i32) {
    let bits = value.to_bits();
    let fraction = bits & 0x7f_ffff;
    let exponent = ((bits >> 23) & 0xff) as i32;
    if exponent == 0 {
        (i128::from(fraction), -149)
    } else {
        (i128::from(fraction | 0x80_0000), exponent - 150)
    }
}

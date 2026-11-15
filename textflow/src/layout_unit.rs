//! Temporary numeric trial for LLP 1177.005; shared with the layout solver.
#![allow(missing_docs)]
use core::ops::{Add, Sub};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct LayoutUnit(pub i32);
impl LayoutUnit {
    pub fn from_px(px: f32) -> Self {
        assert!(!px.is_nan(), "layout unit needs a resolved length, not NaN");
        let raw = px as f64 * 64.0;
        #[cfg(layout_unit_trial = "nearest")]
        let raw = raw.round();
        Self(raw as i32)
    }
    pub fn to_px(self) -> f32 { (self.0 as f64 / 64.0) as f32 }
}
impl Add for LayoutUnit {
    type Output = Self;
    fn add(self, rhs: Self) -> Self { Self(self.0.saturating_add(rhs.0)) }
}
impl Sub for LayoutUnit {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self { Self(self.0.saturating_sub(rhs.0)) }
}
#[inline]
pub fn q(px: f32) -> f32 {
    if cfg!(any(layout_unit_trial = "trunc", layout_unit_trial = "nearest")) && px.is_finite() {
        LayoutUnit::from_px(px).to_px()
    } else { px }
}
#[inline]
pub fn add(a: f32, b: f32) -> f32 {
    if cfg!(any(layout_unit_trial = "trunc", layout_unit_trial = "nearest")) && a.is_finite() && b.is_finite() {
        (LayoutUnit::from_px(a) + LayoutUnit::from_px(b)).to_px()
    } else { a + b }
}
#[inline]
pub fn sub(a: f32, b: f32) -> f32 {
    if cfg!(any(layout_unit_trial = "trunc", layout_unit_trial = "nearest")) && a.is_finite() && b.is_finite() {
        (LayoutUnit::from_px(a) - LayoutUnit::from_px(b)).to_px()
    } else { a - b }
}
pub fn sum(values: impl Iterator<Item = f32>) -> f32 {
    if cfg!(any(layout_unit_trial = "trunc", layout_unit_trial = "nearest")) {
        values.fold(LayoutUnit(0), |a, b| a + LayoutUnit::from_px(b)).to_px()
    } else { values.sum() }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saturation_and_signed_round_trip() {
        assert_eq!((LayoutUnit(i32::MAX) + LayoutUnit(1)).0, i32::MAX);
        assert_eq!((LayoutUnit(i32::MIN) - LayoutUnit(1)).0, i32::MIN);
        assert_eq!(LayoutUnit::from_px(f32::MAX).0, i32::MAX);
        assert_eq!(LayoutUnit::from_px(-f32::MAX).0, i32::MIN);
        for raw in [-65537, -65, -1, 0, 1, 65, 65537] {
            assert_eq!(LayoutUnit::from_px(LayoutUnit(raw).to_px()).0, raw);
        }
    }
    #[test]
    #[should_panic(expected = "resolved length")]
    fn nan_is_refused() { LayoutUnit::from_px(f32::NAN); }
}

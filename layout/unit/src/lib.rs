//! Fixed-point box geometry and its conversion boundaries (LLP 1186 §1).
#![cfg_attr(exact_core_no_std, no_std)]
#![forbid(unsafe_code)]
extern crate alloc;

mod distribution;
pub use distribution::*;

pub const SCALE: i32 = 64;

/// A line whose advance is within one layout unit of its offer still fits
/// (CSS Text 3 §5: the browser compares in layout units). Greedy and
/// balanced line breaking both decide fit by [`fits`].
pub const FIT_ALLOWANCE: f64 = 1. / SCALE as f64;

/// Whether an advance of `used` pixels fits an offer of `offer` pixels.
pub fn fits(used: f64, offer: f64) -> bool {
    used <= offer + FIT_ALLOWANCE
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayoutUnit(i32);

impl LayoutUnit {
    pub const SCALE: i32 = SCALE;
    pub const ZERO: Self = Self(0);
    pub const MIN: Self = Self(i32::MIN);
    pub const MAX: Self = Self(i32::MAX);
    pub const fn from_raw(raw: i32) -> Self {
        Self(raw)
    }
    pub const fn raw(self) -> i32 {
        self.0
    }
    pub const fn add(self, rhs: Self) -> Self {
        Self(self.0.saturating_add(rhs.0))
    }
    pub const fn sub(self, rhs: Self) -> Self {
        Self(self.0.saturating_sub(rhs.0))
    }
    #[inline]
    pub fn from_f32(v: f32, r: Rounding) -> Result<Self, UnitDiagnostic> {
        Self::from_f64(f64::from(v), r)
    }
    #[inline]
    pub fn from_f64(v: f64, r: Rounding) -> Result<Self, UnitDiagnostic> {
        let (unit, diagnostic) = Self::quantize(v, r)?;
        diagnostic.map_or(Ok(unit), Err)
    }
    /// Layout geometry clamps overflow while still refusing an undefined value.
    #[inline]
    pub fn saturating_from_f64(v: f64, r: Rounding) -> Result<Self, UnitDiagnostic> {
        if matches!(r, Rounding::Trunc) {
            if v.is_nan() {
                return Err(UnitDiagnostic::NanInput);
            }
            return Ok(Self((v * f64::from(SCALE)) as i32));
        }
        Self::quantize(v, r).map(|(unit, _)| unit)
    }
    #[inline]
    fn quantize(v: f64, r: Rounding) -> Result<(Self, Option<UnitDiagnostic>), UnitDiagnostic> {
        if v.is_nan() {
            return Err(UnitDiagnostic::NanInput);
        }
        let raw = v * f64::from(SCALE);
        #[cfg(not(exact_core_no_std))]
        let rounded = match r {
            Rounding::Trunc => raw.trunc(),
            Rounding::Floor => raw.floor(),
            Rounding::Ceil => raw.ceil(),
            Rounding::NearestAway => raw.round(),
        };
        #[cfg(exact_core_no_std)]
        let rounded = match r {
            Rounding::Trunc => libm::trunc(raw),
            Rounding::Floor => libm::floor(raw),
            Rounding::Ceil => libm::ceil(raw),
            Rounding::NearestAway => libm::round(raw),
        };
        if rounded < f64::from(i32::MIN) {
            Ok((Self::MIN, Some(UnitDiagnostic::Saturated)))
        } else if rounded > f64::from(i32::MAX) {
            Ok((Self::MAX, Some(UnitDiagnostic::Saturated)))
        } else {
            Ok((Self(rounded as i32), None))
        }
    }
    pub fn to_f64(self) -> f64 {
        f64::from(self.0) / f64::from(SCALE)
    }
}
impl core::ops::Add for LayoutUnit {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        self.add(rhs)
    }
}
impl core::ops::Sub for LayoutUnit {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        self.sub(rhs)
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayoutSum(i64);
impl LayoutSum {
    pub const ZERO: Self = Self(0);
    pub const fn from_raw(raw: i64) -> Self {
        Self(raw)
    }
    pub const fn raw(self) -> i64 {
        self.0
    }
    pub fn add_unit(self, v: LayoutUnit) -> Self {
        Self(self.0.saturating_add(i64::from(v.0)))
    }
    pub fn sub_unit(self, v: LayoutUnit) -> Self {
        Self(self.0.saturating_sub(i64::from(v.0)))
    }
    #[inline]
    pub fn saturate_to_unit(self) -> LayoutUnit {
        LayoutUnit(self.0.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32)
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayoutPos(i64);
impl LayoutPos {
    pub const fn from_raw(raw: i64) -> Self {
        Self(raw)
    }
    pub const fn raw(self) -> i64 {
        self.0
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
pub struct LayoutSize {
    pub width: LayoutUnit,
    pub height: LayoutUnit,
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
pub struct LayoutPoint {
    pub x: LayoutUnit,
    pub y: LayoutUnit,
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
pub struct LayoutRect {
    pub x: LayoutUnit,
    pub y: LayoutUnit,
    pub width: LayoutUnit,
    pub height: LayoutUnit,
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
pub struct LayoutSides {
    pub top: LayoutUnit,
    pub right: LayoutUnit,
    pub bottom: LayoutUnit,
    pub left: LayoutUnit,
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
pub enum Available {
    Definite(LayoutUnit),
    MinContent,
    #[default]
    MaxContent,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    Trunc,
    Floor,
    Ceil,
    NearestAway,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitDiagnostic {
    NanInput,
    ZeroDenominator,
    Saturated,
    FactorClamped,
    NeedsIntrinsicSize,
}

fn narrow(v: i128) -> (LayoutUnit, Option<UnitDiagnostic>) {
    let raw = v.clamp(i32::MIN.into(), i32::MAX.into());
    (
        LayoutUnit(raw as i32),
        (raw != v).then_some(UnitDiagnostic::Saturated),
    )
}
pub fn mul_div(
    len: LayoutUnit,
    num: i64,
    den: i64,
    rounding: Rounding,
) -> (LayoutUnit, Option<UnitDiagnostic>) {
    if den == 0 {
        return (LayoutUnit::ZERO, Some(UnitDiagnostic::ZeroDenominator));
    }
    let n = i128::from(len.0) * i128::from(num) * i128::from(den.signum());
    let d = i128::from(den).abs();
    let result = match rounding {
        Rounding::Trunc => n / d,
        Rounding::Floor => n.div_euclid(d),
        Rounding::Ceil => -(-n).div_euclid(d),
        Rounding::NearestAway => {
            n / d
                + if (n % d).abs() * 2 >= d {
                    n.signum()
                } else {
                    0
                }
        }
    };
    narrow(result)
}
/// The percentage is a fraction of the basis (1.0 means 100%).
pub fn resolve_percent(
    basis: LayoutUnit,
    percent: f32,
    rounding: Rounding,
) -> Result<LayoutUnit, UnitDiagnostic> {
    LayoutUnit::from_f64(percent_px(basis, percent), rounding)
}
pub fn percent_px(basis: LayoutUnit, fraction: f32) -> f64 {
    basis.to_f64() * f64::from(fraction)
}
pub fn eval_calc_f64(val: f64, rounding: Rounding) -> Result<LayoutUnit, UnitDiagnostic> {
    LayoutUnit::from_f64(val, rounding)
}

fn snapped(raw: i128, num: i64, den: i64) -> i128 {
    assert!(den > 0 && num > 0, "display scale must be positive");
    (raw * i128::from(num) + 32 * i128::from(den)).div_euclid(64 * i128::from(den))
}
fn device_px(v: i128) -> i64 {
    v.clamp(i64::MIN.into(), i64::MAX.into()) as i64
}
pub fn snap_edge(raw: LayoutPos, scale_num: i64, scale_den: i64) -> i64 {
    device_px(snapped(i128::from(raw.0), scale_num, scale_den))
}
/// Returns the snapped origin and extent. Compose the end before narrowing.
pub fn snap_span(start: LayoutPos, extent: LayoutUnit, num: i64, den: i64) -> (i64, i64) {
    let raw = i128::from(start.0);
    let first = snapped(raw, num, den);
    (
        device_px(first),
        device_px(snapped(raw + i128::from(extent.0), num, den) - first),
    )
}
pub struct ConversionSite {
    pub site: &'static str,
    pub rounding: Rounding,
    pub source: &'static str,
}
use Rounding::{Ceil, Floor, Trunc};
pub const CONVERSION_TABLE: &[ConversionSite] = &[
    ConversionSite {
        site: "authored length",
        rounding: Trunc,
        source: "1177.005 §3.1, §3.4",
    },
    ConversionSite {
        site: "percentage",
        rounding: Trunc,
        source: "1186 §1.2",
    },
    ConversionSite {
        site: "mixed calc",
        rounding: Trunc,
        source: "1186 §1.1",
    },
    ConversionSite {
        site: "measured size",
        rounding: Trunc,
        source: "1186 §1.1",
    },
    ConversionSite {
        site: "ratio transfer",
        rounding: Trunc,
        source: "1177.005 §3.1",
    },
    ConversionSite {
        site: "per-item share",
        rounding: Trunc,
        source: "1186 §1.2 candidate",
    },
    ConversionSite {
        site: "cumulative share",
        rounding: Floor,
        source: "1186 §1.2 candidate",
    },
    ConversionSite {
        site: "glyph run origin",
        rounding: Trunc,
        source: "1186 §1.3 candidate",
    },
    ConversionSite {
        site: "line inline size",
        rounding: Ceil,
        source: "1186 §1.3 candidate, clamped on fit",
    },
    ConversionSite {
        site: "intrinsic inline size",
        rounding: Ceil,
        source: "1186 §1.3 candidate",
    },
    ConversionSite {
        site: "device edge plus half a pixel",
        rounding: Floor,
        source: "1186 §1.4",
    },
];

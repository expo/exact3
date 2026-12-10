//! A size or padding lowered to the engine clamped at zero, for a row with no
//! negative values (CSS Values 4 §9.1): a math function's result clamps there.

use super::{Dimension, DimensionTaffy as _, Env};
use crate::taffy::prelude::{length, percent};

pub(crate) trait DimensionFloor {
    /// The engine value for a [`super::calc::nonnegative_row`] size, clamped at zero.
    fn floor_taffy(&self, env: &Env) -> crate::taffy::style::Dimension;
    /// [`Self::floor_taffy`] for a minimum or maximum size.
    fn floor_lpa(&self, env: &Env) -> crate::taffy::style::LengthPercentageAuto;
    /// [`Self::floor_taffy`] for a padding, plus `added` points after the clamp.
    fn floor_lp(&self, env: &Env, added: f32) -> crate::taffy::style::LengthPercentage;
    /// [`Self::floor_lp`] for a padding that clears an inset itself.
    fn floor_lp_at_least(&self, env: &Env, least: f32) -> crate::taffy::style::LengthPercentage;
}

impl DimensionFloor for Dimension {
    fn floor_taffy(&self, env: &Env) -> crate::taffy::style::Dimension {
        self.floor_lpa(env).into()
    }

    fn floor_lpa(&self, env: &Env) -> crate::taffy::style::LengthPercentageAuto {
        match self.resolve(env) {
            Dimension::Points(v) => length(v.max(0.0)),
            Dimension::Percent(p) => percent(p.max(0.0) / 100.0),
            Dimension::Calc(p, v) => crate::taffy::style::LengthPercentageAuto::calc(
                super::calc_handle_in(p, v, true, 0.0),
            ),
            Dimension::Compare(c) => {
                crate::taffy::style::LengthPercentageAuto::calc(super::tree_handle(c, true, 0.0))
            }
            _ => self.to_lpa(env),
        }
    }

    fn floor_lp(&self, env: &Env, added: f32) -> crate::taffy::style::LengthPercentage {
        match self.resolve(env) {
            Dimension::Points(v) => length(v.max(0.0) + added),
            Dimension::Percent(p) if added == 0.0 => percent(p.max(0.0) / 100.0),
            Dimension::Percent(p) => crate::taffy::style::LengthPercentage::calc(
                super::calc_handle_in(p.max(0.0), 0.0, false, added),
            ),
            Dimension::Calc(p, v) => crate::taffy::style::LengthPercentage::calc(
                super::calc_handle_in(p, v, true, added),
            ),
            Dimension::Compare(c) => {
                crate::taffy::style::LengthPercentage::calc(super::tree_handle(c, true, added))
            }
            _ => length(added),
        }
    }

    fn floor_lp_at_least(&self, env: &Env, least: f32) -> crate::taffy::style::LengthPercentage {
        let text = match self.resolve(env) {
            Dimension::Points(v) => return length(v.max(0.0).max(least)),
            Dimension::Percent(p) => format!("{}%", exact_num::Shortest(f64::from(p))),
            Dimension::Calc(p, v) => format!(
                "calc({}% + {}px)",
                exact_num::Shortest(f64::from(p)),
                exact_num::Shortest(f64::from(v))
            ),
            Dimension::Compare(c) => {
                let mut text = String::new();
                c.css(&mut text);
                text
            }
            _ => return length(least),
        };
        let least = exact_num::Shortest(f64::from(least));
        match Dimension::parse_calc(&format!("max({text}, {least}px)")) {
            Some(Dimension::Points(v)) => length(v.max(0.0)),
            Some(d) => d.floor_lp(env, 0.0),
            None => self.floor_lp(env, 0.0),
        }
    }
}

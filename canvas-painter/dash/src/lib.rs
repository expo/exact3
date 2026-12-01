//! Dashed strokes for Canvas 2D recordings drawn by the GPU painter
//! (LLP 1187 D5): a `setLineDash` pattern's acceptance and the cutter that
//! lays it along a path, as a link unit of their own (P9).
//!
//! The adapter names nothing here. A context is given [`DASHES`] by the
//! program that makes it, and a generated registry does so only for a list
//! schema that carries the line-dash records; every other program links
//! none of this crate, and its adapter refuses a pattern by name.
#![forbid(unsafe_code)]
mod cursor;
mod dash;
mod measure;

use exact_canvas_painter::dashes::{Pattern, Unit, Unpaired};
use std::sync::Arc;

struct Cutter;

/// The dash unit, for `exact_canvas_painter::Context::with_dashes`.
pub const DASHES: &dyn Unit = &Cutter;

impl Unit for Cutter {
    fn accept(
        &self,
        lengths: &mut dyn Iterator<Item = f64>,
    ) -> Result<Option<Arc<dyn Pattern>>, Unpaired> {
        let dash = dash::Dash::new(lengths).ok_or(Unpaired)?;
        Ok(dash.active().then(|| Arc::new(dash) as Arc<dyn Pattern>))
    }
}

const _: () = assert!(cursor::CUT_LIMIT < exact_canvas_painter::RECORDING_POINTS);

#[cfg(test)]
#[path = "dash_drawn_tests.rs"]
mod dash_drawn_tests;
#[cfg(test)]
#[path = "seam_tests.rs"]
mod seam_tests;
#[cfg(test)]
mod source_tests;

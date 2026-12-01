//! What the adapter asks of the dash link unit (LLP 1187 D5, P9).
//!
//! Accepting a `setLineDash` pattern and cutting a stroke by it live in
//! `exact-canvas-painter-dash`, which depends on this crate; this crate does
//! not depend on it. A context reaches the unit only through the [`Unit`]
//! its maker gives it ([`crate::Context::with_dashes`]), so a program whose
//! list schema carries no line-dash record names the unit nowhere and links
//! none of it.
//!
//! A stroke is cut once. The unit gives back its centreline, and the
//! adapter expands that one cut into the stroke's outline and, where the
//! stroke casts a shadow, into the shadow's.
use exact_gpu_painter::{Allowance, Contour, Exhausted, Path, Point, Transform};
use std::sync::Arc;

/// A stroke to cut.
pub struct Stroke<'a> {
    /// The path in the user space the stroke is drawn under, in single
    /// precision as the browser's path holds it.
    pub path: &'a Path,
    /// What is added to a user-space point to give its stroke-space point.
    pub shift: [f64; 2],
    /// The path is one closed rectangle along the axes of user space, as
    /// its author wrote it. The recorder decides it where the path is
    /// authored; it is never read back from the path's points.
    pub rectangle: bool,
    /// A zero-length dash takes a cap: the stroke's cap is not butt.
    pub caps: bool,
    /// The matrix the stroke space is drawn under.
    pub matrix: Transform,
    /// `lineDashOffset`.
    pub offset: f64,
}

/// A stroke's centreline after its one cut, in stroke space: the dashes,
/// each an open run, and the points where a dash of no length takes a cap.
#[derive(Debug, Default)]
pub struct Centreline {
    pub runs: Vec<Contour>,
    pub dots: Vec<Point>,
}

impl Centreline {
    /// The same cut again, for a second outline, its points paid for.
    pub fn again(&self, left: &mut Allowance) -> Result<Self, Exhausted> {
        let points = self.runs.iter().map(|r| r.points.len()).sum::<usize>();
        left.take(points + self.dots.len())?;
        Ok(Self {
            runs: self.runs.clone(),
            dots: self.dots.clone(),
        })
    }
}

/// Why a dashed stroke was not cut.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// More transitions than one stroke may take.
    Transitions,
    /// The callback's point allowance was spent.
    Exhausted,
}

impl From<Exhausted> for Refusal {
    fn from(_: Exhausted) -> Self {
        Self::Exhausted
    }
}

/// A list of lengths that are not paired, or of which one is negative.
#[derive(Debug, PartialEq, Eq)]
pub struct Unpaired;

/// A pattern the unit accepted.
pub trait Pattern: Send + Sync {
    /// The centreline of `stroke` cut by the pattern, every step and point
    /// paid for from `left`. One call serves one stroke: the transitions it
    /// may take are counted once, whatever is drawn from the cut.
    fn cut(&self, stroke: &Stroke<'_>, left: &mut Allowance) -> Result<Centreline, Refusal>;
}

/// The dash link unit.
pub trait Unit: Sync {
    /// Accept a `setLineDash` list, whose entries the caller has paid for:
    /// the pattern, or `None` for a list that dashes nothing.
    fn accept(
        &self,
        lengths: &mut dyn Iterator<Item = f64>,
    ) -> Result<Option<Arc<dyn Pattern>>, Unpaired>;
}

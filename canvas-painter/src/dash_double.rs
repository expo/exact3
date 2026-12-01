//! Doubles of the dash link unit for the adapter's own tests: what the
//! adapter does with a pattern, an empty outline and a refusal. The unit
//! itself is tested in its own crate.
use crate::dashes::{Centreline, Pattern, Refusal, Stroke, Unit, Unpaired};
use exact_gpu_painter::{Allowance, Contour};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Accepts any paired list with a length above zero; its pattern's cut is
/// `0`'s.
pub(crate) struct Double(fn() -> Result<Centreline, Refusal>);

/// Counts the cuts asked of its patterns. Each cut is one dash.
#[derive(Default)]
pub(crate) struct Counting(Arc<AtomicUsize>);

impl Counting {
    pub fn cuts(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

impl Unit for Counting {
    fn accept(
        &self,
        _: &mut dyn Iterator<Item = f64>,
    ) -> Result<Option<Arc<dyn Pattern>>, Unpaired> {
        Ok(Some(Arc::new(Counting(self.0.clone()))))
    }
}

impl Pattern for Counting {
    fn cut(&self, _: &Stroke<'_>, _: &mut Allowance) -> Result<Centreline, Refusal> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(Centreline {
            runs: vec![Contour {
                points: vec![[8., 16.], [24., 16.]],
                closed: false,
            }],
            dots: vec![],
        })
    }
}

/// A pattern whose dashes cover nothing.
pub(crate) const COVERS_NOTHING: &dyn Unit = &Double(|| Ok(Centreline::default()));
/// A pattern whose stroke takes more transitions than one stroke may.
pub(crate) const REFUSES: &dyn Unit = &Double(|| Err(Refusal::Transitions));

impl Unit for Double {
    fn accept(
        &self,
        lengths: &mut dyn Iterator<Item = f64>,
    ) -> Result<Option<Arc<dyn Pattern>>, Unpaired> {
        let lengths: Vec<f64> = lengths.collect();
        if !lengths.len().is_multiple_of(2) || lengths.iter().any(|n| *n < 0.) {
            return Err(Unpaired);
        }
        let on = lengths.iter().any(|n| *n > 0.);
        Ok(on.then(|| Arc::new(Double(self.0)) as Arc<dyn Pattern>))
    }
}

impl Pattern for Double {
    fn cut(&self, _: &Stroke<'_>, _: &mut Allowance) -> Result<Centreline, Refusal> {
        (self.0)()
    }
}

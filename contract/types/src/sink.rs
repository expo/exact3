//! Diagnostic sink for closed-type inference.

use std::collections::BTreeMap;

use contract_syntax::Span;

use crate::holes::HoleInfo;
use crate::surface_arguments::SurfaceArguments;
use crate::{Ty, TypeError, MAX_REFUSALS};

/// Refusals from one check, in the order they were found. A refusal that
/// mentions `?` after another is a consequence of it, and a repeat is not
/// news: neither is kept.
#[derive(Debug, Default)]
pub(crate) struct Sink {
    pub(crate) errors: Vec<TypeError>,
    pub(crate) holes: BTreeMap<Span, HoleInfo>,
    pub(crate) surfaces: Option<SurfaceArguments>,
}

impl Sink {
    pub(crate) fn push(&mut self, e: TypeError) {
        // The use checks' refusal of a missing prop or an unknown component
        // repeats expansion's at the same use.
        fn same(id: &'static str) -> &'static str {
            match id {
                "type-missing-prop" => "syntax-missing-prop",
                "type-unknown-component" => "syntax-unknown-component",
                id => id,
            }
        }
        let is_hole = e.id == "type-hole";
        if (!is_hole && self.errors.len() >= MAX_REFUSALS)
            || (!is_hole && !self.errors.is_empty() && e.message.contains("`?`"))
            || self
                .errors
                .iter()
                .any(|x| same(x.id) == same(e.id) && x.span == e.span)
        {
            return;
        }
        self.errors.push(e);
    }

    /// The type, or `?` once the refusal is recorded.
    pub(crate) fn keep(&mut self, result: Result<Ty, TypeError>) -> Ty {
        result.unwrap_or_else(|e| {
            self.push(e);
            Ty::Unknown
        })
    }

    pub(crate) fn keep_unit(&mut self, result: Result<(), TypeError>) {
        if let Err(e) = result {
            self.push(e);
        }
    }
}

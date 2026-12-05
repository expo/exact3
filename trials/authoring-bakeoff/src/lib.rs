//! Reproducible 12-task authoring-surface bake-off harness for LLP 1210.001 (D2 & D3).
//!
//! Compares modernized Contract against the bounded-TSX trial frontend (`trials/tsx-surface/`)
//! over `1210.002` Phase 1's shared `exact_plan::Plan` IR, with external automated acceptance
//! grading (`CoreEngine`, seeded-fault refusal, P9 bundle bounds, Exact Studio / Forma P19
//! round-trip), deterministic 10,000-resample bootstrap 95% CIs, and the D3 total-ordering
//! verdict evaluator.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod grader;
pub mod runner;
pub mod stats;
pub mod tasks;
pub mod tokenizer;

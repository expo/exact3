//! The roster's function bodies that need no plan value: one body for each, which the
//! current engine, the core's evaluator and the kernel's case link all call
//! (`rules/RULES.md` P11). A function over plan values is in `runner/src/lists.rs`,
//! `runner/src/strings.rs` or `runner/src/format`, each one source both engines compile.
#![forbid(unsafe_code)]
pub mod number;
pub mod text;
pub mod time;

#[cfg(test)]
mod tests;

#![forbid(unsafe_code)]
//! Test262, pinned to one revision, run over any engine implementing [`Engine`]
//! (LLP 1208 D5 Bar 2, LLP 1210.003 D3).
//!
//! The suite's rules live here once: the metadata block, the harness files a
//! test includes, the strict and sloppy runs, the asynchronous protocol and
//! the phase and type of a negative test. An engine supplies only [`Engine`].
pub mod cli;
pub mod ibex;
pub mod meta;
pub mod run;
pub mod suite;
pub mod totals;

/// Execution bounds given to a single test run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub heap_bytes: usize,
    pub call_fuel: u64,
    pub task_fuel: u64,
    pub snapshot_holder_bytes: usize,
}

/// How a program text is to be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Global code. `strict` is true when the text begins with the runner's
    /// `"use strict";` line or its own strict directive.
    Script { strict: bool },
    /// Module code; always strict.
    Module,
}

/// The phase a negative test names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Parse,
    Resolution,
    Runtime,
}

/// One program for an engine to compile: the harness files and the test,
/// already joined by the runner.
pub struct Program<'a> {
    pub text: &'a str,
    pub prelude_len: usize,
    pub kind: Kind,
    /// The test's path below the suite root, for module specifiers.
    pub path: &'a str,
    /// A module specifier's text, resolved against the referring file.
    pub fixture: &'a dyn Fn(&str, &str) -> Option<String>,
}

/// Why an engine did not produce a unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The language's own early or resolution error, by constructor name.
    /// `at`, when known, is its byte offset in [`Program::text`]; the runner
    /// counts it as the test's own only when it lies in the test's text.
    Error {
        phase: Phase,
        name: String,
        detail: String,
        at: Option<usize>,
    },
    /// The engine cannot compile this program; `code` names the refusal and
    /// `at`, when known, is its byte offset in [`Program::text`].
    Unsupported {
        code: String,
        detail: String,
        at: Option<usize>,
    },
}

/// What an engine declares it does not run, so those tests are counted as
/// such rather than run.
pub struct Profile {
    /// False for an engine with no sloppy mode: tests run strict only, a
    /// test that asks for both runs can at best be `passed-strict`, and a
    /// test that has no strict run is counted unsupported.
    pub sloppy: bool,
    /// The agent's `[[CanBlock]]`: a test flagged for the other value is
    /// counted unsupported.
    pub can_block: bool,
    /// `features` entries the engine declares unsupported.
    pub unsupported: &'static [&'static str],
    /// Suite path prefixes mapped to an unsupported reason (e.g. Stage-3 Temporal
    /// or disabled `eval`/`Function` under Exact 3's hardened profile).
    pub unsupported_prefixes: &'static [(&'static str, &'static str)],
}

/// An engine under test.
pub trait Engine: Sync {
    type Unit;
    /// The engine's name in ledgers and reports.
    fn name(&self) -> &'static str;
    fn profile(&self) -> Profile;
    fn compile(&self, program: &Program<'_>) -> Result<Self::Unit, Refused>;
    /// Instantiate a fresh realm under `limits`, execute `unit`, drain microtasks,
    /// and return how the run ended together with everything passed to `print`.
    /// When `images` is true, also verify a snapshot round-trip at turn boundaries.
    fn execute(&self, unit: Self::Unit, limits: Limits, images: bool)
        -> (run::End, Option<String>);
}

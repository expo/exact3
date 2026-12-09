#![forbid(unsafe_code)]
//! Test262, pinned to one revision, run over any engine behind the realm
//! interface (LLP 1189 §7).
//!
//! The suite's rules live here once: the metadata block, the harness files a
//! test includes, the strict and sloppy runs, the asynchronous protocol and
//! the phase and type of a negative test. An engine supplies only [`Engine`].
pub mod cli;
pub mod ibex3;
pub mod meta;
pub mod run;
pub mod suite;
pub mod totals;
pub mod vm_api;

pub use vm_api::{Failure, JsRealm, Limits};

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
    /// Suite path prefixes (below the suite root, e.g. `test/intl402/`) the
    /// engine declares outside its profile.
    pub unsupported_prefixes: &'static [&'static str],
    /// Global functions the realm refuses to call (a capability-safe realm
    /// refuses `eval` and `Function`), which no `features` entry names: a
    /// test whose own text calls one is counted unsupported, unless it is
    /// negative at parse or resolution, which the compiler decides before
    /// anything runs. A call by any other route is found at run time
    /// ([`Engine::called`]).
    pub refused_calls: &'static [&'static str],
}

/// A builtin the realm refuses to call, entered while the program ran: its
/// name, and the length of the program's printed log when it was entered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Called {
    pub name: &'static str,
    pub printed: usize,
}

/// An engine under test.
///
/// The unit `compile` returns, once instantiated, exports two functions the
/// runner calls through [`JsRealm::start_call`] with no arguments: `run`,
/// which evaluates the program and answers unit; and `printed`, which answers
/// a string of every value the program passed to a global `print` function,
/// each followed by a newline. The engine defines `print`.
pub trait Engine: Sync {
    type Realm: JsRealm;
    type Unit;
    /// The engine's name in ledgers and reports.
    fn name(&self) -> &'static str;
    fn profile(&self) -> Profile;
    fn compile(&self, program: &Program<'_>) -> Result<Self::Unit, Refused>;
    /// A fresh realm under `limits` with `unit` loaded.
    fn instantiate(&self, unit: Self::Unit, limits: Limits) -> Result<Self::Realm, Failure>;
    /// The last of [`Profile::refused_calls`] the realm saw the program
    /// enter, however it was reached and whether or not its refusal was
    /// caught. An engine that refuses none answers `None`.
    fn called(&self, _: &Self::Realm) -> Option<Called> {
        None
    }
    /// A thrown value's constructor name, when the engine reports it, and
    /// its message, from the thrown value or text at the door.
    fn thrown(
        &self,
        thrown: &crate::vm_api::Thrown,
        realm: Option<&mut Self::Realm>,
    ) -> (Option<String>, String);
}

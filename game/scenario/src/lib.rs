//! Hostless world scenarios as Rust values (LLP 1183.001 A6).
//!
//! A scenario owns its frozen start and ordered lines. Drives may advance a
//! simulation; expectations only read the tick they reach or the journal made by
//! the preceding drive. Every line receives a verdict.
#![forbid(unsafe_code)]

mod drive;
#[cfg(not(target_arch = "wasm32"))]
mod program;
mod report;
mod run;
mod start;
mod wasm;

pub use drive::{
    drive, drive_from_save, drive_history, drive_history_with, Drive, DriveHash, DriveInput,
    DrivePin, History,
};
#[cfg(not(target_arch = "wasm32"))]
pub use program::{drive_command, drive_program};
pub use report::{
    JournalEntry, LineReport, PinEvidence, PinReport, Report, RunOutcome, Status, Summary,
};
#[cfg(debug_assertions)]
pub use run::ScenarioFault;
pub use run::{
    Budget, BudgetKind, Condition, ConditionValue, Expect, JournalRange, Line, Look, LookTarget,
    Pin, RollbackInput, Scenario, Step,
};
pub use start::{Anchor, Origin, PersonSettings, PlayerStart, Start, ViewStart};
#[doc(hidden)]
pub use wasm::DriveBuffer;

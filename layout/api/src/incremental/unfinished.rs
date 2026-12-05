//! The assertion a development build makes at each entry of the job: its caller finished
//! what it began before it called anything else (LLP 1186 §3.1). A release build links
//! none of it.
use super::TxnEnd;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::*;

impl<T: LayoutTree> LayoutJob<T> {
    /// The operation the caller has begun and not finished, the innermost of them.
    pub(crate) fn unfinished(&self) -> Option<&'static str> {
        let txn = &self.state.txn;
        Some(match txn.ending {
            Some(TxnEnd::Commit) => "commit",
            Some(TxnEnd::Rollback(_)) => "rollback",
            None if txn.removing.is_some() => "removal",
            None if txn.validating => "revalidation",
            None if txn.active => "turn",
            None if self.state.current.is_some() => "layout",
            None if self.applying || !self.writes.is_empty() => "batch of writes",
            None => return None,
        })
    }
}

/// Asserts that `$job` has nothing unfinished but an operation `$call` is a part of, or
/// has a meaning beside (`$with`).
macro_rules! finished {
    ($job:expr, $call:literal $(, $with:literal)*) => {
        debug_assert!(
            matches!($job.unfinished(), None $(| Some($with))*),
            concat!("`", $call, "` before the {} is finished"),
            $job.unfinished().unwrap_or_default()
        )
    };
}
pub(crate) use finished;

/// Asserts that `$job` has a turn open for `$call`, which edits what the turn's layout
/// reads, and nothing else unfinished.
macro_rules! in_turn {
    ($job:expr, $call:literal) => {
        finished!($job, $call, "turn");
        debug_assert!(
            $job.state.txn.active,
            concat!("`", $call, "` with no turn open")
        )
    };
}
pub(crate) use in_turn;

//! Failure vocabulary re-exported from `exact-engine-api` (LLP 1210.000 D1),
//! plus runner-local error conversion and VM column helpers.

use crate::runner::RunnerError;
pub use exact_engine_api::host_seams::failure::{Failure, FailureCode};

/// The failure a runner error makes.
pub fn of_runner_error(error: &RunnerError) -> Failure {
    match error {
        RunnerError::Data { error, .. } => Failure::of_data_error(error),
        RunnerError::Shape { resource, why } => Failure {
            code: FailureCode::Shape,
            message: format!("`{resource}` answered outside its shape: {why}"),
            reason: String::new(),
        },
        other => Failure {
            code: FailureCode::Error,
            message: format!("{other:?}"),
            reason: String::new(),
        },
    }
}

/// Resource `i`'s failure, or `None` while it has not failed: what
/// `failure(x)` reads, so a reader is current only while this is unchanged.
pub(crate) fn state<'a>(
    failed: impl Into<crate::vm::Column<'a, Option<Vec<exact_plan::Value>>>>,
    why: impl Into<crate::vm::Column<'a, Option<Failure>>>,
    i: usize,
) -> Option<Failure> {
    let (failed, why) = (failed.into(), why.into());
    failed.get(i)?.as_ref()?;
    Some(
        why.get(i)
            .cloned()
            .flatten()
            .unwrap_or(Failure::error("it failed".into())),
    )
}

/// Every resource's [`state`].
pub(crate) fn states<'a>(
    failed: impl Into<crate::vm::Column<'a, Option<Vec<exact_plan::Value>>>>,
    why: impl Into<crate::vm::Column<'a, Option<Failure>>>,
) -> Vec<Option<Failure>> {
    let (failed, why) = (failed.into(), why.into());
    (0..failed.len()).map(|i| state(failed, why, i)).collect()
}

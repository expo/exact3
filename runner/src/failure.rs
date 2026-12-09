//! Why a resource failed, as `failure(x)` answers it (LLP 1109 D3).

pub use exact_data_seam::failure::{Failure, FailureCode};

use crate::runner::{DataError, RunnerError};

/// The failure a reply's error makes.
pub fn of_runner_error(error: &RunnerError) -> Failure {
    let (code, message, reason) = match error {
        RunnerError::Data { error, .. } => match error {
            DataError::Failed(code, s, reason) => (*code, s.clone(), reason.clone()),
            DataError::UnknownSource(s)
            | DataError::BadArguments(s)
            | DataError::Unavailable(s)
            | DataError::DeferredAtBake { message: s, .. }
            | DataError::Interface(s)
            | DataError::Overrun(s) => (FailureCode::Error, s.clone(), String::new()),
        },
        RunnerError::Shape { resource, why } => (
            FailureCode::Shape,
            format!("`{resource}` answered outside its shape: {why}"),
            String::new(),
        ),
        other => (FailureCode::Error, format!("{other:?}"), String::new()),
    };
    Failure {
        code,
        message,
        reason,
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

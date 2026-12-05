//! Failure vocabulary shared by data sources and host seams (LLP 1210.000 D1).

use super::request::FailureKind;
use super::source::DataError;

/// The closed failure vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureCode {
    /// A request the source made reached no server: no connection, DNS,
    /// TLS, a reset (`FailureKind::Network`, the driver's `fail fetch`).
    Offline,
    /// A request's deadline (`exactTimeout`) passed (`FailureKind::Timeout`).
    Timeout,
    /// The host refused a request outside the app's grants or limits: its
    /// admission, or a response over its size limit, the same on every host
    /// (`FailureKind::Refused`).
    Refused,
    /// The answer is outside the resource's declared shape.
    Shape,
    /// A storage call failed (a coded storage refusal: `denied`, `full`,
    /// `EBUSY`, a filesystem error, storage unavailable here).
    Storage,
    /// Anything else: the source's own error, an aborted request, a host
    /// that cannot make it, a module's budget, a seam that cannot carry it.
    Error,
}

impl FailureCode {
    /// Every code, in the grammar's order.
    pub const ALL: [FailureCode; 6] = [
        FailureCode::Offline,
        FailureCode::Timeout,
        FailureCode::Refused,
        FailureCode::Shape,
        FailureCode::Storage,
        FailureCode::Error,
    ];

    /// The code's spelling in Contract.
    pub fn name(self) -> &'static str {
        match self {
            FailureCode::Offline => "offline",
            FailureCode::Timeout => "timeout",
            FailureCode::Refused => "refused",
            FailureCode::Shape => "shape",
            FailureCode::Storage => "storage",
            FailureCode::Error => "error",
        }
    }

    /// The code spelled `name`.
    pub fn from_name(name: &str) -> Option<FailureCode> {
        Self::ALL.into_iter().find(|c| c.name() == name)
    }

    /// What a TypeScript module let through, by the class its seam names
    /// (`failure` in js/src/reply.js `fail`) and the `reason` its error
    /// carried: `Failed`, or `Unavailable` for its own error that names no
    /// reason.
    pub fn seam_error(failure: Option<&str>, message: String, reason: Option<&str>) -> DataError {
        let reason = reason.unwrap_or("").to_string();
        let code = failure
            .and_then(FailureCode::from_name)
            .unwrap_or(FailureCode::Error);
        if code == FailureCode::Error && reason.is_empty() {
            DataError::Unavailable(message)
        } else {
            DataError::Failed(code, message, reason)
        }
    }

    /// A failed request's code, when the source lets its failure through.
    pub fn of_kind(kind: FailureKind) -> FailureCode {
        match kind {
            FailureKind::Network => FailureCode::Offline,
            FailureKind::Timeout => FailureCode::Timeout,
            FailureKind::Refused => FailureCode::Refused,
            FailureKind::Unsupported | FailureKind::Aborted | FailureKind::NotFound => {
                FailureCode::Error
            }
        }
    }
}

/// Why a resource's latest request failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// Infrastructure class; `exposed_code` supplies Contract's domain code when present.
    pub code: FailureCode,
    /// What `failure(x).message` and `state.failed` read.
    pub message: String,
    /// What `failure(x).reason` reads: the reason the source's error named
    /// (a domain refusal's code), else empty.
    pub reason: String,
}

impl Failure {
    /// A domain refusal keeps the source's typed code; infrastructure keeps its class.
    pub fn exposed_code(&self) -> &str {
        if self.reason.is_empty() {
            self.code.name()
        } else {
            &self.reason
        }
    }

    /// The failure a data error makes.
    pub fn of_data_error(error: &DataError) -> Failure {
        let (code, message, reason) = match error {
            DataError::Failed(code, s, reason) => (*code, s.clone(), reason.clone()),
            DataError::UnknownSource(s)
            | DataError::BadArguments(s)
            | DataError::Unavailable(s)
            | DataError::DeferredAtBake { message: s, .. }
            | DataError::Interface(s)
            | DataError::Overrun(s) => (FailureCode::Error, s.clone(), String::new()),
        };
        Failure {
            code,
            message,
            reason,
        }
    }

    /// An `error` saying `message`, naming no reason.
    pub fn error(message: String) -> Failure {
        Failure {
            code: FailureCode::Error,
            message,
            reason: String::new(),
        }
    }
}

/// Resource `i`'s failure, or `None` while it has not failed.
pub fn state<'a>(
    failed: impl Into<super::vm::Column<'a, Option<Vec<exact_plan::Value>>>>,
    why: impl Into<super::vm::Column<'a, Option<Failure>>>,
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
pub fn states<'a>(
    failed: impl Into<super::vm::Column<'a, Option<Vec<exact_plan::Value>>>>,
    why: impl Into<super::vm::Column<'a, Option<Failure>>>,
) -> Vec<Option<Failure>> {
    let (failed, why) = (failed.into(), why.into());
    (0..failed.len()).map(|i| state(failed, why, i)).collect()
}

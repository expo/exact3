//! What the account sources answer: the non-secret `Account` and `AuthOutcome` records, each
//! in the record shape the plan's source row declares (LLP 1172.026.006 §8). Neither carries a
//! credential: the snapshot and the outcome hold none.
use exact_auth_oauth::{AccountSnapshot, AccountState, AuthOutcome};
use exact_plan::{Plan, TypesId, Value};

/// `exactAccount().state`. A locked store is `locked`, never `signed-out` (LLP 1172.009 E11).
pub fn state_name(state: AccountState) -> &'static str {
    match state {
        AccountState::SignedOut => "signed-out",
        AccountState::SignedIn => "signed-in",
        AccountState::Locked => "locked",
        AccountState::Unavailable => "unavailable",
    }
}

/// The record `ty` declares, each field by name from `field`; `None` names the first field
/// it has no value for.
fn record(
    plan: &Plan,
    ty: TypesId,
    mut field: impl FnMut(&str) -> Option<Value>,
) -> Result<Value, String> {
    let fields = plan.type_(ty).fields.iter().map(|id| {
        let name = plan.str(plan.field(id).name);
        field(name).ok_or_else(|| format!("the account link answers no field `{name}`"))
    });
    Ok(Value::record(fields.collect::<Result<Vec<_>, _>>()?))
}

/// `exactAccount()`'s answer for `snapshot`: `state`, the `subject` while signed in, and the
/// `error` code of a store that could not be read.
pub fn account_value(
    plan: &Plan,
    ty: TypesId,
    snapshot: &AccountSnapshot,
) -> Result<Value, String> {
    let signed_in = snapshot.state == AccountState::SignedIn;
    record(plan, ty, |name| match name {
        "state" => Some(Value::str(state_name(snapshot.state))),
        "subject" => Some(Value::str(if signed_in { &snapshot.subject } else { "" })),
        "error" => Some(Value::str(&snapshot.error)),
        _ => None,
    })
}

/// `exactSignIn()`'s or `exactSignOut()`'s answer: `ok`, the outcome's `code`, its help
/// `message` and whether it is `retryable`.
pub fn outcome_value(plan: &Plan, ty: TypesId, outcome: &AuthOutcome) -> Result<Value, String> {
    record(plan, ty, |name| match name {
        "ok" => Some(Value::Bool(outcome.ok)),
        "code" => Some(Value::str(outcome.code)),
        "message" => Some(Value::str(&outcome.message)),
        "retryable" => Some(Value::Bool(outcome.retryable)),
        _ => None,
    })
}

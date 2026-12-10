//! Lowering's refusals.

use contract_syntax::Span;

/// A typed rejection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LowerError {
    /// Stable id.
    pub id: &'static str,
    /// What went wrong.
    pub message: String,
    /// Where.
    pub span: Span,
}

impl std::fmt::Display for LowerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} [{}] {}", self.span, self.id, self.message)
    }
}

/// One refusal, as the plural result lowering returns.
pub(crate) fn err_one(id: &'static str, message: impl Into<String>, span: Span) -> Vec<LowerError> {
    vec![LowerError {
        id,
        message: message.into(),
        span,
    }]
}

pub(crate) fn err<T>(
    id: &'static str,
    message: impl Into<String>,
    span: Span,
) -> Result<T, LowerError> {
    Err(LowerError {
        id,
        message: message.into(),
        span,
    })
}

/// The refusal of a count or index an author's source sizes that does not
/// fit the instruction operand it becomes.
pub const OPERAND_LIMIT: &str = "lower-operand-limit";

/// `n`, a count or index the author's source sizes (a field index, a local,
/// a parameter, an argument or member count), as the operand type `T` an
/// instruction holds, or refused at `span`: never truncated. `what` is given
/// the largest `T` and says what overflowed and what to change.
pub(crate) fn operand<T: TryFrom<usize>>(
    n: usize,
    span: Span,
    what: impl FnOnce(u64) -> String,
) -> Result<T, LowerError> {
    T::try_from(n).map_err(|_| LowerError {
        id: OPERAND_LIMIT,
        message: what(u64::MAX >> (64 - 8 * std::mem::size_of::<T>())),
        span,
    })
}

/// One more local bound in the body being lowered, refused at `span` past
/// the most a `LoadLocal` operand addresses.
pub(crate) fn next_local(locals: &mut u16, span: Span) -> Result<u16, LowerError> {
    let at = *locals;
    *locals = operand(usize::from(at) + 1, span, |most| {
        format!("this expression binds a local past the {most} one action or view body holds at once: move part of it into an action or a shared function")
    })?;
    Ok(at)
}

use std::collections::HashSet;

pub(crate) fn merge_refusals(
    all: Vec<LowerError>,
    fatal: Vec<LowerError>,
    limit: usize,
) -> Vec<LowerError> {
    distinct_errors(all.into_iter().chain(fatal), limit)
}

/// Keep each distinct diagnostic once in first-occurrence order, up to `limit`.
pub(crate) fn distinct_errors(
    errors: impl IntoIterator<Item = LowerError>,
    limit: usize,
) -> Vec<LowerError> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for e in errors {
        let key = (
            e.id,
            e.span.source_id,
            e.span.line,
            e.span.col,
            e.message.clone(),
        );
        if seen.insert(key) {
            out.push(e);
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
#[test]
fn an_operand_past_its_type_is_refused_and_a_local_past_the_last_is_not_bound() {
    let at = Span::default();
    let named = |most| format!("past {most}");
    assert_eq!(operand::<u16>(65_535, at, named), Ok(65_535));
    let refused = operand::<u16>(65_536, at, named).unwrap_err();
    assert_eq!(
        (refused.id, refused.message.as_str()),
        (OPERAND_LIMIT, "past 65535")
    );
    assert_eq!(
        operand::<u32>(1 << 32, at, named).unwrap_err().message,
        "past 4294967295"
    );
    let mut locals = 65_534;
    assert_eq!(next_local(&mut locals, at), Ok(65_534));
    assert_eq!(next_local(&mut locals, at).unwrap_err().id, OPERAND_LIMIT);
    assert_eq!(locals, 65_535, "a refused local leaves the count");
}

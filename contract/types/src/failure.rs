//! `failed(x)` and `failure(x)` (LLP 1054.000.002, LLP 1109 D3): whether
//! resource `x`'s latest request failed without an answer, and why. Like
//! `pending`, each reads a resource's status, not its value, so its argument
//! is a name.

use super::{err, Ref, Scope, Shapes, Ty, TypeError};
use contract_syntax::Expr;
use contract_syntax::Span;

/// The authored identity a status read observes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusRef {
    /// A resource's component index.
    Resource(u32),
    /// A mutation's component index.
    Mutation(u32),
    /// The declaration of an origin collection.
    Collection(Span),
    /// The statement that binds a write result.
    Write(Span),
}

impl Scope {
    /// Resolve a status operand in the scope of its authored occurrence.
    pub fn status_ref(&self, name: &str, span: Span, shapes: &Shapes) -> Option<StatusRef> {
        match self.lookup(name) {
            Some((Ref::Resource(index), _)) => Some(StatusRef::Resource(index)),
            Some((Ref::Mutation(index), _)) => Some(StatusRef::Mutation(index)),
            Some(_) => None,
            None if self.component().is_empty() => None,
            None => shapes.collections.as_ref()?.status(name, span),
        }
    }
}

/// The record `failure(x)` answers, in the order the runner builds it: a code from the closed
/// vocabulary the grammar lists, the message the agent's `state.failed` shows, then the
/// reason the source's error named.
pub(super) fn declare(shapes: &mut Shapes) {
    shapes.map.insert(
        "Failure".into(),
        vec![
            ("code".into(), Ty::String),
            ("message".into(), Ty::String),
            ("reason".into(), Ty::String),
        ],
    );
}

/// The type of `failed(x)` (`bool`), `failure(x)` (`option<Failure>`),
/// `pending(x)` or `current(x)` (`bool`), or `None` when `name` is none of
/// them. The operand names the resource, mutation, collection or write
/// being observed (LLP 1161.001 and LLP 1172.026.006).
pub(super) fn check(
    name: &str,
    args: &[Expr],
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
) -> Option<Result<Ty, TypeError>> {
    if let Some(op) = crate::page_status(name) {
        return Some(crate::pages::check_status(op, name, args, span, scope));
    }
    let (id, answer) = match name {
        "pending" => ("type-pending-argument", Ty::Bool),
        "current" => ("type-current-argument", Ty::Bool),
        "failed" => ("type-failed-argument", Ty::Bool),
        "failure" => (
            "type-failure-argument",
            Ty::Option(Box::new(Ty::Record("Failure".into()))),
        ),
        _ => return None,
    };
    let what = if name == "current" {
        "resource"
    } else {
        "resource or mutation"
    };
    let [Expr::Ident(target, tspan)] = args else {
        return Some(err(id, format!("`{name}(x)` names one {what}"), span));
    };
    Some(match scope.status_ref(target, *tspan, shapes) {
        Some(StatusRef::Resource(_) | StatusRef::Collection(_)) => Ok(answer),
        Some(StatusRef::Mutation(_) | StatusRef::Write(_)) if name != "current" => Ok(answer),
        Some(StatusRef::Write(_)) => err(
            id,
            format!("`{target}` names a write; read `pending({target})` or `failed({target})`"),
            *tspan,
        ),
        None if scope.lookup(target).is_none() && shapes.collections.as_ref().is_some_and(|collections| {
            collections.foreign_result(scope.component(), target, *tspan)
        }) => err(
            id,
            format!("`{target}` names a write in another file; read the write status in the file of the action that writes"),
            *tspan,
        ),
        _ => err(id, format!("`{target}` is not a {what}"), *tspan),
    })
}

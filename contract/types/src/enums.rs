//! Finite strings: assignment admission differs from expression unification.
use super::{checks, infer, Ref, Scope, Shapes, Ty};
use contract_syntax::Expr;

pub(super) fn contains(ty: &Ty) -> bool {
    match ty {
        Ty::Enum(_) => true,
        Ty::Option(t) | Ty::List(t) | Ty::BoundedList(t, _) | Ty::Set(t) => contains(t),
        Ty::Map(k, v) | Ty::MapEntry(k, v) => contains(k) || contains(v),
        Ty::Action(params) => params.iter().any(contains),
        _ => false,
    }
}

/// Check literal membership recursively, retaining declared constraints.
/// Each child is inferred in its own context: mixed enum/literal lists may
/// have widened during expression inference without becoming unsafe assignments.
pub(super) fn accepts_expr(
    want: &Ty,
    expr: &Expr,
    have: &Ty,
    scope: &Scope,
    shapes: &Shapes,
) -> bool {
    accepts(want, expr, have, scope, shapes, false)
}

pub(super) fn accepts_write(
    want: &Ty,
    expr: &Expr,
    have: &Ty,
    scope: &Scope,
    shapes: &Shapes,
) -> bool {
    accepts(want, expr, have, scope, shapes, true)
}

fn accepts(
    want: &Ty,
    expr: &Expr,
    have: &Ty,
    scope: &Scope,
    shapes: &Shapes,
    writer: bool,
) -> bool {
    let child = |want: &Ty, expr: &Expr, scope: &Scope| {
        infer(expr, scope, shapes)
            .is_ok_and(|have| accepts(want, expr, &have, scope, shapes, writer))
    };
    let constrained = || contains(want) || want.contains_list_maximum();
    match (want, expr) {
        (Ty::Enum(values), Expr::Str(value, _)) => values.contains(value),
        (Ty::Option(inner), Expr::Some(value, _)) => child(inner, value, scope),
        (Ty::Option(inner), _) if !matches!(have, Ty::Option(_) | Ty::Unknown) => {
            accepts(inner, expr, have, scope, shapes, writer)
        }
        (Ty::BoundedList(_, max), Expr::List(values, _)) if values.len() > *max as usize => false,
        (Ty::List(inner) | Ty::BoundedList(inner, _), Expr::List(values, _)) => {
            values.iter().all(|value| {
                infer(value, scope, shapes)
                    .is_ok_and(|have| accepts(inner, value, &have, scope, shapes, false))
            })
        }
        (_, Expr::Ternary(_, a, b, _)) if constrained() => {
            child(want, a, scope) && child(want, b, scope)
        }
        (
            _,
            Expr::Match {
                subject,
                var,
                some,
                none,
                ..
            },
        ) if constrained() => {
            let Ok(Ty::Option(inner)) = infer(subject, scope, shapes) else {
                return false;
            };
            let mut inner_scope = scope.clone();
            inner_scope.push(vec![(var.clone(), Ref::Local(0), *inner)]);
            child(want, some, &inner_scope) && child(want, none, scope)
        }
        (
            _,
            Expr::Let {
                name, value, body, ..
            },
        ) if constrained() => {
            let Ok(t) = infer(value, scope, shapes) else {
                return false;
            };
            let mut inner_scope = scope.clone();
            inner_scope.push(vec![(name.clone(), Ref::Local(0), t)]);
            child(want, body, &inner_scope)
        }
        (Ty::BoundedList(want, max), _) => match have {
            Ty::List(item) | Ty::BoundedList(item, _) => {
                checks::can_unify(want, item)
                    && (super::list_maximum::fits(*max, expr, have, scope, shapes)
                        || (writer
                            && super::list_maximum::computed_write(
                                *max, expr, have, scope, shapes,
                            )))
            }
            _ => false,
        },
        _ => checks::can_unify(want, have),
    }
}

/// An assignment diagnostic keeps the rejected literal visible through wrappers.
pub(super) fn assignment_error(target: &str, want: &Ty, expr: &Expr, have: &Ty) -> String {
    let mut message = format!("`{target}` is `{want}`, cannot assign `{have}`");
    message.push_str(&super::ids::mismatch_hint(want, have));
    if let Some(value) = rejected(want, expr) {
        message.push_str(&format!("; {value:?} is not a declared member"));
    }
    if let Ty::BoundedList(_, max) = want {
        if let Expr::List(values, _) = expr {
            if values.len() > *max as usize {
                message.push_str(&format!(
                    "; list length {} exceeds the declared maximum {max}",
                    values.len()
                ));
            }
        }
    }
    message
}

/// A state's initializer that does not fit its declared type, worded as an
/// assignment's refusal is.
pub(super) fn initializer_error(state: &str, want: &Ty, expr: &Expr, have: &Ty) -> String {
    let mut message =
        format!("state `{state}` is declared `{want}`, and its initializer is `{have}`");
    if let Some(value) = rejected(want, expr) {
        message.push_str(&format!("; {value:?} is not a declared member"));
    }
    if let Ty::BoundedList(_, max) = want {
        if let Expr::List(values, _) = expr {
            if values.len() > *max as usize {
                message.push_str(&format!(
                    "; list length {} exceeds the declared maximum {max}",
                    values.len()
                ));
            }
        }
    }
    message.push_str(": start it from a value of the declared type, or declare the type it holds");
    message
}

fn rejected<'a>(want: &Ty, expr: &'a Expr) -> Option<&'a str> {
    match (want, expr) {
        (Ty::Enum(values), Expr::Str(value, _)) if !values.contains(value) => Some(value),
        (Ty::Option(inner), Expr::Some(value, _)) => rejected(inner, value),
        (Ty::List(inner) | Ty::BoundedList(inner, _), Expr::List(values, _)) => {
            values.iter().find_map(|v| rejected(inner, v))
        }
        (_, Expr::Ternary(_, a, b, _)) => rejected(want, a).or_else(|| rejected(want, b)),
        (_, Expr::Match { some, none, .. }) => {
            rejected(want, some).or_else(|| rejected(want, none))
        }
        (_, Expr::Let { body, .. }) => rejected(want, body),
        _ => None,
    }
}

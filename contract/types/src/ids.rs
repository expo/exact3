//! Opaque equality-only `Id<T[, carrier]>` checking (LLP 1196 D2a).
//!
//! Each declaration site writes its wire carrier (`string` default or `number`).
//! Same-entity cross-carrier equality (`Id<Note, number> == Id<Note, string>`)
//! and number-to-string widening are admitted because the compiler prints the
//! number carrier canonically where the two meet. String-to-number conversion,
//! cross-entity mixing, ordering, arithmetic, and string operations are refused
//! with structured fixes.

use crate::{err, infer, Scope, Shapes, Ty, TypeError};
use contract_syntax::{Expr, IdCarrier, Span};

/// Display a [`Ty`] in diagnostics.
pub(crate) fn fmt_ty(ty: &Ty, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match ty {
        Ty::Number => write!(f, "number"),
        Ty::String => write!(f, "string"),
        Ty::Enum(values) => write!(
            f,
            "enum<{}>",
            values
                .iter()
                .map(|s| format!("{s:?}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Ty::Id(entity, carrier) => write!(f, "Id<{entity}, {carrier}>"),
        Ty::TaggedEnum(name) => write!(f, "{name}"),
        Ty::Bool => write!(f, "bool"),
        Ty::Unit => write!(f, "unit"),
        Ty::Option(t) if matches!(t.as_ref(), Ty::Unknown) => write!(f, "unknown?"),
        Ty::Option(t) => write!(f, "{t}?"),
        Ty::List(t) => write!(f, "{t}[]"),
        Ty::BoundedList(t, max) => write!(f, "{t}[{max}]"),
        Ty::Map(k, v) => write!(f, "Map<{k}, {v}>"),
        Ty::Set(t) => write!(f, "Set<{t}>"),
        Ty::MapEntry(k, v) => write!(f, "Entry<{k}, {v}>"),
        Ty::Record(n) => write!(f, "{n}"),
        Ty::Action(ps) => write!(
            f,
            "action({})",
            ps.iter()
                .map(|p| p.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Ty::Unknown => write!(f, "?"),
    }
}

/// Unify two closed types (symmetric, with `Id<T, number>` + `Id<T, string>` -> `Id<T, string>`).
pub(crate) fn unify_ty(a: &Ty, b: &Ty) -> Option<Ty> {
    match (a, b) {
        (Ty::String, Ty::Enum(_)) | (Ty::Enum(_), Ty::String) => Some(Ty::String),
        (Ty::Id(x, IdCarrier::Number), Ty::Id(y, IdCarrier::String))
        | (Ty::Id(x, IdCarrier::String), Ty::Id(y, IdCarrier::Number))
            if x == y =>
        {
            Some(Ty::Id(x.clone(), IdCarrier::String))
        }
        (Ty::Enum(a), Ty::Enum(b)) => {
            let mut values = a.clone();
            for value in b {
                if !values.contains(value) {
                    values.push(value.clone());
                }
            }
            Some(Ty::Enum(values))
        }
        (Ty::Unknown, t) | (t, Ty::Unknown) => Some(t.clone()),
        (Ty::Option(a), Ty::Option(b)) => a.unify(b).map(|t| Ty::Option(Box::new(t))),
        // Implicit `T -> T?` lifting (`LLP 1217.000` F4).
        (Ty::Option(a), b) | (b, Ty::Option(a)) if !matches!(b, Ty::Option(_)) => {
            a.unify(b).map(|t| Ty::Option(Box::new(t)))
        }
        (Ty::BoundedList(a, n), Ty::BoundedList(b, m)) => a
            .unify(b)
            .map(|t| Ty::BoundedList(Box::new(t), (*n).max(*m))),
        (Ty::List(a), Ty::List(b) | Ty::BoundedList(b, _))
        | (Ty::BoundedList(a, _), Ty::List(b)) => a.unify(b).map(|t| Ty::List(Box::new(t))),
        (Ty::Map(ak, av), Ty::Map(bk, bv)) => {
            Some(Ty::Map(Box::new(ak.unify(bk)?), Box::new(av.unify(bv)?)))
        }
        (Ty::Set(a), Ty::Set(b)) => a.unify(b).map(|t| Ty::Set(Box::new(t))),
        (Ty::MapEntry(ak, av), Ty::MapEntry(bk, bv)) => Some(Ty::MapEntry(
            Box::new(ak.unify(bk)?),
            Box::new(av.unify(bv)?),
        )),
        (Ty::Action(a), Ty::Action(b)) if a.is_empty() => Some(Ty::Action(b.clone())),
        (Ty::Action(a), Ty::Action(b)) if b.is_empty() => Some(Ty::Action(a.clone())),
        (Ty::Action(a), Ty::Action(b)) if a.len() == b.len() => a
            .iter()
            .zip(b)
            .map(|(x, y)| x.unify(y))
            .collect::<Option<Vec<_>>>()
            .map(Ty::Action),
        (a, b) if a == b => Some(a.clone()),
        _ => None,
    }
}

/// Whether `ty` fits a stdlib roster parameter spelling.
pub(crate) fn matches_roster_ty(ty: &Ty, spec: &str) -> bool {
    match spec {
        "number" => *ty == Ty::Number,
        "number | string" => matches!(ty, Ty::Number | Ty::String | Ty::Enum(_)),
        "string" => matches!(ty, Ty::String | Ty::Enum(_)),
        "bool" => *ty == Ty::Bool,
        "any" => matches!(
            ty,
            Ty::Number | Ty::String | Ty::Enum(_) | Ty::Bool | Ty::List(_) | Ty::BoundedList(_, _)
        ),
        "list<number>" => {
            matches!(ty, Ty::List(t) | Ty::BoundedList(t, _) if matches!(**t, Ty::Number | Ty::Unknown))
        }
        _ => *ty == from_roster_ty(spec) && *ty != Ty::Unknown,
    }
}

/// A stdlib roster return spelling as a [`Ty`].
pub(crate) fn from_roster_ty(spec: &str) -> Ty {
    match spec {
        "number" => Ty::Number,
        "string" => Ty::String,
        "bool" => Ty::Bool,
        "Router" | "Entry" | "Geometry" | "SharedFiles" => Ty::Record(spec.into()),
        "list<Entry>" => Ty::List(Box::new(Ty::Record("Entry".into()))),
        "list<string>" => Ty::List(Box::new(Ty::String)),
        "list<number>" => Ty::List(Box::new(Ty::Number)),
        "option<string>" => Ty::Option(Box::new(Ty::String)),
        "option<number>" => Ty::Option(Box::new(Ty::Number)),
        _ => Ty::Unknown,
    }
}

/// Whether `t` contains any `Id<T>` (including under wrappers).
pub(crate) fn contains(t: &Ty) -> bool {
    match t {
        Ty::Id(..) => true,
        Ty::Option(inner) | Ty::List(inner) | Ty::BoundedList(inner, _) => contains(inner),
        Ty::Action(params) => params.iter().any(contains),
        _ => false,
    }
}

/// Check `parseId<Entity[, carrier]>(expr)`.
pub(crate) fn infer_parse_id(
    entity: &str,
    carrier: IdCarrier,
    expr: &Expr,
    scope: &Scope,
    shapes: &Shapes,
) -> Result<Ty, TypeError> {
    let have = infer(expr, scope, shapes)?;
    if have == Ty::Unknown {
        return Ok(Ty::Id(entity.to_owned(), carrier));
    }
    let ok = match carrier {
        IdCarrier::String => have.is_string(),
        IdCarrier::Number => have == Ty::Number,
    };
    if !ok {
        return err(
            "type-id-parse",
            format!(
                "`parseId<{entity}, {carrier}>` expects `{carrier}`, given `{have}`: pass a `{carrier}` value or declare the matching carrier"
            ),
            expr.span(),
        );
    }
    Ok(Ty::Id(entity.to_owned(), carrier))
}

/// Check `formatId(id) -> string`.
pub(crate) fn infer_format_id(
    args: &[Expr],
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
) -> Result<Ty, TypeError> {
    let [arg] = args else {
        return err(
            "type-arity",
            format!(
                "`formatId` takes 1 argument (`Id<T>`), given {}",
                args.len()
            ),
            span,
        );
    };
    let have = infer(arg, scope, shapes)?;
    match have {
        Ty::Id(..) | Ty::Unknown => Ok(Ty::String),
        other => err(
            "type-argument",
            format!("`formatId` expects an `Id<T>`, given `{other}`"),
            arg.span(),
        ),
    }
}

impl Shapes {
    /// Record that the expression at `span` widens `Id<T, number>` to string.
    pub(crate) fn mark_id_print(&self, span: Span) {
        if let Ok(mut guard) = self.id_prints.lock() {
            guard.insert(span);
        }
    }

    /// Whether the expression at `span` widens `Id<T, number>` to string.
    pub fn prints_id_to_string(&self, span: Span) -> bool {
        self.id_prints.lock().is_ok_and(|set| set.contains(&span))
    }
}

/// Check `==` / `!=` when at least one operand is an `Id<T>`.
pub(crate) fn check_eq(
    ta: &Ty,
    tb: &Ty,
    a_span: Span,
    b_span: Span,
    span: Span,
    shapes: &Shapes,
) -> Result<(), TypeError> {
    match (ta, tb) {
        (Ty::Id(a, ca), Ty::Id(b, cb)) if a == b => {
            if *ca == IdCarrier::Number && *cb == IdCarrier::String {
                shapes.mark_id_print(a_span);
            } else if *ca == IdCarrier::String && *cb == IdCarrier::Number {
                shapes.mark_id_print(b_span);
            }
            Ok(())
        }
        (Ty::Id(a, _), Ty::Id(b, _)) => err(
            "type-id-mismatch",
            format!(
                "cannot compare `{ta}` with `{tb}`: `Id<{a}>` and `Id<{b}>` identify different entities"
            ),
            span,
        ),
        (Ty::Id(entity, carrier), other) | (other, Ty::Id(entity, carrier)) => err(
            "type-id-raw",
            format!(
                "cannot compare `{ta}` with `{tb}`: wrap the raw `{other}` with `parseId<{entity}, {carrier}>(...)` or format the id with `formatId(...)`"
            ),
            span,
        ),
        _ => Ok(()),
    }
}

/// Diagnostic suffix explaining an `Id<T>` mismatch (wrong entity or string->number carrier).
pub(crate) fn mismatch_hint(want: &Ty, have: &Ty) -> String {
    match (want, have) {
        (Ty::Id(a, IdCarrier::Number), Ty::Id(b, IdCarrier::String)) if a == b => format!(
            "; cannot implicitly pass string-carried `Id<{a}, string>` where number-carried `Id<{a}, number>` is expected: change the site to `Id<{a}, string>` or parse explicitly with `parseNumber(formatId(...))` and `parseId<{a}, number>(...)`"
        ),
        (Ty::Id(a, _), Ty::Id(b, _)) if a != b => format!(
            "; `Id<{b}>` and `Id<{a}>` identify different entities"
        ),
        (Ty::Id(entity, carrier), other) => format!(
            "; convert raw `{other}` explicitly with `parseId<{entity}, {carrier}>(...)`"
        ),
        (other, Ty::Id(..)) if other.is_string() => {
            "; format an opaque `Id<T>` explicitly with `formatId(...)`".into()
        }
        _ => String::new(),
    }
}

/// Refuse ordering or arithmetic on `Id<T>` with an explicit fix.
pub(crate) fn refuse_op(what: &str, ta: &Ty, tb: &Ty, span: Span) -> Option<TypeError> {
    if matches!(ta, Ty::Id(..)) || matches!(tb, Ty::Id(..)) {
        Some(TypeError {
            id: "type-id-op",
            message: format!(
                "{what} is not allowed on opaque `Id<T>` (given `{ta}` and `{tb}`): `Id<T>` admits only `==`, `!=`, keying, `path(...)`, and explicit `formatId(...)`"
            ),
            span,
        })
    } else {
        None
    }
}

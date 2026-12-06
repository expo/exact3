//! Records built in expressions (LLP 1035.005.000 D3): `Shape(field=expr,
//! …)` names every field of a declared shape once, none defaulted, and
//! `Shape(base, field=expr, …)` copies `base` with the named fields replaced.
//! Lowering reads the same arguments (`contract-lower`'s `record`).

use super::{checks, err, infer, Scope, Shapes, Ty, TypeError};
use contract_syntax::{Expr, Span};

/// The compiler shapes an app builds as it builds its own: the Media
/// Session's `MediaMetadata`, by the API's constructor (LLP 1098 D1), and a
/// textarea's `TextDecorations` with its spans (LLP 1114.007), a
/// Markdown node's `AtomFace` (LLP 1045.000 D2), and a capture's `clip=`
/// as Geometry's `DOMRect` (LLP 1020.002 D7).
pub const COMPILER_RECORDS: &[&str] = &[
    "MediaMetadata",
    "TextDecorations",
    "TextDecorationSpan",
    "AtomFace",
    "DOMRect",
];

/// Whether `name(…)` builds a record: a shape the app declares or one of
/// [`COMPILER_RECORDS`], never another compiler shape (`Router`,
/// `Geometry`) or a `fn`.
pub fn is_record_call(name: &str, shapes: &Shapes) -> bool {
    (shapes.declared.contains(name) || COMPILER_RECORDS.contains(&name))
        && !shapes.fns.contains_key(name)
}

/// The base a copy starts from (the one positional argument), if any.
pub fn base(args: &[Expr]) -> Option<&Expr> {
    args.first().filter(|a| !matches!(a, Expr::NamedArg(..)))
}

/// Type `shape(args)` (or `{ ...base, field: val }` when `is_spread` is true):
/// the shape, once every field is named exactly once (or copied from a base)
/// with a value of its type.
pub(crate) fn infer_record(
    shape: &str,
    args: &[Expr],
    is_spread: bool,
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
) -> Result<Ty, TypeError> {
    if !is_spread && base(args).is_some() && shapes.is_strict_source(span.source_id) {
        return err(
            "type-legacy-record-update",
            format!(
                "positional-base record update `{shape}(base, ...)` is removed in Exact 3 (`P17`): write `{{ ...base, field: val }}` instead"
            ),
            span,
        );
    }
    infer_fields(shape, args, span, scope, shapes, Fields::Record)
}

pub(crate) enum Fields<'a> {
    Record,
    Add(&'a str),
    Put,
    /// `set`'s named fields: any subset of the fields other than this key.
    Set(&'a str),
}

pub(crate) fn infer_fields(
    shape: &str,
    args: &[Expr],
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
    mode: Fields<'_>,
) -> Result<Ty, TypeError> {
    let generated_key = match mode {
        Fields::Add(key) => Some(key),
        _ => None,
    };
    let fields = &shapes.map[shape];
    let list = || {
        fields
            .iter()
            .map(|(f, _)| f.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let base = base(args);
    if let Some(stray) = args
        .iter()
        .skip(usize::from(base.is_some()))
        .find(|a| !matches!(a, Expr::NamedArg(..)))
    {
        return err(
            "type-record-base",
            format!(
                "`{shape}(…)` takes one positional argument, first: the `{shape}` it copies; every other argument is `field=value`"
            ),
            stray.span(),
        );
    }
    if let Some(b) = base {
        let t = infer(b, scope, shapes)?;
        let want = Ty::Record(shape.to_owned());
        if !checks::can_unify(&want, &t) {
            return err(
                "type-record-base",
                format!("`{shape}(base, …)` copies a `{shape}`, given `{t}`"),
                b.span(),
            );
        }
    }
    let call = if matches!(mode, Fields::Set(_)) {
        "set"
    } else {
        shape
    };
    let mut given: Vec<&str> = Vec::new();
    for arg in args {
        let Expr::NamedArg(name, value, at) = arg else {
            continue;
        };
        if generated_key == Some(name) {
            return err(
                "type-write-add-key",
                format!(
                    "`add` generates `{name}`; omit it from `{shape}(…)` or use `put` with the key"
                ),
                *at,
            );
        }
        if matches!(mode, Fields::Set(key) if key == name) {
            return err(
                "type-write-key-change",
                format!("`set` cannot change the key `{name}`; `remove` the row and write it again with `add` or `put`"),
                *at,
            );
        }
        let Some((_, want)) = shapes.field(shape, name) else {
            return err(
                "type-record-unknown-field",
                format!("`{shape}` has no field `{name}`; its fields are {}", list()),
                *at,
            );
        };
        if given.contains(&name.as_str()) {
            return err(
                "type-record-duplicate",
                format!("`{name}` is given twice in `{call}(…)`"),
                *at,
            );
        }
        given.push(name);
        hint_record_lit(want, value, shapes);
        let t = infer(value, scope, shapes)?;
        if !checks::accepts_expr(want, value, &t, scope, shapes) {
            return err(
                "type-argument",
                format!("field `{name}` of `{shape}` is `{want}`, given `{t}`"),
                value.span(),
            );
        }
    }
    if base.is_none() && !matches!(mode, Fields::Set(_)) {
        let defaults = shapes.shape_defaults.get(shape);
        let missing: Vec<&str> = fields
            .iter()
            .map(|(f, _)| f.as_str())
            .filter(|f| {
                Some(*f) != generated_key
                    && !given.contains(f)
                    && !defaults.is_some_and(|d| d.contains_key(*f))
            })
            .collect();
        if !missing.is_empty() {
            let fields = missing
                .iter()
                .map(|f| format!("`{f}`"))
                .collect::<Vec<_>>()
                .join(", ");
            let message = if matches!(mode, Fields::Record) {
                format!(
                    "`{shape}(…)` names every field, and {} {} missing: a field is never defaulted; `{shape}(base, field=value)` copies the rest from `base`",
                    fields,
                    if missing.len() == 1 { "is" } else { "are" }
                )
            } else {
                format!("supply {fields} in the `{shape}(…)` constructor")
            };
            return err("type-record-missing", message, span);
        }
    }
    Ok(Ty::Record(shape.to_owned()))
}

/// Seed a contextual expected shape onto `{ ... }` record literals before inference
/// (`LLP 1217.000` D5 §2), recursively through `some(...)`, list literals, and conditionals.
pub(crate) fn hint_record_lit(want: &Ty, expr: &Expr, shapes: &Shapes) {
    match (want, expr) {
        (Ty::Option(inner), Expr::Some(e, _)) => hint_record_lit(inner, e, shapes),
        (Ty::Option(inner), e) => hint_record_lit(inner, e, shapes),
        (Ty::List(inner) | Ty::BoundedList(inner, _), Expr::List(items, _)) => {
            for item in items {
                hint_record_lit(inner, item, shapes);
            }
        }
        (want, Expr::Ternary(_, yes, no, _)) => {
            hint_record_lit(want, yes, shapes);
            hint_record_lit(want, no, shapes);
        }
        (want, Expr::Let { body, .. }) => hint_record_lit(want, body, shapes),
        (want, Expr::Match { some, none, .. }) => {
            hint_record_lit(want, some, shapes);
            hint_record_lit(want, none, shapes);
        }
        (want, Expr::EnumMatch { arms, .. }) => {
            for arm in arms {
                hint_record_lit(want, &arm.body, shapes);
            }
        }
        (Ty::Record(shape), Expr::Call(name, args, span))
            if name == contract_syntax::RECORD_LIT_CALL
                && (shapes.declared.contains(shape)
                    || COMPILER_RECORDS.contains(&shape.as_str())) =>
        {
            if shape_matches_fields(shape, args, shapes) {
                shapes
                    .resolved_records
                    .lock()
                    .expect("resolved records lock")
                    .insert(*span, shape.clone());
            }
        }
        _ => {}
    }
}

fn shape_matches_fields(shape: &str, args: &[Expr], shapes: &Shapes) -> bool {
    let Some(fields) = shapes.map.get(shape) else {
        return false;
    };
    let defaults = shapes.shape_defaults.get(shape);
    let mut given: Vec<&str> = Vec::new();
    for arg in args {
        let Expr::NamedArg(name, _, _) = arg else {
            return false;
        };
        if !fields.iter().any(|(f, _)| f == name) || given.contains(&name.as_str()) {
            return false;
        }
        given.push(name);
    }
    fields
        .iter()
        .all(|(f, _)| given.contains(&f.as_str()) || defaults.is_some_and(|d| d.contains_key(f)))
}

/// Type a shape-inferred record literal `{ field: expr, shorthand }` or
/// single-base leading spread `{ ...base, field: expr }` (`LLP 1217.000` D5 §2, `LLP 1217.004` R1).
pub(crate) fn infer_record_lit(
    args: &[Expr],
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
) -> Result<Ty, TypeError> {
    if let Some(base_expr) = base(args) {
        let base_ty = infer(base_expr, scope, shapes)?;
        match base_ty {
            Ty::Unknown => return Ok(Ty::Unknown),
            Ty::Option(inner) => {
                return err(
                    "type-record-spread-optional",
                    format!(
                        "cannot spread optional `{}`: unwrap `{inner}` first with `if let`, `match`, or `??`",
                        Ty::Option(inner.clone())
                    ),
                    base_expr.span(),
                );
            }
            Ty::Record(shape) => {
                if !(shapes.declared.contains(&shape) || COMPILER_RECORDS.contains(&shape.as_str()))
                {
                    return err(
                        "type-record-spread-unconstructible",
                        format!(
                            "`{shape}` is a read-only compiler shape and cannot be updated with record spread"
                        ),
                        base_expr.span(),
                    );
                }
                shapes
                    .resolved_records
                    .lock()
                    .expect("resolved records lock")
                    .insert(span, shape.clone());
                return infer_record(&shape, args, true, span, scope, shapes);
            }
            other => {
                let hint = if matches!(other, Ty::TaggedEnum(_)) {
                    ": use `match` to transform enum variants"
                } else {
                    ""
                };
                return err(
                    "type-record-spread-not-record",
                    format!("record spread requires a declared shape, given `{other}`{hint}"),
                    base_expr.span(),
                );
            }
        }
    }
    if let Some(hint) = shapes.resolved_record(span) {
        return infer_record(&hint, args, true, span, scope, shapes);
    }
    let candidates: Vec<&str> = shapes
        .declared
        .iter()
        .map(String::as_str)
        .filter(|s| shape_matches_fields(s, args, shapes))
        .collect();
    let chosen = match candidates.as_slice() {
        [] => {
            let names: Vec<&str> = args
                .iter()
                .filter_map(|a| match a {
                    Expr::NamedArg(n, _, _) => Some(n.as_str()),
                    _ => None,
                })
                .collect();
            return err(
                "type-record-literal",
                format!(
                    "no declared shape matches record literal fields {{{}}}; declare a matching `shape` or construct `Shape(field=…)` explicitly",
                    names.join(", ")
                ),
                span,
            );
        }
        [only] => *only,
        many => {
            let typed: Vec<&str> = many
                .iter()
                .copied()
                .filter(|s| infer_record(s, args, true, span, scope, shapes).is_ok())
                .collect();
            match typed.as_slice() {
                [only] => *only,
                _ => {
                    let list = many.join(", ");
                    return err(
                        "type-record-ambiguous",
                        format!(
                            "record literal matches multiple shapes ({list}); annotate its target type or write `Shape(field=…)`"
                        ),
                        span,
                    );
                }
            }
        }
    };
    let ty = infer_record(chosen, args, true, span, scope, shapes)?;
    shapes
        .resolved_records
        .lock()
        .expect("resolved records lock")
        .insert(span, chosen.to_string());
    Ok(ty)
}

/// A mismatch between differently named shapes with identical fields must explain that
/// shape identity is its name. The edit keeps the shape a `use` brings, which is the
/// one already shared.
pub(crate) fn nominal(e: &mut TypeError, shapes: &Shapes, file: &contract_syntax::File) {
    let mut named: Vec<&str> = Vec::new();
    // The odd pieces are inside backticks.
    for quoted in e.message.split('`').skip(1).step_by(2) {
        let words = quoted.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'));
        for w in words.filter(|w| shapes.declared.contains(*w)) {
            if !named.contains(&w) {
                named.push(w);
            }
        }
    }
    let fields = |name: &str| {
        let mut f = shapes.map.get(name).cloned().unwrap_or_default();
        f.sort_by(|a, b| a.0.cmp(&b.0));
        f
    };
    let pair = named.iter().enumerate().find_map(|(i, a)| {
        named[i + 1..]
            .iter()
            .find(|b| fields(a) == fields(b))
            .map(|b| (*a, *b))
    });
    let Some((a, b)) = pair else {
        return;
    };
    // Whether a shape is declared in the refused line's file; the loader
    // has merged the used files' declarations by now, each with its span.
    let here = |name: &str| {
        file.shapes
            .iter()
            .find(|s| s.name == name)
            .map(|s| s.span.source_id == e.span.source_id)
    };
    let edit = match (here(a), here(b)) {
        (Some(false), Some(true)) => format!("write `{a}` for `{b}`, naming `{a}` in the `use` of the file that declares it, and delete `shape {b}`"),
        (Some(true), Some(false)) => format!("write `{b}` for `{a}`, naming `{b}` in the `use` of the file that declares it, and delete `shape {a}`"),
        _ => "declare it once, in a file both use, and `use` it in the other".to_string(),
    };
    e.message.push_str(&format!(
        "; `{a}` and `{b}` have the same fields, but a shape matches only itself, by name: {edit}"
    ));
}

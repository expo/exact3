//! Records built in expressions (LLP 1035.005.000 D3, LLP 1249 D2):
//! `Shape(field=expr, …)` names every field of a declared shape once, none
//! defaulted, and postfix `base with { field: expr, … }` copies `base` with
//! the named fields replaced. Lowering reads the same arguments
//! (`contract-lower`'s `record` / `compile_record_update`).

use super::{checks, err, infer, Scope, Shapes, Ty, TypeError};
use contract_syntax::{Expr, Span};
use std::collections::BTreeMap;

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

/// How each `base with { ... }` resolved its nominal shape, by its span
/// (`LLP 1249` D2): consumers without a full expression type environment
/// (`contract lean` and `RefinementChecker`) query [`Shapes::record_update_shape`];
/// lowering compiles `base` directly and reads its returned [`Ty::Record`].
#[derive(Debug, Default)]
pub(crate) struct RecordUpdateShapes {
    by_span: BTreeMap<Span, String>,
}

impl Shapes {
    /// The nominal shape resolved for a `base with { ... }` expression at `span`.
    pub fn record_update_shape(&self, span: Span) -> Option<String> {
        self.record_updates
            .lock()
            .ok()
            .and_then(|map| map.by_span.get(&span).cloned())
    }
}

/// The base a copy starts from (the one positional argument), if any.
pub fn base(args: &[Expr]) -> Option<&Expr> {
    args.first().filter(|a| !matches!(a, Expr::NamedArg(..)))
}

/// Type `base with { field: expr, ... }` (`LLP 1249` D2): `base` must have a
/// buildable record shape, and every named field must exist on that shape once
/// with a value of its declared type.
pub(crate) fn infer_record_update(
    base_expr: &Expr,
    fields: &[Expr],
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
) -> Result<Ty, TypeError> {
    let base_ty = infer(base_expr, scope, shapes)?;
    if base_ty == Ty::Unknown {
        return Ok(Ty::Unknown);
    }
    let Ty::Record(shape) = base_ty else {
        return err(
            "type-record-base",
            format!("`with {{ … }}` updates a record value, given `{base_ty}`"),
            base_expr.span(),
        );
    };
    if !is_record_call(&shape, shapes) {
        return err(
            "type-record-base",
            format!(
                "`{shape}` is a compiler-owned record and cannot be updated with `with {{ … }}`"
            ),
            base_expr.span(),
        );
    }
    if let Ok(mut guard) = shapes.record_updates.lock() {
        if let Some(prev) = guard.by_span.get(&span) {
            if prev != &shape {
                return err(
                    "type-record-base",
                    format!(
                        "`with {{ … }}` updates `{prev}` in one use and `{shape}` in another: declare the prop's type"
                    ),
                    span,
                );
            }
        } else {
            guard.by_span.insert(span, shape.clone());
        }
    }
    check_named_fields(&shape, fields, scope, shapes, Fields::Update)?;
    Ok(Ty::Record(shape))
}

/// Type `shape(args)`: the shape, once every field is named exactly once
/// with a value of its type.
pub(crate) fn infer_record(
    shape: &str,
    args: &[Expr],
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
) -> Result<Ty, TypeError> {
    infer_fields(shape, args, span, scope, shapes, Fields::Record)
}

#[derive(Clone, Copy)]
pub(crate) enum Fields<'a> {
    Record,
    Update,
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
    let base = base(args);
    if let Some(b) = base {
        if matches!(mode, Fields::Record) {
            return err(
                "type-legacy-record-copy",
                format!(
                    "`{shape}(base, …)` was retired in Contract Slate (LLP 1249): write `base with {{ field: value, … }}` (or `base` directly when updating no fields)"
                ),
                b.span(),
            );
        }
    }
    if let Some(stray) = args
        .iter()
        .skip(usize::from(base.is_some()))
        .find(|a| !matches!(a, Expr::NamedArg(..)))
    {
        return err(
            "type-record-base",
            format!("`{shape}(…)` takes only `field=value` arguments"),
            stray.span(),
        );
    }
    let given = check_named_fields(shape, args, scope, shapes, mode)?;
    if base.is_none() && !matches!(mode, Fields::Set(_) | Fields::Update) {
        let missing: Vec<&str> = fields
            .iter()
            .map(|(f, _)| f.as_str())
            .filter(|f| Some(*f) != generated_key && !given.contains(f))
            .collect();
        if !missing.is_empty() {
            let fields = missing
                .iter()
                .map(|f| format!("`{f}`"))
                .collect::<Vec<_>>()
                .join(", ");
            let message = if matches!(mode, Fields::Record) {
                format!(
                    "`{shape}(…)` names every field, and {} {} missing: a field is never defaulted; `base with {{ field: value }}` copies the rest from `base`",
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

fn check_named_fields<'a>(
    shape: &str,
    args: &'a [Expr],
    scope: &Scope,
    shapes: &Shapes,
    mode: Fields<'_>,
) -> Result<Vec<&'a str>, TypeError> {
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
    let call = match mode {
        Fields::Set(_) => "set(…)",
        Fields::Update => "with { … }",
        _ => "",
    };
    let mut given: Vec<&'a str> = Vec::new();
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
            let where_in = if call.is_empty() {
                format!("`{shape}(…)`")
            } else {
                format!("`{call}`")
            };
            return err(
                "type-record-duplicate",
                format!("`{name}` is given twice in {where_in}"),
                *at,
            );
        }
        given.push(name);
        let t = infer(value, scope, shapes)?;
        if !checks::accepts_expr(want, value, &t, scope, shapes) {
            return err(
                "type-argument",
                format!("field `{name}` of `{shape}` is `{want}`, given `{t}`"),
                value.span(),
            );
        }
    }
    Ok(given)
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

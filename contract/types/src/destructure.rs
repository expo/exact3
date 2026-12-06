//! Shared record pattern destructuring validation and expression-`let` shadow checks
//! (`LLP 1217.004` R1/R2).

use super::{err, Ref, Scope, Shapes, Ty, TypeError};
use contract_syntax::{RecordPat, RecordPatKind, Span};

impl Shapes {
    /// Whether `source_id` enforces strict Exact 3 rules (standalone `app` file or an
    /// `Origin::App` file in a multi-file strict `app`, keeping `Origin::Package`/`Builtin`
    /// exempt until `LLP 1217.005` Wave 4).
    pub(crate) fn is_strict_source(&self, source_id: u32) -> bool {
        self.strict_app
            && (self.strict_sources.is_empty() || self.strict_sources.contains(&source_id))
    }
}

/// Validate a [`RecordPat`] against `target` across all five destructuring binding sites
/// (`LLP 1217.004` R2):
/// - `Ty::Unknown` defers cleanly (fixpoint or upstream error suppression).
/// - `Ty::Option(_)` fails with `type-destructure-optional` (at root or any nested field).
/// - `Ty::MapEntry(K, V)` admits `key` and `value`.
/// - `Ty::Record(shape)` validates every field unconditionally (even unused bindings) and
///   recursively checks nested patterns.
/// - Any other type fails with `type-destructure-not-record`.
pub(crate) fn check_record_pat(
    pat: &RecordPat,
    target: &Ty,
    shapes: &Shapes,
) -> Result<(), TypeError> {
    match target {
        Ty::Unknown => Ok(()),
        Ty::Option(inner) => err(
            "type-destructure-optional",
            format!(
                "cannot destructure optional `{target}`: unwrap `{inner}` first with `if let` or `match`"
            ),
            pat.span,
        ),
        Ty::MapEntry(k, v) => {
            for f in &pat.fields {
                let field_ty = match f.field.as_str() {
                    "key" => k.as_ref(),
                    "value" => v.as_ref(),
                    other => {
                        return err(
                            "type-unknown-field",
                            format!("map entry `{target}` has only `key` and `value`, not `{other}`"),
                            f.field_span,
                        );
                    }
                };
                if let RecordPatKind::Nested(sub) = &f.kind {
                    check_record_pat(sub, field_ty, shapes)?;
                }
            }
            Ok(())
        }
        Ty::Record(shape) => {
            for f in &pat.fields {
                let Some((_, field_ty)) = shapes.field(shape, &f.field) else {
                    let known = shapes
                        .map
                        .get(shape)
                        .map(|fs| {
                            fs.iter()
                                .map(|(n, _)| n.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                        .unwrap_or_default();
                    return err(
                        "type-unknown-field",
                        format!("`{shape}` has no field `{}`; its fields are {known}", f.field),
                        f.field_span,
                    );
                };
                if let RecordPatKind::Nested(sub) = &f.kind {
                    check_record_pat(sub, field_ty, shapes)?;
                }
            }
            Ok(())
        }
        other => err(
            "type-destructure-not-record",
            format!("cannot destructure non-record `{other}`: record patterns require a shape or map entry"),
            pat.span,
        ),
    }
}

/// Enforce `type-let-shadow` on authored non-lifted `Expr::Let` bindings (`LLP 1217.004` R2).
pub(crate) fn check_expr_let_shadow(
    name: &str,
    span: Span,
    scope: &Scope,
) -> Result<(), TypeError> {
    let Some((r, _)) = scope.lookup(name) else {
        return Ok(());
    };
    let what = match r {
        Ref::Slot(_) => "a state",
        Ref::Derive(_) => "a derive",
        Ref::Resource(_) => "a resource",
        Ref::Mutation(_) => "a mutation",
        Ref::Action(_) => "an action",
        Ref::Prop(_) => "a prop",
        Ref::Param(_) => "a parameter",
        Ref::Item(_) | Ref::Index(_) | Ref::Bound(_) | Ref::Local(_) => "a local",
    };
    err(
        "type-let-shadow",
        format!(
            "`{name}` is already {what} here: a `let` never shadows a name in scope; give the local its own name"
        ),
        span,
    )
}

/// Record one use of data source `source` in the component's signature
/// table, unifying with the uses before it: one source, one signature.
pub(crate) fn record_source(
    ct: &mut crate::ComponentTypes,
    source: &str,
    params: Vec<Ty>,
    result: Ty,
    span: Span,
) -> Result<(), TypeError> {
    if source == "exactAccount" || exact_plan::runner_owned_source(source) {
        ct.sources
            .entry(source.to_string())
            .or_insert((params, result));
        return Ok(());
    }
    let Some((have_params, have_result)) = ct.sources.get(source) else {
        ct.sources.insert(source.to_string(), (params, result));
        return Ok(());
    };
    if have_params.len() != params.len() {
        return err(
            "type-source-signature",
            format!(
                "`{source}` takes {} arguments here and {} elsewhere: one source, one signature",
                params.len(),
                have_params.len()
            ),
            span,
        );
    }
    let mut unified = Vec::with_capacity(params.len());
    for (i, (a, b)) in have_params.iter().zip(&params).enumerate() {
        match a.unify(b) {
            Some(u) => unified.push(u),
            None => {
                return err(
                    "type-source-signature",
                    format!("`{source}` takes `{b}` as argument {i} here and `{a}` elsewhere: one source, one signature"),
                    span,
                )
            }
        }
    }
    let result = match have_result.unify(&result) {
        Some(u) => u,
        None => {
            return err(
                "type-source-signature",
                format!("`{source}` answers `{result}` here and `{have_result}` elsewhere: one source, one signature"),
                span,
            )
        }
    };
    ct.sources.insert(source.to_string(), (unified, result));
    Ok(())
}

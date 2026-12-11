//! Exhaustive multi-arm `match` over `Outcome`, tagged `enum`, and string-vocab `enum`,
//! plus view-level `Node::Let` (with `type-let-shadow`) and `Node::WithStyle` checking
//! (`LLP 1223.001` D1, D5, D6).

use crate::{checks, disagree, err, infer, Ref, Scope, Shapes, Sink, Ty, TypeError};
use contract_syntax::ast::vnext::{MatchPattern, OutcomeSubject};
use contract_syntax::{Attr, EnumMatchArm, Expr, Node, Span, ViewMatchArm};
use std::collections::{BTreeMap, BTreeSet};

/// Resolved kind of a multi-arm `match` subject.
#[derive(Debug, Clone)]
pub(crate) enum MatchKind {
    /// Unshadowed `resource` or `mutation` outcome.
    Outcome {
        name: String,
        is_mutation: bool,
        has_gate: bool,
        ok_ty: Ty,
    },
    /// Declared payload-bearing `enum`.
    TaggedEnum(String),
    /// String-vocabulary `enum<...>`.
    StringEnum(Vec<String>),
    /// Open `string` subject requiring a wildcard `_` arm for exhaustiveness (`LLP 1259.000`).
    String,
    /// Subject type was `?` (`Ty::Unknown`): avoid cascading errors.
    Unknown,
}

/// Classify a multi-arm `match` subject.
pub(crate) fn classify(
    subject: &Expr,
    outcome: Option<&OutcomeSubject>,
    scope: &Scope,
    shapes: &Shapes,
) -> Result<MatchKind, TypeError> {
    if let Some(o) = outcome {
        if let Some(g) = &o.gate {
            let gt = infer(g, scope, shapes)?;
            if gt != Ty::Bool && gt != Ty::Unknown {
                return err(
                    "type-condition",
                    format!("resource gate `when` needs a bool, given `{gt}`"),
                    g.span(),
                );
            }
        }
        let sub_ty = infer(subject, scope, shapes)?;
        let ok_ty = if o.is_mutation {
            match sub_ty {
                Ty::Option(inner) => *inner,
                _ => Ty::Unknown,
            }
        } else {
            sub_ty
        };
        return Ok(MatchKind::Outcome {
            name: o.name.clone(),
            is_mutation: o.is_mutation,
            has_gate: o.gate.is_some(),
            ok_ty,
        });
    }
    let ts = infer(subject, scope, shapes)?;
    match ts {
        Ty::Unknown => Ok(MatchKind::Unknown),
        Ty::TaggedEnum(enum_name) => {
            if !shapes.tagged_enums.contains_key(&enum_name) {
                return err(
                    "type-unknown-enum",
                    format!("unknown enum `{enum_name}`"),
                    subject.span(),
                );
            }
            Ok(MatchKind::TaggedEnum(enum_name))
        }
        Ty::Enum(values) => Ok(MatchKind::StringEnum(values)),
        Ty::String => Ok(MatchKind::String),
        other => err(
            "type-match-subject",
            format!(
                "exhaustive `match` needs a declared `enum`, string `enum<...>`, `string`, or `resource`/`mutation` outcome, given `{other}`"
            ),
            subject.span(),
        ),
    }
}

/// Check one arm's pattern against `kind`, updating coverage and returning bound locals (excluding `_`).
pub(crate) fn check_arm_pattern(
    kind: &MatchKind,
    pattern: &MatchPattern,
    span: Span,
    shapes: &Shapes,
    covered: &mut BTreeSet<String>,
    has_wildcard: &mut bool,
) -> Result<Vec<(String, Ty)>, TypeError> {
    if *has_wildcard {
        return err(
            "type-match-unreachable",
            "match arm is unreachable after wildcard `_`",
            span,
        );
    }
    match kind {
        MatchKind::Unknown => Ok(pattern
            .bindings()
            .iter()
            .filter(|b| b.as_str() != "_")
            .map(|b| (b.clone(), Ty::Unknown))
            .collect()),
        MatchKind::Outcome {
            name,
            is_mutation,
            has_gate,
            ok_ty,
        } => match pattern {
            MatchPattern::Wildcard => {
                *has_wildcard = true;
                Ok(Vec::new())
            }
            MatchPattern::StrLits(_) => err(
                "type-match-variant",
                format!(
                    "`match` on outcome `{name}` expects `Ok(v)`, `Pending`, `Failed(err)`{}",
                    if *is_mutation || *has_gate {
                        ", or `Idle`"
                    } else {
                        ""
                    }
                ),
                span,
            ),
            MatchPattern::Variant {
                qualifier,
                variant,
                bindings,
            } => {
                if let Some(q) = qualifier {
                    if q != "Outcome" {
                        return err(
                            "type-match-variant",
                            format!("arm names `{q}.{variant}`, but the match subject is an outcome `{name}`"),
                            span,
                        );
                    }
                }
                let expected_tys: Vec<Ty> = match variant.as_str() {
                    "Ok" => vec![ok_ty.clone()],
                    "Failed" => vec![Ty::Record("Failure".into())],
                    "Pending" => vec![],
                    "Idle" => {
                        if !*is_mutation && !*has_gate {
                            return err(
                                "type-match-unreachable",
                                format!(
                                    "ungated resource `{name}` is never `Idle`; remove `case Idle` or add a `when` gate to `{name}`"
                                ),
                                span,
                            );
                        }
                        vec![]
                    }
                    other => {
                        let choices = if *is_mutation || *has_gate {
                            "`Ok`, `Pending`, `Failed`, `Idle`"
                        } else {
                            "`Ok`, `Pending`, `Failed`"
                        };
                        return err(
                            "type-match-variant",
                            format!("unknown outcome variant `{other}`; expected one of {choices}"),
                            span,
                        );
                    }
                };
                if !covered.insert(variant.clone()) {
                    return err(
                        "type-match-duplicate",
                        format!("variant `{variant}` is matched twice"),
                        span,
                    );
                }
                if bindings.len() != expected_tys.len() {
                    return err(
                        "type-match-arity",
                        format!(
                            "outcome variant `{variant}` carries {} payload value(s), but this arm binds {}",
                            expected_tys.len(),
                            bindings.len()
                        ),
                        span,
                    );
                }
                Ok(bindings
                    .iter()
                    .zip(expected_tys)
                    .filter(|(b, _)| b.as_str() != "_")
                    .map(|(b, t)| (b.clone(), t))
                    .collect())
            }
        },
        MatchKind::TaggedEnum(enum_name) => {
            let variants = &shapes.tagged_enums[enum_name];
            match pattern {
                MatchPattern::Wildcard => {
                    *has_wildcard = true;
                    Ok(Vec::new())
                }
                MatchPattern::StrLits(_) => err(
                    "type-match-variant",
                    format!("`match` on `{enum_name}` expects variant patterns, not string literals"),
                    span,
                ),
                MatchPattern::Variant {
                    qualifier,
                    variant,
                    bindings,
                } => {
                    if let Some(q) = qualifier {
                        if q != enum_name {
                            return err(
                                "type-match-variant",
                                format!(
                                    "arm names `{q}.{variant}`, but the match subject is `{enum_name}`"
                                ),
                                span,
                            );
                        }
                    }
                    let Some((_, fields)) = variants.iter().find(|(v, _)| v == variant) else {
                        let choices = variants
                            .iter()
                            .map(|(v, _)| format!("`{v}`"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        return err(
                            "type-match-variant",
                            format!("`{enum_name}` has no variant `{variant}`; declared variants: {choices}"),
                            span,
                        );
                    };
                    if !covered.insert(variant.clone()) {
                        return err(
                            "type-match-duplicate",
                            format!("variant `{variant}` is matched twice"),
                            span,
                        );
                    }
                    if bindings.len() != fields.len() {
                        return err(
                            "type-match-arity",
                            format!(
                                "variant `{enum_name}.{variant}` carries {} payload value(s), but this arm binds {}",
                                fields.len(),
                                bindings.len()
                            ),
                            span,
                        );
                    }
                    Ok(bindings
                        .iter()
                        .zip(fields)
                        .filter(|(b, _)| b.as_str() != "_")
                        .map(|(b, (_, t))| (b.clone(), t.clone()))
                        .collect())
                }
            }
        }
        MatchKind::String => match pattern {
            MatchPattern::Wildcard => {
                *has_wildcard = true;
                Ok(Vec::new())
            }
            MatchPattern::StrLits(lits) => {
                for lit in lits {
                    if !covered.insert(lit.clone()) {
                        return err(
                            "type-match-duplicate",
                            format!("value `\"{lit}\"` is matched twice"),
                            span,
                        );
                    }
                }
                Ok(Vec::new())
            }
            MatchPattern::Variant { variant, .. } => err(
                "type-match-variant",
                format!(
                    "`match` on `string` expects string literal patterns or `_`, found `{variant}`"
                ),
                span,
            ),
        },
        MatchKind::StringEnum(values) => match pattern {
            MatchPattern::Wildcard => {
                *has_wildcard = true;
                Ok(Vec::new())
            }
            MatchPattern::StrLits(lits) => {
                for lit in lits {
                    if !values.contains(lit) {
                        let choices = values
                            .iter()
                            .map(|v| format!("`\"{v}\"`"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        return err(
                            "type-match-variant",
                            format!("`\"{lit}\"` is not a member of this enum; allowed values: {choices}"),
                            span,
                        );
                    }
                    if !covered.insert(lit.clone()) {
                        return err(
                            "type-match-duplicate",
                            format!("value `\"{lit}\"` is matched twice"),
                            span,
                        );
                    }
                }
                Ok(Vec::new())
            }
            MatchPattern::Variant { variant, .. } => err(
                "type-match-variant",
                format!(
                    "`match` on string enum expects string literal patterns or `_`, found `{variant}`"
                ),
                span,
            ),
        },
    }
}

/// Verify all variants/values of `kind` are covered unless `_` is present.
pub(crate) fn check_exhaustive(
    kind: &MatchKind,
    covered: &BTreeSet<String>,
    has_wildcard: bool,
    span: Span,
    shapes: &Shapes,
) -> Result<(), TypeError> {
    if has_wildcard {
        return Ok(());
    }
    match kind {
        MatchKind::Unknown => Ok(()),
        MatchKind::Outcome {
            name,
            is_mutation,
            has_gate,
            ..
        } => {
            let required: &[&str] = if *is_mutation || *has_gate {
                &["Ok", "Pending", "Failed", "Idle"]
            } else {
                &["Ok", "Pending", "Failed"]
            };
            let missing: Vec<String> = required
                .iter()
                .filter(|v| !covered.contains(**v))
                .map(|v| format!("`{v}`"))
                .collect();
            if !missing.is_empty() {
                return err(
                    "type-match-nonexhaustive",
                    format!(
                        "`match` on `{name}` is missing outcome arm(s): {}",
                        missing.join(", ")
                    ),
                    span,
                );
            }
            Ok(())
        }
        MatchKind::TaggedEnum(enum_name) => {
            let variants = &shapes.tagged_enums[enum_name];
            let missing: Vec<String> = variants
                .iter()
                .filter(|(v, _)| !covered.contains(v.as_str()))
                .map(|(v, _)| format!("`{v}`"))
                .collect();
            if !missing.is_empty() {
                return err(
                    "type-match-nonexhaustive",
                    format!(
                        "`match` on `{enum_name}` is missing variant(s): {}",
                        missing.join(", ")
                    ),
                    span,
                );
            }
            Ok(())
        }
        MatchKind::String => err(
            "type-match-nonexhaustive",
            "`match` on `string` requires a wildcard arm: `_`",
            span,
        ),
        MatchKind::StringEnum(values) => {
            let missing: Vec<String> = values
                .iter()
                .filter(|v| !covered.contains(v.as_str()))
                .map(|v| format!("`\"{v}\"`"))
                .collect();
            if !missing.is_empty() {
                return err(
                    "type-match-nonexhaustive",
                    format!(
                        "`match` on enum is missing value(s): {}",
                        missing.join(", ")
                    ),
                    span,
                );
            }
            Ok(())
        }
    }
}

/// Best-effort binding types for one arm pattern (used in owner-scope collection and secondary walkers).
pub(crate) fn arm_bindings_lenient(
    kind: &MatchKind,
    pattern: &MatchPattern,
    shapes: &Shapes,
) -> Vec<(String, Ty)> {
    let MatchPattern::Variant {
        variant, bindings, ..
    } = pattern
    else {
        return Vec::new();
    };
    match kind {
        MatchKind::Outcome { ok_ty, .. } => {
            let failure_ty = Ty::Record("Failure".into());
            let expected: &[Ty] = match variant.as_str() {
                "Ok" => std::slice::from_ref(ok_ty),
                "Failed" => std::slice::from_ref(&failure_ty),
                _ => &[],
            };
            bindings
                .iter()
                .zip(expected)
                .filter(|(b, _)| b.as_str() != "_")
                .map(|(b, t)| (b.clone(), t.clone()))
                .collect()
        }
        MatchKind::TaggedEnum(enum_name) => {
            let Some(variants) = shapes.tagged_enums.get(enum_name) else {
                return Vec::new();
            };
            let Some((_, fields)) = variants.iter().find(|(v, _)| v == variant) else {
                return Vec::new();
            };
            bindings
                .iter()
                .zip(fields)
                .filter(|(b, _)| b.as_str() != "_")
                .map(|(b, (_, t))| (b.clone(), t.clone()))
                .collect()
        }
        MatchKind::StringEnum(_) | MatchKind::String | MatchKind::Unknown => bindings
            .iter()
            .filter(|b| b.as_str() != "_")
            .map(|b| (b.clone(), Ty::Unknown))
            .collect(),
    }
}

/// Type-check an expression `Expr::EnumMatch` across `Outcome`, tagged `enum`, and string `enum`.
pub(crate) fn infer_expr_match(
    e: &Expr,
    subject: &Expr,
    outcome: Option<&OutcomeSubject>,
    arms: &[EnumMatchArm],
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
) -> Result<Ty, TypeError> {
    let kind = classify(subject, outcome, scope, shapes)?;
    let mut covered = BTreeSet::new();
    let mut has_wildcard = false;
    let mut result = Ty::Unknown;
    for arm in arms {
        let bindings = check_arm_pattern(
            &kind,
            &arm.pattern,
            arm.span,
            shapes,
            &mut covered,
            &mut has_wildcard,
        )?;
        let mut inner = scope.clone();
        if !bindings.is_empty() {
            inner.push(
                bindings
                    .into_iter()
                    .map(|(b, t)| (b, Ref::Local(0), t))
                    .collect(),
            );
        }
        let arm_ty = infer(&arm.body, &inner, shapes)?;
        result = result
            .unify(&arm_ty)
            .ok_or_else(|| disagree(e, &result, &arm_ty))?;
    }
    check_exhaustive(&kind, &covered, has_wildcard, span, shapes)?;
    Ok(result)
}

/// Type-check a view `Node::MatchArms`.
#[inline(never)]
pub(crate) fn check_view_match(
    subject: &Expr,
    outcome: Option<&OutcomeSubject>,
    arms: &[ViewMatchArm],
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
    sink: &mut Sink,
) {
    let kind = match classify(subject, outcome, scope, shapes) {
        Ok(k) => k,
        Err(e) => {
            sink.push(e);
            return;
        }
    };
    let mut covered = BTreeSet::new();
    let mut has_wildcard = false;
    for arm in arms {
        let bindings = match check_arm_pattern(
            &kind,
            &arm.pattern,
            arm.span,
            shapes,
            &mut covered,
            &mut has_wildcard,
        ) {
            Ok(b) => b,
            Err(e) => {
                sink.push(e);
                continue;
            }
        };
        let mut inner = scope.clone();
        if !bindings.is_empty() {
            inner.push(
                bindings
                    .into_iter()
                    .enumerate()
                    .map(|(i, (b, t))| (b, Ref::Local(i as u32), t))
                    .collect(),
            );
        }
        checks::check_view(&arm.body, &inner, shapes, sink);
    }
    sink.keep_unit(check_exhaustive(
        &kind,
        &covered,
        has_wildcard,
        span,
        shapes,
    ));
}

/// Type-check view-level `Node::Let`, enforcing `type-let-shadow` (`LLP 1223.001` D5).
#[inline(never)]
pub(crate) fn check_view_let(
    name: &str,
    value: &Expr,
    body: &[Node],
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
    sink: &mut Sink,
) {
    // Compiler-freshened names from inlined child components (`@` or `#viewN` with N > 0) skip
    // root-scope shadowing checks (each child component was checked standalone in `check_children`).
    // Root's own view `let` carries `#view0` after expansion: check both the renamed local and
    // the authored base name against root members (`state`/`derive`/`prop`/`action`).
    let shadow_check = if !name.contains(['@', '#']) {
        Some((name, scope.lookup(name)))
    } else if let Some(base) = name.strip_suffix("#view0") {
        Some((base, scope.lookup(name).or_else(|| scope.lookup(base))))
    } else {
        None
    };
    if let Some((display_name, Some((r, _)))) = shadow_check {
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
        sink.push(TypeError {
            id: "type-let-shadow",
            message: format!(
                "`{display_name}` is already {what} here: a `let` never shadows a name in scope; give the local its own name"
            ),
            span,
        });
    }
    let ty = sink.keep(infer(value, scope, shapes));
    let mut inner = scope.clone();
    inner.push(vec![(name.to_owned(), Ref::Local(0), ty)]);
    checks::check_view(body, &inner, shapes, sink);
}

/// Type-check `Node::WithStyle` attributes and body.
#[inline(never)]
pub(crate) fn check_view_with_style(
    attrs: &[Attr],
    body: &[Node],
    scope: &Scope,
    shapes: &Shapes,
    sink: &mut Sink,
) {
    for a in attrs {
        sink.keep_unit(checks::check_attr(a, scope, shapes));
    }
    checks::check_view(body, scope, shapes, sink);
}

/// Type-check `Node::Section` attributes, optional `when`, and body.
#[inline(never)]
pub(crate) fn check_view_section(
    attrs: &[Attr],
    when: Option<&Expr>,
    body: &[Node],
    scope: &Scope,
    shapes: &Shapes,
    sink: &mut Sink,
) {
    for a in attrs {
        sink.keep_unit(checks::check_attr(a, scope, shapes));
    }
    if let Some(cond) = when {
        match infer(cond, scope, shapes) {
            Ok(Ty::Bool | Ty::Unknown) => {}
            Ok(_) => sink.push(TypeError {
                id: "type-condition",
                message: "`when` needs a bool".into(),
                span: cond.span(),
            }),
            Err(e) => sink.push(e),
        }
    }
    checks::check_view(body, scope, shapes, sink);
}

/// Collect `Owner::Arm` scopes for every arm of `Node::MatchArms` (`LLP 1223.001` D6).
#[inline(never)]
pub(crate) fn collect_owner_match_arms(
    tag: u32,
    subject: &Expr,
    outcome: Option<&OutcomeSubject>,
    arms: &[ViewMatchArm],
    scope: &Scope,
    shapes: &Shapes,
    scopes: &mut BTreeMap<(u32, u8), Scope>,
    recurse: &mut dyn FnMut(&[Node], &Scope, &Shapes, &mut BTreeMap<(u32, u8), Scope>) -> bool,
) -> bool {
    let Ok(kind) = classify(subject, outcome, scope, shapes) else {
        return false;
    };
    let mut complete = !matches!(kind, MatchKind::Unknown);
    for (i, arm) in arms.iter().enumerate() {
        let mut inner = scope.clone();
        let bindings = arm_bindings_lenient(&kind, &arm.pattern, shapes);
        inner.push_region(None);
        if !bindings.is_empty() {
            inner.push(
                bindings
                    .into_iter()
                    .enumerate()
                    .map(|(bi, (b, t))| (b, Ref::Local(bi as u32), t))
                    .collect(),
            );
        }
        scopes.insert((tag, i as u8), inner.clone());
        complete &= recurse(&arm.body, &inner, shapes, scopes);
    }
    complete
}

/// Collect `Owner::Arm` scope for a `Node::Each` (kept out-of-line for small debug stack frames).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_owner_each(
    tag: u32,
    var: &str,
    index: Option<&str>,
    list: &Expr,
    body: &[Node],
    scope: &Scope,
    shapes: &Shapes,
    scopes: &mut BTreeMap<(u32, u8), Scope>,
    recurse: &mut dyn FnMut(&[Node], &Scope, &Shapes, &mut BTreeMap<(u32, u8), Scope>) -> bool,
) -> bool {
    let Ok(Ty::List(item) | Ty::BoundedList(item, _)) = infer(list, scope, shapes) else {
        return false;
    };
    let mut inner = scope.clone();
    inner.push_each(var, index, *item);
    scopes.insert((tag, 0), inner.clone());
    recurse(body, &inner, shapes, scopes)
}

/// Prepare `Owner::Arm` scopes for an Option `Node::Match` (returns before recursing so the
/// recursive frame stays small).
#[inline(never)]
pub(crate) fn prepare_owner_match(
    tag: u32,
    subject: &Expr,
    var: &str,
    scope: &Scope,
    shapes: &Shapes,
    scopes: &mut BTreeMap<(u32, u8), Scope>,
) -> Option<(Scope, Scope)> {
    let Ok(Ty::Option(item)) = infer(subject, scope, shapes) else {
        return None;
    };
    let mut inner = scope.clone();
    inner.push_region(Some((var.to_owned(), Ref::Bound(0), *item)));
    scopes.insert((tag, 0), inner.clone());
    let mut none_scope = scope.clone();
    none_scope.push_region(None);
    scopes.insert((tag, 1), none_scope.clone());
    Some((inner, none_scope))
}

/// Type-check `Node::Each` (kept out-of-line for small debug stack frames).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn check_view_each(
    var: &str,
    index: Option<&str>,
    list: &Expr,
    key: &Expr,
    body: &[Node],
    scope: &Scope,
    shapes: &Shapes,
    sink: &mut Sink,
) {
    let item = match infer(list, scope, shapes) {
        Ok(Ty::List(item) | Ty::BoundedList(item, _)) if !item.is_complete() => {
            sink.push(TypeError {
                id: "type-cannot-infer",
                message: format!(
                    "cannot infer what `{}` holds: `for` needs a typed list, and `[]` shows nothing",
                    var
                ),
                span: list.span(),
            });
            return;
        }
        Ok(Ty::List(item) | Ty::BoundedList(item, _)) => *item,
        Ok(lt) => {
            sink.push(TypeError {
                id: "type-each-list",
                message: format!("`for` needs a list, given `{lt}`"),
                span: list.span(),
            });
            return;
        }
        Err(e) => {
            sink.push(e);
            return;
        }
    };
    let mut inner = scope.clone();
    inner.push_each(var, index, item);
    match infer(key, &inner, shapes) {
        Ok(Ty::String | Ty::Enum(_) | Ty::Id(..) | Ty::Number | Ty::Bool) => {}
        Ok(kt) => sink.push(TypeError {
            id: "type-each-key",
            message: format!("a key must be a string, number, or bool, not `{kt}`"),
            span: key.span(),
        }),
        Err(e) => sink.push(e),
    }
    checks::check_view(body, &inner, shapes, sink);
}

/// Prepare scopes for Option `Node::Match` (returns before recursing so the recursive frame stays small).
#[inline(never)]
pub(crate) fn prepare_view_option_match(
    subject: &Expr,
    var: &str,
    scope: &Scope,
    shapes: &Shapes,
    sink: &mut Sink,
) -> (Option<Scope>, Scope) {
    let item = match infer(subject, scope, shapes) {
        Ok(Ty::Option(item)) => Some(*item),
        Ok(st) => {
            sink.push(TypeError {
                id: "type-match-subject",
                message: format!("`match` needs an option, given `{st}`"),
                span: subject.span(),
            });
            None
        }
        Err(e) => {
            sink.push(e);
            None
        }
    };
    let some_scope = item.map(|item| {
        let mut inner = scope.clone();
        inner.push_region(Some((var.to_owned(), Ref::Bound(0), item)));
        inner
    });
    let mut none_scope = scope.clone();
    none_scope.push_region(None);
    (some_scope, none_scope)
}

#[cfg(test)]
mod tests {
    use crate::{checks::can_unify, Ty};

    #[test]
    fn compatibility_preserves_unknowns_nested_types_and_action_wildcards() {
        let atoms = vec![
            Ty::Number,
            Ty::String,
            Ty::Bool,
            Ty::Unit,
            Ty::Unknown,
            Ty::Record("A".into()),
            Ty::Record("B".into()),
            Ty::Action(None),
            Ty::Action(Some(vec![])),
        ];
        let mut types = atoms.clone();
        for t in &atoms {
            types.push(Ty::Option(Box::new(t.clone())));
            types.push(Ty::List(Box::new(t.clone())));
            types.push(Ty::Action(Some(vec![t.clone()])));
            types.push(Ty::Option(Box::new(Ty::List(Box::new(t.clone())))));
            for u in &atoms {
                types.push(Ty::Action(Some(vec![t.clone(), u.clone()])));
            }
        }
        for a in &types {
            for b in &types {
                assert_eq!(can_unify(a, b), a.unify(b).is_some(), "{a:?} / {b:?}");
            }
        }
    }
}

//! Post-inlining control-flow-aware `a11y-merge=true` pass (`LLP 1223.001` D4).
//!
//! Runs on the expanded root view BEFORE `components::prepare` and `warnings::names::refusals`:
//! - Refuses explicit `aria-label=` alongside `a11y-merge=true` (`lower-a11y-merge-conflict`).
//! - Refuses non-bool literal `a11y-merge` (`lower-attr-value`).
//! - Walks expanded descendants (`text`, `p`, `strong`, `em`, `time`, child `aria-label`/`alt`,
//!   skipping `aria-hidden="true"` and `display="none"`), synthesizing `Expr::Ternary` for
//!   `Node::When`, `Expr::Match` for `Node::Match`, and `Expr::EnumMatch` for `Node::MatchArms`
//!   with empty-segment separator elision (never leaving a dangling `", "`).
//! - Marks merged passive text leaves `aria-hidden="true"` without turning native buttons bare.
//! - Refuses `Node::Each` (`lower-a11y-merge-dynamic-list`) and textless subtrees (`lower-a11y-merge-empty`).

use crate::{err, LowerError};
use contract_syntax::ast::vnext::EnumMatchArm;
use contract_syntax::{Attr, BinOp, Component, Expr, Node, Span, TemplatePart};
use std::collections::BTreeMap;

const INTERACTIVE_TAGS: &[&str] = &[
    "button", "link", "input", "textarea", "select", "details", "summary",
];

/// Fast check: does `nodes` contain any `a11y-merge` attribute at any depth?
pub(crate) fn needs_pass(nodes: &[Node]) -> bool {
    Node::walk(nodes).any(|n| match n {
        Node::Element { attrs, .. } => attrs.iter().any(|a| a.name == "a11y-merge"),
        _ => false,
    })
}

/// Transform all `a11y-merge` attributes in `nodes` in place (post-inlining).
pub(crate) fn lower_a11y_merge(nodes: &mut [Node]) -> Result<(), Vec<LowerError>> {
    lower_a11y_merge_with_templates(nodes, None)
}

/// Transform all `a11y-merge` attributes in `nodes` in place, resolving retained
/// `Node::Use` sites via precomputed derive-hygienic templates (`LLP 1243.002` D4).
pub(crate) fn lower_a11y_merge_with_templates(
    nodes: &mut [Node],
    templates: Option<&BTreeMap<String, Option<Expr>>>,
) -> Result<(), Vec<LowerError>> {
    let mut errors = Vec::new();
    walk_nodes(nodes, templates, &mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Compute the derive-substituted accessible-text expression template for a pure-display
/// component (`LLP 1243.002` D4): returns `Ok(Some(expr))` for text-bearing bodies,
/// `Ok(None)` for silent bodies (e.g. decorative `<svg>`), or `Err` when extraction
/// cannot be summarized cleanly (caller keeps `a11y-merge` uses of this component inline).
pub(crate) fn component_template(c: &Component) -> Result<Option<Expr>, LowerError> {
    let resolved = contract_syntax::inline::resolved_derives(c).map_err(|e| LowerError {
        id: e.id,
        message: e.message,
        span: e.span,
    })?;
    let derive_map: BTreeMap<String, Expr> = resolved
        .into_iter()
        .map(|(binding, expr)| (binding.name.clone(), expr))
        .collect();
    let mut view = c.view.clone();
    let extracted = extract_nodes(&mut view, c.span, None)?;
    Ok(extracted.map(|expr| contract_syntax::inline::subst_values(&expr, &derive_map)))
}

/// Mark passive text/accessible leaves inside a compiled-once component view as
/// `aria-hidden="true"` when lowering its `a11y_merged` variant (`LLP 1243.002` D4).
pub(crate) fn mark_merged_view(nodes: &mut [Node], span: Span) -> Result<(), LowerError> {
    let _ = extract_nodes(nodes, span, None)?;
    Ok(())
}

fn walk_nodes(
    nodes: &mut [Node],
    templates: Option<&BTreeMap<String, Option<Expr>>>,
    errors: &mut Vec<LowerError>,
) {
    for node in nodes {
        match node {
            Node::Element {
                attrs,
                children,
                span,
                ..
            } => {
                // First process nested elements bottom-up so inner merges resolve cleanly.
                walk_nodes(children, templates, errors);

                let Some(pos) = attrs.iter().position(|a| a.name == "a11y-merge") else {
                    continue;
                };
                let merge_attr = attrs.remove(pos);
                let enabled = match &merge_attr.value {
                    Expr::Bool(b, _) => *b,
                    _ => {
                        errors.push(LowerError {
                            id: "lower-attr-value",
                            message: "`a11y-merge` expects a boolean literal (`true` or `false`)"
                                .into(),
                            span: merge_attr.span,
                        });
                        continue;
                    }
                };
                if !enabled {
                    continue;
                }
                if let Some(existing) = attrs.iter().find(|a| a.name == "aria-label") {
                    errors.push(LowerError {
                        id: "lower-a11y-merge-conflict",
                        message: "`a11y-merge=true` conflicts with an explicit `aria-label=` on the same element; remove one".into(),
                        span: existing.span,
                    });
                    continue;
                }
                match extract_nodes(children, *span, templates) {
                    Ok(Some(label_expr)) => {
                        attrs.push(Attr {
                            name: "aria-label".into(),
                            value: label_expr,
                            span: merge_attr.span,
                            written: false,
                        });
                    }
                    Ok(None) => {
                        errors.push(LowerError {
                            id: "lower-a11y-merge-empty",
                            message: "`a11y-merge=true` found no visible text or child `aria-label`/`alt` to merge".into(),
                            span: merge_attr.span,
                        });
                    }
                    Err(e) => errors.push(e),
                }
            }
            other => {
                for (list, _) in other.scoped_child_lists_mut() {
                    walk_nodes(list, templates, errors);
                }
            }
        }
    }
}

/// Extract a merged label expression from `nodes` (returning `Ok(None)` when subtree yields no text),
/// marking merged passive leaves `aria-hidden="true"`.
fn extract_nodes(
    nodes: &mut [Node],
    span: Span,
    templates: Option<&BTreeMap<String, Option<Expr>>>,
) -> Result<Option<Expr>, LowerError> {
    let mut parts: Vec<Expr> = Vec::new();
    for node in nodes {
        if let Some(part) = extract_node(node, span, templates)? {
            parts.push(part);
        }
    }
    Ok(join_parts(parts, span))
}

fn extract_node(
    node: &mut Node,
    span: Span,
    templates: Option<&BTreeMap<String, Option<Expr>>>,
) -> Result<Option<Expr>, LowerError> {
    match node {
        Node::Element {
            tag,
            positional,
            attrs,
            children,
            span: el_span,
            ..
        } => {
            if is_hidden_from_a11y(attrs) {
                return Ok(None);
            }
            let interactive = INTERACTIVE_TAGS.contains(&tag.as_str())
                || attrs.iter().any(|a| {
                    a.name == "role"
                        && matches!(
                            &a.value,
                            Expr::Str(r, _) if matches!(r.as_str(), "button" | "link" | "tab" | "menuitem" | "checkbox" | "switch" | "radio")
                        )
                });
            // Explicit child `aria-label` or `alt` takes precedence as this subtree's label.
            if let Some(lbl) = attrs
                .iter()
                .find(|a| a.name == "aria-label" || a.name == "alt")
                .map(|a| a.value.clone())
            {
                if !interactive {
                    mark_aria_hidden(attrs, *el_span);
                }
                return Ok(Some(lbl));
            }
            if matches!(tag.as_str(), "text" | "p" | "strong" | "em" | "time") {
                let mut segs: Vec<Expr> = Vec::new();
                for p in positional.iter() {
                    segs.push(as_string_expr(p, *el_span));
                }
                if let Some(child_expr) = extract_nodes(children, *el_span, templates)? {
                    segs.push(child_expr);
                }
                if segs.is_empty() {
                    return Ok(None);
                }
                if !interactive {
                    mark_aria_hidden(attrs, *el_span);
                }
                return Ok(join_parts(segs, *el_span));
            }
            if interactive {
                // Interactive descendants stay accessible; read their text without hiding them.
                return extract_nodes_readonly(children, *el_span, templates);
            }
            extract_nodes(children, *el_span, templates)
        }
        Node::When {
            cond,
            then,
            otherwise,
            span: wspan,
            ..
        } => {
            let t = extract_nodes(then, *wspan, templates)?;
            let f = extract_nodes(otherwise, *wspan, templates)?;
            match (t, f) {
                (None, None) => Ok(None),
                (Some(t), Some(f)) => Ok(Some(Expr::Ternary(
                    Box::new(cond.clone()),
                    Box::new(t),
                    Box::new(f),
                    *wspan,
                ))),
                (Some(t), None) => Ok(Some(Expr::Ternary(
                    Box::new(cond.clone()),
                    Box::new(t),
                    Box::new(Expr::Str(String::new(), *wspan)),
                    *wspan,
                ))),
                (None, Some(f)) => Ok(Some(Expr::Ternary(
                    Box::new(cond.clone()),
                    Box::new(Expr::Str(String::new(), *wspan)),
                    Box::new(f),
                    *wspan,
                ))),
            }
        }
        Node::Match {
            subject,
            some,
            none,
            span: mspan,
            ..
        } => {
            let s = extract_nodes(&mut some.1, *mspan, templates)?;
            let n = extract_nodes(none, *mspan, templates)?;
            match (s, n) {
                (None, None) => Ok(None),
                (s, n) => Ok(Some(Expr::Match {
                    subject: Box::new(subject.clone()),
                    var: some.0.clone(),
                    some: Box::new(s.unwrap_or_else(|| Expr::Str(String::new(), *mspan))),
                    none: Box::new(n.unwrap_or_else(|| Expr::Str(String::new(), *mspan))),
                    span: *mspan,
                })),
            }
        }
        Node::MatchArms {
            subject,
            outcome,
            arms,
            span: mspan,
            ..
        } => {
            let mut any = false;
            let mut expr_arms = Vec::with_capacity(arms.len());
            for arm in arms.iter_mut() {
                let extracted = extract_nodes(&mut arm.body, arm.span, templates)?;
                if extracted.is_some() {
                    any = true;
                }
                expr_arms.push(EnumMatchArm {
                    pattern: arm.pattern.clone(),
                    body: extracted.unwrap_or_else(|| Expr::Str(String::new(), arm.span)),
                    span: arm.span,
                });
            }
            if !any {
                return Ok(None);
            }
            Ok(Some(Expr::EnumMatch {
                subject: Box::new(subject.clone()),
                outcome: outcome.clone(),
                arms: expr_arms,
                span: *mspan,
            }))
        }
        Node::Let {
            name,
            value,
            body,
            span: lspan,
        } => {
            let Some(inner) = extract_nodes(body, *lspan, templates)? else {
                return Ok(None);
            };
            Ok(Some(Expr::Let {
                name: name.clone(),
                value: Box::new(value.clone()),
                body: Box::new(inner),
                span: *lspan,
            }))
        }
        Node::WithStyle { body, span: wspan, .. } => extract_nodes(body, *wspan, templates),
        Node::Each { span: espan, .. } => err(
            "lower-a11y-merge-dynamic-list",
            "`a11y-merge=true` cannot merge across a `for` loop: provide an explicit `aria-label=` instead",
            *espan,
        ),
        Node::Use {
            name,
            args,
            children,
            span: uspan,
        } => {
            if let Some(Some(tmpl)) = templates.and_then(|map| map.get(name.as_str())) {
                let arg_map: BTreeMap<String, Expr> = args
                    .iter()
                    .map(|a| (a.name.clone(), a.value.clone()))
                    .collect();
                let substituted = contract_syntax::inline::subst_values(tmpl, &arg_map);
                if let Some(child_expr) = extract_nodes(children, *uspan, templates)? {
                    return Ok(join_parts(vec![substituted, child_expr], *uspan));
                }
                return Ok(Some(substituted));
            }
            extract_nodes(children, *uspan, templates)
        }
        Node::Section { body, span: sspan, .. } => extract_nodes(body, *sspan, templates),
        Node::Children { .. } | Node::Empty(_) | Node::Hole(_) | Node::Slot { .. } => {
            let _ = span;
            Ok(None)
        }
    }
}

/// Extract text inside an interactive descendant without hiding it from assistive tech.
fn extract_nodes_readonly(
    nodes: &mut [Node],
    span: Span,
    templates: Option<&BTreeMap<String, Option<Expr>>>,
) -> Result<Option<Expr>, LowerError> {
    let mut cloned = nodes.to_vec();
    extract_nodes(&mut cloned, span, templates)
}

fn is_hidden_from_a11y(attrs: &[Attr]) -> bool {
    attrs.iter().any(|a| {
        (a.name == "aria-hidden"
            && (matches!(&a.value, Expr::Str(s, _) if s == "true")
                || matches!(&a.value, Expr::Bool(true, _))))
            || (a.name == "display" && matches!(&a.value, Expr::Str(s, _) if s == "none"))
    })
}

fn mark_aria_hidden(attrs: &mut Vec<Attr>, span: Span) {
    if !attrs.iter().any(|a| a.name == "aria-hidden") {
        attrs.push(Attr {
            name: "aria-hidden".into(),
            value: Expr::Str("true".into(), span),
            span,
            written: false,
        });
    }
}

fn as_string_expr(e: &Expr, span: Span) -> Expr {
    match e {
        Expr::Str(..) | Expr::Template(..) => e.clone(),
        _ => Expr::Template(vec![TemplatePart::Expr(e.clone())], span),
    }
}

/// Join non-empty segments with `", "`, eliding separators around dynamically empty branches (`P1`).
fn join_parts(parts: Vec<Expr>, span: Span) -> Option<Expr> {
    let mut iter = parts
        .into_iter()
        .filter(|e| !matches!(e, Expr::Str(s, _) if s.is_empty()));
    let mut acc = iter.next()?;
    for next in iter {
        acc = join_two(acc, next, span);
    }
    Some(acc)
}

fn join_two(left: Expr, right: Expr, span: Span) -> Expr {
    match (&left, &right) {
        (Expr::Str(a, _), Expr::Str(b, _)) => Expr::Str(format!("{a}, {b}"), span),
        (Expr::Str(a, _), _) if !a.is_empty() => {
            // Left is statically non-empty; guard only right against `""`.
            let r_name = "__a11y_r".to_string();
            let r_ref = Expr::Ident(r_name.clone(), span);
            let is_empty = Expr::Binary(
                BinOp::Eq,
                Box::new(r_ref.clone()),
                Box::new(Expr::Str(String::new(), span)),
                span,
            );
            let joined = Expr::Template(
                vec![
                    TemplatePart::Text(format!("{a}, ")),
                    TemplatePart::Expr(r_ref),
                ],
                span,
            );
            Expr::Let {
                name: r_name,
                value: Box::new(right),
                body: Box::new(Expr::Ternary(
                    Box::new(is_empty),
                    Box::new(left),
                    Box::new(joined),
                    span,
                )),
                span,
            }
        }
        (_, Expr::Str(b, _)) if !b.is_empty() => {
            // Right is statically non-empty; guard only left against `""`.
            let l_name = "__a11y_l".to_string();
            let l_ref = Expr::Ident(l_name.clone(), span);
            let is_empty = Expr::Binary(
                BinOp::Eq,
                Box::new(l_ref.clone()),
                Box::new(Expr::Str(String::new(), span)),
                span,
            );
            let joined = Expr::Template(
                vec![
                    TemplatePart::Expr(l_ref),
                    TemplatePart::Text(format!(", {b}")),
                ],
                span,
            );
            Expr::Let {
                name: l_name,
                value: Box::new(left),
                body: Box::new(Expr::Ternary(
                    Box::new(is_empty),
                    Box::new(right),
                    Box::new(joined),
                    span,
                )),
                span,
            }
        }
        _ => {
            // Both may be dynamically empty: bind each once via `Expr::Let`.
            let l_name = "__a11y_l".to_string();
            let r_name = "__a11y_r".to_string();
            let l_ref = Expr::Ident(l_name.clone(), span);
            let r_ref = Expr::Ident(r_name.clone(), span);
            let l_empty = Expr::Binary(
                BinOp::Eq,
                Box::new(l_ref.clone()),
                Box::new(Expr::Str(String::new(), span)),
                span,
            );
            let r_empty = Expr::Binary(
                BinOp::Eq,
                Box::new(r_ref.clone()),
                Box::new(Expr::Str(String::new(), span)),
                span,
            );
            let joined = Expr::Template(
                vec![
                    TemplatePart::Expr(l_ref.clone()),
                    TemplatePart::Text(", ".into()),
                    TemplatePart::Expr(r_ref.clone()),
                ],
                span,
            );
            let inner = Expr::Ternary(
                Box::new(l_empty),
                Box::new(r_ref),
                Box::new(Expr::Ternary(
                    Box::new(r_empty),
                    Box::new(l_ref),
                    Box::new(joined),
                    span,
                )),
                span,
            );
            Expr::Let {
                name: l_name,
                value: Box::new(left),
                body: Box::new(Expr::Let {
                    name: r_name,
                    value: Box::new(right),
                    body: Box::new(inner),
                    span,
                }),
                span,
            }
        }
    }
}

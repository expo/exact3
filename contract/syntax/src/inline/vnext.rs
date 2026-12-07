//! Out-of-line helpers for vNext node inlining and binder alpha-renaming.
//! Kept `#[inline(never)]` so recursive `inline_nodes` and `rename_nodes` stay
//! within small debug-thread stack budgets (`stack_depth`).

use super::{
    inline_nodes, map_attr_value, rename_nodes, renamed_locals, subst_expr, Ctx, Instance, Subst,
};
use crate::ast::vnext::{MatchPattern, OutcomeSubject, ViewMatchArm};
use crate::{Attr, Expr, Node, Span, SyntaxError};
use std::collections::{BTreeMap, BTreeSet};

#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn inline_compiled_use(
    name: &str,
    args: &[Attr],
    span: Span,
    subst: &mut Subst<'_, Expr>,
    ctx: &mut Ctx<'_>,
    out: &mut Vec<Node>,
) {
    ctx.instances.push(Instance {
        component: name.to_owned(),
        parent: Some(ctx.instance),
        span: ctx.capture_callers.then_some(span),
    });
    let args = args
        .iter()
        .map(|a| Attr {
            name: a.name.clone(),
            value: subst_expr(&a.value, subst),
            span: a.span,
            written: a.written,
        })
        .collect();
    out.push(Node::Use {
        name: name.to_owned(),
        args,
        children: Vec::new(),
        span,
    });
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn inline_let(
    name: &str,
    value: &Expr,
    body: &[Node],
    span: Span,
    subst: &mut Subst<'_, Expr>,
    ctx: &mut Ctx<'_>,
    out: &mut Vec<Node>,
) -> Result<(), SyntaxError> {
    let value = subst_expr(value, subst);
    let body = inline_nodes(body, subst, ctx)?;
    out.push(Node::Let {
        name: name.to_owned(),
        value,
        body,
        span,
    });
    Ok(())
}

#[inline(never)]
pub(super) fn inline_with_style(
    attrs: &[Attr],
    body: &[Node],
    span: Span,
    subst: &mut Subst<'_, Expr>,
    ctx: &mut Ctx<'_>,
    out: &mut Vec<Node>,
) -> Result<(), SyntaxError> {
    let attrs = attrs
        .iter()
        .map(|a| Attr {
            name: a.name.clone(),
            value: map_attr_value(a, |e| subst_expr(e, subst)),
            span: a.span,
            written: a.written,
        })
        .collect();
    let body = inline_nodes(body, subst, ctx)?;
    out.push(Node::WithStyle { attrs, body, span });
    Ok(())
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn inline_section(
    name: &str,
    attrs: &[Attr],
    when: Option<&Expr>,
    body: &[Node],
    span: Span,
    subst: &mut Subst<'_, Expr>,
    ctx: &mut Ctx<'_>,
    out: &mut Vec<Node>,
) -> Result<(), SyntaxError> {
    let attrs = attrs
        .iter()
        .map(|a| Attr {
            name: a.name.clone(),
            value: subst_expr(&a.value, subst),
            span: a.span,
            written: a.written,
        })
        .collect();
    let when = when.map(|w| subst_expr(w, subst));
    let body = inline_nodes(body, subst, ctx)?;
    out.push(Node::Section {
        name: name.to_owned(),
        attrs,
        when,
        body,
        span,
    });
    Ok(())
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn inline_match_arms(
    subject: &Expr,
    outcome: Option<&OutcomeSubject>,
    arms: &[ViewMatchArm],
    span: Span,
    subst: &mut Subst<'_, Expr>,
    ctx: &mut Ctx<'_>,
    out: &mut Vec<Node>,
) -> Result<(), SyntaxError> {
    let tag = ctx.tag();
    let inlined_arms = arms
        .iter()
        .enumerate()
        .map(|(i, arm)| {
            let body = ctx.in_arm(tag, i as u8, None, |ctx| {
                inline_nodes(&arm.body, subst, ctx)
            })?;
            Ok(ViewMatchArm {
                pattern: arm.pattern.clone(),
                body,
                span: arm.span,
            })
        })
        .collect::<Result<Vec<_>, SyntaxError>>()?;
    out.push(Node::MatchArms {
        tag,
        subject: subst_expr(subject, subst),
        outcome: outcome.map(|o| super::subst::subst_outcome_subject(o, subst)),
        arms: inlined_arms,
        span,
    });
    Ok(())
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn rename_match_arms(
    tag: u32,
    subject: &Expr,
    outcome: Option<&OutcomeSubject>,
    arms: &[ViewMatchArm],
    span: Span,
    map: &BTreeMap<String, String>,
    n: u32,
    discarded_slots: &BTreeSet<String>,
) -> Node {
    let binder = |name: &str| format!("{name}#view{n}");
    Node::MatchArms {
        tag,
        subject: renamed_locals(subject, map),
        outcome: outcome.map(|o| {
            Box::new(OutcomeSubject {
                name: o.name.clone(),
                is_mutation: o.is_mutation,
                gate: o.gate.as_deref().map(|g| Box::new(renamed_locals(g, map))),
            })
        }),
        arms: arms
            .iter()
            .map(|arm| {
                let mut inner = map.clone();
                let pattern = match &arm.pattern {
                    MatchPattern::Variant {
                        qualifier,
                        variant,
                        bindings,
                    } => MatchPattern::Variant {
                        qualifier: qualifier.clone(),
                        variant: variant.clone(),
                        bindings: bindings
                            .iter()
                            .map(|b| {
                                if b == "_" {
                                    b.clone()
                                } else {
                                    let fresh = binder(b);
                                    inner.insert(b.clone(), fresh.clone());
                                    fresh
                                }
                            })
                            .collect(),
                    },
                    other => other.clone(),
                };
                ViewMatchArm {
                    pattern,
                    body: rename_nodes(&arm.body, &inner, n, discarded_slots),
                    span: arm.span,
                }
            })
            .collect(),
        span,
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn rename_let(
    name: &str,
    value: &Expr,
    body: &[Node],
    span: Span,
    map: &BTreeMap<String, String>,
    n: u32,
    discarded_slots: &BTreeSet<String>,
) -> Node {
    let mut inner = map.clone();
    let fresh = format!("{name}#view{n}");
    inner.insert(name.to_owned(), fresh.clone());
    Node::Let {
        name: fresh,
        value: renamed_locals(value, map),
        body: rename_nodes(body, &inner, n, discarded_slots),
        span,
    }
}

#[inline(never)]
pub(super) fn rename_with_style(
    attrs: &[Attr],
    body: &[Node],
    span: Span,
    map: &BTreeMap<String, String>,
    n: u32,
    discarded_slots: &BTreeSet<String>,
) -> Node {
    Node::WithStyle {
        attrs: attrs
            .iter()
            .map(|a| Attr {
                name: a.name.clone(),
                value: map_attr_value(a, |e| renamed_locals(e, map)),
                span: a.span,
                written: a.written,
            })
            .collect(),
        body: rename_nodes(body, map, n, discarded_slots),
        span,
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn rename_section(
    name: &str,
    attrs: &[Attr],
    when: Option<&Expr>,
    body: &[Node],
    span: Span,
    map: &BTreeMap<String, String>,
    n: u32,
    discarded_slots: &BTreeSet<String>,
) -> Node {
    Node::Section {
        name: name.to_owned(),
        attrs: attrs
            .iter()
            .map(|a| Attr {
                name: a.name.clone(),
                value: renamed_locals(&a.value, map),
                span: a.span,
                written: a.written,
            })
            .collect(),
        when: when.map(|w| renamed_locals(w, map)),
        body: rename_nodes(body, map, n, discarded_slots),
        span,
    }
}

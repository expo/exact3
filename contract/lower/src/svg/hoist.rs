//! Hoisting non-constant `if`/`elif`/`else` conditionals out of `<svg>` (`LLP 1254.001` D2).

use super::{constant_children, plain_svg};
use contract_syntax::{Expr, Node, Span};
use std::collections::BTreeSet;

/// Maximum number of `<svg>` arms produced by hoisting a non-constant conditional
/// out of `<svg>` (`LLP 1254.001` D2).
const MAX_HOISTED_SVG_ARMS: usize = 32;

/// Distribute an `<svg>` element over a direct non-constant `Node::When` child
/// (`LLP 1254.001` D2) when all arms contain only plain SVG geometry and no
/// arm-owned component state, up to [`MAX_HOISTED_SVG_ARMS`] arms.
pub(crate) fn hoist_conditional_svg(
    node: &Node,
    decide: &mut impl FnMut(&Expr) -> Result<Option<bool>, crate::keyframes::Limit>,
    arm_owners: &BTreeSet<u32>,
) -> Option<Node> {
    let Node::Element {
        tag,
        positional,
        attrs,
        children,
        span,
        instance,
    } = node
    else {
        return None;
    };
    if tag != "svg" {
        return None;
    }

    let folded = constant_children(children, decide, arm_owners);
    if folded.len() != 1 {
        return None;
    }
    let (
        Node::When {
            tag: when_tag,
            cond,
            then,
            otherwise,
            span: when_span,
        },
        None,
    ) = folded[0]
    else {
        return None;
    };
    if arm_owners.contains(when_tag)
        || !plain_svg(then, arm_owners)
        || !plain_svg(otherwise, arm_owners)
    {
        return None;
    }

    let mut arms = 0usize;
    let wrap_svg = |arm_children: Vec<Node>| -> Vec<Node> {
        if arm_children.is_empty() {
            return Vec::new();
        }
        vec![Node::Element {
            tag: tag.clone(),
            positional: positional.clone(),
            attrs: attrs.clone(),
            children: arm_children,
            span: *span,
            instance: *instance,
        }]
    };

    #[allow(clippy::too_many_arguments)]
    fn distribute(
        when_tag: u32,
        cond: &Expr,
        then: &[Node],
        otherwise: &[Node],
        when_span: Span,
        decide: &mut impl FnMut(&Expr) -> Result<Option<bool>, crate::keyframes::Limit>,
        arm_owners: &BTreeSet<u32>,
        wrap_svg: &impl Fn(Vec<Node>) -> Vec<Node>,
        arms: &mut usize,
    ) -> Option<Node> {
        *arms += 1;
        if *arms > MAX_HOISTED_SVG_ARMS {
            return None;
        }
        let then_folded = constant_children(then, decide, arm_owners);
        if then_folded.iter().any(|(_, lim)| lim.is_some()) {
            return None;
        }
        let then_nodes: Vec<Node> = if then_folded.len() == 1 {
            if let (
                Node::When {
                    tag: t2,
                    cond: c2,
                    then: th2,
                    otherwise: ow2,
                    span: sp2,
                },
                None,
            ) = then_folded[0]
            {
                vec![distribute(
                    *t2, c2, th2, ow2, *sp2, decide, arm_owners, wrap_svg, arms,
                )?]
            } else {
                wrap_svg(then_folded.into_iter().map(|(n, _)| n.clone()).collect())
            }
        } else {
            wrap_svg(then_folded.into_iter().map(|(n, _)| n.clone()).collect())
        };

        let otherwise_folded = constant_children(otherwise, decide, arm_owners);
        if otherwise_folded.iter().any(|(_, lim)| lim.is_some()) {
            return None;
        }
        let otherwise_nodes: Vec<Node> = if otherwise_folded.is_empty() {
            Vec::new()
        } else if otherwise_folded.len() == 1 {
            if let (
                Node::When {
                    tag: t2,
                    cond: c2,
                    then: th2,
                    otherwise: ow2,
                    span: sp2,
                },
                None,
            ) = otherwise_folded[0]
            {
                vec![distribute(
                    *t2, c2, th2, ow2, *sp2, decide, arm_owners, wrap_svg, arms,
                )?]
            } else {
                *arms += 1;
                if *arms > MAX_HOISTED_SVG_ARMS {
                    return None;
                }
                wrap_svg(
                    otherwise_folded
                        .into_iter()
                        .map(|(n, _)| n.clone())
                        .collect(),
                )
            }
        } else {
            *arms += 1;
            if *arms > MAX_HOISTED_SVG_ARMS {
                return None;
            }
            wrap_svg(
                otherwise_folded
                    .into_iter()
                    .map(|(n, _)| n.clone())
                    .collect(),
            )
        };

        Some(Node::When {
            tag: when_tag,
            cond: cond.clone(),
            then: then_nodes,
            otherwise: otherwise_nodes,
            span: when_span,
        })
    }

    distribute(
        *when_tag, cond, then, otherwise, *when_span, decide, arm_owners, &wrap_svg, &mut arms,
    )
}

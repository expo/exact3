//! Hoisting non-constant `if`/`elif`/`else` conditionals out of `<svg>` (`LLP 1254.001` D2).

use super::{constant_children, plain_svg};
use contract_syntax::{Expr, Node};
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
    let [(when @ Node::When { .. }, None)] = folded.as_slice() else {
        return None;
    };
    if !plain_svg(std::slice::from_ref(*when), arm_owners) {
        return None;
    }

    // Each split replaces one leaf with two, including an empty drawing.
    let mut remaining_splits = MAX_HOISTED_SVG_ARMS - 1;
    let wrap_svg = |children| Node::Element {
        tag: tag.clone(),
        positional: positional.clone(),
        attrs: attrs.clone(),
        children,
        span: *span,
        instance: *instance,
    };
    distribute(when, decide, arm_owners, &wrap_svg, &mut remaining_splits)
}

fn distribute(
    when: &Node,
    decide: &mut impl FnMut(&Expr) -> Result<Option<bool>, crate::keyframes::Limit>,
    arm_owners: &BTreeSet<u32>,
    wrap_svg: &impl Fn(Vec<Node>) -> Node,
    remaining_splits: &mut usize,
) -> Option<Node> {
    let Node::When {
        tag,
        cond,
        then,
        otherwise,
        span,
    } = when
    else {
        return None;
    };
    *remaining_splits = remaining_splits.checked_sub(1)?;
    let mut arm = |children: &[Node]| {
        let folded = constant_children(children, decide, arm_owners);
        if folded.iter().any(|(_, limit)| limit.is_some()) {
            return None;
        }
        let selected = match folded.as_slice() {
            [(nested @ Node::When { .. }, None)] => {
                distribute(nested, decide, arm_owners, wrap_svg, remaining_splits)?
            }
            _ => wrap_svg(folded.into_iter().map(|(node, _)| node.clone()).collect()),
        };
        Some(vec![selected])
    };
    Some(Node::When {
        tag: *tag,
        cond: cond.clone(),
        then: arm(then)?,
        otherwise: arm(otherwise)?,
        span: *span,
    })
}

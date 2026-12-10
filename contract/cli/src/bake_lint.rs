//! Layout lint helpers for `bake_plan`.

use crate::bake::BakedSession;
use crate::BakeError;
use exact_kernel_style::style_tree::{StyleNodeRef, StyleTree};
use exact_kernel_style::{Dimension, Display, NodeType, Overflow, PropId, PropValue};

/// Lay out the session's first frame at an explicit `(width, height)` viewport and run
/// the layout lint (`bake-layout`, `bake-scroll-unbounded`, `bake-zero-size`).
pub(crate) fn lint_at(
    runner: &mut BakedSession,
    viewport: (f32, f32),
    answered: bool,
) -> Result<(), BakeError> {
    let (w, h) = viewport;
    let roots = runner.roots();
    for root in &roots {
        let site = runner.site_of(*root);
        runner
            .compute_layout(*root, w, h)
            .map_err(|e| BakeError::Lint {
                site,
                id: "bake-layout",
                message: format!("the first frame does not lay out: {e}"),
            })?;
    }
    let tree = runner.tree();
    for id in runner.preorder_ids() {
        let Some(node) = tree.node(id) else {
            continue;
        };
        let frame = runner.frame(id);
        let test_id = node.props.iter().find_map(|(prop_id, v)| match v {
            PropValue::Str(s) if prop_id.name() == "testId" => Some(s.to_string()),
            _ => None,
        });
        let at = match &test_id {
            Some(t) => format!("`{}` testId=\"{t}\"", node.node_type.name()),
            None => format!("`{}` #{}", node.node_type.name(), node.id),
        };
        match node.node_type {
            NodeType::ScrollView | NodeType::List if answered => {
                if node.node_type == NodeType::List
                    && !node.props.iter().any(|(prop_id, value)| {
                        prop_id == PropId::Virtualized && matches!(value, PropValue::Bool(true))
                    })
                {
                    continue;
                }
                let s = node.style;
                if matches!(s.overflow_y, Overflow::Hidden) {
                    continue;
                }
                let unbounded = matches!(s.height, Dimension::Auto)
                    && matches!(s.max_height, Dimension::Auto)
                    && s.flex_grow == 0.0;
                if !unbounded {
                    continue;
                }
                let extent = node
                    .children()
                    .iter()
                    .map(|c| {
                        let cf = runner.frame(*c);
                        cf.y + cf.height - frame.y
                    })
                    .fold(0.0f32, f32::max);
                let bottom_padding = match s.padding_bottom {
                    Dimension::Points(p) => p,
                    _ => 0.0,
                };
                if extent > 0.0 && (frame.height - (extent + bottom_padding)).abs() < 0.5 {
                    return Err(BakeError::Lint {
                        site: runner.site_of(node.id),
                        id: "bake-scroll-unbounded",
                        message: format!(
                            "{at} is exactly as tall as its children ({:.0} pt) at {w:.0}×{h:.0} and nothing bounds it, so it grows with its content and never scrolls — give it a `height`, `max-height`, or `flex`",
                            frame.height
                        ),
                    });
                }
            }
            NodeType::Pressable | NodeType::Control
                if node.node_type == NodeType::Pressable
                    || node.props.str(PropId::Type) == Some("button") =>
            {
                if hidden(tree, node) {
                    continue;
                }
                if frame.width > 0.0 && frame.height > 0.0 {
                    continue;
                }
                if (!answered && !has_zero_dimension(node)) || in_placeholder(tree, node) {
                    continue;
                }
                let mut stack = node.children();
                let mut replaced = false;
                while let Some(child_id) = stack.pop() {
                    if let Some(c) = tree.node(child_id) {
                        if matches!(c.node_type, NodeType::Image | NodeType::Canvas) {
                            replaced = true;
                            break;
                        }
                        stack.extend(c.children());
                    }
                }
                if !replaced {
                    return Err(BakeError::Lint {
                        site: runner.site_of(node.id),
                        id: "bake-zero-size",
                        message: format!(
                            "{at} has zero area ({:.0}×{:.0}) at {w:.0}×{h:.0}, so nothing can press it — give it children or a size",
                            frame.width, frame.height
                        ),
                    });
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Whether a node is in the split's own placeholder (LLP 1116.006 D2): no box
/// but where a wide window's split shows it, which this layout is not.
pub(crate) fn in_placeholder(tree: &StyleTree, node: StyleNodeRef<'_>) -> bool {
    let mut at = Some(node);
    while let Some(n) = at {
        if n.props.str(PropId::NavigationSplit) == Some("placeholder") {
            return true;
        }
        at = n.parent.and_then(|p| tree.node(p));
    }
    false
}

pub(crate) fn has_zero_dimension(node: StyleNodeRef<'_>) -> bool {
    let zero = |d: Dimension| matches!(d, Dimension::Points(p) if p == 0.0);
    zero(node.style.width.clone()) || zero(node.style.height.clone())
}

pub(crate) fn hidden(tree: &StyleTree, node: StyleNodeRef<'_>) -> bool {
    let mut at = Some(node);
    while let Some(n) = at {
        if matches!(n.style.display, Display::None) {
            return true;
        }
        at = n.parent.and_then(|p| tree.node(p));
    }
    false
}

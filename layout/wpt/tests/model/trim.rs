use super::{Document, Resolved};
use exact_layout::{LayoutTree, NodeKey, SimpleTree};
use std::collections::BTreeMap;

/// Resolve every container against the same untrimmed tree. One child can
/// share a collapsed margin with more than one container.
pub(super) fn apply(
    doc: &Document<'_>,
    styles: &[Resolved],
    nodes: &[NodeKey],
    tree: &mut SimpleTree,
) -> Result<(), String> {
    let mut trimmed = BTreeMap::<NodeKey, [bool; 4]>::new();
    for (style, &node) in styles.iter().zip(nodes) {
        if let Some(trim) = style.margin_trim.filter(|_| !style.hidden) {
            for (child, side) in trim.resolve(tree, node)? {
                trimmed.entry(child).or_default()[side] = true;
            }
        }
    }
    if !trimmed.is_empty() {
        for (element, &node) in doc.elements.iter().zip(nodes) {
            if let Some(edges) = trimmed.remove(&node) {
                if element.name == "br" {
                    return Err("margin-trim forced break".into());
                }
                let mut style = tree.style(node).clone();
                style.trimmed_margins = edges;
                tree.set_style(node, style);
            }
        }
        // Incremental style updates target DOM nodes only.
        if !trimmed.is_empty() {
            return Err("margin-trim generated box".into());
        }
    }
    Ok(())
}

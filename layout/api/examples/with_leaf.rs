#![forbid(unsafe_code)]
mod common;
use exact_layout::*;
use std::rc::Rc;
fn main() {
    let mut registry = common::registry();
    registry.register_measured_leaves();
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, BoxStyle::default());
    let size = [LayoutUnit::from_raw(12 * 64), LayoutUnit::from_raw(7 * 64)];
    tree.set_measured_leaf(
        root,
        tree.epoch(root),
        Some(Rc::new(LeafMetrics::fixed(size))),
    )
    .unwrap();
    common::run(tree, root, registry);
}

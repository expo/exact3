#![forbid(unsafe_code)]
mod common;
use exact_layout::*;
fn main() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, BoxStyle::default());
    common::run(tree, root, common::registry());
}

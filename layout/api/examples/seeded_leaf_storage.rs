#![forbid(unsafe_code)]
//! The seed the link check refuses: no leaf is registered or posted, but leaf
//! storage is kept beside the tree and consulted on each layout, as a tree that
//! always carried a table of sources would.
mod common;
use exact_layout::*;
use std::{collections::HashMap, rc::Rc};
fn main() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, BoxStyle::default());
    let mut storage = HashMap::<NodeKey, Rc<dyn MeasureLeaf>>::new();
    // Never true when the check runs it; the compiler cannot know that.
    if std::env::args().count() > 8 {
        let size = [LayoutUnit::ZERO; 2];
        storage.insert(root, Rc::new(LeafMetrics::fixed(size)));
    }
    if let Some(source) = storage.get(&root) {
        println!("{:?}", source.measure([None; 2]).map(|m| m.size));
    }
    storage.remove(&root);
    common::run(tree, root, common::registry());
}

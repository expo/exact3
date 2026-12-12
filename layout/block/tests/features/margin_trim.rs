use super::common::*;
use exact_layout::*;
use exact_layout_block::BlockMarginTrim;

#[test]
fn trim_crosses_only_self_collapsing_siblings() {
    for (mode, start, end) in [
        (WritingMode::HorizontalTb, 0, 2),
        (WritingMode::VerticalLr, 3, 1),
        (WritingMode::VerticalRl, 1, 3),
    ] {
        let mut tree = SimpleTree::default();
        let mut style = block();
        style.writing.mode = mode;
        let root = tree.insert(None, style.clone());
        tree.insert(
            Some(root),
            BoxStyle {
                position: Position::Absolute,
                ..style.clone()
            },
        );
        let leading = tree.insert(Some(root), style.clone());
        let mut solid = style.clone();
        solid.size[1] = LengthValue::Px(10.);
        let first = tree.insert(Some(root), solid.clone());
        tree.insert(
            Some(root),
            BoxStyle {
                float: FloatSide::Left,
                ..style.clone()
            },
        );
        let last = tree.insert(Some(root), solid.clone());
        let mut zero = style;
        zero.size[1] = LengthValue::Px(0.);
        let trailing = tree.insert(Some(root), zero);
        assert_eq!(
            BlockMarginTrim::Start.resolve(&tree, root).unwrap(),
            [(leading, start), (leading, end), (first, start)]
        );
        assert_eq!(
            BlockMarginTrim::End.resolve(&tree, root).unwrap(),
            [(trailing, end), (trailing, start), (last, end)]
        );
        // A positive-height child overflows its zero-height parent. Its
        // margins no longer collapse through to the last sibling.
        tree.insert(Some(trailing), solid);
        assert_eq!(
            BlockMarginTrim::End.resolve(&tree, root).unwrap(),
            [(trailing, end)]
        );
    }
}

#[test]
fn trimmed_block_edges_match_on_cold_and_resumed_layout() {
    let make = || {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, block());
        let mut item = sized(20., 8.);
        item.margin[0] = LengthValue::Px(5.);
        item.margin[2] = LengthValue::Px(7.);
        for _ in 0..24 {
            tree.insert(Some(root), item.clone());
        }
        (tree, root)
    };
    let (tree, root) = make();
    let mut job = session(tree);
    let before = run(&mut job, root, 100, 4096).root;
    let height = 24 * 8 + 23 * 7;
    assert_eq!(job.arena().get(before).size.height, px(height + 12));
    let apply = |tree: &mut SimpleTree, root| {
        for (node, side) in BlockMarginTrim::Both.resolve(tree, root).unwrap() {
            let mut style = tree.style(node).clone();
            style.trimmed_margins[side] = true;
            tree.set_style(node, style);
        }
    };
    let (mut fresh, fresh_root) = make();
    fresh.begin_turn();
    apply(&mut fresh, fresh_root);
    assert_eq!(
        job.write(move |tree| apply(tree, root)),
        WriteDisposition::Applied
    );
    let edited = run(&mut job, root, 100, 4096).root;
    let mut fresh = session(fresh);
    let slow = run(&mut fresh, fresh_root, 100, 1).root;
    assert_eq!(job.arena().get(edited).size.height, px(height));
    assert_eq!(
        canonicalize_fragment_tree(job.arena(), edited),
        canonicalize_fragment_tree(fresh.arena(), slow)
    );
}

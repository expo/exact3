use super::*;

#[test]
fn walking_a_parent_preserves_a_fixed_width_childs_classification() {
    let mut tree = SimpleTree::default();
    let flex = BoxStyle {
        display: Display::Flex,
        ..BoxStyle::default()
    };
    let parent = tree.insert(None, flex.clone());
    let child = tree.insert(
        Some(parent),
        BoxStyle {
            size: [LengthValue::Px(17.), LengthValue::Auto],
            ..flex
        },
    );
    tree.insert(
        Some(child),
        BoxStyle {
            display: Display::Block,
            ..Default::default()
        },
    );
    let arena = FragmentArena::default();
    assert!(!natural_width_item(&tree, &arena, child, tree.style(child)));
    assert!(natural_width_item(
        &tree,
        &arena,
        parent,
        tree.style(parent)
    ));
    assert!(!natural_width_item(&tree, &arena, child, tree.style(child)));
}

//! The offers for which a compound button's anonymous label can be laid out.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_layout::*;

/// Refuse label contexts whose intrinsic or fragmentation offer cannot be resolved.
pub fn check_button_contents(tree: &dyn LayoutTree, owner: NodeKey) -> Result<(), LayoutRefusal> {
    check(tree, owner, false, |node| tree.style(node))
}

/// Variant of [`check_button_contents`] for Tier-2 inline text drivers that admit
/// `paragraph_limit` (`line-clamp`) on text labels inside compound card buttons.
pub(crate) fn check_button_contents_with_clamped_labels(
    tree: &dyn LayoutTree,
    owner: NodeKey,
) -> Result<(), LayoutRefusal> {
    check(tree, owner, true, |node| tree.style(node))
}

fn check<'a>(
    tree: &'a dyn LayoutTree,
    owner: NodeKey,
    allow_clamped_labels: bool,
    mut read: impl FnMut(NodeKey) -> &'a BoxStyle,
) -> Result<(), LayoutRefusal> {
    let button = read(owner);
    let items = |s: &BoxStyle| matches!(s.display, Display::Flex | Display::Grid);
    let has_label = !tree.children(owner).is_empty();
    if !has_label && !button.establishes_columns() {
        return Ok(());
    }
    let parent = tree.parent(owner);
    let mut columns = false;
    let mut in_items = false;
    let mut parent_item = false;
    let mut scrolling_item = false;
    let mut outer_button = None;
    let shifted_control = has_label
        && button.display == Display::Flex
        && button.is_scroll_container()
        && button.position == Position::Relative
        && matches!(button.inset[0], LengthValue::Px(offset) if offset != 0.);
    let mut baseline_item = None;
    for node in core::iter::successors(parent, |&n| tree.parent(n)) {
        let s = read(node);
        if shifted_control {
            if Some(node) == parent
                && s.display == Display::Block
                && !crate::positioned(s)
                && tree.children(node).first() == Some(&owner)
                && tree.text(node).is_empty()
            {
                baseline_item = tree.parent(node).map(|outer| (outer, s.align_self));
            }
            if baseline_item.is_some_and(|(outer, align)| {
                outer == node
                    && s.display == Display::Flex
                    && matches!(
                        s.flex_direction,
                        FlexDirection::Row | FlexDirection::RowReverse
                    )
                    && (align == AlignSelf::Baseline
                        || align == AlignSelf::Auto && s.align_items == AlignItems::Baseline)
            }) {
                return Err(LayoutRefusal::UnsupportedFragmentation(
                    "relative compound control supplying a flex item baseline",
                ));
            }
        }
        columns |= s.establishes_columns();
        in_items |= items(s);
        if Some(node) == parent {
            parent_item = items(s);
            scrolling_item = parent_item
                && s.is_scroll_container()
                && s.size[1].is_percentage()
                && button.size == [LengthValue::Auto; 2];
        }
        if s.leaf_sizing == LeafSizing::Button && outer_button.is_none() {
            outer_button = Some(
                s.size[1].is_percentage()
                    || matches!(s.position, Position::Absolute | Position::Fixed),
            );
        }
    }
    if button.establishes_columns() && (columns || parent_item) {
        return Err(LayoutRefusal::UnsupportedFragmentation(
            "column button in a flex, grid or fragmented flow",
        ));
    }
    if !has_label {
        return Ok(());
    }
    let fixed = !columns
        && !in_items
        && !button.is_scroll_container()
        && matches!(button.position, Position::Static | Position::Relative)
        && button.size.iter().all(|s| matches!(s, LengthValue::Px(_)));
    let mut stack = vec![(
        owner,
        0,
        !outer_button.unwrap_or(false) && !scrolling_item,
        columns || button.establishes_columns(),
    )];
    while let Some((parent, index, compound, fragmented)) = stack.last_mut() {
        let Some(&node) = tree.children(*parent).get(*index) else {
            stack.pop();
            continue;
        };
        *index += 1;
        let style = read(node);
        if style.display == Display::None || style.leaf_sizing == LeafSizing::Button {
            continue;
        }
        let direct = *parent == owner;
        let auto = style.size == [LengthValue::Auto; 2];
        if (!tree.text(node).is_empty() || crate::is_inline(style))
            && (*fragmented
                || !*compound && !(direct && style.display == Display::Block && auto)
                || !(style.display == Display::Block
                    || (allow_clamped_labels
                        && style.display == Display::Inline
                        && !direct
                        && read(*parent).display == Display::Block)
                    || items(style)
                        && !button.is_scroll_container()
                        && !(direct && button.size[1].is_percentage()))
                || !matches!(style.position, Position::Static | Position::Relative)
                || !(auto
                    || fixed
                        && style
                            .size
                            .iter()
                            .all(|s| matches!(s, LengthValue::Px(_) | LengthValue::Auto)))
                || (!allow_clamped_labels && tree.paragraph_limit(node).is_some()))
        {
            return Err(LayoutRefusal::UnsupportedFragmentation(
                "button label in a nested formatting context",
            ));
        }
        let next = (
            node,
            0,
            *compound && !style.is_scroll_container(),
            *fragmented || style.establishes_columns(),
        );
        stack.push(next);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn label_scope_reads_each_ancestor_and_descendant_once() {
        for n in [8, 64] {
            let mut tree = SimpleTree::default();
            let style = BoxStyle {
                display: Display::Block,
                ..Default::default()
            };
            let mut parent = None;
            for _ in 0..n {
                parent = Some(tree.insert(parent, style.clone()));
            }
            let mut button = style.clone();
            crate::configure_button_content(&mut button).unwrap();
            let owner = tree.insert(parent, button);
            let mut read_count = 0;
            let mut validate = |tree: &SimpleTree, repeated: bool| {
                read_count = 0;
                let started = std::time::Instant::now();
                for _ in 0..=usize::from(repeated) {
                    check(tree, owner, false, |node| {
                        read_count += 1;
                        tree.style(node)
                    })
                    .unwrap();
                }
                eprintln!(
                    "{n} ancestors, {} children: {read_count} style reads in {:?}",
                    tree.children(owner).len(),
                    started.elapsed()
                );
                read_count
            };
            assert_eq!(validate(&tree, false), 1);
            for _ in 0..n {
                tree.insert(Some(owner), style.clone());
            }
            let bound = 1 + 2 * n;
            assert_eq!(validate(&tree, false), bound);
            assert!(validate(&tree, true) > bound);
        }
    }
}

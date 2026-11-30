//! Block flow under right-to-left placement, captured from the pinned
//! browser: block children of a right-to-left container with fixed,
//! percentage and automatic widths and margins, over-constrained ones
//! resolving on the left (CSS 2.2 §10.3.3), in a container with and without
//! unequal inline padding and borders, a child of either direction, and
//! nested under every combination of three directions.
use super::inline::{browser_matches_capture, matches_browser};
use crate::{
    document::Node,
    property::{Border, Extent, Length, Property as P, Size},
};
use exact_layout::Direction;

pub(super) const PLACEMENT: &str = "rtl-block-placement";

fn block(width: Size, height: u16) -> Node {
    Node::default()
        .with(P::Width(width))
        .with(P::Height(Size::Px(height)))
}

fn parent(children: Vec<Node>) -> Node {
    Node {
        children,
        ..Node::default()
    }
}

/// The edges a right-to-left container may carry: none, or unequal padding
/// and borders on its two inline sides and a fractional width.
fn edged(node: Node, edges: bool, width: u16) -> Node {
    if !edges {
        return node.with(P::Width(Size::Px(width)));
    }
    node.with(P::Width(Size::Units(width * 64 - 32)))
        .with(P::PaddingLeft(Extent::Px(3)))
        .with(P::PaddingRight(Extent::Px(11)))
        .with(P::BorderLeft(Border(2)))
        .with(P::BorderRight(Border(5)))
}

pub(super) fn placement() -> Vec<(String, Node)> {
    let widths = [
        ("100px", Size::Px(100)),
        ("37%", Size::Percent(37)),
        ("auto", Size::Auto),
    ];
    let margins = [
        ("0", Length::Px(0)),
        ("13px", Length::Px(13)),
        ("-7px", Length::Px(-7)),
        ("auto", Length::Auto),
        ("5%", Length::Percent(5)),
        ("190px", Length::Px(190)),
    ];
    let mut cases = Vec::new();
    for edges in [false, true] {
        for own in [None, Some(Direction::Ltr)] {
            for (width_name, width) in widths {
                for (left_name, left) in margins {
                    for (right_name, right) in margins {
                        let mut child = block(width, 10)
                            .with(P::MarginLeft(left))
                            .with(P::MarginRight(right));
                        if let Some(own) = own {
                            child.set(P::Direction(own));
                        }
                        let root = edged(parent(vec![child, block(Size::Auto, 5)]), edges, 300)
                            .with(P::Direction(Direction::Rtl));
                        cases.push((
                            format!(
                                "{} {} child width {width_name} margins {left_name} {right_name}",
                                if edges { "edged" } else { "plain" },
                                own.map_or("inherited", |_| "ltr"),
                            ),
                            root,
                        ));
                    }
                }
            }
        }
    }
    // Nested: a 200 px child with unequal margins and a grandchild with
    // fixed, percentage or automatic width and margins, under every
    // combination of the three directions.
    let grand_widths = [
        ("50px", Size::Px(50)),
        ("30%", Size::Percent(30)),
        ("auto", Size::Auto),
    ];
    let grand_margins = [
        ("7px 11px", Length::Px(7), Length::Px(11)),
        ("auto 11px", Length::Auto, Length::Px(11)),
        ("7px auto", Length::Px(7), Length::Auto),
        ("150px 90px", Length::Px(150), Length::Px(90)),
    ];
    for outer in [Direction::Rtl, Direction::Ltr] {
        for middle in [Direction::Rtl, Direction::Ltr] {
            for inner in [Direction::Rtl, Direction::Ltr] {
                for (width_name, width) in grand_widths {
                    for (margin_name, left, right) in grand_margins {
                        let grandchild = block(width, 6)
                            .with(P::MarginLeft(left))
                            .with(P::MarginRight(right))
                            .with(P::Direction(inner));
                        let child = parent(vec![grandchild])
                            .with(P::Width(Size::Px(200)))
                            .with(P::MarginLeft(Length::Px(13)))
                            .with(P::MarginRight(Length::Px(29)))
                            .with(P::PaddingLeft(Extent::Px(4)))
                            .with(P::PaddingRight(Extent::Px(9)))
                            .with(P::Direction(middle));
                        let root = parent(vec![child])
                            .with(P::Width(Size::Px(300)))
                            .with(P::Direction(outer));
                        cases.push((
                            format!(
                                "nested {outer:?} {middle:?} {inner:?} grandchild width {width_name} margins {margin_name}"
                            ),
                            root,
                        ));
                    }
                }
            }
        }
    }
    cases
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_right_to_left_placement_matches_its_capture() {
    browser_matches_capture(PLACEMENT, &placement());
}

#[test]
fn right_to_left_block_placement_matches_the_browser() {
    matches_browser(PLACEMENT, &placement());
}

/// Seed: a frame that places block children of a right-to-left container
/// from its left edge, as a left-to-right one does.
#[cfg(debug_assertions)]
#[test]
fn seeded_block_rule_right_to_left_placement_is_refused() {
    use exact_layout_block::BlockRule;
    let turned = super::seeds::omitting(PLACEMENT, &placement(), BlockRule::RightToLeftPlacement);
    println!(
        "{} of {} placement controls turn",
        turned.len(),
        placement().len()
    );
    assert!(turned.len() >= 270, "{}", turned.len());
    super::seeds::turns(
        &turned,
        "plain inherited child width 100px margins 0 0",
        1,
        "x",
    );
    super::seeds::turns(
        &turned,
        "nested Rtl Ltr Rtl grandchild width 50px margins 7px 11px",
        1,
        "x",
    );
}

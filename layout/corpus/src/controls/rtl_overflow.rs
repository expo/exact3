//! Children wider than their right-to-left container, captured from the
//! pinned browser: visible, hidden, clipped and scrolling containers with and
//! without unequal inline edges, children of either direction with margins
//! on either side or automatic ones, a grandchild wider than both, and text
//! wider than its box. The scrollable overflow extends left from the right
//! padding edge, where scrolling starts (CSS Overflow 3 §2.2).
use super::inline::{browser_matches_capture, matches_browser};
use crate::{
    document::Node,
    property::{Border, Extent, Length, Property as P, Size},
};
use exact_layout::{Direction, Overflow};

pub(super) const OVERFLOWING: &str = "rtl-overflowing-children";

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

pub(super) fn overflowing() -> Vec<(String, Node)> {
    let overflows = [
        ("visible", None),
        ("hidden", Some(Overflow::Hidden)),
        ("auto", Some(Overflow::Auto)),
        ("scroll", Some(Overflow::Scroll)),
        ("clip", Some(Overflow::Clip)),
    ];
    let widths = [
        ("201px", Size::Px(201)),
        ("260px", Size::Px(260)),
        ("150%", Size::Percent(150)),
    ];
    let margins = [
        ("none", Length::Px(0), Length::Px(0)),
        ("left 20px", Length::Px(20), Length::Px(0)),
        ("right 20px", Length::Px(0), Length::Px(20)),
        ("left -15px", Length::Px(-15), Length::Px(0)),
        ("auto", Length::Auto, Length::Auto),
    ];
    let mut cases = Vec::new();
    for (overflow_name, overflow) in overflows {
        for edges in [false, true] {
            for own in [None, Some(Direction::Ltr)] {
                for (width_name, width) in widths {
                    for (margin_name, left, right) in margins {
                        let mut child = block(width, 30)
                            .with(P::MarginLeft(left))
                            .with(P::MarginRight(right));
                        if let Some(own) = own {
                            child.set(P::Direction(own));
                        }
                        let mut container = edged(parent(vec![child]), edges, 200)
                            .with(P::Height(Size::Px(60)))
                            .with(P::Direction(Direction::Rtl));
                        if let Some(overflow) = overflow {
                            container.set(P::Overflow(overflow));
                        }
                        cases.push((
                            format!(
                                "{overflow_name} {} {} child {width_name} margins {margin_name}",
                                if edges { "edged" } else { "plain" },
                                own.map_or("inherited", |_| "ltr"),
                            ),
                            parent(vec![container]).with(P::Width(Size::Px(400))),
                        ));
                    }
                }
            }
        }
    }
    // A grandchild wider than its child and the scroller, under each
    // direction of the child, and a child whose own text overflows.
    for (overflow_name, overflow) in overflows {
        for middle in [Direction::Rtl, Direction::Ltr] {
            let grandchild = block(Size::Px(330), 12);
            let child = parent(vec![grandchild])
                .with(P::Width(Size::Px(150)))
                .with(P::MarginRight(Length::Px(10)))
                .with(P::Direction(middle));
            let mut container = parent(vec![child])
                .with(P::Width(Size::Px(200)))
                .with(P::Height(Size::Px(60)))
                .with(P::PaddingRight(Extent::Px(6)))
                .with(P::Direction(Direction::Rtl));
            if let Some(overflow) = overflow {
                container.set(P::Overflow(overflow));
            }
            cases.push((
                format!("{overflow_name} nested {middle:?} grandchild 330px"),
                parent(vec![container]).with(P::Width(Size::Px(400))),
            ));
        }
        let text = Node {
            text: "XXXXXXXXXXXXXXXX".into(),
            ..Node::default()
        }
        .with(P::Width(Size::Px(120)));
        let mut container = parent(vec![text])
            .with(P::Width(Size::Px(200)))
            .with(P::Height(Size::Px(60)))
            .with(P::Direction(Direction::Rtl));
        if let Some(overflow) = overflow {
            container.set(P::Overflow(overflow));
        }
        cases.push((
            format!("{overflow_name} child text 256px"),
            parent(vec![container]).with(P::Width(Size::Px(400))),
        ));
    }
    cases
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_right_to_left_overflow_matches_its_capture() {
    browser_matches_capture(OVERFLOWING, &overflowing());
}

#[test]
fn right_to_left_overflowing_children_match_the_browser() {
    matches_browser(OVERFLOWING, &overflowing());
}

/// Seed: a frame that reads a right-to-left scroll container's scrollable
/// overflow as a left-to-right one's, from its left padding edge.
#[cfg(debug_assertions)]
#[test]
fn seeded_block_rule_right_to_left_overflow_is_refused() {
    use exact_layout_block::BlockRule;
    let turned =
        super::seeds::omitting(OVERFLOWING, &overflowing(), BlockRule::RightToLeftOverflow);
    println!(
        "{} of {} overflow controls turn",
        turned.len(),
        overflowing().len()
    );
    assert!(turned.len() >= 185, "{}", turned.len());
    super::seeds::turns(
        &turned,
        "auto plain inherited child 260px margins none",
        1,
        "port-height",
    );
    super::seeds::turns(
        &turned,
        "scroll edged ltr child 150% margins left 20px",
        1,
        "scroll-width",
    );
}

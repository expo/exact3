//! Inline alignment of block-level and absolutely positioned boxes in a
//! block container (CSS Box Alignment 3 §6.1) past the recorded captures:
//! each position keyword from the parent's `justify-items` and from the
//! box's own `justify-self`, safe and unsafe overflow, both directions with a
//! box of the other direction, an automatic width that fits its content,
//! margins and auto margins, and a positioned box with automatic insets and
//! with one inset.
use crate::document::Node;
use crate::property::{Justify, JustifySelf, Length, Place, Property as P, Size};
use exact_layout::{Direction, Position};

fn sized(width: u16, height: u16) -> Node {
    Node::default()
        .with(P::Width(Size::Px(width)))
        .with(P::Height(Size::Px(height)))
}

fn place(place: Place, safe: bool) -> Justify {
    Justify::Position { place, safe }
}

pub(super) fn block_justify() -> Vec<(String, Node)> {
    let mut cases = Vec::new();
    let places = [
        Place::Start,
        Place::End,
        Place::Center,
        Place::FlexEnd,
        Place::SelfStart,
        Place::SelfEnd,
        Place::Left,
        Place::Right,
    ];
    for direction in [Direction::Ltr, Direction::Rtl] {
        let other = if direction == Direction::Ltr {
            Direction::Rtl
        } else {
            Direction::Ltr
        };
        for (i, &at) in places.iter().enumerate() {
            // The parent's justify-items, a fixed child of the other
            // direction, and an automatic child holding a box.
            let fixed = sized(37, 7).with(P::Direction(other));
            let automatic = Node {
                children: vec![sized(23 + 3 * i as u16, 5)],
                ..Node::default()
            };
            let positioned = sized(13, 6).with(P::Position(Position::Absolute));
            let parent = Node {
                children: vec![fixed, automatic, positioned],
                ..Node::default()
            }
            .with(P::Width(Size::Px(171)))
            .with(P::Direction(direction))
            .with(P::Position(Position::Relative))
            .with(P::JustifyItems(place(at, false)));
            cases.push((format!("items-{direction:?}-{at:?}"), parent));
        }
        for safe in [false, true] {
            for at in [Place::Center, Place::End] {
                // The box's own justify-self, wider than the parent.
                let parent = Node {
                    children: vec![
                        sized(219, 7).with(P::JustifySelf(JustifySelf::Justify(place(at, safe)))),
                        sized(30, 5)
                            .with(P::MarginLeft(Length::Px(9)))
                            .with(P::MarginRight(Length::Px(17)))
                            .with(P::JustifySelf(JustifySelf::Justify(place(at, safe)))),
                        sized(30, 5)
                            .with(P::MarginLeft(Length::Auto))
                            .with(P::JustifySelf(JustifySelf::Justify(place(at, safe)))),
                    ],
                    ..Node::default()
                }
                .with(P::Width(Size::Px(171)))
                .with(P::Direction(direction));
                cases.push((format!("self-{direction:?}-{at:?}-{safe}"), parent));
            }
        }
        let parent = Node {
            children: vec![
                sized(19, 6)
                    .with(P::Position(Position::Absolute))
                    .with(P::Left(Length::Px(11))),
                sized(19, 6)
                    .with(P::Position(Position::Absolute))
                    .with(P::Top(Length::Px(4))),
            ],
            ..Node::default()
        }
        .with(P::Width(Size::Px(171)))
        .with(P::Height(Size::Px(20)))
        .with(P::Direction(direction))
        .with(P::Position(Position::Relative))
        .with(P::JustifyItems(place(Place::Center, false)));
        cases.push((format!("inset-{direction:?}"), parent));
    }
    cases
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_block_justify_controls_match_their_captures() {
    super::inline::browser_matches_capture("block-justify", &block_justify());
}

#[test]
fn block_children_align_as_the_browser_aligns_them() {
    super::inline::matches_browser("block-justify", &block_justify());
}

/// Seed: every box below the root one unit to the right; every control
/// refuses it.
#[test]
fn seeded_alignment_offset_is_refused_by_the_browser_capture() {
    let failures = super::inline::compare("block-justify", &block_justify(), |frames| {
        for frame in frames.iter_mut().skip(1).flatten() {
            frame.rect[0] += 1;
        }
    });
    assert_eq!(failures.len(), block_justify().len());
}

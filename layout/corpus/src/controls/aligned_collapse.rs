//! Margins collapse through a block that carries an alignment, captured from
//! the pinned browser: `justify-self` (its own or from its parent's
//! `justify-items`), `align-self` and `text-align` change where a box or its
//! content sits, not whether its margins adjoin (CSS 2.2 §8.3.1, CSS Box
//! Alignment 3 §6.1). The aligned block is empty, empty with clearance, or a
//! parent whose first and last child's margins collapse with its own, between
//! siblings and as its own parent's first child, in both directions.
use super::inline::{browser_matches_capture, matches_browser};
use crate::{
    document::Node,
    property::{Justify, JustifySelf, Length, Place, Property as P, Size},
};
use exact_layout::{AlignSelf, ClearSide, Direction, FloatSide, TextAlign};

pub(super) const FAMILY: &str = "aligned-block-margin-collapse";

fn sized(width: Size, height: u16) -> Node {
    Node::default()
        .with(P::Width(width))
        .with(P::Height(Size::Px(height)))
}

fn justify_self(place: Place) -> P {
    P::JustifySelf(JustifySelf::Justify(Justify::Position {
        place,
        safe: false,
    }))
}

/// The alignment on the middle block, and whether its parent carries it as
/// `justify-items` instead.
fn alignments() -> Vec<(&'static str, Option<P>, bool)> {
    vec![
        ("none", None, false),
        (
            "justify-self center",
            Some(justify_self(Place::Center)),
            false,
        ),
        ("justify-self end", Some(justify_self(Place::End)), false),
        ("justify-self left", Some(justify_self(Place::Left)), false),
        (
            "justify-items end",
            Some(P::JustifyItems(Justify::Position {
                place: Place::End,
                safe: false,
            })),
            true,
        ),
        (
            "align-self center",
            Some(P::AlignSelf(AlignSelf::Center)),
            false,
        ),
        ("align-self end", Some(P::AlignSelf(AlignSelf::End)), false),
        (
            "text-align center",
            Some(P::TextAlign(TextAlign::Center)),
            false,
        ),
        (
            "text-align right",
            Some(P::TextAlign(TextAlign::Right)),
            false,
        ),
    ]
}

/// Margins: the sibling before, the aligned block's top and bottom, its
/// child's top and bottom, and the sibling after.
const MARGINS: [[i16; 6]; 3] = [
    [13, 7, 9, 5, 11, 3],
    [-5, 9, -11, 3, -6, 17],
    [20, -30, 4, -6, 25, -2],
];

pub(super) fn controls() -> Vec<(String, Node)> {
    let shapes = [
        "empty",
        "empty cleared",
        "parent",
        "parent of empty",
        "first child",
    ];
    let mut cases = Vec::new();
    for direction in [Direction::Ltr, Direction::Rtl] {
        for (alignment_name, alignment, on_parent) in alignments() {
            for shape in shapes {
                for (m, margins) in MARGINS.iter().enumerate() {
                    let [before, top, bottom, child_top, child_bottom, after] =
                        margins.map(Length::Px);
                    let mut aligned = Node::default()
                        .with(P::MarginTop(top))
                        .with(P::MarginBottom(bottom));
                    if let (Some(rule), false) = (&alignment, on_parent) {
                        aligned.set(rule.clone());
                    }
                    let child = match shape {
                        "parent" | "first child" => Some(sized(Size::Px(40), 10)),
                        "parent of empty" => Some(sized(Size::Px(40), 0)),
                        _ => None,
                    };
                    if let Some(child) = child {
                        aligned.children.push(
                            child
                                .with(P::MarginTop(child_top))
                                .with(P::MarginBottom(child_bottom)),
                        );
                    }
                    if shape == "empty cleared" {
                        aligned.set(P::Clear(ClearSide::Both));
                    }
                    let mut children = Vec::new();
                    if shape == "empty cleared" {
                        children
                            .push(sized(Size::Px(30), 25).with(P::Float(FloatSide::InlineStart)));
                    }
                    if shape != "first child" {
                        children.push(sized(Size::Auto, 10).with(P::MarginBottom(before)));
                    }
                    children.push(aligned);
                    children.push(sized(Size::Auto, 10).with(P::MarginTop(after)));
                    let mut container = Node {
                        children,
                        ..Node::default()
                    }
                    .with(P::Width(Size::Px(200)))
                    .with(P::Direction(direction));
                    if let (Some(rule), true) = (&alignment, on_parent) {
                        container.set(rule.clone());
                    }
                    let root = Node {
                        children: vec![sized(Size::Auto, 6), container],
                        ..Node::default()
                    }
                    .with(P::Width(Size::Px(260)));
                    cases.push((
                        format!("{direction:?} {alignment_name} {shape} margins {m}"),
                        root,
                    ));
                }
            }
        }
    }
    cases
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_aligned_block_margin_collapse_matches_its_capture() {
    browser_matches_capture(FAMILY, &controls());
}

#[test]
fn margins_collapse_through_an_aligned_block_as_the_browser_collapses_them() {
    matches_browser(FAMILY, &controls());
}

/// Seed: a frame in which a block carrying an alignment establishes an
/// independent formatting context, so no margin adjoins through it.
#[cfg(debug_assertions)]
#[test]
fn seeded_block_rule_aligned_block_margins_is_refused() {
    use exact_layout_block::BlockRule;
    let cases = controls();
    let turned = super::seeds::omitting(FAMILY, &cases, BlockRule::AlignedBlockMargins);
    println!(
        "{} of {} aligned-block controls turn",
        turned.len(),
        cases.len()
    );
    assert!(turned.len() >= 240, "{}", turned.len());
    // An unaligned block is untouched by the seed.
    assert!(turned.iter().all(|(name, _)| !name.contains(" none ")));
    super::seeds::turns(
        &turned,
        "Ltr justify-self center empty margins 0",
        0,
        "height",
    );
    super::seeds::turns(
        &turned,
        "Rtl text-align right parent margins 1",
        0,
        "height",
    );
}

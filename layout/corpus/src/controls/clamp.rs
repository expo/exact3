//! Legacy line clamping past the generator's range: more lines than the box
//! holds, edges, an atomic inline taller than the line on a later line, a
//! positioned box against the clamped size, right-to-left text, preserved
//! line breaks, an authored height, `min-height` and `max-height` around the
//! clamp, and a clamped box as a flex item and a grid item.
use crate::{
    document::{Element, Node},
    property::{Border, Extent, Length, Maximum, Property as P, Size},
};
use exact_layout::{AlignItems, Direction, Display, FloatSide, Overflow, Position, WhiteSpace};
use std::num::NonZeroU8;

const WORDS: &str = "XX YYY Z X XX YY ";

fn text(node: Node, repeat: usize) -> Node {
    Node {
        text: WORDS.repeat(repeat),
        ..node
    }
}

fn clamped(lines: u8) -> Node {
    Node::default()
        .with(P::Width(Size::Px(97)))
        .with(P::FontSize(10))
        .with(P::LineHeight(13))
        .with(P::OverflowX(Overflow::Hidden))
        .with(P::OverflowY(Overflow::Hidden))
        .with(P::LegacyBox("-webkit-box"))
        .with(P::LegacyVertical("vertical"))
        .with(P::LegacyClamp(NonZeroU8::new(lines).unwrap()))
}

fn edged(node: Node, padding: u16, border: u16) -> Node {
    node.with(P::PaddingTop(Extent::Px(padding + 1)))
        .with(P::PaddingBottom(Extent::Px(padding)))
        .with(P::BorderBottom(Border(border)))
}

fn root(children: Vec<Node>) -> Node {
    Node {
        children,
        ..Node::default()
    }
    .with(P::Width(Size::Px(181)))
}

pub(super) fn clamps() -> Vec<(String, Node)> {
    let mut cases = Vec::new();
    for lines in [1, 3, 7] {
        cases.push((format!("own-{lines}"), root(vec![text(clamped(lines), 4)])));
        cases.push((
            format!("edges-{lines}"),
            root(vec![edged(text(clamped(lines), 3), 6, 3)]),
        ));
    }
    let mut atomic = clamped(1);
    atomic.children = vec![
        text(Node::default(), 0).with(P::Width(Size::Auto)),
        Node::default()
            .with(P::Display(Display::InlineBlock))
            .with(P::Width(Size::Px(11)))
            .with(P::Height(Size::Px(37))),
        text(Node::default(), 3),
    ];
    atomic.children[0].text = "XX ".into();
    cases.push(("atomic-inline".into(), root(vec![atomic])));
    let mut positioned = text(clamped(2), 4).with(P::Position(Position::Relative));
    positioned.children.push(
        Node::default()
            .with(P::Position(Position::Absolute))
            .with(P::Bottom(Length::Px(3)))
            .with(P::Width(Size::Px(9)))
            .with(P::Height(Size::Px(5))),
    );
    cases.push(("positioned".into(), root(vec![positioned])));
    cases.push((
        "right-to-left".into(),
        root(vec![text(clamped(3), 4).with(P::Direction(Direction::Rtl))]),
    ));
    let mut preserved = clamped(2).with(P::WhiteSpace(WhiteSpace::Pre));
    preserved.text = "one\ntwo\nthree\nfour".into();
    cases.push(("preserved".into(), root(vec![preserved])));
    cases.push((
        "fewer-lines".into(),
        root(vec![edged(text(clamped(7), 1), 2, 2)]),
    ));
    // The clamped size passes through the box's own limits: a floor above
    // it and a ceiling below it, each with a child whose percentage height
    // is resolved only against a definite size.
    for (name, limit) in [
        ("min-height", P::MinHeight(Size::Px(61))),
        ("max-height", P::MaxHeight(Maximum::Length(Extent::Px(17)))),
    ] {
        for percent in [false, true] {
            let mut subject = text(clamped(3), 4).with(limit.clone());
            if percent {
                // The child block comes first; the lines follow in a block of
                // their own, so no run continues past the clamp line.
                subject = clamped(3).with(limit.clone());
                subject.children = vec![
                    Node::default()
                        .with(P::Width(Size::Px(9)))
                        .with(P::Height(Size::Percent(50))),
                    text(Node::default(), 4),
                ];
            }
            let suffix = if percent { "-percent-child" } else { "" };
            cases.push((format!("{name}{suffix}"), root(vec![subject])));
        }
    }
    cases.push((
        "authored-height".into(),
        root(vec![text(clamped(2), 4).with(P::Height(Size::Px(61)))]),
    ));
    cases.push((
        "flex-item".into(),
        root(vec![text(clamped(3), 4)])
            .with(P::Display(Display::Flex))
            .with(P::AlignItems(AlignItems::Start)),
    ));
    cases.push((
        "grid-item".into(),
        root(vec![text(clamped(2), 4)])
            .with(P::Display(Display::Grid))
            .with(P::AlignItems(AlignItems::Start)),
    ));
    cases
}

/// Two levels of blocks, each with its own lines and end edges, then later
/// blocks that end at their first line.
fn nested(lines: u8) -> Node {
    let inner = edged(text(Node::default(), 2), 3, 2);
    let middle = Node {
        children: vec![inner.clone(), edged(text(Node::default(), 1), 1, 1)],
        ..edged(Node::default(), 4, 1)
    };
    let mut subject = clamped(lines);
    subject.children = vec![middle, edged(text(Node::default(), 2), 2, 2), inner];
    root(vec![subject])
}

/// A clamp line two blocks below the clamped box: the size the clamp gives
/// the inner block is no part of the middle block's cache key, so an edit
/// could reuse a stale middle block; the shape is refused by name.
#[test]
fn a_clamp_line_below_a_child_block_is_refused_by_name() {
    for lines in [2, 4, 6] {
        let reading = crate::engine::read_for(super::inline::harness(), &nested(lines)).unwrap();
        assert_eq!(
            format!("{reading:?}"),
            r#"Refused("UnlinkedSolver(\"line-clamp-nested-path\")")"#,
            "{lines} lines"
        );
    }
}

/// A float after the clamped box's own text, with an inline run after it:
/// the float waits for a line it fits beside, which the solver does not
/// model, so the shape is refused by name before layout.
#[test]
fn a_float_after_text_is_refused_by_name() {
    for repeat in [1, 6] {
        let mut subject = text(clamped(2), repeat);
        subject.children.push(
            text(Node::default(), 3)
                .with(P::Float(FloatSide::Right))
                .with(P::Width(Size::Px(23))),
        );
        subject.children.push(text(
            Node {
                element: Element::Span,
                ..Node::default()
            },
            2,
        ));
        assert_eq!(
            crate::generate::probe_refusal(&root(vec![subject])),
            Some("float-after-inline")
        );
    }
}

/// An atomic inline on the clamp's own line, narrow (the line goes on with
/// text) and wide (it fills the line). The browser reserves the ellipsis on
/// that line: with the narrow one it breaks the following text differently
/// (the inline box after it has 8 pieces in the capture where the solver
/// gave 7), so both shapes are refused by name.
#[test]
fn an_atomic_inline_on_the_clamped_line_is_refused_by_name() {
    for width in [11, 60] {
        let mut subject = clamped(1);
        subject.text = "XX ".into();
        subject.children = vec![
            Node::default()
                .with(P::Display(Display::InlineBlock))
                .with(P::Width(Size::Px(width)))
                .with(P::Height(Size::Px(9))),
            text(
                Node {
                    element: Element::Span,
                    ..Node::default()
                },
                3,
            ),
        ];
        let reading =
            crate::engine::read_for(super::inline::harness(), &root(vec![subject])).unwrap();
        assert_eq!(
            format!("{reading:?}"),
            r#"Refused("UnlinkedSolver(\"line-clamp-atomic-line\")")"#,
            "{width} px"
        );
    }
}

/// A clamp line in a run of lines that has a block sibling after it: the
/// browser ends the run's anonymous block there, which the solver does not
/// model, so the layout is refused by name.
#[test]
fn a_clamp_inside_an_anonymous_block_is_refused_by_name() {
    let mut subject = text(clamped(2), 3);
    subject.children.push(text(Node::default(), 1));
    let reading = crate::engine::read_for(super::inline::harness(), &root(vec![subject])).unwrap();
    assert_eq!(
        format!("{reading:?}"),
        r#"Refused("UnlinkedSolver(\"line-clamp-anonymous-block\")")"#
    );
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_clamp_controls_match_their_captures() {
    super::inline::browser_matches_capture("line-clamp", &clamps());
}

#[test]
fn clamped_boxes_lay_out_as_the_browser_does() {
    super::inline::matches_browser("line-clamp", &clamps());
}

/// Seed: the clamped box one unit taller, as an engine that ends it below its
/// last line would publish it; every control refuses it.
#[test]
fn seeded_clamped_height_is_refused_by_the_browser_capture() {
    let failures = super::inline::compare("line-clamp", &clamps(), |frames| {
        frames[1].as_mut().unwrap().rect[3] += 1;
    });
    assert_eq!(failures.len(), clamps().len());
}

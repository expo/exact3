//! A button's whole box past the generator's range: automatic sizes in both
//! axes, a block-level button whose content is wider and narrower than its
//! offer, content taller than a fixed height, a button without a baseline in
//! a line and in a baseline-aligned flex row, flex, grid and inline-flex
//! displays, and a positioned button with a positioned child. The browser
//! gives a button's text its own font, which the writers do not model, so
//! the controls' content is boxes.
use crate::{
    document::{Element, Node},
    property::{Extent, Length, Property as P, Size},
};
use exact_layout::{AlignItems, Display, FlexWrap, Position};

fn sized(width: u16, height: u16) -> Node {
    Node::default()
        .with(P::Width(Size::Px(width)))
        .with(P::Height(Size::Px(height)))
}

fn button(children: Vec<Node>) -> Node {
    Node {
        element: Element::Button,
        children,
        ..Node::default()
    }
}

fn root(children: Vec<Node>) -> Node {
    Node {
        children,
        text: String::new(),
        ..Node::default()
    }
    .with(P::Width(Size::Px(211)))
}

pub(super) fn buttons() -> Vec<(String, Node)> {
    let mut cases = Vec::new();
    for (width, height) in [(23, 9), (61, 17)] {
        cases.push((
            format!("inline-auto-{width}"),
            root(vec![
                Node {
                    text: "XX ".into(),
                    element: Element::Span,
                    ..Node::default()
                },
                button(vec![sized(width, height)]),
            ]),
        ));
        cases.push((
            format!("inline-fixed-{width}"),
            root(vec![button(vec![sized(width, height)])
                .with(P::Width(Size::Px(47)))
                .with(P::Height(Size::Px(13)))]),
        ));
    }
    for (width, offer) in [(37, 211), (263, 211)] {
        cases.push((
            format!("block-fit-{width}"),
            root(vec![
                button(vec![sized(width, 11), sized(width / 3, 5)])
                    .with(P::Display(Display::Block))
                    .with(P::MarginLeft(Length::Px(3))),
                sized(5, 4),
            ])
            .with(P::Width(Size::Px(offer))),
        ));
    }
    // An automatic-width flex or grid button in block flow fits its content
    // as a block button does, narrower and wider than its offer.
    for display in [Display::Flex, Display::Grid] {
        for (width, offer) in [(37, 211), (263, 211)] {
            cases.push((
                format!("fit-{display:?}-{width}"),
                root(vec![
                    button(vec![sized(width, 11), sized(width / 3, 5)])
                        .with(P::Display(display))
                        .with(P::MarginLeft(Length::Px(3))),
                    sized(5, 4),
                ])
                .with(P::Width(Size::Px(offer))),
            ));
        }
    }
    // Content that wraps between the offer with both inline margins taken
    // off once (80 px) and twice (60 px): three 25 px flex items. A line box
    // in a button takes the control font's strut, so the content is a
    // wrapping flex line, not inline boxes.
    for display in [Display::Block, Display::Flex] {
        let tiles: Vec<Node> = (0..3).map(|_| sized(25, 7)).collect();
        let content = match display {
            Display::Flex => tiles,
            _ => vec![Node {
                children: tiles,
                ..Node::default()
            }
            .with(P::Display(Display::Flex))
            .with(P::FlexWrap(FlexWrap::Wrap))],
        };
        let mut subject = button(content)
            .with(P::Display(display))
            .with(P::MarginLeft(Length::Px(10)))
            .with(P::MarginRight(Length::Px(10)));
        if display == Display::Flex {
            subject = subject.with(P::FlexWrap(FlexWrap::Wrap));
        }
        cases.push((
            format!("margins-{display:?}"),
            root(vec![subject]).with(P::Width(Size::Px(100))),
        ));
    }
    cases.push((
        "block-tall-content".into(),
        root(vec![button(vec![sized(30, 70)])
            .with(P::Display(Display::Block))
            .with(P::Height(Size::Px(40)))
            .with(P::PaddingTop(Extent::Px(4)))]),
    ));
    for display in [Display::Block, Display::Flex, Display::Grid] {
        cases.push((
            format!("flex-baseline-{display:?}"),
            root(vec![
                Node {
                    text: "XX".into(),
                    ..Node::default()
                },
                button(vec![sized(19, 7)])
                    .with(P::Display(display))
                    .with(P::Height(Size::Px(31))),
            ])
            .with(P::Display(Display::Flex))
            .with(P::AlignItems(AlignItems::Baseline)),
        ));
    }
    cases.push((
        "inline-flex".into(),
        root(vec![
            Node {
                text: "XX ".into(),
                element: Element::Span,
                ..Node::default()
            },
            button(vec![sized(19, 7), sized(11, 13)])
                .with(P::Display(Display::InlineFlex))
                .with(P::Height(Size::Px(29))),
        ]),
    ));
    cases.push((
        "positioned".into(),
        root(vec![button(vec![
            sized(17, 6),
            sized(5, 5)
                .with(P::Position(Position::Absolute))
                .with(P::Bottom(Length::Px(2)))
                .with(P::Right(Length::Px(3))),
        ])
        .with(P::Position(Position::Absolute))
        .with(P::Top(Length::Px(7)))])
        .with(P::Position(Position::Relative))
        .with(P::Height(Size::Px(50))),
    ));
    cases
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_button_box_controls_match_their_captures() {
    super::inline::browser_matches_capture("button-box", &buttons());
}

#[test]
fn button_boxes_lay_out_as_the_browser_does() {
    super::inline::matches_browser("button-box", &buttons());
}

/// Seed: every box below the root other than an inline box one unit
/// wider, a button among them; every control refuses it.
#[test]
fn seeded_button_width_is_refused_by_the_browser_capture() {
    let failures = super::inline::compare("button-box", &buttons(), |frames| {
        for frame in frames.iter_mut().skip(1).flatten() {
            if frame.pieces.is_none() {
                frame.rect[2] += 1;
            }
        }
    });
    assert_eq!(failures.len(), buttons().len());
}

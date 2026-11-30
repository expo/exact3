//! The static position of an absolutely positioned box in a right-to-left
//! block container, captured from the pinned browser: block- and
//! inline-level boxes (the display before blockification decides, CSS 2.2
//! §10.3.7), first, after text, after text that wraps or ends in a space,
//! after a float of either side, inside an inline box, before more text and
//! before a block, with automatic insets on one side and on both, under the
//! container's own `text-align`, and in a nested right-to-left static
//! parent inside a containing block of either direction.
use super::inline::{browser_matches_capture, compare, span};
use crate::{
    document::{Element, Node},
    property::{Border, Extent, Length, Property as P, Size},
};
use exact_layout::{ClearSide, Direction, FloatSide, Position, TextAlign};

pub(super) const STATIC: &str = "rtl-static-positions";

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

pub(super) fn static_positions() -> Vec<(String, Node)> {
    // What precedes the positioned box, and whether the box is the child of
    // the last of those (an inline box) rather than of the container.
    type Before = fn() -> (String, Vec<Node>, bool);
    let before: [(&str, Before); 11] = [
        ("nothing", || (String::new(), vec![], false)),
        ("text", || ("XX XX".into(), vec![], false)),
        ("two lines of text", || {
            ("XXXXX XXXXX XXXXX XXX".into(), vec![], false)
        }),
        ("text and a space", || ("XX XX ".into(), vec![], false)),
        ("a full line and a space", || {
            ("XXXXX XXXXX XXXXX ".into(), vec![], false)
        }),
        ("start float", || {
            let float = block(Size::Px(50), 20).with(P::Float(FloatSide::InlineStart));
            (String::new(), vec![float], false)
        }),
        ("end float", || {
            let float = block(Size::Px(50), 20).with(P::Float(FloatSide::InlineEnd));
            (String::new(), vec![float], false)
        }),
        ("float then text", || {
            let float = block(Size::Px(50), 20).with(P::Float(FloatSide::Left));
            (String::new(), vec![float, span("XX")], false)
        }),
        ("text in a span", || ("XX ".into(), vec![span("YYY")], true)),
        ("text in a bordered span", || {
            let bordered = span("YYY")
                .with(P::BorderLeft(Border(2)))
                .with(P::PaddingRight(Extent::Px(3)));
            ("XX ".into(), vec![bordered], true)
        }),
        ("text then an inline-level box", || {
            let atomic =
                block(Size::Px(20), 12).with(P::Display(exact_layout::Display::InlineBlock));
            ("XX".into(), vec![atomic], false)
        }),
    ];
    let insets: [(&str, Vec<P>); 4] = [
        ("both auto", vec![]),
        ("left 10px", vec![P::Left(Length::Px(10))]),
        ("right 10px", vec![P::Right(Length::Px(10))]),
        (
            "top 5px margins",
            vec![
                P::Top(Length::Px(5)),
                P::MarginLeft(Length::Px(3)),
                P::MarginRight(Length::Px(8)),
            ],
        ),
    ];
    let mut cases = Vec::new();
    for (before_name, content) in before {
        for element in [Element::Div, Element::Span] {
            for (inset_name, rules) in &insets {
                for (after_name, inline_after) in [("then a block", false), ("then text", true)] {
                    let owns: &[Option<Direction>] = if inline_after {
                        &[None]
                    } else {
                        &[None, Some(Direction::Ltr)]
                    };
                    for &own in owns {
                        let (text, mut children, into_span) = content();
                        let mut positioned = Node {
                            element,
                            ..Node::default()
                        }
                        .with(P::Position(Position::Absolute))
                        .with(P::Width(Size::Px(40)))
                        .with(P::Height(Size::Px(10)));
                        for rule in rules {
                            positioned.set(rule.clone());
                        }
                        if let Some(own) = own {
                            positioned.set(P::Direction(own));
                        }
                        match children.last_mut() {
                            Some(last) if into_span => last.children.push(positioned),
                            _ => children.push(positioned),
                        }
                        if inline_after {
                            children.push(span("ZZ"));
                        }
                        children.push(block(Size::Auto, 7));
                        let root = Node {
                            text,
                            children,
                            ..Node::default()
                        }
                        .with(P::Width(Size::Px(300)))
                        .with(P::PaddingLeft(Extent::Px(5)))
                        .with(P::PaddingRight(Extent::Px(17)))
                        .with(P::Position(Position::Relative))
                        .with(P::Direction(Direction::Rtl));
                        cases.push((
                            format!(
                                "{before_name} {} {inset_name} {} {after_name}",
                                element.tag(),
                                own.map_or("inherited", |_| "ltr"),
                            ),
                            root,
                        ));
                    }
                }
            }
        }
    }
    // The container's own alignment moves the line the box's place is on.
    for (before_name, content) in [before[0], before[1], before[5], before[7]] {
        for element in [Element::Div, Element::Span] {
            for (align_name, align) in [
                ("center", TextAlign::Center),
                ("end", TextAlign::End),
                ("left", TextAlign::Left),
            ] {
                for (inset_name, rules) in [&insets[0], &insets[3]] {
                    let (text, mut children, _) = content();
                    let mut positioned = Node {
                        element,
                        ..Node::default()
                    }
                    .with(P::Position(Position::Absolute))
                    .with(P::Width(Size::Px(40)))
                    .with(P::Height(Size::Px(10)));
                    for rule in rules {
                        positioned.set(rule.clone());
                    }
                    children.push(positioned);
                    children.push(block(Size::Auto, 7));
                    let root = Node {
                        text,
                        children,
                        ..Node::default()
                    }
                    .with(P::Width(Size::Px(301)))
                    .with(P::PaddingLeft(Extent::Px(5)))
                    .with(P::PaddingRight(Extent::Px(17)))
                    .with(P::Position(Position::Relative))
                    .with(P::TextAlign(align))
                    .with(P::Direction(Direction::Rtl));
                    cases.push((
                        format!(
                            "text-align {align_name} {before_name} {} {inset_name}",
                            element.tag()
                        ),
                        root,
                    ));
                }
            }
        }
    }
    // Nested: the static parent is a right-to-left block with unequal
    // margins and padding inside a containing block of either direction,
    // the positioned box first, after text, or after a cleared block.
    for outer in [Direction::Rtl, Direction::Ltr] {
        for (before_name, text, cleared) in [
            ("first", "", false),
            ("after text", "XXX", false),
            ("after cleared block", "", true),
        ] {
            for element in [Element::Div, Element::Span] {
                for (inset_name, rules) in &insets {
                    let mut positioned = Node {
                        element,
                        ..Node::default()
                    }
                    .with(P::Position(Position::Absolute))
                    .with(P::Width(Size::Px(40)))
                    .with(P::Height(Size::Px(10)));
                    for rule in rules {
                        positioned.set(rule.clone());
                    }
                    let mut children = vec![];
                    if cleared {
                        children.push(block(Size::Px(30), 15).with(P::Float(FloatSide::Right)));
                        children.push(block(Size::Px(20), 4).with(P::Clear(ClearSide::Both)));
                    }
                    children.push(positioned);
                    let middle = Node {
                        text: text.into(),
                        children,
                        ..Node::default()
                    }
                    .with(P::Width(Size::Px(200)))
                    .with(P::MarginLeft(Length::Px(19)))
                    .with(P::MarginRight(Length::Px(31)))
                    .with(P::PaddingLeft(Extent::Px(2)))
                    .with(P::PaddingRight(Extent::Px(13)))
                    .with(P::Direction(Direction::Rtl));
                    let root = parent(vec![middle])
                        .with(P::Width(Size::Px(300)))
                        .with(P::Position(Position::Relative))
                        .with(P::Direction(outer));
                    cases.push((
                        format!(
                            "nested {outer:?} {before_name} {} {inset_name}",
                            element.tag()
                        ),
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
fn browser_static_position_controls_match_their_capture() {
    browser_matches_capture(STATIC, &static_positions());
}

/// The controls a collapsible space decides. It ends a run before a
/// positioned box's place, which stays in the run its text began though a
/// block follows; or it ends a full line before a place, with text after
/// the box that wraps. The space is the line's trailing white space (CSS
/// Text 3 §4.1.3), the place being no content of the line.
#[cfg(debug_assertions)]
fn space_before_a_place() -> Vec<String> {
    let insets = ["both auto", "left 10px", "right 10px", "top 5px margins"];
    let mut names = Vec::new();
    for before in ["text and a space", "a full line and a space"] {
        for element in ["div", "span"] {
            for inset in insets {
                for own in ["inherited", "ltr"] {
                    names.push(format!("{before} {element} {inset} {own} then a block"));
                }
            }
        }
        if before == "a full line and a space" {
            for element in ["div", "span"] {
                for inset in insets {
                    names.push(format!("{before} {element} {inset} inherited then text"));
                }
            }
        }
    }
    names
}

#[test]
fn right_to_left_static_positions_match_the_browser() {
    let cases = static_positions();
    let differing: Vec<_> = compare(STATIC, &cases, |_| {});
    assert!(differing.is_empty(), "{differing:?}");
}

/// Seed: a frame that hands the text engine a positioned box's place as an
/// atomic inline with a fragment. Exactly the controls of
/// `space_before_a_place` turn, each at its paragraph's line or at the box
/// that ends its run.
#[cfg(debug_assertions)]
#[test]
fn seeded_block_rule_space_before_place_trails_is_refused() {
    use exact_layout_block::BlockRule;
    let cases = static_positions();
    let turned = super::seeds::omitting(STATIC, &cases, BlockRule::SpaceBeforePlaceTrails);
    let mut names: Vec<_> = turned.iter().map(|(name, _)| name.clone()).collect();
    let mut expected = space_before_a_place();
    names.sort();
    expected.sort();
    assert_eq!(names, expected);
    for (name, result) in &turned {
        let edge = result.difference.as_ref().unwrap();
        // The box that ends its run moves, or the line it stands on.
        assert!(
            matches!((edge.node, edge.edge), (0, "line-x") | (1, "x")),
            "{name}"
        );
    }
}

/// Seed: a frame that places every positioned box as a block-level one,
/// whatever its display before blockification.
#[cfg(debug_assertions)]
#[test]
fn seeded_block_rule_inline_static_position_is_refused() {
    use exact_layout_block::BlockRule;
    let cases = static_positions();
    let turned = super::seeds::omitting(STATIC, &cases, BlockRule::InlineStaticPosition);
    println!(
        "{} of {} static-position controls turn",
        turned.len(),
        cases.len()
    );
    assert_eq!(turned.len(), 132);
    super::seeds::turns(
        &turned,
        "text span both auto inherited then a block",
        1,
        "x",
    );
    super::seeds::turns(
        &turned,
        "start float span both auto inherited then a block",
        2,
        "x",
    );
    super::seeds::turns(&turned, "text-align center nothing span both auto", 1, "x");
}

/// Seed: a frame that gives a line of only positioned boxes' places a
/// line box's height.
#[cfg(debug_assertions)]
#[test]
fn seeded_block_rule_placeholder_phantom_line_is_refused() {
    use exact_layout_block::BlockRule;
    let cases = static_positions();
    let turned = super::seeds::omitting(STATIC, &cases, BlockRule::PlaceholderPhantomLine);
    println!(
        "{} of {} static-position controls turn",
        turned.len(),
        cases.len()
    );
    assert_eq!(turned.len(), 52);
    super::seeds::turns(
        &turned,
        "nothing span both auto inherited then a block",
        0,
        "height",
    );
}

/// Seed: a frame that starts every block-level positioned box on a line
/// below that line. A box that follows a full line and a space then starts
/// one line lower than its capture has it.
#[cfg(debug_assertions)]
#[test]
fn seeded_block_rule_block_static_position_on_line_is_refused() {
    use exact_layout_block::BlockRule;
    let cases = static_positions();
    let name = "a full line and a space div both auto inherited then text";
    let (_, node) = cases.iter().find(|(case, _)| case == name).unwrap();
    let (expected, _) = super::seeds::frames(STATIC, &cases, node);
    let actual = super::seeds::frames_omitting(node, BlockRule::BlockStaticPositionOnLine);
    assert_eq!(expected[1].as_ref().unwrap().rect[1], 0);
    assert_eq!(actual[1].as_ref().unwrap().rect[1], 16 * 64);
}

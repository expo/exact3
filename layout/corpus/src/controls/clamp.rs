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
    for percent in [4, 60] {
        for definite in [false, true] {
            let paragraph = text(clamped(1), 4).with(P::Height(Size::Percent(percent)));
            let mut container = root(vec![paragraph]);
            if definite {
                container = container.with(P::Height(Size::Px(200)));
            }
            cases.push((
                format!("percentage-height-{percent}-definite-{definite}"),
                container,
            ));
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
    for limit in [1, 2] {
        let image = Node {
            element: Element::image(11, 9),
            ..Node::default()
        };
        let mut subject = clamped(limit).with(P::WhiteSpace(WhiteSpace::Pre));
        subject.text = "aa\n".into();
        subject.children = vec![
            image.clone(),
            Node {
                element: Element::Span,
                text: "\naa\naa".into(),
                ..Node::default()
            }
            .with(P::Display(Display::Contents)),
        ];
        cases.push((
            format!("image-on-line-two-limit-{limit}"),
            root(vec![subject]),
        ));
        cases.push((
            format!("image-after-paragraph-limit-{limit}"),
            root(vec![
                text(clamped(limit), 4),
                image.with(P::Display(Display::Block)),
            ]),
        ));
    }
    for width in [37, 51, 61] {
        for limit in [1, 2] {
            for words in [4, 8] {
                for image_first in [false, true] {
                    let subject = image_and_text(width, limit, words, image_first);
                    cases.push((
                        format!(
                            "image-first-{image_first}-width-{width}-limit-{limit}-words-{words}"
                        ),
                        root(vec![subject, Node::default().with(P::Height(Size::Px(1)))]),
                    ));
                }
            }
        }
    }
    cases
}

fn image_and_text(width: u16, limit: u8, words: usize, image_first: bool) -> Node {
    let mut subject = clamped(limit)
        .with(P::Width(Size::Px(width)))
        .with(P::LineHeight(12));
    let image = Node {
        element: Element::image(11, 9),
        ..Node::default()
    }
    .with(P::VerticalAlign(crate::property::Vertical::Top));
    let text = vec!["aa"; words].join(" ");
    if image_first {
        subject.children = vec![
            image,
            Node {
                element: Element::Span,
                text: format!(" {text}"),
                ..Node::default()
            }
            .with(P::Display(Display::Contents)),
        ];
    } else {
        subject.text = format!("{text} ");
        subject.children = vec![image];
    }
    subject
}

#[test]
fn a_leading_image_refuses_a_cut_through_its_following_text() {
    for width in [42, 50] {
        let subject = image_and_text(width, 1, 8, true);
        let reading =
            crate::engine::read_for(super::inline::harness(), &root(vec![subject])).unwrap();
        assert_eq!(
            format!("{reading:?}"),
            r#"Refused("UnlinkedSolver(\"line-clamp-atomic-line\")")"#
        );
    }
    let mut wrapped = image_and_text(61, 1, 8, true);
    wrapped.children[1].set(P::Display(Display::Inline));
    let reading = crate::engine::read_for(super::inline::harness(), &root(vec![wrapped])).unwrap();
    assert_eq!(
        format!("{reading:?}"),
        r#"Refused("UnlinkedSolver(\"line-clamp-atomic-line\")")"#
    );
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

fn mixed_spellings() -> Vec<(String, Node)> {
    let mut rows = Vec::new();
    for limit in [1, 3] {
        for standard in [2, 5] {
            for first in [false, true] {
                let mut subject = text(clamped(limit), 8);
                let declaration = P::Clamp(NonZeroU8::new(standard).unwrap());
                if first {
                    subject.properties.insert(0, declaration);
                } else {
                    subject.set(declaration);
                }
                rows.push((
                    format!("legacy {limit} standard {standard} first {first}"),
                    root(vec![subject]),
                ));
            }
        }
    }
    rows
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_clamp_spellings_together() {
    super::inline::browser_matches_capture("clamp-spellings", &mixed_spellings());
}

#[test]
fn the_browser_uses_the_legacy_limit_in_either_declaration_order() {
    super::inline::matches_browser("clamp-spellings", &mixed_spellings());
}

/// Project the authored contexts of the parity capture onto the layout tree.
/// Text following an element uses a boxless run. A forced break between these
/// words is a preserved line feed, with the same soft wraps on either side.
fn context_document(name: &str, limited: bool) -> (Node, usize) {
    use crate::property::{ColumnCount, ColumnFill, Justify, Place, Vertical};
    let fields: Vec<_> = name.split('/').collect();
    let [context, overflow, position, words, limit, width] = fields[..] else {
        panic!("{name}")
    };
    let width: u16 = width.parse().unwrap();
    let limit: NonZeroU8 = limit.parse().unwrap();
    let words: usize = words.parse().unwrap();
    let columns = P::ColumnCount(ColumnCount(NonZeroU8::new(2).unwrap()));
    let gap = P::ColumnGap(Extent::Px(0));
    let mut outer = Node::default().with(P::Width(Size::Px(if context == "columns" {
        2 * width
    } else {
        width
    })));
    match context {
        "columns" => {
            outer = outer
                .with(columns.clone())
                .with(gap.clone())
                .with(P::Height(Size::Px(360)))
                .with(P::ColumnFill(ColumnFill::Auto))
        }
        "flex-item" => {
            outer = outer
                .with(P::Display(Display::Flex))
                .with(P::FlexDirection(exact_layout::FlexDirection::Column))
                .with(P::AlignItems(AlignItems::Start))
        }
        "grid-item" => {
            outer = outer
                .with(P::Display(Display::Grid))
                .with(P::JustifyItems(Justify::Position {
                    place: Place::Start,
                    safe: false,
                }))
        }
        _ => (),
    }
    let mut subject = Node::default()
        .with(P::Width(Size::Px(width)))
        .with(P::FontSize(10))
        .with(P::LineHeight(12));
    match context {
        "flex-box" => subject.set(P::Display(Display::Flex)),
        "grid-box" => subject.set(P::Display(Display::Grid)),
        "scroll-box" => subject.set(P::Overflow(Overflow::Auto)),
        "column-box" => subject = subject.with(columns).with(gap),
        _ => (),
    }
    if limited && !matches!(context, "flex-box" | "grid-box" | "scroll-box") {
        subject = subject
            .with(P::LegacyBox("-webkit-box"))
            .with(P::LegacyVertical("vertical"))
            .with(P::LegacyClamp(limit));
        if overflow == "hidden" {
            subject.set(P::Overflow(Overflow::Hidden))
        }
    }
    if context == "float" {
        subject.children.push(
            super::inline::span("")
                .with(P::Float(FloatSide::Left))
                .with(P::Width(Size::Px(14)))
                .with(P::Height(Size::Px(29))),
        );
    }
    let image = Node {
        element: Element::EmptyImage,
        ..Node::default()
    }
    .with(P::Width(Size::Px(11)))
    .with(P::Height(Size::Px(9)))
    .with(P::VerticalAlign(Vertical::Top));
    let index = match position {
        "start" => 0,
        "end" | "sibling" => words,
        "limit-line" => usize::from(limit.get() - 1),
        _ => panic!("{name}"),
    };
    let separator = if position == "limit-line" {
        subject.set(P::WhiteSpace(WhiteSpace::PreLine));
        "\n"
    } else {
        " "
    };
    let run = |n: usize| vec!["aa"; n].join(separator);
    let mut before = run(index);
    if index > 0 && position != "sibling" {
        before.push_str(separator);
    }
    if subject.children.is_empty() {
        subject.text = before;
    } else if !before.is_empty() {
        subject
            .children
            .push(super::inline::span(&before).with(P::Display(Display::Contents)));
    }
    let image_index = subject.count() + 1;
    if position == "sibling" {
        outer.children.extend([subject, image]);
    } else {
        subject.children.push(image);
        if index < words {
            subject.children.push(
                super::inline::span(&format!("{separator}{}", run(words - index)))
                    .with(P::Display(Display::Contents)),
            );
        }
        outer.children.push(subject);
    }
    outer
        .children
        .push(Node::default().with(P::Height(Size::Px(1))));
    (outer, image_index)
}

fn replay_contexts(mut seed: impl FnMut(&str, bool, usize, &mut crate::engine::Reading)) {
    use crate::engine::{read_seeded_for, Seeds};
    let differing = compare_clamp_contexts(|name, limited, image, document| {
        let seeds = Seeds {
            source_lines: Some(Default::default()),
            ..Default::default()
        };
        let mut reading = read_seeded_for(super::inline::harness(), document, seeds).unwrap();
        seed(name, limited, image, &mut reading);
        reading
    });
    let awaited: Vec<_> = include_str!("clamp-awaited.tsv").lines().skip(1).collect();
    assert_eq!(differing, awaited, "changed clamp-context differences");
}

#[test]
fn replay_measured_clamp_contexts() {
    replay_contexts(|_, _, _, _| {});
}

#[test]
#[should_panic(expected = "changed clamp-context differences")]
fn one_more_clamp_context_differing_is_refused() {
    replay_contexts(|name, limited, _, reading| {
        if limited && name == "block/hidden/start/4/1/37" {
            let crate::engine::Reading::Frames(frames) = reading else {
                panic!("expected frames")
            };
            frames[1].as_mut().unwrap().rect[3] += 1;
        }
    });
}

#[test]
#[should_panic(expected = "changed clamp-context differences")]
fn one_awaited_clamp_context_agreeing_is_refused() {
    replay_contexts(|name, limited, image, reading| {
        if limited && name == "float/visible/sibling/4/1/37" {
            let crate::engine::Reading::Frames(frames) = reading else {
                panic!("expected frames")
            };
            frames[image].as_mut().unwrap().rect[0] = 0;
        }
    });
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_binds_the_projected_clamp_contexts() {
    let mut browser = crate::browser::Browser::start_for(super::inline::harness()).unwrap();
    let differing = compare_clamp_contexts(|_, _, _, document| {
        crate::engine::Reading::Frames(browser.capture(&[document]).unwrap().pop().unwrap())
    });
    assert!(differing.is_empty(), "{differing:?}");
}

fn compare_clamp_contexts(
    mut layout: impl FnMut(&str, bool, usize, &Node) -> crate::engine::Reading,
) -> Vec<String> {
    use crate::engine::Reading;
    let table = include_str!("../../../parity/replaced-clamp-contexts.tsv");
    let rows = table.lines().filter(|r| !r.starts_with('#'));
    assert_eq!(rows.clone().count(), 576, "measured clamp-context pairs");
    let mut differing = Vec::new();
    for row in rows {
        let v: Vec<_> = row.split('\t').collect();
        let name = v[0];
        let mut draws = Vec::new();
        for (limited, at) in [(true, 3), (false, 6)] {
            let (document, image) = context_document(name, limited);
            let reading = layout(name, limited, image, &document);
            let want: [f64; 4] = serde_json::from_str(v[at + 1]).unwrap();
            let want = (
                v[at].parse::<f64>().unwrap(),
                want,
                v[at + 2].parse::<f64>().unwrap(),
            );
            let got = match &reading {
                Reading::Frames(frames) => frames[1]
                    .as_ref()
                    .zip(frames[image].as_ref())
                    .zip(frames.last().unwrap().as_ref())
                    .map(|((p, img), after)| {
                        (
                            f64::from(p.rect[3]) / 64.,
                            img.rect.map(|u| f64::from(u) / 64.),
                            f64::from(after.rect[1]) / 64.,
                        )
                    }),
                _ => None,
            };
            if got != Some(want) {
                let draw = if limited { "limited" } else { "control" };
                draws.push(draw);
                println!(
                    "{name} {draw}: expected {want:?}, got {}",
                    got.map_or_else(|| format!("{reading:?}"), |g| format!("{g:?}"))
                );
            }
        }
        if !draws.is_empty() {
            differing.push(format!("{name}\t{}", draws.join(" ")));
        }
    }
    differing.sort();
    differing
}

//! The static position of an absolutely positioned child of a right-to-left
//! grid container (CSS Grid 2 §10.2, CSS Position 3 §3.5.2): the grid's
//! content box, or the grid area its placement names where the grid is its
//! containing block, under each self-alignment, with signed margins, a box
//! wider than its area and text of either direction.
use super::inline::{browser_matches_capture, compare};
use crate::{
    document::Node,
    geometry::Frames,
    property::{
        Border, Breadth, Extent, Justify, JustifySelf, Length, Line, Place, Property as P, Size,
        Template, Track,
    },
};
use exact_layout::{AlignSelf, Direction, Display, JustifyContent, Position};
use std::cell::Cell;

const FAMILY: &str = "grid-rtl-static-position";
/// Controls the seed turns that reads the rectangle from the physical
/// left, and the rounding controls the rectangle-alone seed turns.
#[cfg(debug_assertions)]
const FROM_START: usize = 184;
const ALONE: usize = 176;

fn place(place: Place, safe: bool) -> JustifySelf {
    JustifySelf::Justify(Justify::Position { place, safe })
}

fn alignments() -> Vec<(&'static str, JustifySelf, AlignSelf)> {
    let auto = AlignSelf::Auto;
    vec![
        ("auto", JustifySelf::Auto, auto),
        ("stretch", JustifySelf::Justify(Justify::Stretch), auto),
        ("start", place(Place::Start, false), auto),
        ("end", place(Place::End, false), auto),
        ("center", place(Place::Center, false), auto),
        ("self-start", place(Place::SelfStart, false), auto),
        ("self-end", place(Place::SelfEnd, false), auto),
        ("left", place(Place::Left, false), auto),
        ("right", place(Place::Right, false), auto),
        ("safe end", place(Place::End, true), auto),
        ("block start", JustifySelf::Auto, AlignSelf::Start),
        ("block end", JustifySelf::Auto, AlignSelf::End),
        ("block center", JustifySelf::Auto, AlignSelf::Center),
        (
            "center both",
            place(Place::Center, false),
            AlignSelf::Center,
        ),
        ("end both", place(Place::End, false), AlignSelf::End),
    ]
}

fn areas() -> Vec<(&'static str, Vec<P>)> {
    let line = Line::line;
    vec![
        ("no area", vec![]),
        ("column 2 / auto", vec![P::GridColumnStart(line(2))]),
        ("column auto / 3", vec![P::GridColumnEnd(line(3))]),
        (
            "column 2 / 4",
            vec![P::GridColumnStart(line(2)), P::GridColumnEnd(line(4))],
        ),
        (
            "row 2 / 3",
            vec![P::GridRowStart(line(2)), P::GridRowEnd(line(3))],
        ),
        (
            "column 3 / 4 row 1 / 2",
            vec![
                P::GridColumnStart(line(3)),
                P::GridColumnEnd(line(4)),
                P::GridRowStart(line(1)),
                P::GridRowEnd(line(2)),
            ],
        ),
        (
            "column 5 / 7",
            vec![P::GridColumnStart(line(5)), P::GridColumnEnd(line(7))],
        ),
    ]
}

fn shapes(container: Direction) -> Vec<(&'static str, Node)> {
    let sized = |width| {
        Node::default()
            .with(P::Width(width))
            .with(P::Height(Size::Px(17)))
    };
    let other = match container {
        Direction::Ltr => Direction::Rtl,
        Direction::Rtl => Direction::Ltr,
    };
    vec![
        ("23.17px", sized(Size::Units(23 * 64 + 11))),
        (
            "signed margins",
            sized(Size::Px(23))
                .with(P::MarginLeft(Length::Px(5)))
                .with(P::MarginRight(Length::Px(-3)))
                .with(P::MarginTop(Length::Px(2)))
                .with(P::MarginBottom(Length::Px(1))),
        ),
        (
            "text of the other direction",
            Node {
                text: "XX X".into(),
                ..Node::default()
            }
            .with(P::Direction(other))
            .with(P::MarginRight(Length::Px(4))),
        ),
        ("97px wide", sized(Size::Px(97))),
    ]
}

/// A padded, bordered grid of three columns and two rows wider than its
/// tracks, holding one in-flow item and the positioned child, inside a
/// padded relative block.
fn document(
    outer: Direction,
    direction: Direction,
    position: Position,
    content: JustifyContent,
    child: Node,
) -> Node {
    document_in(outer, direction, position, content, 0, child)
}

/// The same document with `odd` sixty-fourths more on the grid's width and
/// height and on its second column and row, so that the content box, the
/// padding box and each area that holds those tracks are an odd count wide
/// and tall.
fn document_in(
    outer: Direction,
    direction: Direction,
    position: Position,
    content: JustifyContent,
    odd: u16,
    child: Node,
) -> Node {
    let length = |px: u16| Extent::Units(px * 64 + odd);
    let grid = Node {
        children: vec![Node::default(), child.with(P::Position(Position::Absolute))],
        ..Node::default()
    }
    .with(P::Display(Display::Grid))
    .with(P::Direction(direction))
    .with(P::Position(position))
    .with(P::JustifyContent(content))
    .with(P::Width(Size::Units(260 * 64 + odd)))
    .with(P::Height(Size::Units(90 * 64 + odd)))
    .with(P::GridColumns(Template::tracks(vec![
        Track::fixed(40),
        Track::Breadth(Breadth::length(length(60))),
        Track::fixed(51),
    ])))
    .with(P::GridRows(Template::tracks(vec![
        Track::fixed(30),
        Track::Breadth(Breadth::length(length(21))),
    ])))
    .with(P::ColumnGap(Extent::Px(4)))
    .with(P::RowGap(Extent::Px(6)))
    .with(P::PaddingTop(Extent::Px(7)))
    .with(P::PaddingRight(Extent::Px(11)))
    .with(P::PaddingBottom(Extent::Px(5)))
    .with(P::PaddingLeft(Extent::Px(13)))
    .with(P::BorderTop(Border(2)))
    .with(P::BorderRight(Border(3)))
    .with(P::BorderBottom(Border(1)))
    .with(P::BorderLeft(Border(4)));
    Node {
        children: vec![grid],
        ..Node::default()
    }
    .with(P::Direction(outer))
    .with(P::Position(Position::Relative))
    .with(P::Width(Size::Px(400)))
    .with(P::PaddingLeft(Extent::Px(9)))
    .with(P::PaddingRight(Extent::Px(14)))
    .with(P::PaddingTop(Extent::Px(6)))
    .with(P::FontSize(10))
    .with(P::LineHeight(12))
}

fn aligned(mut child: Node, rules: &[P], justify: JustifySelf, align: AlignSelf) -> Node {
    for rule in rules {
        child.set(rule.clone());
    }
    child
        .with(P::JustifySelf(justify))
        .with(P::AlignSelf(align))
}

pub(super) fn controls() -> Vec<(String, Node)> {
    use Direction::{Ltr, Rtl};
    let mut cases = Vec::new();
    let normal = JustifyContent::Normal;
    // The grid is the containing block: every area, alignment and shape.
    for (area, rules) in areas() {
        for (alignment, justify, align) in alignments() {
            for (shape, child) in shapes(Rtl) {
                let child = aligned(child, &rules, justify, align);
                cases.push((
                    format!("Rtl containing, {area}, {alignment}, {shape}"),
                    document(Rtl, Rtl, Position::Relative, normal, child),
                ));
            }
        }
    }
    // A static grid: the outer block is the containing block and the grid's
    // content box the static rectangle, whatever the placement says.
    for (area, rules) in [areas().remove(0), areas().remove(3)] {
        for (alignment, justify, align) in alignments() {
            for (shape, child) in shapes(Rtl) {
                let child = aligned(child, &rules, justify, align);
                cases.push((
                    format!("Rtl static, {area}, {alignment}, {shape}"),
                    document(Rtl, Rtl, Position::Static, normal, child),
                ));
            }
        }
    }
    // The left-to-right mirror of both.
    for position in [Position::Relative, Position::Static] {
        for (area, rules) in [areas().remove(0), areas().remove(3)] {
            for (alignment, justify, align) in alignments() {
                for (shape, child) in [shapes(Ltr).remove(0), shapes(Ltr).remove(2)] {
                    let child = aligned(child, &rules, justify, align);
                    cases.push((
                        format!("Ltr {position:?}, {area}, {alignment}, {shape}"),
                        document(Ltr, Ltr, position, normal, child),
                    ));
                }
            }
        }
    }
    // The grid's direction against its parent's, aligned tracks, and one
    // inset set beside an automatic axis.
    for (outer, direction) in [(Ltr, Rtl), (Rtl, Ltr)] {
        for position in [Position::Relative, Position::Static] {
            for content in [normal, JustifyContent::Center, JustifyContent::End] {
                for (alignment, justify, align) in [
                    alignments().remove(0),
                    alignments().remove(3),
                    alignments().remove(13),
                ] {
                    for (inset, rule) in [
                        ("no inset", None),
                        ("top 3px", Some(P::Top(Length::Px(3)))),
                        ("left 5px", Some(P::Left(Length::Px(5)))),
                        ("right 5px", Some(P::Right(Length::Px(5)))),
                    ] {
                        let (_, mut child) = shapes(direction).remove(0);
                        if let Some(rule) = rule {
                            child.set(rule);
                        }
                        let rules = areas().remove(3).1;
                        let child = aligned(child, &rules, justify, align);
                        cases.push((
                            format!(
                                "{direction:?} in {outer:?} {position:?}, {content:?} tracks, {alignment}, {inset}"
                            ),
                            document(outer, direction, position, content, child),
                        ));
                    }
                }
            }
        }
    }
    cases.extend(rounding().into_iter().map(|(_, name, node)| (name, node)));
    cases
}

/// What a rounding control varies that the seed reads.
#[derive(Clone, Copy)]
struct Round {
    direction: Direction,
    contains: bool,
    odd: i32,
    area: bool,
    centre: bool,
    safe: bool,
}

/// Centring to the sixty-fourth: static rectangles and boxes of odd and even
/// counts, a box wider than its area, and one wider than the largest space
/// centred on its static position in the containing block, with the grid's
/// direction with and against its containing block's.
fn rounding() -> Vec<(Round, String, Node)> {
    use Direction::{Ltr, Rtl};
    let mut cases = Vec::new();
    let normal = JustifyContent::Normal;
    for outer in [Ltr, Rtl] {
        for direction in [Ltr, Rtl] {
            for position in [Position::Relative, Position::Static] {
                for odd in [0, 1] {
                    for (area, rules) in [
                        ("no area", vec![]),
                        (
                            "column 2 / 4 row 2 / 3",
                            vec![
                                P::GridColumnStart(Line::line(2)),
                                P::GridColumnEnd(Line::line(4)),
                                P::GridRowStart(Line::line(2)),
                                P::GridRowEnd(Line::line(3)),
                            ],
                        ),
                    ] {
                        for (shape, width, height) in [
                            ("odd box", 23 * 64 + 11, 17 * 64 + 1),
                            ("even box", 23 * 64 + 12, 17 * 64),
                            ("odd box wider than its area", 137 * 64 + 1, 31 * 64 + 1),
                            ("odd box wider than the grid", 270 * 64 + 1, 17 * 64 + 1),
                            (
                                "odd box wider than the centred space",
                                331 * 64 + 1,
                                17 * 64 + 1,
                            ),
                        ] {
                            for (alignment, at, block) in [
                                ("center", Place::Center, AlignSelf::Center),
                                ("end", Place::End, AlignSelf::End),
                            ] {
                                // An end position rounds nothing: one parity
                                // and the boxes that can overflow.
                                if at == Place::End && (odd == 1 || shape == "even box") {
                                    continue;
                                }
                                for safe in [false, true] {
                                    let child = Node::default()
                                        .with(P::Width(Size::Units(width)))
                                        .with(P::Height(Size::Units(height)));
                                    let child = aligned(child, &rules, place(at, safe), block);
                                    let round = Round {
                                        direction,
                                        contains: position == Position::Relative,
                                        odd: odd.into(),
                                        area: !rules.is_empty(),
                                        centre: at == Place::Center,
                                        safe,
                                    };
                                    cases.push((
                                        round,
                                        format!(
                                            "{direction:?} in {outer:?} {position:?}, {odd} odd, {area}, {shape}, {alignment}, safe {safe}"
                                        ),
                                        document_in(outer, direction, position, normal, odd, child),
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    cases
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_grid_rtl_static_position_matches_its_capture() {
    browser_matches_capture(FAMILY, &controls());
}

/// Controls the containing block decides: the grid is static, so the outer
/// block resolves the child's static position, and the answer depends on
/// that block's padding box or inline direction. They are a centred odd box
/// under a containing block of the other direction, and a box wider than
/// the space its containing block leaves it.
#[cfg(debug_assertions)]
fn decided_by_the_containing_block(name: &str) -> bool {
    let has = |part: &str| name.contains(part);
    let mirrored = has("Ltr in Rtl") || has("Rtl in Ltr");
    let widest = has("wider than the centred space");
    if !has(" Static, ") {
        false
    } else if has(" tracks, center both, ") {
        has("no inset") || has("top 3px")
    } else if has(", center, safe ") && mirrored {
        !has("even box") && !(widest && has("safe false"))
    } else {
        widest && !mirrored && (has(", center, safe ") || has(", end, safe true"))
    }
}

#[test]
fn grid_rtl_static_position_matches_the_browser() {
    let cases = controls();
    let differing: Vec<_> = compare(FAMILY, &cases, |_| {});
    assert!(differing.is_empty(), "{differing:?}");
}

/// Seed: a block frame that resolves an exported static position as the
/// grid would have to, in an unbounded space that runs the grid's way.
/// Exactly the controls of `decided_by_the_containing_block` turn, each at
/// the positioned child.
#[cfg(debug_assertions)]
#[test]
fn seeded_block_rule_static_position_in_containing_block_is_refused() {
    use exact_layout_block::BlockRule;
    let cases = controls();
    let turned = super::seeds::omitting(FAMILY, &cases, BlockRule::StaticPositionInContainingBlock);
    let names: Vec<_> = turned.iter().map(|(name, _)| name.as_str()).collect();
    let expected: Vec<_> = cases
        .iter()
        .map(|(name, _)| name.as_str())
        .filter(|name| decided_by_the_containing_block(name))
        .collect();
    assert_eq!(expected.len(), 88);
    assert_eq!(names, expected);
    for (name, result) in &turned {
        assert_eq!(result.difference.as_ref().unwrap().node, 3, "{name}");
    }
}

/// Seed: a containing block that reads an exported static rectangle from
/// the physical left, as a left-to-right grid states it. The rule is left
/// out where it is applied, so only a right-to-left static grid's child
/// can move, and it moves at its inline position.
#[cfg(debug_assertions)]
#[test]
fn seeded_block_rule_static_rectangle_from_its_start_is_refused() {
    use exact_layout_block::BlockRule;
    let cases = controls();
    let turned = super::seeds::omitting(FAMILY, &cases, BlockRule::StaticRectangleFromItsStart);
    println!("{} of {} controls turn", turned.len(), cases.len());
    for (name, result) in &turned {
        let difference = result.difference.as_ref().unwrap();
        assert_eq!((difference.node, difference.edge), (3, "x"), "{name}");
        assert!(
            name.contains("Rtl in ") || name.starts_with("Rtl static"),
            "{name}"
        );
    }
    assert_eq!(turned.len(), FROM_START);
}

/// The rule of this family removed from the solver's frames: the box
/// aligned in its static rectangle alone, spare space halved from the grid's
/// own start in each axis and `safe` judged against that rectangle, where
/// the solver aligns it in the space its containing block leaves around the
/// static position.
fn rectangle_alone(round: Round, frames: &mut Frames) {
    let px = |n: i32| n * 64;
    let grid = frames[1].as_ref().unwrap().rect;
    let child = &mut frames[3].as_mut().unwrap().rect;
    let content = [
        grid[0] + px(17),
        grid[1] + px(9),
        grid[2] - px(31),
        grid[3] - px(15),
    ];
    let [left, top, width, height] = match (round.contains, round.area) {
        (false, _) => content,
        (true, false) => [
            grid[0] + px(4),
            grid[1] + px(2),
            grid[2] - px(7),
            grid[3] - px(3),
        ],
        (true, true) => {
            let width = px(115) + round.odd;
            let left = match round.direction {
                Direction::Ltr => content[0] + px(44),
                Direction::Rtl => content[0] + content[2] - px(44) - width,
            };
            [left, content[1] + px(36), width, px(21) + round.odd]
        }
    };
    let free = width - child[2];
    let inline = match round.centre {
        _ if round.safe && free < 0 => 0,
        true => free / 2,
        false => free,
    };
    child[0] = match round.direction {
        Direction::Ltr => left + inline,
        Direction::Rtl => left + width - inline - child[2],
    };
    if round.centre {
        child[1] = top + (height - child[3]) / 2;
    }
}

/// Seed: `rectangle_alone` on every rounding control. The controls that
/// turn are the ones this family's rule matched.
#[test]
fn seeded_alignment_in_the_static_rectangle_alone_is_refused() {
    let cases = controls();
    let rounds = rounding();
    let first = cases.len() - rounds.len();
    let at = Cell::new(0_usize);
    let differing = compare(FAMILY, &cases, |frames| {
        let index = at.replace(at.get() + 1);
        if let Some(round) = index.checked_sub(first) {
            rectangle_alone(rounds[round].0, frames);
        }
    });
    let turned: Vec<_> = differing.iter().map(|(name, _)| name.as_str()).collect();
    println!(
        "{} of {} rounding controls turn",
        turned.len(),
        rounds.len()
    );
    for (position, kind) in [
        ("Relative", "odd box, center, safe false"),
        ("Relative", "odd box wider than its area, center, safe true"),
        ("Static", "odd box wider than the grid, center, safe true"),
        ("Static", "odd box wider than the grid, end, safe true"),
    ] {
        let turns = |name: &&str| name.contains(position) && name.ends_with(kind);
        assert!(turned.iter().any(turns), "{position}, {kind}");
    }
    assert_eq!(turned.len(), ALONE);
}

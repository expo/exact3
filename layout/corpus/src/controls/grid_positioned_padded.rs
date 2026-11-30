//! An absolutely positioned child whose containing block is a grid
//! container with padding and borders (CSS Grid 2 §10.1): the grid area its
//! placement names, a line on one side and the padding edge on the other,
//! or the whole padding box, with insets set and automatic, sizes fixed,
//! automatic and percentages of the area, and automatic margins.
use super::inline::{browser_matches_capture, compare, matches_browser};
use crate::{
    document::Node,
    property::{Border, Extent, Length, Line, Property as P, Size, Template, Track},
};
use exact_layout::{AlignContent, Direction, Display, JustifyContent, Position};
use std::cell::Cell;

const FAMILY: &str = "grid-positioned-padded";

fn placements() -> Vec<(&'static str, Vec<P>)> {
    let line = Line::line;
    vec![
        ("no area", vec![]),
        (
            "column 2 / 3",
            vec![P::GridColumnStart(line(2)), P::GridColumnEnd(line(3))],
        ),
        ("column 2 / auto", vec![P::GridColumnStart(line(2))]),
        ("column auto / 3", vec![P::GridColumnEnd(line(3))]),
        (
            "column 1 / -1 row 2 / 3",
            vec![
                P::GridColumnStart(line(1)),
                P::GridColumnEnd(line(-1)),
                P::GridRowStart(line(2)),
                P::GridRowEnd(line(3)),
            ],
        ),
        (
            "column 2 / span 2 row auto / 2",
            vec![
                P::GridColumnStart(line(2)),
                P::GridColumnEnd(Line::span(2)),
                P::GridRowEnd(line(2)),
            ],
        ),
        (
            "column 4 / 6 row 2 / auto",
            vec![
                P::GridColumnStart(line(4)),
                P::GridColumnEnd(line(6)),
                P::GridRowStart(line(2)),
            ],
        ),
    ]
}

fn insets() -> Vec<(&'static str, Vec<P>)> {
    let px = Length::Px;
    vec![
        ("no inset", vec![]),
        ("left 5px top 3px", vec![P::Left(px(5)), P::Top(px(3))]),
        (
            "right 7px bottom 4px",
            vec![P::Right(px(7)), P::Bottom(px(4))],
        ),
        ("left 5px right 7px", vec![P::Left(px(5)), P::Right(px(7))]),
        ("top 3px bottom 4px", vec![P::Top(px(3)), P::Bottom(px(4))]),
        (
            "every inset",
            vec![
                P::Left(px(5)),
                P::Right(px(7)),
                P::Top(px(3)),
                P::Bottom(px(4)),
            ],
        ),
        (
            "left 10% top 25% right -6px",
            vec![
                P::Left(Length::Percent(10)),
                P::Top(Length::Percent(25)),
                P::Right(px(-6)),
            ],
        ),
    ]
}

fn sizes() -> Vec<(&'static str, Node)> {
    vec![
        (
            "23.17px by 17px",
            Node::default()
                .with(P::Width(Size::Units(23 * 64 + 11)))
                .with(P::Height(Size::Px(17))),
        ),
        (
            "automatic with text",
            Node {
                text: "XX X".into(),
                ..Node::default()
            },
        ),
        (
            "50% by 75%",
            Node::default()
                .with(P::Width(Size::Percent(50)))
                .with(P::Height(Size::Percent(75))),
        ),
    ]
}

/// Sides in the order top, right, bottom, left.
type Sides = [u16; 4];

fn document(
    direction: Direction,
    padding: Sides,
    border: Sides,
    aligned: bool,
    child: Node,
) -> Node {
    let grid = Node {
        children: vec![Node::default(), child.with(P::Position(Position::Absolute))],
        ..Node::default()
    }
    .with(P::Display(Display::Grid))
    .with(P::Direction(direction))
    .with(P::Position(Position::Relative))
    .with(P::Width(Size::Px(260)))
    .with(P::Height(Size::Px(90)))
    .with(P::GridColumns(Template::tracks(vec![
        Track::fixed(40),
        Track::fixed(60),
        Track::fixed(51),
    ])))
    .with(P::GridRows(Template::tracks(vec![
        Track::fixed(30),
        Track::fixed(21),
    ])))
    .with(P::ColumnGap(Extent::Px(4)))
    .with(P::RowGap(Extent::Px(6)))
    .with(P::PaddingTop(Extent::Px(padding[0])))
    .with(P::PaddingRight(Extent::Px(padding[1])))
    .with(P::PaddingBottom(Extent::Px(padding[2])))
    .with(P::PaddingLeft(Extent::Px(padding[3])))
    .with(P::BorderTop(Border(border[0])))
    .with(P::BorderRight(Border(border[1])))
    .with(P::BorderBottom(Border(border[2])))
    .with(P::BorderLeft(Border(border[3])))
    .with(P::FontSize(10))
    .with(P::LineHeight(12));
    if aligned {
        grid.with(P::JustifyContent(JustifyContent::End))
            .with(P::AlignContent(AlignContent::Center))
    } else {
        grid
    }
}

pub(super) fn controls() -> Vec<(String, Node)> {
    let mut cases = Vec::new();
    let edges: [(&str, Sides, Sides); 2] = [
        (
            "padding 7 11 5 13 border 2 3 1 4",
            [7, 11, 5, 13],
            [2, 3, 1, 4],
        ),
        (
            "padding 16 1 9 30 border 5 0 0 7",
            [16, 1, 9, 30],
            [5, 0, 0, 7],
        ),
    ];
    for direction in [Direction::Ltr, Direction::Rtl] {
        for (edge, padding, border) in edges {
            for (placement, lines) in placements() {
                for (inset, offsets) in insets() {
                    for (size, mut child) in sizes() {
                        for rule in lines.iter().chain(&offsets) {
                            child.set(rule.clone());
                        }
                        cases.push((
                            format!("{direction:?} {edge}, {placement}, {inset}, {size}"),
                            document(direction, padding, border, false, child),
                        ));
                    }
                }
            }
        }
    }
    // Aligned tracks move the lines but not the padding edge; automatic
    // margins centre a box between its insets; no padding at all.
    for direction in [Direction::Ltr, Direction::Rtl] {
        for (placement, lines) in placements() {
            for (margin, margins) in [
                ("no margin", vec![]),
                (
                    "automatic margins",
                    vec![
                        P::MarginLeft(Length::Auto),
                        P::MarginRight(Length::Auto),
                        P::MarginTop(Length::Auto),
                        P::MarginBottom(Length::Auto),
                    ],
                ),
                (
                    "margin 3px -2px 1px 6px",
                    vec![
                        P::MarginTop(Length::Px(3)),
                        P::MarginRight(Length::Px(-2)),
                        P::MarginBottom(Length::Px(1)),
                        P::MarginLeft(Length::Px(6)),
                    ],
                ),
            ] {
                for (inset, offsets) in [insets().remove(0), insets().remove(5)] {
                    let (_, mut child) = sizes().remove(0);
                    for rule in lines.iter().chain(&offsets).chain(&margins) {
                        child.set(rule.clone());
                    }
                    cases.push((
                        format!("{direction:?} aligned tracks, {placement}, {inset}, {margin}"),
                        document(direction, [7, 11, 5, 13], [2, 3, 1, 4], true, child.clone()),
                    ));
                    cases.push((
                        format!("{direction:?} no padding, {placement}, {inset}, {margin}"),
                        document(direction, [0; 4], [0; 4], false, child),
                    ));
                }
            }
        }
    }
    cases
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_grid_positioned_padded_matches_its_capture() {
    browser_matches_capture(FAMILY, &controls());
}

#[test]
fn grid_positioned_padded_matches_the_browser() {
    matches_browser(FAMILY, &controls());
}

/// Seed: the content box as the containing block's origin, where the rule is
/// the padding box. Every control whose child names no grid area and whose
/// grid has padding turns, and no other.
#[test]
fn seeded_content_box_origin_is_refused() {
    let cases = controls();
    let at = Cell::new(0);
    let turned: Vec<_> = compare(FAMILY, &cases, |frames| {
        let name = &cases[at.replace(at.get() + 1)].0;
        let [left, top] = match () {
            _ if !name.contains(", no area, ") || name.contains(" no padding, ") => return,
            _ if name.contains("padding 16 1 9 30") => [30, 16],
            _ => [13, 7],
        };
        let child = &mut frames[2].as_mut().unwrap().rect;
        child[0] += left * 64;
        child[1] += top * 64;
    })
    .into_iter()
    .map(|(name, _)| name)
    .collect();
    let padded = |name: &&(String, Node)| {
        name.0.contains(", no area, ") && !name.0.contains(" no padding, ")
    };
    let expected: Vec<_> = cases.iter().filter(padded).map(|(name, _)| name).collect();
    assert_eq!(expected.len(), 96);
    assert!(turned.iter().eq(expected));
}

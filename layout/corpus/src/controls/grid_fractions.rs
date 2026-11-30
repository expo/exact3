//! Flexible columns at their rounding and freezing boundaries (CSS Grid 2 §12.7).
use crate::{
    captures::{atomic_write, data_path, hex, render_frames},
    document::Node,
    geometry::Frame,
    property::{Breadth, Extent, Floor, Line, Property as P, Size, Template, Track},
};
use exact_layout::{Direction, Display};
use std::{fmt::Write, num::NonZeroU16};

#[path = "../box_page.rs"]
mod box_page;

const FAMILY: &str = "grid-fractional-tracks";

fn column(minimum: u16, tenths: u16) -> Track {
    let fraction = Breadth::FractionTenths(NonZeroU16::new(tenths).unwrap());
    if minimum == 0 {
        Track::Breadth(fraction)
    } else {
        Track::MinMax(Floor::Length(Extent::Units(minimum)), fraction)
    }
}

fn definite(width: u16, gap: u16, rtl: bool, tracks: Vec<Track>) -> Node {
    Node {
        children: vec![Node::default().with(P::Height(Size::Px(1))); tracks.len()],
        ..Node::default()
    }
    .with(P::Display(Display::Grid))
    .with(P::Width(Size::Units(width)))
    .with(P::GridColumns(Template::tracks(tracks)))
    .with(P::ColumnGap(Extent::Units(gap)))
    .with(P::Direction(if rtl {
        Direction::Rtl
    } else {
        Direction::Ltr
    }))
}

fn cases() -> Vec<(String, Node)> {
    let mut cases = Vec::new();
    let fr = column(0, 10);
    for width in [5, 14, 65, 41600] {
        cases.push((
            format!("three equal in {width}u"),
            definite(width, 0, false, vec![fr; 3]),
        ));
    }
    for minimum in [19, 20] {
        let tracks = vec![
            column(0, 40),
            column(minimum, 20),
            column(0, 40),
            column(0, 7),
            column(0, 30),
        ];
        let fixed_minima = tracks
            .iter()
            .map(|track| match *track {
                Track::Breadth(factor) => Track::MinMax(Floor::Length(Extent::Px(0)), factor),
                other => other,
            })
            .collect();
        cases.push((
            format!("second minimum {minimum}u in 127u, fixed zero peers"),
            definite(127, 0, false, fixed_minima)
                .with(P::GridRows(Template::tracks(vec![Track::fixed(10)]))),
        ));
        cases.push((
            format!("second minimum {minimum}u in 127u"),
            definite(127, 0, false, tracks),
        ));
    }
    for (name, minima) in [
        ("first", [7, 0, 0]),
        ("middle", [0, 7, 0]),
        ("last", [0, 0, 7]),
        ("first and middle", [7, 7, 0]),
    ] {
        for (gap, rtl) in [(0, false), (1, false), (0, true)] {
            cases.push((
                format!("frozen {name}, gap {gap}u, rtl {rtl}"),
                definite(
                    20 + gap * 2,
                    gap,
                    rtl,
                    minima.map(|m| column(m, 10)).to_vec(),
                ),
            ));
        }
    }
    cases.push((
        "two separated minima of 7u in 31u".into(),
        definite(
            31,
            0,
            false,
            [0, 7, 0, 7, 0].map(|m| column(m, 10)).to_vec(),
        ),
    ));
    let capped = Track::MinMax(
        Floor::Length(Extent::Px(0)),
        Breadth::length(Extent::Units(7)),
    );
    cases.push((
        "middle maximum 7u in 20u".into(),
        definite(20, 0, false, vec![fr, capped, fr]),
    ));
    for width in [9, 65] {
        cases.push((
            format!("unequal tenths in {width}u"),
            definite(
                width,
                0,
                false,
                vec![column(0, 1), column(0, 20), column(0, 133)],
            ),
        ));
    }
    for width in [5, 14, 63, 64, 65, 66, 67] {
        for gap in [0, 1] {
            let child = Node::default()
                .with(P::GridColumnStart(Line::line(1)))
                .with(P::GridColumnEnd(Line::line(4)))
                .with(P::Width(Size::Units(width)))
                .with(P::Height(Size::Px(1)));
            let grid = Node {
                children: vec![child],
                ..Node::default()
            }
            .with(P::Display(Display::InlineGrid))
            .with(P::GridColumns(Template::tracks(vec![fr; 3])))
            .with(P::ColumnGap(Extent::Units(gap)));
            let root = Node {
                children: vec![grid],
                ..Node::default()
            }
            .with(P::FontSize(0))
            .with(P::LineHeight(0));
            cases.push((format!("inline span {width}u, gap {gap}u"), root.clone()));
            if matches!(width, 5 | 14 | 65) {
                let mut measured = root;
                let grid = &mut measured.children[0];
                grid.children
                    .extend(vec![Node::default().with(P::Height(Size::Px(1))); 3]);
                cases.push((
                    format!("inline span {width}u and track boxes, gap {gap}u"),
                    measured.clone(),
                ));
                let grid = &mut measured.children[0];
                let zero_minimum = Track::MinMax(Floor::Length(Extent::Px(0)), Breadth::fr(1));
                grid.set(P::GridColumns(Template::tracks(vec![zero_minimum; 3])));
                cases.push((
                    format!("inline span {width}u with fixed zero track minima, gap {gap}u"),
                    measured,
                ));
            }
        }
    }
    cases
}

fn page(node: &Node) -> String {
    box_page::page(&node.browser_html(), "")
}

#[test]
#[ignore = "requires the pinned browser"]
fn pinned_grid_fractional_tracks_match_capture() {
    let mut out = String::new();
    for (name, node) in cases() {
        let page = page(&node);
        let frames = box_page::read(&page)
            .into_iter()
            .map(|[x, y, w, h, sw, sh]| Some(Frame::new([x, y, w, h], [sw, sh], None)))
            .collect();
        writeln!(out, "{name}\t{}\t{}", hex(&page), render_frames(&frames)).unwrap();
    }
    let path = data_path(&format!("controls-{FAMILY}.tsv"));
    if std::env::var_os("EXACT_CONTROLS_RECORD").is_some() {
        atomic_write(&path, &out).unwrap();
    } else {
        assert_eq!(out, std::fs::read_to_string(path).unwrap());
    }
}

#[test]
fn grid_fractional_tracks_match_browser() {
    let mut differences = String::new();
    for (name, result) in
        super::inline::compare_with_digest(FAMILY, &cases(), |node| hex(page(node)), |_| {})
    {
        assert_eq!(result.unpublished, 0, "{name}");
        writeln!(
            differences,
            "{FAMILY}\t{name}\t{}",
            result.difference.unwrap()
        )
        .unwrap();
    }
    assert!(differences.is_empty(), "\n{differences}");
}

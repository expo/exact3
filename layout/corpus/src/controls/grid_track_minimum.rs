//! A track narrower or shorter than its item's automatic minimum or
//! minimum content (CSS Grid 2 §6.6, §12.3 to §12.5): fixed, percentage and
//! `minmax()` tracks under an unbreakable word, wrapping words, a fixed
//! child and a minimum or preferred size, in one track and across several,
//! with the item's overflow visible, clipped or scrolling, each
//! self-alignment in both directions, and what the columns do to the rows.
use super::inline::{browser_matches_capture, compare, matches_browser};
use crate::{
    document::Node,
    property::{
        Breadth, Extent, Floor, Justify, JustifySelf, Line, NonEmpty, Place, Property as P, Size,
        Template, Track,
    },
};
use exact_layout::{AlignSelf, Direction, Display, Overflow};
use std::cell::Cell;

const FAMILY: &str = "grid-track-under-minimum";
/// Controls the unclamped-minimum seed turns.
const UNCLAMPED: usize = 50;

fn px(px: u16) -> Breadth {
    Breadth::length(Extent::Px(px))
}

/// Tracks whose used size is 20 px in a 200 px container.
fn narrow(size: u16) -> Vec<(&'static str, Track)> {
    vec![
        ("fixed", Track::fixed(size)),
        ("10%", Track::Breadth(Breadth::length(Extent::Percent(10)))),
        (
            "minmax(0px, fixed)",
            Track::MinMax(Floor::Length(Extent::Px(0)), px(size)),
        ),
        (
            "minmax(fixed, fixed + 10px)",
            Track::MinMax(Floor::Length(Extent::Px(size)), px(size + 10)),
        ),
        ("minmax(auto, fixed)", Track::MinMax(Floor::Auto, px(size))),
        (
            "minmax(min-content, fixed)",
            Track::MinMax(Floor::MinContent, px(size)),
        ),
    ]
}

fn contents() -> Vec<(&'static str, Node)> {
    let text = |text: &str| Node {
        text: text.into(),
        ..Node::default()
    };
    vec![
        ("one word", text("XXXXXXXX")),
        ("words", text("XXXX XX XXXX")),
        (
            "a 70px by 30px child",
            Node {
                children: vec![Node::default()
                    .with(P::Width(Size::Px(70)))
                    .with(P::Height(Size::Px(30)))],
                ..Node::default()
            },
        ),
        (
            "min-width 50px min-height 40px",
            Node::default()
                .with(P::MinWidth(Size::Px(50)))
                .with(P::MinHeight(Size::Px(40))),
        ),
        (
            "width 50px height 40px",
            Node::default()
                .with(P::Width(Size::Px(50)))
                .with(P::Height(Size::Px(40))),
        ),
    ]
}

fn spans() -> [(&'static str, i16, i16); 3] {
    [
        ("one track", 1, 2),
        ("two tracks", 1, 3),
        ("a track and an automatic one", 2, 4),
    ]
}

fn justify(place: Place) -> P {
    P::JustifySelf(JustifySelf::Justify(Justify::Position {
        place,
        safe: false,
    }))
}

/// Two narrow tracks and an automatic one in each axis the case sizes; the
/// item, and a second item below it that shows where the rows fall.
fn document(
    display: Display,
    direction: Direction,
    columns: Track,
    rows: Option<Track>,
    item: Node,
) -> Node {
    let line = Line::line;
    let mut grid = Node {
        children: vec![
            item,
            Node {
                text: "X".into(),
                ..Node::default()
            }
            .with(P::GridColumnStart(line(1)))
            .with(P::GridRowStart(line(3))),
        ],
        ..Node::default()
    }
    .with(P::Display(display))
    .with(P::Direction(direction))
    .with(P::GridColumns(Template::tracks(vec![
        columns,
        columns,
        Track::Breadth(Breadth::AUTO),
    ])))
    .with(P::FontSize(10))
    .with(P::LineHeight(12));
    if display == Display::Grid {
        grid.set(P::Width(Size::Px(200)));
    }
    if let Some(rows) = rows {
        grid.set(P::Height(Size::Px(120)));
        grid.set(P::GridRows(Template::tracks(vec![rows, rows])));
        grid.set(P::GridAutoRows(NonEmpty::one(Track::fixed(14))));
    }
    // An inline grid is measured inside a block.
    Node {
        children: vec![grid],
        ..Node::default()
    }
    .with(P::Width(Size::Px(300)))
}

fn placed(item: Node, column: (i16, i16), row: (i16, i16)) -> Node {
    let line = Line::line;
    item.with(P::GridColumnStart(line(column.0)))
        .with(P::GridColumnEnd(line(column.1)))
        .with(P::GridRowStart(line(row.0)))
        .with(P::GridRowEnd(line(row.1)))
}

pub(super) fn controls() -> Vec<(String, Node)> {
    use Direction::{Ltr, Rtl};
    let mut cases = Vec::new();
    // Columns: every track, content, span and overflow.
    for (track, column) in narrow(20) {
        for (content, item) in contents() {
            for (span, start, end) in spans() {
                for overflow in [
                    Overflow::Visible,
                    Overflow::Hidden,
                    Overflow::Clip,
                    Overflow::Auto,
                ] {
                    let item =
                        placed(item.clone(), (start, end), (1, 2)).with(P::Overflow(overflow));
                    cases.push((
                        format!("{track} column, {content}, {span}, {overflow:?}"),
                        document(Display::Grid, Ltr, column, None, item),
                    ));
                }
            }
        }
    }
    // Self-alignment of the overflowing item, in both directions.
    for direction in [Ltr, Rtl] {
        for (alignment, place) in [
            ("normal", None),
            ("start", Some(Place::Start)),
            ("center", Some(Place::Center)),
            ("end", Some(Place::End)),
        ] {
            if direction == Ltr && place.is_none() {
                continue;
            }
            for i in [0, 1, 4] {
                let (track, column) = narrow(20).remove(i);
                for j in [0, 1, 4] {
                    let (content, item) = contents().remove(j);
                    for (span, start, end) in [spans()[0], spans()[1]] {
                        let mut item = placed(item.clone(), (start, end), (1, 2));
                        if let Some(place) = place {
                            item.set(justify(place));
                        }
                        cases.push((
                            format!(
                                "{direction:?} {track} column, {content}, {span}, justify {alignment}"
                            ),
                            document(Display::Grid, direction, column, None, item),
                        ));
                    }
                }
            }
        }
    }
    // Rows shorter than the item under fixed 20 px columns.
    for (track, row) in narrow(12) {
        for (span, end) in [("one row", 2), ("two rows", 3)] {
            for j in [1, 2, 3] {
                let (content, item) = contents().remove(j);
                for overflow in [Overflow::Visible, Overflow::Hidden] {
                    for (alignment, align) in [("auto", AlignSelf::Auto), ("end", AlignSelf::End)] {
                        let item = placed(item.clone(), (1, 2), (1, end))
                            .with(P::Overflow(overflow))
                            .with(P::AlignSelf(align));
                        cases.push((
                            format!(
                                "{track} row, {content}, {span}, {overflow:?}, align {alignment}"
                            ),
                            document(Display::Grid, Ltr, Track::fixed(20), Some(row), item),
                        ));
                    }
                }
            }
        }
    }
    // A percentage track of an indefinite width: an inline grid.
    for i in [1, 4] {
        let (track, column) = narrow(20).remove(i);
        for (content, item) in contents() {
            for (span, start, end) in spans() {
                let item = placed(item.clone(), (start, end), (1, 2));
                cases.push((
                    format!("inline grid {track} column, {content}, {span}"),
                    document(Display::InlineGrid, Ltr, column, None, item),
                ));
            }
        }
    }
    cases
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_grid_track_under_minimum_matches_its_capture() {
    browser_matches_capture(FAMILY, &controls());
}

#[test]
fn grid_track_under_minimum_matches_the_browser() {
    matches_browser(FAMILY, &controls());
}

/// Seed: the automatic minimum of an item that is not a scroll container
/// taken whole, where the rule clamps it to tracks whose maximum is fixed
/// (CSS Grid 2 §6.6). The item widens to its content's minimum in each
/// control whose tracks are narrower than it, and in none that spans an
/// automatic track, which holds the minimum already.
#[test]
fn seeded_unclamped_automatic_minimum_is_refused() {
    let cases = controls();
    let at = Cell::new(0);
    let turned: Vec<_> = compare(FAMILY, &cases, |frames| {
        let name = &cases[at.replace(at.get() + 1)].0;
        let stratum = name.contains(" column, ") && !name.contains("justify ");
        let minimum = match () {
            _ if !stratum || name.starts_with("inline grid") => return,
            _ if name.ends_with("Hidden") || name.ends_with("Auto") => return,
            _ if name.contains(", one word, ") => 80,
            _ if name.contains(", words, ") => 40,
            _ if name.contains(", a 70px by 30px child, ") => 70,
            _ => return,
        };
        let item = &mut frames[2].as_mut().unwrap().rect;
        item[2] = item[2].max(minimum * 64);
    })
    .into_iter()
    .map(|(name, _)| name)
    .collect();
    assert!(turned.iter().all(|name| !name.contains("automatic one")));
    assert!(turned.contains(&"fixed column, one word, one track, Visible".to_string()));
    assert!(turned.contains(&"10% column, a 70px by 30px child, two tracks, Clip".to_string()));
    assert_eq!(turned.len(), UNCLAMPED);
}

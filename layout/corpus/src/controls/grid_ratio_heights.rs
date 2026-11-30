//! A grid item with a preferred aspect ratio whose one size comes from its
//! track (CSS Grid 2 §6.2, §12.1; CSS Sizing 4 §5): a stretched, fixed,
//! flexible or intrinsic column against an automatic, fixed or flexible
//! row, under minimum and maximum sizes in either axis, a definite size in
//! one, each alignment that decides which axis supplies the size, content
//! wider than the ratio gives, and an item that scrolls or clips it.
use super::inline::{browser_matches_capture, compare, matches_browser};
use crate::{
    document::Node,
    property::{
        Breadth, Extent, Justify, JustifySelf, Line, Maximum, Place, Property as P, Ratio, Size,
        Template, Track,
    },
};
use exact_layout::{AlignSelf, Display, Overflow};
use std::cell::Cell;

const FAMILY: &str = "grid-ratio-heights";
/// Controls the stated-minimum seed turns.
const STATED: usize = 25;

fn columns() -> Vec<(&'static str, Track)> {
    vec![
        ("stretched", Track::Breadth(Breadth::AUTO)),
        ("fixed", Track::fixed(80)),
        ("flexible", Track::Breadth(Breadth::fr(1))),
        ("min-content", Track::Breadth(Breadth::MIN_CONTENT)),
        ("max-content", Track::Breadth(Breadth::MAX_CONTENT)),
    ]
}

/// A row track and the container's height.
fn rows() -> Vec<(&'static str, Track, Size)> {
    vec![
        ("automatic", Track::Breadth(Breadth::AUTO), Size::Auto),
        ("fixed", Track::fixed(40), Size::Auto),
        ("flexible", Track::Breadth(Breadth::fr(1)), Size::Px(150)),
    ]
}

fn sizes() -> Vec<(&'static str, Vec<P>)> {
    let most = |px| Maximum::Length(Extent::Px(px));
    vec![
        ("no size", vec![]),
        ("min-height 50px", vec![P::MinHeight(Size::Px(50))]),
        ("max-height 20px", vec![P::MaxHeight(most(20))]),
        ("min-width 90px", vec![P::MinWidth(Size::Px(90))]),
        ("min-width 10px", vec![P::MinWidth(Size::Px(10))]),
        ("max-width 30px", vec![P::MaxWidth(most(30))]),
        ("height 30px", vec![P::Height(Size::Px(30))]),
        ("width 30px", vec![P::Width(Size::Px(30))]),
    ]
}

fn alignments() -> Vec<(&'static str, Vec<P>)> {
    let start = JustifySelf::Justify(Justify::Position {
        place: Place::Start,
        safe: false,
    });
    vec![
        ("normal", vec![]),
        ("justify start", vec![P::JustifySelf(start)]),
        ("align start", vec![P::AlignSelf(AlignSelf::Start)]),
    ]
}

fn document(column: Track, row: Track, height: Size, item: Node) -> Node {
    let line = Line::line;
    Node {
        children: vec![
            Node::default()
                .with(P::GridColumnStart(line(1)))
                .with(P::GridRowStart(line(1)))
                .with(P::Height(Size::Px(24))),
            item.with(P::GridColumnStart(line(2)))
                .with(P::GridRowStart(line(1))),
        ],
        ..Node::default()
    }
    .with(P::Display(Display::Grid))
    .with(P::Width(Size::Px(240)))
    .with(P::Height(height))
    .with(P::GridColumns(Template::tracks(vec![
        Track::fixed(20),
        column,
    ])))
    .with(P::GridRows(Template::tracks(vec![row])))
    .with(P::FontSize(10))
    .with(P::LineHeight(12))
}

pub(super) fn controls() -> Vec<(String, Node)> {
    let mut cases = Vec::new();
    for (w, h) in [(2, 1), (3, 7)] {
        for (column, column_track) in columns() {
            for (row, row_track, height) in rows() {
                for (i, (size, bounds)) in sizes().into_iter().enumerate() {
                    for (j, (alignment, places)) in alignments().into_iter().enumerate() {
                        // Text under normal alignment where no size is
                        // preferred: content can exceed what the ratio
                        // gives, under an automatic or a stated minimum.
                        for text in ["", "XX XXX"] {
                            if !text.is_empty() && (i > 4 || j > 0) {
                                continue;
                            }
                            let mut item = Node {
                                text: text.into(),
                                ..Node::default()
                            }
                            .with(P::AspectRatio(Ratio::new(w, h)));
                            for rule in bounds.iter().chain(&places) {
                                item.set(rule.clone());
                            }
                            cases.push((
                                format!(
                                    "{w}/{h} {column} column {row} row, {size}, {alignment}, text {text:?}"
                                ),
                                document(column_track, row_track, height, item),
                            ));
                        }
                    }
                }
            }
        }
    }
    // An item that is a scroll container or clips has its own minimum: with
    // and without content wider than the size its ratio transfers.
    for (w, h) in [(2, 1), (3, 7)] {
        for (column, column_track) in columns() {
            for (row, row_track, height) in rows() {
                for overflow in [Overflow::Hidden, Overflow::Clip] {
                    for text in ["", "XX XXX"] {
                        let item = Node {
                            text: text.into(),
                            ..Node::default()
                        }
                        .with(P::AspectRatio(Ratio::new(w, h)))
                        .with(P::Overflow(overflow));
                        cases.push((
                            format!(
                                "{w}/{h} {column} column {row} row, overflow {overflow:?}, text {text:?}"
                            ),
                            document(column_track, row_track, height, item),
                        ));
                    }
                }
            }
        }
    }
    cases
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_grid_ratio_heights_match_their_capture() {
    browser_matches_capture(FAMILY, &controls());
}

#[test]
fn grid_ratio_heights_match_the_browser() {
    matches_browser(FAMILY, &controls());
}

/// The item's width where a seed sets it in each control `width` answers,
/// and the names of the controls that turn.
fn seeded(width: impl Fn(&str, i32) -> Option<i32>) -> Vec<String> {
    let cases = controls();
    let at = Cell::new(0);
    compare(FAMILY, &cases, |frames| {
        let name = &cases[at.replace(at.get() + 1)].0;
        let item = &mut frames[2].as_mut().unwrap().rect;
        if let Some(width) = width(name, item[2]) {
            item[2] = width;
        }
    })
    .into_iter()
    .map(|(name, _)| name)
    .collect()
}

/// The content's size in an intrinsic column: the longest word in a
/// min-content column, the line in a max-content one.
fn content(name: &str) -> i32 {
    match (
        name.contains("text \"\""),
        name.contains("min-content column"),
    ) {
        (true, _) => 0,
        (false, true) => 30 * 64,
        (false, false) => 60 * 64,
    }
}

/// Seed: a stated minimum width stops the transfer, so an intrinsic column
/// holds the larger of that minimum and the content, where the rule is
/// that the row's size through the ratio is the item's contribution.
#[test]
fn seeded_stated_minimum_stopping_the_transfer_is_refused() {
    let turned = seeded(|name, _| {
        let stated = [("min-width 10px", 10 * 64), ("min-width 90px", 90 * 64)]
            .into_iter()
            .find(|(size, _)| name.contains(size))?;
        (name.contains("-content column") && name.contains(", normal, "))
            .then(|| stated.1.max(content(name)))
    });
    assert!(turned.iter().all(|name| name.contains("min-width")));
    assert_eq!(turned.len(), STATED);
}

/// Seed: an item that scrolls its overflow is left out of the transfer, so
/// an intrinsic column holds its content alone, where the rule is that the
/// transfer is its whole contribution.
#[test]
fn seeded_scrolling_item_without_the_transfer_is_refused() {
    let turned = seeded(|name, _| {
        (name.contains("-content column") && name.contains("overflow Hidden"))
            .then(|| content(name))
    });
    assert!(turned.iter().all(|name| name.contains("overflow Hidden")));
    assert_eq!(turned.len(), 21);
}

/// Seed: the content's max-content size joins the contribution under an
/// automatic minimum in a row of fixed size, where the rule is that the
/// transfer is the contribution and only the content's minimum floors it.
#[test]
fn seeded_content_size_over_the_transfer_is_refused() {
    let turned = seeded(|name, width| {
        let automatic = name.contains(", no size, ") || name.contains(", min-height 50px, ");
        (name.contains("max-content column fixed row") && automatic)
            .then(|| width.max(content(name)))
    });
    assert_eq!(
        turned,
        [
            "3/7 max-content column fixed row, no size, normal, text \"XX XXX\"",
            "3/7 max-content column fixed row, min-height 50px, normal, text \"XX XXX\"",
        ]
    );
}

use super::*;
use crate::{
    captures::Expected,
    geometry::{compare, Difference},
    ledger::Outcome,
    property::{Border, Property, Size},
};

fn frames(reading: Result<Reading, String>) -> Frames {
    match reading {
        Ok(Reading::Frames(frames)) => frames,
        other => panic!("expected frames, read {other:?}"),
    }
}

fn hidden_child() -> Node {
    let mut document = Node::default().with(Property::Width(Size::Px(40)));
    document
        .children
        .push(Node::default().with(Property::Display(Display::None)));
    document
}

#[test]
fn seeded_solver_panic_is_a_trap_through_the_real_handler() {
    let seeds = Seeds {
        panicking_solver: true,
        ..Seeds::default()
    };
    assert_eq!(
        read_seeded(&hidden_child(), &seeds),
        Ok(Reading::Trapped("seeded solver panic".into()))
    );
}

#[test]
fn seeded_harness_budget_and_projection_failures_fail_the_instrument() {
    let seeds = Seeds {
        slices: Some(0),
        ..Seeds::default()
    };
    let error = read_seeded(&hidden_child(), &seeds).unwrap_err();
    assert!(error.contains("budget of 0 slices"), "{error}");
    let seeds = Seeds {
        extra_fragment: Some(9),
        ..Seeds::default()
    };
    let error = read_seeded(&hidden_child(), &seeds).unwrap_err();
    assert!(error.contains("names box 9 of 2"), "{error}");
}

#[test]
fn seeded_unexpected_fragment_differs_through_projection_and_classification() {
    let document = hidden_child();
    let frames = frames(read(&document));
    assert_eq!(frames[1], None);
    let expected = Expected::Frames(frames);
    assert_eq!(
        Outcome::from_reading(
            crate::ranges::LEGACY,
            "",
            &expected,
            read(&document).unwrap()
        ),
        Outcome::Matched
    );
    let seeds = Seeds {
        extra_fragment: Some(1),
        ..Seeds::default()
    };
    assert_eq!(
        Outcome::from_reading(
            crate::ranges::LEGACY,
            "",
            &expected,
            read_seeded(&document, &seeds).unwrap()
        ),
        Outcome::Differs(
            Some(Difference {
                node: 1,
                edge: "box",
                expected: None,
                actual: Some(1),
            }),
            0
        )
    );
    let seeds = Seeds {
        extra_fragment: Some(0),
        ..Seeds::default()
    };
    assert_eq!(
        read_seeded(&document, &seeds),
        Ok(Reading::Fragments { node: 0, count: 2 })
    );
}

#[test]
fn seeded_subtree_translation_moves_the_root() {
    let document = hidden_child();
    let expected = frames(read(&document));
    let seeds = Seeds {
        shift: [1, 0],
        ..Seeds::default()
    };
    let moved = frames(read_seeded(&document, &seeds));
    assert_eq!(
        compare(&expected, &moved),
        Some(Difference {
            node: 0,
            edge: "x",
            expected: Some(0),
            actual: Some(1),
        })
    );
}

#[test]
fn seeded_fractional_metrics_lengthen_a_16px_line_by_one_unit() {
    let mut document = Node::default();
    document.children.push(Node {
        text: "X".into(),
        ..Node::default()
    });
    let line = |seeds: &Seeds| {
        frames(read_seeded(&document, seeds))[1]
            .as_ref()
            .unwrap()
            .rect[3]
    };
    assert_eq!(line(&Seeds::default()), 1024);
    let fractional = Seeds {
        metrics: Some(|em| DeterministicShaper { em }.metrics(FontId::default())),
        ..Seeds::default()
    };
    assert_eq!(line(&fractional), 1025);
    for em in [0u16, 1, 4, 5, 6, 8, 10, 13, 16, 20] {
        let m = face_metrics(f32::from(em));
        assert_eq!(m.ascent + m.descent, f32::from(em), "{em} px");
        assert_eq!(m.ascent.fract(), 0.);
    }
}

#[test]
fn seeded_scroll_extent_reads_the_end_border_and_the_reversed_edge() {
    // The browser rounds half up: 31/64 below, 32/64 at and 33/64 above.
    assert_eq!(
        [31, 32, 33].map(|n| browser_pixels(6400 + n)),
        [100, 101, 101]
    );
    // Content ending within a 64-unit end border: the fragment's overflow is
    // the border box; the content reaches 4608 of 4672.
    let content = Some((0, 4608));
    assert_eq!(axis_extent(false, 4672, [0, 64], [0, 4672], content), 4608);
    // Content short of the padding edge reads the padding box.
    assert_eq!(
        axis_extent(false, 4672, [0, 64], [0, 4672], Some((0, 100))),
        4608
    );
    // Content reaching the outer border edge reads to it, not the padding box.
    assert_eq!(
        axis_extent(false, 4672, [0, 64], [0, 4672], Some((0, 4672))),
        4672
    );
    // The same box reversed: the start border is the far one, and content
    // reaching left past it is read from the overflow.
    assert_eq!(axis_extent(true, 4672, [64, 0], [-640, 4672], None), 5312);
    assert_eq!(
        axis_extent(true, 4672, [64, 0], [0, 4672], Some((0, 4672))),
        4672
    );
    assert_eq!(
        axis_extent(true, 4672, [64, 0], [0, 4672], Some((64, 4672))),
        4608
    );
    assert_eq!(line_extent(&[]), None);
    let line = LineRecord {
        inline_extent: [LayoutUnit::from_raw(-10), LayoutUnit::from_raw(30)],
        height: LayoutUnit::from_raw(40),
        ..Default::default()
    };
    assert_eq!(line_extent(&[line]), Some([-10, 0, 30, 40]));
}

#[test]
fn every_principal_box_has_scroll_extents_and_an_rtl_end_border_is_read() {
    use crate::property::Length;
    // A 72 px right-to-left box with a 1 px left border and a 72 px child:
    // the child reaches the outer border, so the scrolling area is 72 px.
    let mut document = Node::default()
        .with(Property::Width(Size::Px(72)))
        .with(Property::Direction(Direction::Rtl))
        .with(Property::BorderLeft(Border(1)))
        .with(Property::BoxSizing(BoxSizing::BorderBox));
    document.children.push(
        Node::default()
            .with(Property::Width(Size::Px(72)))
            .with(Property::Height(Size::Px(1)))
            .with(Property::MarginLeft(Length::Px(0))),
    );
    document.children.push(Node::default());
    let frames = frames(read(&document));
    assert_eq!(frames[0].as_ref().unwrap().scroll, [72, 1]);
    assert_eq!(frames[2].as_ref().unwrap().scroll, [71, 0]);
}

#[test]
fn seeded_overflow_half_a_pixel_off_moves_the_host_bars_at_the_stored_thresholds() {
    use crate::{
        captures::load,
        generate::{generate, stratum},
        geometry::compare,
        ranges::{selected, Set},
    };
    let corpus = selected("scroll").unwrap();
    let mut counts = [0; 2];
    for (seed, expected) in load(corpus, Set::Development).unwrap() {
        if stratum(seed).is_some_and(|s| s.starts_with("flex and grid")) {
            continue;
        }
        let Expected::Frames(expected) = expected else {
            unreachable!()
        };
        let document = generate(seed);
        for (bias, count) in [0, 32].into_iter().zip(&mut counts) {
            let seeds = Seeds {
                current: true,
                overflow_bias: bias,
                ..Seeds::default()
            };
            if compare(&expected, &frames(read_seeded(&document, &seeds))).is_some() {
                *count += 1;
            }
        }
    }
    println!("threshold documents differing without and with the seed: {counts:?}");
    assert_eq!(counts[0], 0);
    assert!(counts[1] >= 40, "{counts:?}");
}

/// Pieces are projected by their published `Fragment.index`. The seed swaps
/// the indices of an inline box's first two pieces and keeps their
/// rectangles: a matched development document then differs on a piece.
#[test]
fn seeded_swapped_piece_indices_differ_where_coordinates_are_unchanged() {
    let corpus = crate::ranges::selected("inline").unwrap();
    let [development, _] = crate::captures::load_both(corpus).unwrap();
    let seeds = Seeds {
        current: true,
        ..Seeds::default()
    };
    let swapped = Seeds {
        swap_piece_indices: true,
        ..seeds.clone()
    };
    let mut tried = 0;
    for (seed, expected) in &development {
        let Expected::Frames(frames) = expected else {
            unreachable!()
        };
        if !frames.iter().flatten().any(|f| {
            f.pieces
                .as_ref()
                .is_some_and(|p| p.len() >= 2 && p[0] != p[1])
        }) {
            continue;
        }
        let document = crate::generate::generate(*seed);
        let Ok(Reading::Frames(actual)) = read_seeded(&document, &seeds) else {
            continue;
        };
        if compare(frames, &actual).is_some() {
            continue;
        }
        tried += 1;
        let difference = compare(frames, &self::frames(read_seeded(&document, &swapped)))
            .unwrap_or_else(|| panic!("seed {seed}: swapped indices still match"));
        assert!(
            difference.edge.starts_with("piece-"),
            "seed {seed}: {difference}"
        );
        if tried == 4 {
            return;
        }
    }
    panic!("only {tried} matched development documents with two pieces");
}

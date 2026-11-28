use crate::{
    browser::Browser,
    document::{Element, Node},
    property::{Extent, Property as P, Size},
    ranges::CORPORA,
};
use exact_layout::{BoxSizing, Display};

pub(super) fn buttons() -> Vec<(String, Node)> {
    [Display::Block, Display::Flex, Display::Grid]
        .into_iter()
        .flat_map(|display| {
            [(293, 170), (293, 197)].map(move |(width, child_height)| {
                let button = Node {
                    element: Element::Button,
                    children: vec![Node::default()
                        .with(P::Width(Size::Px(193)))
                        .with(P::Height(Size::Px(child_height)))],
                    ..Node::default()
                }
                .with(P::Display(display))
                .with(P::BoxSizing(BoxSizing::ContentBox))
                .with(P::Width(Size::Px(width)))
                .with(P::Height(Size::Px(191)))
                .with(P::PaddingTop(Extent::Px(17)))
                .with(P::PaddingLeft(Extent::Px(19)))
                .with(P::PaddingRight(Extent::Px(23)));
                (
                    format!("{display:?}-{width}-{child_height}"),
                    Node {
                        children: vec![button],
                        ..Node::default()
                    },
                )
            })
        })
        .collect()
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_button_content_controls_match_their_captures() {
    super::inline::browser_matches_capture("button-content", &buttons());
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_legacy_clamp_changes_height_without_removing_text_range_rectangles() {
    let unclamped = |legacy: &Node| {
        let mut plain = legacy.clone();
        plain.children[0].properties.retain(|p| {
            !matches!(
                p,
                P::LegacyBox(_) | P::LegacyVertical(_) | P::LegacyClamp(_)
            )
        });
        plain
    };
    // The first document of the legacy scenario whose text has more lines
    // than its clamp, by the engine's reading, which matches the browser's.
    let height = |document: &Node| match crate::engine::read_for(CORPORA[1], document) {
        Ok(crate::engine::Reading::Frames(frames)) => frames[1].as_ref().unwrap().rect[3],
        other => panic!("{other:?}"),
    };
    let legacy = (15001..15100)
        .step_by(8)
        .map(crate::generate::generate)
        .find(|legacy| height(legacy) < height(&unclamped(legacy)))
        .expect("a legacy document whose clamp applies");
    let plain = unclamped(&legacy);
    let mut standard = plain.clone();
    let clamp = match legacy.children[0].get(crate::property::Kind::LegacyClamp) {
        Some(P::LegacyClamp(lines)) => *lines,
        _ => panic!("the control requires a legacy clamp"),
    };
    standard.children[0].set(P::Clamp(clamp));
    let mut browser = Browser::start_for(CORPORA[1]).unwrap();
    let frames = browser.capture(&[&legacy, &plain, &standard]).unwrap();
    let frames: [_; 3] = frames.try_into().unwrap();
    let [legacy, plain, standard] = frames.each_ref().map(|boxes| boxes[1].as_ref().unwrap());
    assert!(legacy.rect[3] < plain.rect[3]);
    assert_eq!(legacy.text, plain.text);
    assert_eq!(standard, plain);
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_legacy_clamp_measures_a_covered_suffix_edit() {
    let clamp = std::num::NonZeroU8::new(2).unwrap();
    let original = Node {
        text: "first\nsecond\nthird\nfourth".into(),
        ..Node::default()
    }
    .with(P::Width(Size::Px(100)))
    .with(P::FontSize(10))
    .with(P::LineHeight(12))
    .with(P::WhiteSpace(exact_layout::WhiteSpace::Pre))
    .with(P::OverflowX(exact_layout::Overflow::Hidden))
    .with(P::OverflowY(exact_layout::Overflow::Hidden))
    .with(P::LegacyBox("-webkit-box"))
    .with(P::LegacyVertical("vertical"))
    .with(P::LegacyClamp(clamp));
    let mut edited = original.clone();
    edited.text.push_str("\nfifth\nsixth\nseventh");
    let mut browser = Browser::start_for(CORPORA[1]).unwrap();
    let frames = browser.capture(&[&original, &edited]).unwrap();
    let a = frames[0][0].as_ref().unwrap();
    let b = frames[1][0].as_ref().unwrap();
    assert_eq!(a.rect, b.rect);
    assert_eq!(a.rect[3], 24 * 64);
    assert_eq!([a.scroll[1], b.scroll[1]], [48, 84]);
    assert_eq!(a.text.as_ref().unwrap()[..2], b.text.as_ref().unwrap()[..2]);
}

#[test]
fn button_content_uses_the_browser_sizing_and_placement() {
    super::inline::matches_browser("button-content", &buttons());
}

#[test]
fn seeded_button_placement_is_refused_by_the_browser_capture() {
    let failures = super::inline::compare("button-content", &buttons(), |frames| {
        frames[2].as_mut().unwrap().rect[1] += 64;
    });
    assert_eq!(failures.len(), buttons().len());
}

pub(super) fn named_grid_lines() -> Vec<(String, Node)> {
    use crate::property::Line;
    use exact_layout::Direction;
    let mut cases: Vec<(String, Node)> = [Direction::Ltr, Direction::Rtl]
        .into_iter()
        .flat_map(|direction| {
            [295, 411].into_iter().map(move |width| {
                let root = Node {
                    children: vec![Node::default()
                        .with(P::NamedColumn("middle"))
                        .with(P::GridColumnEnd(Line::span(2)))
                        .with(P::Height(Size::Px(27)))],
                    ..Node::default()
                }
                .with(P::Display(Display::Grid))
                .with(P::Direction(direction))
                .with(P::Width(Size::Px(width)))
                .with(P::NamedColumns(
                    "[first] 81px [middle alias] 63px [last] 107px",
                ));
                (format!("{direction:?}-{width}"), root)
            })
        })
        .collect();
    // Areas over three rows, placed by area and by their implicit lines, an
    // explicit name beside an area's implicit one, in both directions.
    for direction in [Direction::Ltr, Direction::Rtl] {
        let items = vec![
            Node::default()
                .with(P::NamedArea("nav"))
                .with(P::Height(Size::Px(13))),
            Node::default()
                .with(P::NamedArea("body"))
                .with(P::Height(Size::Px(31))),
            Node::default()
                .with(P::NamedColumn("tail"))
                .with(P::NamedColumnEnd("body"))
                .with(P::Height(Size::Px(7))),
            Node::default()
                .with(P::NamedColumn("middle"))
                .with(P::NamedColumnEnd("nav"))
                .with(P::Height(Size::Px(5))),
        ];
        let root = Node {
            children: items,
            ..Node::default()
        }
        .with(P::Display(Display::Grid))
        .with(P::Direction(direction))
        .with(P::Width(Size::Px(337)))
        .with(P::NamedColumns("[first] 81px [middle] 63px [last] 107px"))
        .with(P::NamedAreas("'nav nav tail' 'body body tail' '. . tail'"));
        cases.push((format!("areas-{direction:?}"), root));
    }
    // Areas that no item names still size the explicit grid: two columns
    // from `'a b'`, so two automatic items stand side by side; and an
    // explicit `a-start` after the area's own, which the area's first line
    // wins.
    for (name, template, areas) in [
        ("unnamed-items", None, "'a b'"),
        ("unnamed-items-rows", None, "'a' 'b'"),
        (
            "explicit-after-area",
            Some("[x] 41px [a-start] 37px"),
            "'a b'",
        ),
    ] {
        let mut items: Vec<Node> = (0..2)
            .map(|i| {
                Node::default()
                    .with(P::Height(Size::Px(11 + i)))
                    .with(P::Width(Size::Px(17)))
            })
            .collect();
        if template.is_some() {
            items[0] = items[0].clone().with(P::NamedColumn("a"));
        }
        let mut root = Node {
            children: items,
            ..Node::default()
        }
        .with(P::Display(Display::Grid))
        .with(P::Width(Size::Px(203)))
        .with(P::NamedAreas(areas));
        if let Some(template) = template {
            root = root.with(P::NamedColumns(template));
        }
        cases.push((name.to_owned(), root));
    }
    cases
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_named_grid_lines_controls_match_their_captures() {
    super::inline::browser_matches_capture("named-grid-lines", &named_grid_lines());
}

#[test]
fn named_grid_lines_place_the_item_in_the_browser_track() {
    super::inline::matches_browser("named-grid-lines", &named_grid_lines());
}

#[test]
fn seeded_grid_line_resolution_is_refused_by_the_browser_capture() {
    let failures = super::inline::compare("named-grid-lines", &named_grid_lines(), |frames| {
        frames[1].as_mut().unwrap().rect[0] += 64;
    });
    assert_eq!(failures.len(), named_grid_lines().len());
}

pub(super) fn length_math() -> Vec<(String, Node)> {
    use crate::property::LengthMath;
    [Display::Block, Display::Flex, Display::Grid]
        .into_iter()
        .flat_map(|display| {
            // The sum wins in the first five, the last three of them a unit
            // apart in exact and single-precision evaluation of the
            // percentage term; `2px` wins in the next three; the last two
            // cross the bound as the percentage basis changes.
            [
                (311, 91, 97),
                (521, 3, 201),
                (800, 53, 5),
                (300, 29, 3),
                (700, 57, 13),
                (311, 0, 1),
                (100, 1, 0),
                (63, 2, 0),
                (150, 1, 0),
                (250, 1, 0),
            ]
            .map(move |(width, percentage, pixels)| {
                let node = Node {
                    children: vec![Node::default()
                        .with(P::MathWidth(LengthMath(percentage, pixels)))
                        .with(P::Height(Size::Px(18)))],
                    ..Node::default()
                }
                .with(P::Display(display))
                .with(P::Width(Size::Px(width)));
                (format!("{display:?}-{width}-{percentage}-{pixels}"), node)
            })
        })
        .collect()
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_length_math_controls_match_their_captures() {
    super::inline::browser_matches_capture("length-math", &length_math());
}

#[test]
fn length_math_resolves_against_the_browser_containing_block() {
    super::inline::matches_browser("length-math", &length_math());
}

/// Seeds that delete the comparison: storing only its first argument
/// (`2px`) or only its second (the sum). Each turns the controls where the
/// other argument wins into differences.
#[test]
fn seeded_comparison_arguments_are_refused_by_the_browser_capture() {
    let capture =
        std::fs::read_to_string(crate::captures::data_path("controls-length-math.tsv")).unwrap();
    for (argument, wins) in [(0, "sum"), (1, "2px")] {
        let mut failed = Vec::new();
        for ((name, node), row) in length_math().iter().zip(capture.lines()) {
            let mut fields = row.split('\t').skip(2);
            let expected = crate::captures::parse_frames(0, &mut fields).unwrap();
            let seeds = crate::engine::Seeds {
                math_argument: Some(argument),
                ..Default::default()
            };
            let crate::engine::Reading::Frames(actual) =
                crate::engine::read_seeded_for(super::inline::harness(), node, seeds).unwrap()
            else {
                panic!("{name}: no frames");
            };
            let result = crate::geometry::compare_all(&expected, &actual);
            if result.difference.is_some() {
                failed.push(name.clone());
            }
        }
        // Each display has five controls where the sum wins and three where
        // `2px` wins; of the two crossing ones, 150 px gives `2px` and 250 px
        // gives the sum. The sum alone is a linear length, evaluated exactly,
        // which also moves `800-53-5` by a unit.
        let suffixes: &[&str] = if wins == "sum" {
            &[
                "311-91-97",
                "521-3-201",
                "800-53-5",
                "300-29-3",
                "700-57-13",
                "250-1-0",
            ]
        } else {
            &["800-53-5", "311-0-1", "100-1-0", "63-2-0", "150-1-0"]
        };
        let expected: Vec<String> = ["Block", "Flex", "Grid"]
            .iter()
            .flat_map(|display| suffixes.iter().map(move |s| format!("{display}-{s}")))
            .collect();
        assert_eq!(failed, expected, "argument {argument}");
    }
}

#[test]
fn seeded_length_math_width_is_refused_by_the_browser_capture() {
    let failures = super::inline::compare("length-math", &length_math(), |frames| {
        frames[1].as_mut().unwrap().rect[2] += 64;
    });
    assert_eq!(failures.len(), length_math().len());
}

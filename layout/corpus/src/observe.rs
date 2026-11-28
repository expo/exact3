//! Browser observations of the two writers: the user-agent style of an
//! unstyled box, and each declaration row's effect on the computed style of
//! its box and of an undeclared child.
use crate::{
    browser::Browser,
    computed,
    document::{viewport, Node},
    property::Property,
};
use exact_layout::{Direction, Display, TextStyle};

/// The engine's computed values for every authored box, in preorder.
fn engine_rows(document: &Node) -> Vec<Vec<String>> {
    fn visit(
        node: &Node,
        direction: Direction,
        text: &TextStyle,
        parent: Display,
        rows: &mut Vec<Vec<String>>,
    ) {
        let (style, text) = node.computed(direction, text, parent);
        rows.push(computed::engine(&style, &text));
        for child in &node.children {
            visit(child, style.writing.direction, &text, style.display, rows);
        }
    }
    let (root, text) = viewport().computed(Direction::Ltr, &TextStyle::default(), Display::Block);
    let mut rows = Vec::new();
    visit(
        document,
        root.writing.direction,
        &text,
        root.display,
        &mut rows,
    );
    rows
}

/// Every row where the engine's computed value and the browser's disagree.
fn disagreements(browser: &mut Browser, label: &str, document: &Node) -> Vec<String> {
    let names = computed::names();
    let observed = browser
        .computed(&[document], &names)
        .unwrap()
        .pop()
        .unwrap();
    let mut failures = Vec::new();
    for (index, (engine, values)) in engine_rows(document).iter().zip(&observed).enumerate() {
        let browser = computed::browser(values);
        for ((name, _), (engine, browser)) in computed::ROWS.iter().zip(engine.iter().zip(&browser))
        {
            if !computed::agree(engine, browser) {
                failures.push(format!(
                    "{label} box {index} {name}: engine {engine}, browser {browser}"
                ));
            }
        }
    }
    failures
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_user_agent_style_is_the_engine_initial_style() {
    let mut browser = Browser::start().unwrap();
    let mut document = Node::default();
    document.children.push(Node::default());
    let failures = disagreements(&mut browser, "unstyled", &document);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_ahem_line_and_baseline_match_at_every_generator_font_size() {
    use crate::{
        engine::{read, Reading},
        geometry::compare,
    };
    use exact_layout::{AlignItems, Display};
    // A 16 px line at `line-height: normal` is exactly one em in the browser.
    let mut line = Node::default();
    line.children.push(Node {
        text: "X".into(),
        ..Node::default()
    });
    // Baseline alignment places each item by its rounded ascent.
    let mut baselines = Node::default()
        .with(Property::Display(Display::Flex))
        .with(Property::AlignItems(AlignItems::Baseline));
    for size in [40, 0, 1, 4, 5, 6, 8, 10, 13, 16, 20] {
        baselines.children.push(Node {
            text: "X".into(),
            ..Node::default().with(Property::FontSize(size))
        });
    }
    let mut browser = Browser::start().unwrap();
    let expected = browser.capture(&[&line, &baselines]).unwrap();
    assert_eq!(
        expected[0][1].as_ref().unwrap().rect[3],
        1024,
        "{:?}",
        expected[0]
    );
    for (document, expected) in [&line, &baselines].into_iter().zip(&expected) {
        let Ok(Reading::Frames(actual)) = read(document) else {
            panic!("engine did not lay out the control")
        };
        assert_eq!(compare(expected, &actual), None, "{expected:?}\n{actual:?}");
    }
}

/// A box with the declaration and an undeclared child, so both the declared
/// and the inherited or initial value are compared.
fn declared(property: &Property) -> Node {
    let mut document = Node::default().with(property.clone());
    document.children.push(Node::default());
    document
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_each_declaration_row_is_observed_in_both_writers() {
    use crate::{
        generate::generate,
        ranges::{seeds, Set},
    };
    use std::collections::BTreeMap;
    let mut browser = Browser::start().unwrap();
    let unstyled = engine_rows(&declared(&Property::Order(0)))[0].clone();
    let mut failures = Vec::new();
    // Each row's sample changes the browser's computed style and the engine's,
    // in the same rows.
    let samples = Property::samples();
    for property in samples.iter().filter(|p| p.has_engine_projection()) {
        let document = declared(&property);
        let label = format!("{:?}", property.declaration());
        failures.extend(disagreements(&mut browser, &label, &document));
        let engine = &engine_rows(&document)[0];
        if engine == &unstyled {
            failures.push(format!("{label} changes no engine row"));
        }
    }
    // Every declaration the generator and the reducer write.
    fn collect(node: &Node, rows: &mut BTreeMap<String, Property>) {
        for property in &node.properties {
            let mut pending = vec![property.clone()];
            while let Some(p) = pending.pop() {
                pending.extend(p.simpler());
                rows.insert(format!("{:?}", p.declaration()), p);
            }
        }
        for child in &node.children {
            collect(child, rows);
        }
    }
    let mut rows = BTreeMap::new();
    for set in [Set::Development, Set::HeldOut] {
        for seed in seeds(set) {
            collect(&generate(seed), &mut rows);
        }
    }
    assert!(rows.len() > 300, "{} declarations", rows.len());
    let mut contextual = 0;
    for (label, property) in &rows {
        if property.requires_layout_context() {
            contextual += 1;
        } else {
            failures.extend(disagreements(&mut browser, label, &declared(property)));
        }
    }
    println!(
        "observed {} rows and {} declarations, {contextual} declarations checked through layout",
        samples.iter().filter(|p| p.has_engine_projection()).count(),
        rows.len() - contextual
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_one_and_twenty_nine_percent_read_exactly_as_the_engine_holds_them() {
    use crate::property::Size;
    let mut browser = Browser::start().unwrap();
    let names = computed::names();
    let row = names.iter().position(|name| *name == "width").unwrap();
    let observed: Vec<(u16, String)> = [1, 29]
        .into_iter()
        .map(|p| {
            let document = declared(&Property::Width(Size::Percent(p)));
            let values = browser
                .computed(&[&document], &names)
                .unwrap()
                .pop()
                .unwrap();
            (p, computed::browser(&values[0])[row].clone())
        })
        .collect();
    assert_eq!(
        computed::percentage_failures(computed::written_percentage, &observed),
        Vec::<String>::new()
    );
    // The same comparison refuses the nearest binary fraction.
    assert_eq!(
        computed::percentage_failures(computed::binary_fraction_percentage, &observed).len(),
        4
    );
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_observation_refuses_a_row_written_to_another_field() {
    use crate::property::Size;
    // The declaration says `height`; the engine writer wrote `width`.
    let mut browser = Browser::start().unwrap();
    let written = declared(&Property::Height(Size::Px(9)));
    let names = computed::names();
    let observed = browser
        .computed(&[&written], &names)
        .unwrap()
        .pop()
        .unwrap();
    let browser_rows = computed::browser(&observed[0]);
    let engine = &engine_rows(&declared(&Property::Width(Size::Px(9))))[0];
    let differing: Vec<_> = computed::ROWS
        .iter()
        .zip(engine.iter().zip(&browser_rows))
        .filter(|(_, (e, b))| !computed::agree(e, b))
        .map(|((name, _), _)| *name)
        .collect();
    assert_eq!(differing, ["width", "height"]);
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_scroll_extent_controls_fix_the_rounding_and_overflow_direction() {
    use crate::{
        engine::{browser_pixels, overflow_directions},
        property::{Length, Size},
    };
    let mut browser = Browser::start().unwrap();
    // Just below, at and just above half a pixel, at three box positions.
    let mut documents = Vec::new();
    for position in [0, 16, 32] {
        for fraction in [31, 32, 33] {
            let mut document = Node::default()
                .with(Property::Width(Size::Px(5)))
                .with(Property::MarginLeft(Length::Units(position)));
            document.children.push(
                Node::default()
                    .with(Property::Width(Size::Units(6400 + fraction)))
                    .with(Property::Height(Size::Px(1))),
            );
            documents.push((document, browser_pixels(i32::from(6400 + fraction))));
        }
    }
    let nodes: Vec<_> = documents.iter().map(|(d, _)| d).collect();
    for (frames, (_, expected)) in browser.capture(&nodes).unwrap().iter().zip(&documents) {
        assert_eq!(
            frames[0].as_ref().unwrap().scroll[0],
            *expected,
            "{frames:?}"
        );
    }
    assert_eq!(
        documents.iter().map(|d| d.1).collect::<Vec<_>>()[..3],
        [100, 101, 101]
    );
    assert_eq!(
        direction_control(&mut browser, overflow_directions),
        (0, 12)
    );
}

/// A child overflowing a 100 × 50 flex container in each direction, flex
/// direction, wrap and overflow: the count of documents whose browser extents
/// are not the rule's reading of the browser's own rectangles, and of those
/// the rule reverses.
fn direction_control(
    browser: &mut Browser,
    rule: fn(&exact_layout::BoxStyle) -> (bool, bool),
) -> (usize, usize) {
    use crate::{
        engine::browser_pixels,
        property::{Length, Size},
    };
    use exact_layout::{FlexDirection as FD, FlexWrap as FW, Overflow};
    let mut documents = Vec::new();
    for direction in [Direction::Ltr, Direction::Rtl] {
        for flow in [FD::Row, FD::RowReverse, FD::Column, FD::ColumnReverse] {
            for wrap in [FW::Nowrap, FW::WrapReverse] {
                for overflow in [Overflow::Visible, Overflow::Hidden] {
                    let mut document = Node::default()
                        .with(Property::Display(exact_layout::Display::Flex))
                        .with(Property::Direction(direction))
                        .with(Property::FlexDirection(flow))
                        .with(Property::FlexWrap(wrap))
                        .with(Property::Overflow(overflow))
                        .with(Property::Width(Size::Px(100)))
                        .with(Property::Height(Size::Px(50)))
                        .with(Property::MarginLeft(Length::Px(200)))
                        .with(Property::MarginTop(Length::Px(200)));
                    document.children.push(
                        Node::default()
                            .with(Property::Width(Size::Px(150)))
                            .with(Property::Height(Size::Px(80)))
                            .with(Property::FlexShrink(crate::property::Factor(0))),
                    );
                    documents.push(document);
                }
            }
        }
    }
    let nodes: Vec<_> = documents.iter().collect();
    let (mut wrong, mut reversed) = (0, 0);
    for (frames, document) in browser.capture(&nodes).unwrap().iter().zip(&documents) {
        let (style, _) = document.computed(Direction::Ltr, &TextStyle::default(), Display::Block);
        let (leftward, upward) = rule(&style);
        let [rx, ry, rw, rh] = frames[0].as_ref().unwrap().rect;
        let [cx, cy, cw, ch] = frames[1].as_ref().unwrap().rect;
        let x = if leftward {
            rx + rw - cx.min(rx)
        } else {
            (cx + cw).max(rx + rw) - rx
        };
        let y = if upward {
            ry + rh - cy.min(ry)
        } else {
            (cy + ch).max(ry + rh) - ry
        };
        reversed += usize::from(leftward != (style.writing.direction == Direction::Rtl) || upward);
        wrong += usize::from(frames[0].as_ref().unwrap().scroll != [x, y].map(browser_pixels));
    }
    (wrong, reversed)
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_direction_control_refuses_a_rule_that_ignores_flex_reversal() {
    let mut browser = Browser::start().unwrap();
    let direction_only =
        |s: &exact_layout::BoxStyle| (s.writing.direction == Direction::Rtl, false);
    assert_eq!(direction_control(&mut browser, direction_only), (12, 0));
    let always = |s: &exact_layout::BoxStyle| {
        let (x, y) = crate::engine::overflow_directions(&{
            let mut hidden = s.clone();
            hidden.overflow = [exact_layout::Overflow::Hidden; 2];
            hidden
        });
        (x, y)
    };
    assert_eq!(direction_control(&mut browser, always).0, 12);
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_seeded_wrapping_reads_the_actual_line_count() {
    use crate::{
        engine::{read, Reading},
        geometry::compare,
    };
    let mut document = crate::generate::generate(6000);
    let mut browser = Browser::start().unwrap();
    let expected = browser.capture(&[&document]).unwrap().remove(0);
    let row = |node: &Node| {
        let Reading::Frames(frames) = read(node).unwrap() else {
            panic!("wrapping control did not lay out");
        };
        frames
    };
    assert_eq!(compare(&expected, &row(&document)), None);
    let before = expected[0].as_ref().unwrap().rect[3];
    document.set(Property::WhiteSpace(exact_layout::WhiteSpace::Nowrap));
    let changed = compare(&expected, &row(&document)).unwrap();
    assert_eq!((changed.node, changed.edge), (0, "height"));
    assert!(changed.actual.unwrap() < before);
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_seeded_inline_split_changes_the_authored_span_rect() {
    use crate::geometry::compare;

    let mut document = crate::generate::generate(7002);
    let mut browser = Browser::start().unwrap();
    let expected = browser.capture(&[&document]).unwrap().remove(0);
    assert!(expected[1].as_ref().unwrap().rect[3] > 16 * 64);
    document.children[0].set(Property::WhiteSpace(exact_layout::WhiteSpace::Nowrap));
    let single_line = browser.capture(&[&document]).unwrap().remove(0);
    assert!(single_line[1].as_ref().unwrap().rect[3] < expected[1].as_ref().unwrap().rect[3]);
    let mut seeded = expected.clone();
    seeded[1] = single_line[1].clone();
    let difference = compare(&expected, &seeded).unwrap();
    assert_eq!(difference.node, 1);
    assert!(difference.actual.is_some());
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_seeded_float_exclusion_changes_text_height() {
    use crate::{
        engine::{read, Reading},
        geometry::compare,
        property::Size,
    };
    use exact_layout::FloatSide;

    let mut root = Node::default().with(Property::Width(Size::Px(96)));
    root.children = vec![
        Node::default()
            .with(Property::Float(FloatSide::Left))
            .with(Property::Width(Size::Px(45)))
            .with(Property::Height(Size::Px(50))),
        Node {
            text: "XX XX XX XX XX XX".into(),
            ..Node::default()
        },
    ];
    let expected = Browser::start()
        .unwrap()
        .capture(&[&root])
        .unwrap()
        .remove(0);
    let frames = |node: &Node| {
        let Reading::Frames(frames) = read(node).unwrap() else {
            panic!("float control did not lay out");
        };
        frames
    };
    assert_eq!(compare(&expected, &frames(&root)), None);
    root.children[0].set(Property::Float(FloatSide::None));
    let actual = frames(&root);
    assert!(actual[2].as_ref().unwrap().rect[3] < expected[2].as_ref().unwrap().rect[3]);
    assert!(compare(&expected, &actual).is_some());
}

/// A 100 × 60 `overflow: auto` box. Without `cross` its child is 50 px wide
/// and `excess` sixty-fourths taller than the box; with it the child is 5 px
/// taller, so the vertical bar shows, and `excess` wider than the 87 px that
/// bar leaves: the horizontal bar then shows only because the other took
/// space.
fn threshold(excess: i32, cross: bool, direction: Direction) -> Node {
    use crate::property::Size;
    let mut document = Node::default()
        .with(Property::Overflow(exact_layout::Overflow::Auto))
        .with(Property::Direction(direction))
        .with(Property::Width(Size::Px(100)))
        .with(Property::Height(Size::Px(60)));
    let [width, height] = if cross {
        [(100 - 13) * 64 + excess, 65 * 64]
    } else {
        [50 * 64, 60 * 64 + excess]
    };
    document.children.push(
        Node::default()
            .with(Property::Width(Size::Units(width as u16)))
            .with(Property::Height(Size::Units(height as u16))),
    );
    document
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_seeded_host_activation_reports_an_incorrect_scrollport() {
    use crate::{
        engine::{read_for, read_seeded, Reading, Seeds},
        geometry::compare,
        ranges::selected,
    };
    let corpus = selected("scroll").unwrap();
    let mut browser = Browser::start_for(corpus).unwrap();
    let mut documents = Vec::new();
    for direction in [Direction::Ltr, Direction::Rtl] {
        for cross in [false, true] {
            for excess in [-64, -33, -32, -31, -1, 0, 1, 31, 32, 33, 64] {
                documents.push((excess, direction, threshold(excess, cross, direction)));
            }
        }
    }
    let nodes: Vec<_> = documents.iter().map(|(.., d)| d).collect();
    let captured = browser.capture(&nodes).unwrap();
    let mut shown = Vec::new();
    for ((excess, direction, document), expected) in documents.iter().zip(&captured) {
        let Reading::Frames(actual) = read_for(corpus, document).unwrap() else {
            panic!("expected scroll geometry");
        };
        if let Some(d) = compare(expected, &actual) {
            println!("{excess} {direction:?} {d}");
        }
        let port = expected[0].as_ref().unwrap().port.unwrap();
        shown.push((*excess, port[2] < 100 * 64, port[3] < 60 * 64));
        if port[2] < 100 * 64 {
            // A host that never shows an automatic bar reads another port.
            let seeds = Seeds {
                current: true,
                never_activates: true,
                ..Seeds::default()
            };
            let Reading::Frames(seeded) = read_seeded(document, &seeds).unwrap() else {
                panic!("seed should lay out");
            };
            assert!(compare(expected, &seeded).unwrap().edge.starts_with("port"));
        }
    }
    println!("{shown:?}");
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_seeded_margin_divider_moves_the_adjoining_sibling() {
    use crate::{
        engine::{read, Reading},
        geometry::compare,
        property::{Length, Size},
    };
    let mut document = Node::default();
    document.children = vec![
        Node::default()
            .with(Property::Height(Size::Px(10)))
            .with(Property::MarginBottom(Length::Px(20))),
        Node::default(),
        Node::default()
            .with(Property::Height(Size::Px(10)))
            .with(Property::MarginTop(Length::Px(13))),
    ];
    let mut browser = Browser::start().unwrap();
    let expected = browser.capture(&[&document]).unwrap().remove(0);
    let actual = |node: &Node| {
        let Reading::Frames(frames) = read(node).unwrap() else {
            panic!("missing margin control frames");
        };
        frames
    };
    assert_eq!(compare(&expected, &actual(&document)), None);
    assert_eq!(expected[3].as_ref().unwrap().rect[1], 30 * 64);
    document.children[1].set(Property::PaddingTop(crate::property::Extent::Px(1)));
    let divided = actual(&document);
    assert_eq!(divided[3].as_ref().unwrap().rect[1], 44 * 64);
    assert_eq!(compare(&expected, &divided).unwrap().edge, "height");
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_seeded_intrinsic_track_uses_the_selected_contribution() {
    use crate::{
        engine::{read, Reading},
        geometry::compare,
        property::{Breadth, Template, Track},
    };
    use exact_layout::Display;
    let track = |breadth| Property::GridColumns(Template::tracks(vec![Track::Breadth(breadth)]));
    let mut document = Node::default()
        .with(Property::Display(Display::Grid))
        .with(track(Breadth::MAX_CONTENT));
    document.children.push(Node {
        text: "XX XX".into(),
        ..Node::default()
    });
    let mut browser = Browser::start().unwrap();
    let expected = browser.capture(&[&document]).unwrap().remove(0);
    let row = |document: &Node| {
        let Reading::Frames(frames) = read(document).unwrap() else {
            panic!("missing grid control frames");
        };
        frames
    };
    assert_eq!(compare(&expected, &row(&document)), None);
    assert_eq!(expected[1].as_ref().unwrap().rect[2], 80 * 64);
    document.set(track(Breadth::MIN_CONTENT));
    let seeded = row(&document);
    assert_eq!(seeded[1].as_ref().unwrap().rect[2], 32 * 64);
    assert!(compare(&expected, &seeded).is_some());
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_seeded_image_measurement_controls_natural_size() {
    use crate::{
        document::Element,
        engine::{read, Reading},
        geometry::compare,
        ranges::Corpus,
    };
    let mut document = Node {
        element: Element::image(48, 24),
        ..Node::default()
    }
    .with(Property::Display(exact_layout::Display::Block));
    let mut browser = Browser::start_for(Corpus::for_seed(12000)).unwrap();
    let expected = browser.capture(&[&document]).unwrap().remove(0);
    assert_eq!(expected[0].as_ref().unwrap().rect, [0, 0, 48 * 64, 24 * 64]);
    let frames = |node: &Node| {
        let Reading::Frames(frames) = read(node).unwrap() else {
            panic!("missing image geometry");
        };
        frames
    };
    assert_eq!(compare(&expected, &frames(&document)), None);
    document.element = Element::image(49, 24);
    let difference = compare(&expected, &frames(&document)).unwrap();
    assert_eq!(
        (difference.edge, difference.actual),
        ("width", Some(49 * 64))
    );
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_seeded_nested_cross_size_reaches_outer_container() {
    use crate::{
        engine::{read, Reading},
        geometry::compare,
        property::Size,
    };
    use exact_layout::{Display, FlexDirection, WhiteSpace};

    let mut root = Node::default()
        .with(Property::Display(Display::Flex))
        .with(Property::FlexDirection(FlexDirection::Column))
        .with(Property::Width(Size::Px(80)));
    let mut grid = Node::default().with(Property::Display(Display::Grid));
    let mut block = Node::default();
    block.children.push(Node {
        text: "XX XX XX XX".into(),
        ..Node::default()
    });
    grid.children.push(block);
    root.children.push(grid);
    let frames = |node: &Node| {
        let Reading::Frames(frames) = read(node).unwrap() else {
            panic!("missing nested frames");
        };
        frames
    };
    let expected = Browser::start()
        .unwrap()
        .capture(&[&root])
        .unwrap()
        .remove(0);
    assert_eq!(expected[0].as_ref().unwrap().rect[3], 32 * 64);
    assert_eq!(compare(&expected, &frames(&root)), None);
    root.children[0].children[0].children[0].set(Property::WhiteSpace(WhiteSpace::Nowrap));
    let difference = compare(&expected, &frames(&root)).unwrap();
    assert_eq!(
        (difference.node, difference.edge, difference.actual),
        (0, "height", Some(16 * 64))
    );
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_seeded_swapped_float_and_clear_sides_are_refused() {
    use exact_layout::{ClearSide, FloatSide};
    let mut browser = Browser::start().unwrap();
    let names = computed::names();
    for (written, engine) in [
        (
            Property::Clear(ClearSide::Left),
            Property::Clear(ClearSide::Right),
        ),
        (
            Property::Clear(ClearSide::Right),
            Property::Clear(ClearSide::Left),
        ),
        (
            Property::Float(FloatSide::Left),
            Property::Float(FloatSide::Right),
        ),
        (
            Property::Float(FloatSide::Right),
            Property::Float(FloatSide::Left),
        ),
    ] {
        // Each side read alike in both writers agrees.
        assert!(disagreements(&mut browser, "side", &declared(&written)).is_empty());
        // The browser told one side and the engine the other disagree on
        // that row, whatever the shared table spells.
        let observed = browser
            .computed(&[&declared(&written)], &names)
            .unwrap()
            .pop()
            .unwrap();
        let browser_rows = computed::browser(&observed[0]);
        let engine_row = &engine_rows(&declared(&engine))[0];
        let differing: Vec<_> = computed::ROWS
            .iter()
            .zip(engine_row.iter().zip(&browser_rows))
            .filter(|(_, (e, b))| !computed::agree(e, b))
            .map(|((name, _), _)| *name)
            .collect();
        assert_eq!(differing, [written.declaration().0], "{written:?}");
    }
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_image_display_is_blockified_in_flex_and_grid_in_both_writers() {
    use crate::document::Element;
    use exact_layout::Display as D;
    let mut browser = Browser::start_for(crate::ranges::selected("replaced").unwrap()).unwrap();
    for context in [D::Block, D::Flex, D::Grid] {
        let mut document = Node::default().with(Property::Display(context));
        document.children.push(Node {
            element: Element::image(40, 20),
            ..Node::default()
        });
        let failures = disagreements(&mut browser, "image", &document);
        assert!(failures.is_empty(), "{context:?} {failures:?}");
        // An engine writer that ignored the parent reads `inline` in flex and
        // grid.
        let (style, _) =
            document.children[0].computed(Direction::Ltr, &TextStyle::default(), D::Block);
        let names = computed::names();
        let observed = browser
            .computed(&[&document], &names)
            .unwrap()
            .pop()
            .unwrap();
        let display = computed::browser(&observed[1])[0].clone();
        assert_eq!(style.display, D::Inline);
        assert_eq!(
            display == "inline",
            context == D::Block,
            "{context:?} {display}"
        );
    }
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_content_sized_row_keyword_moves_a_measured_edge() {
    use crate::{
        engine::{read_for, Reading},
        geometry::compare,
        property::{Breadth, Size, Template, Track},
    };
    let corpus = crate::ranges::selected("sizing").unwrap();
    let mut browser = Browser::start_for(corpus).unwrap();
    let row = |track: Track| {
        let mut grid = Node::default()
            .with(Property::Display(exact_layout::Display::Grid))
            .with(Property::Width(Size::Px(120)))
            .with(Property::Height(Size::Px(140)))
            .with(Property::GridRows(Template::tracks(vec![
                track,
                Track::fixed(17),
            ])));
        grid.children.push(Node {
            text: "XX XXX X".into(),
            ..Node::default().with(Property::Width(Size::Px(40)))
        });
        grid
    };
    let documents = [
        row(Track::Breadth(Breadth::AUTO)),
        row(Track::Breadth(Breadth::MAX_CONTENT)),
        row(Track::Breadth(Breadth::MIN_CONTENT)),
    ];
    let captured = browser
        .capture(&documents.iter().collect::<Vec<_>>())
        .unwrap();
    for (document, expected) in documents.iter().zip(&captured) {
        let Reading::Frames(actual) = read_for(corpus, document).unwrap() else {
            panic!("the grid lays out")
        };
        assert_eq!(compare(expected, &actual), None);
    }
    // `auto` takes the definite height's space; the content keywords do not.
    assert_ne!(
        captured[0][1].as_ref().unwrap().rect[3],
        captured[1][1].as_ref().unwrap().rect[3]
    );
    assert_eq!(captured[1], captured[2]);
}

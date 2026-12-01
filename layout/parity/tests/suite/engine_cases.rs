//! Engine cases: recorded and constructed layouts with their expected frames.
use super::*;

#[test]
fn measured_checkbox_uses_the_reported_content_size() {
    let mut case = super::super::corpus::rust_case(
        r#"["checkbox",[[1,null,"Control","","",{"props":["type=Str(\"checkbox\")"],"intrinsic":[22,24]}]],[[1,[0,0,22,24]]],""]"#,
    );
    assert_eq!(evaluate(&case, 0.), Outcome::Matched);
    case.native.get_mut(&1).unwrap().intrinsic = Some([23., 24.]);
    assert_eq!(
        evaluate(&case, 0.),
        Outcome::Differs("#1 width expected 22 got 23".into())
    );
}

/// Lays out "a" at 10 px and "b" at 24 px of one face; the host replies with
/// the face `reply` names for each request. Returns the width, whether the
/// result is provisional, and the instance each text was requested in.
fn two_sizes(reply: fn(FontId) -> FontId) -> (LayoutUnit, bool, HashMap<String, FontId>) {
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        BoxStyle {
            display: Display::Block,
            ..Default::default()
        },
    );
    for (text, size) in [("a", 10.), ("b", 24.)] {
        let node = tree.insert(Some(root), BoxStyle::default());
        let mut style = TextStyle::default();
        style.font.font = FontId(9);
        style.font.size = size;
        tree.set_text_style(node, style);
        tree.set_text(node, text.into());
    }
    let registry = SolverRegistry::new(exact_layout_block::block_factory);
    let mut job = LayoutJob::new(1, 1, tree, registry);
    job.start(root, ConstraintSpace::default(), Solver::Block)
        .unwrap();
    let mut instances = HashMap::new();
    let placed = loop {
        match job.step(&mut Budget::new(256)) {
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let req = input.request();
                    let text = &req.paragraph[req.target.clone()];
                    instances.insert(text.to_owned(), req.font);
                    let mut run = DeterministicShaper {
                        em: req.font.size(),
                    }
                    .shape(&req);
                    run.font = reply(req.font);
                    job.deliver_shaping(ticket, Ok(run)).unwrap();
                }
            }
            Poll::Done(a) => break a.root,
            Poll::Refused(e) => panic!("{e:?}"),
            Poll::Yielded => (),
        }
    };
    let root = job.arena().get(placed);
    (root.size.width, root.provisional.is_some(), instances)
}

#[test]
fn two_sizes_of_one_face_reach_the_shaping_host_separately() {
    let (width, provisional, instances) = two_sizes(|requested| requested);
    assert_eq!((width, provisional), (unit(34.), false));
    assert_eq!(instances["a"].0, instances["b"].0);
    assert_eq!([instances["a"].size(), instances["b"].size()], [10., 24.]);
    assert_ne!(
        instances["a"], instances["b"],
        "one face at 10px and 24px must issue distinct instances"
    );
    // A substituted face keeps the requested size; a reply that reverts to the
    // catalogue's initial size is refused before it is cached.
    let substituted = two_sizes(|requested| FontId(7).at_size(requested.size()));
    assert_eq!((substituted.0, substituted.1), (unit(34.), false));
    assert!(
        two_sizes(|_| FontId(7)).1,
        "a 16 px reply to a 24 px request"
    );
}

#[test]
fn positioned_control_fills_between_insets_and_respects_its_maximum() {
    let cases = include_str!("../../cases/browser_controls.cases");
    for label in [
        "289/checkbox absolute between insets auto",
        "289/checkbox grid max-width",
        "431/progress `width:auto` grid aspect-ratio",
    ] {
        let line = cases
            .lines()
            .find(|line| line.starts_with(&format!("[\"{label}\",")))
            .unwrap();
        assert!(
            matches!(
                evaluate(&super::super::corpus::rust_case(line), 0.),
                Outcome::Partial(_)
            ),
            "{label}"
        );
    }
}

#[test]
fn natural_object_and_ratio_only_object_answer_the_same_offer_differently() {
    let cases = include_str!("../../cases/browser_replaced.cases");
    for name in ["428/canvas ratio 16/9", "428/iframe ratio 16/9"] {
        let line = cases
            .lines()
            .find(|line| line.starts_with(&format!("[\"{name}\",")))
            .unwrap();
        assert!(
            matches!(
                evaluate(&super::super::corpus::rust_case(line), 0.),
                Outcome::Partial(_)
            ),
            "{name}"
        );
    }
}

#[test]
fn cyclic_replaced_minimum_keeps_the_length_in_a_percentage_expression() {
    let cases = include_str!("../../cases/browser_replaced_minimum.cases");
    for name in [
        "10/iframe width:100%;min-width:calc(250px + 10%)",
        "10/canvas max-width:100%;min-width:10%",
    ] {
        let line = cases
            .lines()
            .find(|line| line.starts_with(&format!("[\"{name}\",")))
            .unwrap();
        let result = evaluate(&super::super::corpus::rust_case(line), 0.);
        assert!(matches!(result, Outcome::Partial(_)), "{name}: {result:?}");
    }
}

#[test]
fn a_border_box_ratio_includes_the_block_padding_floor() {
    let line = include_str!("../../cases/browser_replaced_constraints.cases")
        .lines()
        .find(|l| l.starts_with("[\"652/iframe narrow "))
        .unwrap();
    let result = evaluate(&super::super::corpus::rust_case(line), 0.);
    assert!(matches!(result, Outcome::Partial(_)), "{result:?}");
}

#[test]
fn a_controls_automatic_ratio_dependent_height_fits_its_content() {
    for name in [
        "289/checkbox block aspect-ratio",
        "289/switch flex row aspect-ratio",
    ] {
        let line = include_str!("../../cases/browser_controls.cases")
            .lines()
            .find(|l| l.starts_with(&format!("[\"{name}\",")))
            .unwrap();
        let result = evaluate(&super::super::corpus::rust_case(line), 0.);
        assert!(matches!(result, Outcome::Partial(_)), "{name}: {result:?}");
    }
}

#[test]
fn a_native_fields_baseline_follows_the_height_it_is_given() {
    // A 40 px field draws its 19 px line centred: its baseline is 15.2 + 10.5.
    // A field without native appearance keeps its line at the top.
    let line = |look: &str| {
        format!(
            r#"["baseline",[[1,null,"View","width:400px;display:flex;align-items:baseline",""],[2,1,"TextInput","height:40px{look}","",{{"props":[]}}],[3,1,"TextInput","appearance:none","",{{"props":[]}}]],[[2,[0,0,null,40]],[3,[200,10.5,200,19]]],""]"#
        )
    };
    assert_eq!(
        evaluate(&super::super::corpus::rust_case(&line("")), 0.),
        Outcome::Partial("7/12 frame edges compared; unrecorded #1 (all edges), #2 width".into())
    );
    assert_eq!(
        evaluate(
            &super::super::corpus::rust_case(&line(";appearance:none")),
            0.
        ),
        Outcome::Differs("#3 y expected 10.5 got 0".into())
    );
}

/// A block with a 100 px left float, then a 60 by 20 measured leaf: the leaf's
/// placement after a float, which once panicked in the block parent.
fn leaf_after_a_float(direction: Direction) -> (LayoutPoint, LayoutSize) {
    let block = |size: [LengthValue; 2], float| BoxStyle {
        display: Display::Block,
        size,
        float,
        ..Default::default()
    };
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        BoxStyle {
            writing: Writing {
                direction,
                ..Default::default()
            },
            ..block([LengthValue::Px(400.), LengthValue::Auto], FloatSide::None)
        },
    );
    tree.insert(
        Some(root),
        block(
            [LengthValue::Px(100.), LengthValue::Px(50.)],
            if direction == Direction::Ltr {
                FloatSide::Left
            } else {
                FloatSide::Right
            },
        ),
    );
    let leaf = tree.insert(
        Some(root),
        BoxStyle {
            writing: Writing {
                direction,
                ..Default::default()
            },
            ..block([LengthValue::Auto; 2], FloatSide::None)
        },
    );
    let metrics = LeafMetrics::fixed([unit(60.), unit(20.)]);
    tree.set_measured_leaf(leaf, tree.epoch(leaf), Some(Rc::new(metrics)))
        .unwrap();
    let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
    registry.register_measured_leaves();
    let mut job = LayoutJob::new(1, 1, tree, registry);
    job.start(root, ConstraintSpace::default(), Solver::Block)
        .unwrap();
    let placed = loop {
        match job.step(&mut Budget::new(256)) {
            Poll::Done(a) => break a.root,
            Poll::Refused(e) => panic!("{e:?}"),
            Poll::Yielded => (),
            Poll::NeedsShaping(_) => panic!("no text"),
        }
    };
    let children = job.arena().get(placed).children.clone();
    let child = children.get(1).unwrap();
    let fragment = job.arena().get(child.fragment);
    assert_eq!(fragment.node, leaf);
    (child.offset, fragment.size)
}

#[test]
fn a_measured_block_after_a_float_is_laid_out() {
    let (offset, size) = leaf_after_a_float(Direction::Ltr);
    assert_eq!(
        [offset.y, size.width, size.height],
        [0., 60., 20.].map(unit)
    );
}

#[test]
fn a_measured_block_after_a_float_sits_beside_it() {
    for (direction, x) in [(Direction::Ltr, 100.), (Direction::Rtl, 240.)] {
        let (offset, size) = leaf_after_a_float(direction);
        assert_eq!([offset.x, offset.y, size.width], [x, 0., 60.].map(unit));
    }
}

/// A paragraph holding text and a measured leaf of the default (inline)
/// display, 60 by 40: the number of times its source is read, and the
/// paragraph's height.
fn inline_leaf_in_a_paragraph() -> (u32, Rc<Fragment>, Option<Rc<Fragment>>) {
    struct Counted(Rc<std::cell::Cell<u32>>);
    impl MeasureLeaf for Counted {
        fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
            self.0.set(self.0.get() + 1);
            LeafMetrics {
                baseline: Some(unit(29.)),
                ..LeafMetrics::fixed([unit(60.), unit(40.)])
            }
            .measure(known)
        }
    }
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        BoxStyle {
            display: Display::Block,
            ..Default::default()
        },
    );
    let text = tree.insert(Some(root), BoxStyle::default());
    tree.set_text(text, "ab".into());
    let leaf = tree.insert(Some(root), BoxStyle::default());
    let reads = Rc::new(std::cell::Cell::new(0));
    tree.set_measured_leaf(
        leaf,
        tree.epoch(leaf),
        Some(Rc::new(Counted(reads.clone()))),
    )
    .unwrap();
    let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
    registry.register_measured_leaves();
    let mut job = LayoutJob::new(1, 1, tree, registry);
    job.start(root, ConstraintSpace::default(), Solver::Block)
        .unwrap();
    let placed = loop {
        match job.step(&mut Budget::new(256)) {
            Poll::Done(a) => break a.root,
            Poll::Refused(e) => panic!("{e:?}"),
            Poll::Yielded => (),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let run = DeterministicShaper::default().shape(&input.request());
                    job.deliver_shaping(ticket, Ok(run)).unwrap();
                }
            }
        }
    };
    let paragraph = job.arena().get(placed);
    let leaf = paragraph
        .children
        .iter()
        .map(|child| job.arena().get(child.fragment))
        .find(|child| child.node == leaf);
    (reads.get(), paragraph, leaf)
}

#[test]
fn an_inline_measured_leaf_takes_its_place_on_the_line() {
    let (reads, paragraph, leaf) = inline_leaf_in_a_paragraph();
    assert!(reads > 0, "the leaf's source was never read");
    assert_eq!(paragraph.size.height, unit(40.));
    assert_eq!(paragraph.baselines.first, Some(unit(29.)));
    let leaf = leaf.expect("the paragraph publishes the atomic leaf");
    assert_eq!([leaf.size.width, leaf.size.height], [60., 40.].map(unit));
    assert_eq!(leaf.baselines.last, Some(unit(29.)));
}

/// A ratio-less 300 by 150 replaced leaf in a 400 px grid, laid out through the
/// public block, flex and grid registration: the leaf's width.
fn leaf_in_a_grid(width: f32, sizing: LeafSizing, aspect_ratio: Option<AspectRatio>) -> LayoutSize {
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        BoxStyle {
            display: Display::Grid,
            size: [LengthValue::Px(width), LengthValue::Auto],
            ..Default::default()
        },
    );
    let leaf = tree.insert(
        Some(root),
        BoxStyle {
            display: Display::Block,
            leaf_sizing: sizing,
            aspect_ratio,
            ..Default::default()
        },
    );
    let natural = if sizing.is_replaced() {
        [300., 150.]
    } else {
        [27., 12.]
    };
    let mut metrics = LeafMetrics::fixed(natural.map(unit));
    metrics.has_natural_size = !sizing.is_replaced();
    tree.set_measured_leaf(leaf, tree.epoch(leaf), Some(Rc::new(metrics)))
        .unwrap();
    let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
    registry.register_measured_leaves();
    exact_layout_flex::register_flex(&mut registry);
    exact_layout_grid::register_grid(&mut registry);
    let mut job = LayoutJob::new(1, 1, tree, registry);
    job.start(root, ConstraintSpace::default(), Solver::Grid)
        .unwrap();
    let placed = loop {
        match job.step(&mut Budget::new(256)) {
            Poll::Done(a) => break a.root,
            Poll::Refused(e) => panic!("{e:?}"),
            Poll::Yielded | Poll::NeedsShaping(_) => (),
        }
    };
    let children = job.arena().get(placed).children.clone();
    job.arena().get(children.get(0).unwrap().fragment).size
}

#[test]
fn the_public_registration_does_not_stretch_a_replaced_leaf() {
    let size = leaf_in_a_grid(
        400.,
        LeafSizing::Replaced {
            ratio_from_host: false,
        },
        None,
    );
    assert_eq!([size.width, size.height], [300., 150.].map(unit));
}

#[test]
fn normal_grid_inline_size_transfers_to_a_measured_leafs_block_axis() {
    let size = leaf_in_a_grid(180., LeafSizing::Intrinsic, Some(AspectRatio::new(3., 1.)));
    assert_eq!([size.width, size.height], [180., 60.].map(unit));
}

fn assert_frames(nodes: &[(Option<u32>, &str)], frames: &[[f64; 4]]) {
    let case = super::super::Case {
        nodes: nodes
            .iter()
            .enumerate()
            .map(|(i, (parent, css))| {
                super::super::Node::view(i as u32 + 1, *parent, (*css).into())
            })
            .collect(),
        expected: frames
            .iter()
            .enumerate()
            .map(|(i, frame)| (i as u32 + 1, std::array::from_fn(|a| frame.get(a).copied())))
            .collect(),
        ..Default::default()
    };
    assert_eq!(
        with_expected(&case, 0., || case.expected.clone()),
        Outcome::Matched
    );
}

#[test]
fn rtl_float_wraps_at_its_maximum_before_stretching() {
    assert_frames(
        &[
            (None, "width:310px;height:180px;direction:rtl"),
            (
                Some(1),
                "display:flex;flex-wrap:wrap-reverse;float:right;max-width:35px;height:140px",
            ),
            (Some(2), "width:25px;height:20px;flex-shrink:0"),
            (Some(2), "width:25px;flex-shrink:0"),
            (Some(4), "width:10px;height:40px"),
        ],
        &[
            [0., 0., 310., 180.],
            [275., 0., 35., 140.],
            [285., 120., 25., 20.],
            [285., 0., 25., 80.],
            [300., 0., 10., 40.],
        ],
    );
}

#[test]
fn reverse_column_stretches_from_hypothetical_cross_sizes() {
    for (width, second_width, second_x) in [(120., 65., 55.), (70., 40., 30.), (40., 40., 30.)] {
        let css = format!(
            "display:flex;flex-direction:column-reverse;flex-wrap:wrap;width:{width}px;height:35px"
        );
        assert_frames(
            &[
                (None, &css),
                (Some(1), "width:30px;height:30px"),
                (Some(1), "height:30px"),
                (Some(3), "width:40px;height:15px"),
            ],
            &[
                [0., 0., width, 35.],
                [0., 5., 30., 30.],
                [second_x, 5., second_width, 30.],
                [second_x, 5., 40., 15.],
            ],
        );
    }
}

#[test]
fn reverse_flex_shrink_weights_use_unclamped_content_bases() {
    assert_frames(
        &[
            (None, "display:flex;flex-direction:row-reverse;width:240px"),
            (Some(1), "max-width:80px;min-width:0"),
            (Some(2), "width:240px;height:15px"),
            (Some(1), "min-width:0"),
            (Some(4), "width:240px;height:15px"),
        ],
        &[
            [0., 0., 240., 15.],
            [160., 0., 80., 15.],
            [160., 0., 240., 15.],
            [0., 0., 160., 15.],
            [0., 0., 240., 15.],
        ],
    );
}

#[test]
fn insets_give_reversed_wrapping_columns_a_definite_main_size() {
    assert_frames(
        &[
            (None, "position:relative;width:110px;height:130px;direction:rtl"),
            (Some(1), "position:absolute;display:flex;top:10px;bottom:20px;left:5px;right:5px;flex-direction:column-reverse;flex-wrap:wrap;padding:10px"),
            (Some(2), "height:60%"),
            (Some(2), "flex-basis:60%;flex-grow:1"),
        ],
        &[
            [0., 0., 110., 130.],
            [5., 10., 100., 100.],
            [55., 52., 40., 48.],
            [15., 20., 40., 80.],
        ],
    );
}

#[test]
fn content_alignment_moves_nested_blocks_and_floats_together() {
    for (height, y) in [(74., 39.), (39., 4.), (20., 4.)] {
        let css = format!(
            "width:100px;height:{height}px;padding-top:4px;align-content:end;direction:rtl"
        );
        assert_frames(
            &[
                (None, &css),
                (Some(1), "float:inline-start;width:20px;height:12px"),
                (Some(1), "width:70px;height:39px"),
                (Some(3), "width:20px;height:15px"),
            ],
            &[
                [0., 0., 100., height + 4.],
                [80., y, 20., 12.],
                [30., y, 70., 39.],
                [80., y, 20., 15.],
            ],
        );
    }
}

#[test]
fn overflowing_content_alignment_stays_at_the_start_of_a_scroll_container() {
    for overflow in ["visible", "hidden", "auto", "scroll"] {
        for align in ["end", "center", "space-around", "space-evenly"] {
            for (height, y, extent) in [(20., 4., 43.), (74., 39., 78.), (74., 21.5, 78.)] {
                if (y == 39.) != (align == "end") && height == 74. {
                    continue;
                }
                let css = format!(
                    "width:100px;height:{height}px;padding-top:4px;align-content:{align};overflow-y:{overflow}"
                );
                let case = super::super::Case {
                    nodes: vec![
                        super::super::Node::view(1, None, css.clone()),
                        super::super::Node::view(2, Some(1), "width:70px;height:39px".into()),
                    ],
                    expected: vec![
                        (1, [0., 0., 100., height + 4., 100., extent].map(Some)),
                        (
                            2,
                            [0., y, 70., 39.]
                                .map(Some)
                                .into_iter()
                                .chain([None; 2])
                                .collect::<Vec<_>>()
                                .try_into()
                                .unwrap(),
                        ),
                    ],
                    scroll_sizes: true,
                    ..Default::default()
                };
                let outcome = with_expected(&case, 0., || case.expected.clone());
                let agrees = match &outcome {
                    Outcome::Matched => overflow == "visible",
                    Outcome::Partial(d) => d.ends_with("unrecorded #1 scrollport"),
                    _ => false,
                };
                assert!(agrees, "{css}: {outcome:?}");
            }
        }
    }
}

#[test]
fn a_nested_positioned_child_contributes_to_its_flex_containing_block() {
    let case = super::super::Case {
        nodes: vec![
            super::super::Node::view(1, None, "width:220px;height:110px".into()),
            super::super::Node::view(
                2,
                Some(1),
                "display:flex;position:relative;width:60px;height:50px;border-width-left:4px;border-style-left:solid".into(),
            ),
            super::super::Node::view(3, Some(2), "width:15px;height:20px".into()),
            super::super::Node::view(
                4,
                Some(3),
                "position:absolute;left:70px;top:65px;width:25px;height:10px".into(),
            ),
        ],
        expected: vec![
            (1, [0., 0., 220., 110., 220., 110.].map(Some)),
            (2, [0., 0., 64., 50., 95., 75.].map(Some)),
            (3, [4., 0., 15., 20., 15., 20.].map(Some)),
            (4, [74., 65., 25., 10., 25., 10.].map(Some)),
        ],
        kernel_publication: true,
        ..Default::default()
    };
    assert_eq!(
        with_expected(&case, 0., || case.expected.clone()),
        Outcome::Matched
    );
}

/// The unit class, through the real comparison: a recorded value off the
/// 1/64 px grid whose nearer grid neighbour is the solver's value. Seeds:
/// two units off; both on the grid one unit apart (inside the source's
/// layout-unit tolerance); an off-grid recording whose nearer neighbour the
/// solver did not give; a recording no grid value brackets; and a unit
/// field beside an unrecorded edge, which stays partial.
#[test]
fn unit_class_takes_only_the_nearer_grid_value_of_an_off_grid_recording() {
    let outcome = |height: f64, rule: ComparisonRule, x: Option<f64>| {
        let case = super::super::Case {
            nodes: vec![super::super::Node::view(
                1,
                None,
                "width:30px;height:20px".into(),
            )],
            expected: vec![(1, [x, Some(0.), Some(30.), Some(height), None, None])],
            rule,
            ..Default::default()
        };
        evaluate(
            &super::super::corpus::RecordedCase {
                case,
                ..Default::default()
            },
            0.,
        )
    };
    let exact = |height| outcome(height, ComparisonRule::Exact, Some(0.));
    assert_eq!(exact(20.), Outcome::Matched);
    assert_eq!(
        exact(20.005),
        Outcome::Unit("#1 height expected 20.005 got 20".into())
    );
    assert_eq!(
        exact(19.995),
        Outcome::Unit("#1 height expected 19.995 got 20".into())
    );
    for (seed, want) in [
        ("two units off", 20.03),
        ("off the grid, the farther neighbour", 20.01),
        ("off the grid, the farther neighbour below", 19.99),
    ] {
        assert_eq!(
            exact(want),
            Outcome::Differs(format!("#1 height expected {want} got 20")),
            "{seed}"
        );
    }
    for (name, rule, want) in [
        (
            "both on the grid, one unit apart",
            ComparisonRule::LayoutUnit,
            20.015625,
        ),
        ("inside a centipixel", ComparisonRule::Centipixel, 20.005),
    ] {
        assert!(rule.accepts(20., want), "{name}");
        let expected = if name.starts_with("both") {
            format!("#1 height expected {want} got 20, within the source's tolerance")
        } else {
            // Off the grid and nearer 20: a unit, never a match.
            String::new()
        };
        match outcome(want, rule, Some(0.)) {
            Outcome::Differs(detail) => assert_eq!(detail, expected, "{name}"),
            Outcome::Unit(_) => assert!(expected.is_empty(), "{name}"),
            other => panic!("{name}: {other:?}"),
        }
    }
    let beside = outcome(20.005, ComparisonRule::Exact, None);
    assert!(
        matches!(&beside, Outcome::Partial(detail) if detail.contains("recording unit")),
        "{beside:?}"
    );
}

/// A flex root wrapped in the outer rectangle, with a 38.5 px top margin and
/// an absolutely positioned child at `top: 23px`: the margin collapses
/// through the rectangle and carries the child's containing block down, so
/// the child is at 61.5 px, as the recording of `random/000001c3` turn 18
/// and the pinned browser give it. Seed: without the lift the child is at
/// 23 px.
#[test]
fn a_wrapped_roots_top_margin_moves_its_positioned_childs_containing_block() {
    let case = super::super::Case {
        nodes: vec![
            super::super::Node::view(
                1,
                None,
                "width:320px;height:480px;margin-top:38.5px;display:flex".into(),
            ),
            super::super::Node::view(
                2,
                Some(1),
                "width:3px;height:10px;position:absolute;top:23px;left:6px".into(),
            ),
        ],
        expected: vec![
            (
                1,
                [Some(0.), Some(38.5), Some(320.), Some(480.), None, None],
            ),
            (2, [Some(6.), Some(61.5), Some(3.), Some(10.), None, None]),
        ],
        offer: super::super::definite(320., 480.),
        root_margins: true,
        flex_root_in_viewport: true,
        ..Default::default()
    };
    let case = super::super::corpus::RecordedCase {
        case,
        ..Default::default()
    };
    assert_eq!(evaluate(&case, 0.), Outcome::Matched);
    let mut seeded = case;
    seeded.case.expected[1].1[1] = Some(23.);
    assert_eq!(
        evaluate(&seeded, 0.),
        Outcome::Differs("#2 y expected 23 got 61.5".into())
    );
}

#[test]
fn resized_grid_departure_needs_every_browser_rectangle() {
    let line = include_str!("../../cases/browser_cases.cases")
        .lines()
        .find(|line| line.starts_with(r#"["998/650","#))
        .unwrap();
    let mut case = super::super::corpus::rust_case(line);
    let controls = super::super::corpus::fixture_controls();
    let rectangles = &controls["browser_cases.rs/998/650"].1;
    let observed = |case: &_| super::evaluate_fixture(case, 0., Some(rectangles));
    assert!(matches!(observed(&case), Outcome::Departs(_)));
    // The recording reads the first item only. Moving the last must revoke
    // the browser verdict even when the first track keeps the same width.
    case.nodes
        .last_mut()
        .unwrap()
        .css
        .push_str(";margin-top:1px");
    assert!(matches!(observed(&case), Outcome::Differs(_)));
}

#[test]
fn raw_grid_text_content_can_end_inside_the_port() {
    let line = include_str!("../../cases/browser_flex.cases")
        .lines()
        .find(|line| line.starts_with(r#"["173/display:grid;grid-template-rows:"#))
        .unwrap();
    let unspecified = line.replace(r#","raw_content":[1,2]"#, "");
    assert!(super::super::corpus::rust_case(&unspecified)
        .raw_content
        .is_empty());
    let mut case = super::super::corpus::rust_case(line);
    assert!(matches!(evaluate(&case, 0.), Outcome::Partial(_)));
    // Narrowing the child leaves the 200 px scrollWidth unchanged.
    case.nodes[1].css.push_str(";width:95px");
    assert_eq!(
        evaluate(&case, 0.),
        Outcome::Differs("#1 content-width expected 100 got 95".into())
    );
}

#[test]
fn an_embedded_view_scales_its_own_lengths_and_default_object() {
    let source = include_str!("../../cases/browser_zoom.cases");
    for line in source.lines().filter(|l| l.contains("\"WebView\"")) {
        let mut c = super::super::corpus::rust_case(line);
        assert!(
            matches!(super::evaluate(&c, 0.), Outcome::Partial(_)),
            "{line}"
        );
        let fixed_width = c.nodes[1].css.contains("width:400px");
        c.nodes[1].css = c.nodes[1]
            .css
            .split(';')
            .filter(|d| !d.starts_with("zoom:"))
            .collect::<Vec<_>>()
            .join(";");
        if fixed_width {
            assert!(
                matches!(super::evaluate(&c,0.),Outcome::Differs(detail) if detail.contains("width expected 600 got 400"))
            );
        }
    }
}

#[test]
fn embedded_view_zoom_resolves_pixels_before_the_percentage_offer() {
    let controls = [
        ("position:absolute;left:calc(10% + 3px);top:4px;width:calc(50% + 10px);max-width:145px;margin-left:2px;padding-left:4px;zoom:150%",[31.5,6.,141.,225.]),
        ("position:absolute;right:5px;width:min(60%, 70px);height:12px;zoom:2",[90.,0.,140.,24.]),
        ("width:20px;min-width:40%;max-width:60px;zoom:2",[0.,0.,96.,300.]),
        ("width:120px;height:4px;border-width:1px;border-style:solid;zoom:1.5",[0.,0.,182.,8.]),
        ("width:120px;zoom:2;zoom:normal",[0.,0.,120.,150.]),
        ("zoom:0",[0.,0.,300.,150.]),
    ];
    for (css, rect) in controls {
        let port = serde_json::json!([
            "embedded viewport",
            [
                [
                    1,
                    null,
                    "View",
                    "width:240px;height:120px;position:relative",
                    ""
                ],
                [2, 1, "WebView", css, ""]
            ],
            [[1, [0, 0, 240, 120]], [2, rect]],
            ""
        ]);
        let case = super::super::corpus::rust_case(&port.to_string());
        assert_eq!(super::evaluate(&case, 0.), Outcome::Matched, "{css}");
    }
}

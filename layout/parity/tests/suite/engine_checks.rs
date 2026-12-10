use super::*;

#[test]
fn cross_axis_seed_exposes_missing_capture() {
    let line = include_str!("../../cases/browser_flex.cases")
        .lines()
        .find(|line| line.starts_with("[\"793/flex flex-start\","))
        .unwrap();
    let mut case = super::super::corpus::rust_case(line);
    let move_item = |case: &Case| {
        judge(
            case,
            &Default::default(),
            || case.expected.clone(),
            |registry| registry,
            |expected, mut frames| {
                frames.nodes.get_mut(&2).unwrap().edges[0] += 1.;
                compare(case, expected, &frames, 0.)
            },
        )
    };
    let detail = "4/12 frame edges compared; unrecorded #1 (all edges), #2 x, #2 y, #3 x, #3 y";
    assert_eq!(evaluate(&case, 0.), Outcome::Partial(detail.into()));
    assert_eq!(move_item(&case), Outcome::Partial(detail.into()));
    println!("793/flex flex-start: moving #2 x by 1 px is invisible: {detail}");
    case.expected[0].1[0] = Some(0.);
    assert!(matches!(evaluate(&case, 0.), Outcome::Partial(_)));
    assert!(
        matches!(move_item(&case), Outcome::Differs(detail) if detail == "#2 x expected 0 got 1")
    );
}

#[test]
fn line_origin_reads_the_published_block_coordinate() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        BoxStyle {
            padding: [
                LengthValue::Px(7.),
                LengthValue::Auto,
                LengthValue::Auto,
                LengthValue::Auto,
            ],
            ..Default::default()
        },
    );
    tree.set_text(root, "x".into());
    let registry = SolverRegistry::new(exact_layout_block::block_factory);
    let releases = LayoutReleases::default();
    let mut job = releases.job(1, 1, tree, registry);
    job.start(root, ConstraintSpace::default(), Solver::Block)
        .unwrap();
    let mut shaper = DeterministicShaper::default();
    let root = loop {
        match job.step(&mut Budget::new(256)) {
            Poll::Done(accepted) => break accepted.root,
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    job.deliver_shaping(ticket, Ok(shaper.shape(&input.request())))
                        .unwrap();
                }
            }
            Poll::Yielded => (),
            Poll::Refused(reason) => panic!("padded block refused: {reason:?}"),
        }
    };
    let arena = job.arena();
    assert_eq!(
        geometry(arena, &arena.get(root), 0., 3., true).first_line_y,
        Some(10.)
    );
}

#[test]
fn reference_and_candidate_metrics_use_font_size_for_x_height() {
    use exact_kernel::text::Paragraph;
    use exact_kernel::{
        AxisOffer, FromStyleRows as _, LineHeight, MonospaceMeasurer, StyleProps, TextBoxEdge,
        TextBoxTrim, TextMeasureRequest, TextMeasurer, TextRun,
    };

    for (font_size, expected) in [(16., 8.), (20., 10.)] {
        let mut style = StyleProps::default();
        style.font_size = font_size;
        style.line_height = LineHeight::Length(18.);
        let paragraph = Paragraph::from_style(&style);
        let runs = [TextRun::new("x", paragraph.strut)];
        let mut request = TextMeasureRequest {
            runs: &runs,
            paragraph,
            width: AxisOffer::MaxContent,
            height: AxisOffer::MaxContent,
            exclusions: &[],
            atoms: Default::default(),
        };
        let mut reference = MonospaceMeasurer::default();
        let untrimmed = reference.measure(&request);
        request.paragraph.text_box_trim = TextBoxTrim::TrimBoth;
        request.paragraph.text_box_edge = TextBoxEdge::ExAlphabetic;
        let trimmed = reference.measure(&request);
        assert_eq!(trimmed.first_baseline, Some(expected));
        let faces = vec![Face {
            size: font_size,
            height: 18.,
            advance: font_size * 0.6,
        }];
        let metrics = Metrics {
            faces: Rc::new(faces),
            kernel_publication: false,
            fractional_font_metrics: false,
        }
        .metrics(FontId(0));
        assert_eq!(Some(metrics.x_height), trimmed.first_baseline);
        assert_eq!(Some(metrics.ascent), untrimmed.first_baseline);
        assert!((metrics.ascent + metrics.descent - untrimmed.height).abs() < 0.001);
    }
}
#[test]
fn refusal_is_a_difference_on_an_admitted_grid() {
    let case = Case {
        nodes: vec![super::super::Node::view(
            1,
            None,
            "display:grid;width:20px;height:20px;grid-template-columns:20px".into(),
        )],
        expected: vec![(1, [Some(0.), Some(0.), Some(20.), Some(20.), None, None])],
        ..Default::default()
    };
    let case = super::super::corpus::RecordedCase {
        case,
        ..Default::default()
    };
    assert_eq!(evaluate(&case, 0.), Outcome::Matched);
    for refusal in [
        LayoutRefusal::UnlinkedSolver("grid"),
        LayoutRefusal::GridTrackLimit {
            maximum: exact_layout_grid::MAX_GRID_TRACKS,
        },
    ] {
        let outcome = judge(
            &case,
            &Default::default(),
            || case.expected.clone(),
            |mut registry| {
                registry.grid = match refusal {
                    LayoutRefusal::UnlinkedSolver(_) => {
                        |_, _| Err(LayoutRefusal::UnlinkedSolver("grid"))
                    }
                    _ => |_, _| {
                        Err(LayoutRefusal::GridTrackLimit {
                            maximum: exact_layout_grid::MAX_GRID_TRACKS,
                        })
                    },
                };
                registry
            },
            |expected, frames| compare(&case, expected, &frames, 0.),
        );
        assert_eq!(
            outcome,
            Outcome::Differs(format!("solver refused: {refusal:?}"))
        );
    }
    let mut too_many = case;
    too_many.nodes[0].css = "display:grid;grid-template-columns:repeat(4097,1px)".into();
    assert_eq!(
        evaluate(&too_many, 0.),
        Outcome::unsupported("grid-track-limit")
    );
}

#[test]
fn tolerance_and_floor_compare_at_their_source_boundaries() {
    use ComparisonRule::*;
    for (rule, at, beyond) in [
        (Centipixel, 0.01, 0.010_001),
        (FiveCentipixels, 0.05, 0.050_001),
        (UnderTwoCentipixels, 0.019_999, 0.02),
        (LayoutUnit, 1. / 64., 2. / 64.),
        (FlooredUnits, 0.015, 1. / 64.),
        (Exact, 0., 0.000_001),
    ] {
        assert!(rule.accepts(at, 0.));
        assert!(!rule.accepts(beyond, 0.));
    }
    assert!(!FlooredUnits.accepts(-0.001, 0.));
}

/// Republishes each finished block fragment without its scroll geometry,
/// keeping its ordinary overflow.
struct WithoutScroll(Box<dyn SolverFrame>);

impl SolverFrame for WithoutScroll {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        match self.0.step(ctx, budget) {
            FrameStep::Finish(FrameAnswer::Layout(id)) => {
                let fragment = Fragment {
                    scroll: None,
                    ..(*ctx.arena.get(id)).clone()
                };
                ctx.arena.release(id);
                FrameStep::Finish(FrameAnswer::Layout(ctx.arena.insert(fragment)))
            }
            step => step,
        }
    }
}

#[test]
fn a_scroll_container_without_scroll_geometry_differs() {
    let lines = include_str!("../../cases/browser_scroll_padding.cases").lines();
    for line in lines.filter(|line| line.starts_with('[')) {
        let case = super::super::corpus::rust_case(line);
        assert!(matches!(evaluate(&case, 0.), Outcome::Partial(_)), "{line}");
        let seeded = judge(
            &case,
            &Default::default(),
            || case.expected.clone(),
            |registry| {
                let mut grid = SolverRegistry::new(exact_layout_block::block_factory);
                exact_layout_grid::register_grid(&mut grid);
                registry.with_configured_factory(move |question| {
                    let factory = match question.solver {
                        Solver::Block => exact_layout_block::block_factory,
                        Solver::Flex => exact_layout_flex::flex_factory,
                        Solver::Grid => grid.grid,
                        _ => return None,
                    };
                    Some(
                        factory(question.node, &question.kind)
                            .map(|frame| Box::new(WithoutScroll(frame)) as Box<dyn SolverFrame>),
                    )
                })
            },
            |expected, frames| compare(&case, expected, &frames, 0.),
        );
        assert!(
            matches!(&seeded, Outcome::Differs(d) if d.ends_with("published no scroll geometry")),
            "{line}: {seeded:?}"
        );
    }
}

#[test]
fn comparison_refuses_changes_to_either_content_extent() {
    let case = Case {
        nodes: vec![
            super::super::Node::view(1, None, "width:20px;height:20px".into()),
            super::super::Node::view(2, Some(1), "width:30px;height:40px".into()),
        ],
        expected: vec![(1, [0., 0., 20., 20., 30., 40.].map(Some))],
        ..Default::default()
    };
    let case = super::super::corpus::RecordedCase {
        case,
        ..Default::default()
    };
    assert_eq!(
        evaluate(&case, 0.),
        Outcome::Partial("4/8 frame edges compared; unrecorded #2 (all edges)".into())
    );
    for (i, edge) in [(4, "content-width"), (5, "content-height")] {
        let outcome = with_expected(&case, 0., || {
            let mut expected = case.expected.clone();
            *expected[0].1[i].as_mut().unwrap() += 1.;
            expected
        });
        assert!(matches!(outcome, Outcome::Differs(detail) if detail.contains(edge)));
    }
}

#[test]
fn a_protected_height_after_the_first_recorded_difference() {
    use super::super::{agreements::Turns, attribution};
    let id = "layout_equality/size_cache.rs/multicol/00000055/baseline";
    let drawn = attribution::draw(id, ("multicol", 0x55, 30, true), 11, None);
    let mut frames = frames(&drawn.case).unwrap();
    let read = |frames: &Frames| {
        let mut fields = Fields::default();
        let result = compare_fields(&drawn.case, &drawn.expected, frames, 0., &mut fields);
        let mut turns = Turns::default();
        turns.push(11, fields);
        (result, turns.encode())
    };
    let (before, kept) = read(&frames);
    assert!(matches!(&before, Outcome::Differs(s) if s.starts_with("#22 height expected ")));
    let box_ = frames.nodes.get_mut(&6).unwrap();
    assert_eq!(box_.edges[3], 24.);
    box_.edges[3] = 25.;
    let (after, changed) = read(&frames);
    assert_eq!(before, after);
    assert_eq!(
        Turns::losses(id, &kept, &changed),
        [format!("{id} turn 11 #6 height")]
    );
}

#[test]
fn the_farther_grid_neighbour_after_a_first_difference_is_refused() {
    use super::super::{agreements::Turns, attribution};
    let id = "layout_equality/size_cache.rs/multicol/00000055/baseline";
    let mut drawn = attribution::draw(id, ("multicol", 0x55, 30, true), 11, None);
    // Synthesize an off-grid binary32 recording value (101.33333587646484 = 304/3)
    // to exercise the recording-unit nearest-grid-neighbour guard after retirement
    // of the binary32 Taffy solver.
    drawn
        .expected
        .iter_mut()
        .find(|(id, _)| *id == 22)
        .unwrap()
        .1[4] = Some(101.33333587646484);
    let mut frames = frames(&drawn.case).unwrap();
    let read = |frames: &Frames| {
        let mut fields = Fields::default();
        let outcome = compare_fields(&drawn.case, &drawn.expected, frames, 0., &mut fields);
        let mut turns = Turns::default();
        turns.push(11, fields);
        (outcome, turns.encode())
    };
    let (before, previous) = read(&frames);
    assert!(
        matches!(&before, Outcome::Differs(detail) if detail.starts_with("#22 height expected "))
    );
    let want = drawn.expected.iter().find(|(id, _)| *id == 22).unwrap().1[4].unwrap();
    assert_eq!(want, 101.33333587646484);
    let extent = &mut frames.nodes.get_mut(&22).unwrap().edges[4];
    assert_eq!(*extent, 101.328125);
    *extent = 101.34375;
    let (after, changed) = read(&frames);
    assert_eq!(before, after);
    assert_eq!(
        Turns::losses(id, &previous, &changed),
        [format!("{id} turn 11 #22 content-width (recording unit)")]
    );
}

#[test]
fn drawn_recordings_agree_at_every_checkpoint() {
    let mut count = 0;
    for records in [
        include_str!("../../cases/browser_flex.cases"),
        include_str!("../../cases/browser_columns.cases"),
        include_str!("../../cases/browser_ratio.cases"),
        include_str!("../../cases/browser_position.cases"),
        include_str!("../../cases/browser_replaced.cases"),
    ] {
        let cases: Vec<_> = records.lines().filter(|s| s.starts_with('[')).collect();
        let mut drawn = 0;
        for i in 0..cases.len() {
            let case = super::super::corpus::rust_case(cases[(i + cases.len() / 3) % cases.len()]);
            let run = |slice| {
                let mut results = Vec::new();
                let result = layout(
                    &case,
                    &case.native,
                    true,
                    |r| r,
                    slice,
                    |arena, accepted| {
                        results.push((
                            canonicalize_fragment_tree(arena, accepted.root).to_bytes(),
                            accepted.receipt.to_bytes(),
                        ));
                    },
                );
                (result.err(), results)
            };
            let whole = run(u32::MAX);
            assert!(whole == run(1), "different layout, receipt or refusal");
            if whole.0.is_none() {
                assert!(!whole.1.is_empty());
                drawn += 1;
                if drawn == 8 {
                    break;
                }
            }
        }
        assert!(drawn > 0);
        count += drawn;
    }
    println!("{count} recorded documents agreed at every checkpoint");
}

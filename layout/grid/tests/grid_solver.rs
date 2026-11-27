use exact_layout::*;
use exact_layout_grid::*;

fn px(n: i32) -> LayoutUnit {
    LayoutUnit::from_raw(n * 64)
}

fn length(n: f32) -> GridTrackSize {
    GridTrackSize::Length(LengthValue::Px(n))
}

fn point(x: i32, y: i32) -> LayoutPoint {
    LayoutPoint { x: px(x), y: px(y) }
}

struct Leaf(QuestionKind);

impl SolverFrame for Leaf {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        assert!(budget.charge(1));
        let text = ctx.tree.text(ctx.node);
        let sizes = MinMaxSizes {
            min_content: px(text.split_whitespace().map(str::len).max().unwrap_or(0) as i32 * 10),
            max_content: px(text.len() as i32 * 10),
        };
        let style = ctx.tree.style(ctx.node);
        let space = match &self.0 {
            QuestionKind::Intrinsic(_) => return FrameStep::Finish(FrameAnswer::Intrinsic(sizes)),
            QuestionKind::Layout(space) | QuestionKind::Measure(space) => space,
        };
        let size = |axis: usize, fallback| {
            space.fixed[axis]
                .map(|(size, _)| size)
                .unwrap_or_else(|| match style.size[axis] {
                    LengthValue::Px(value) => LayoutUnit::from_f32(value, Rounding::Trunc).unwrap(),
                    LengthValue::Percent(value) => {
                        resolve_percent(space.percent_basis[axis].unwrap(), value, Rounding::Trunc)
                            .unwrap()
                    }
                    _ => fallback,
                })
        };
        let size = LayoutSize {
            width: size(0, sizes.max_content),
            height: size(1, px(10)),
        };
        let f = Fragment {
            node: ctx.node,
            key: ctx.key.unwrap(),
            size,
            proof: HeightProof::Measured,
            baselines: Baselines {
                first: Some(px(7)),
                last: Some(px(7)),
            },
            overflow: LayoutRect {
                width: size.width,
                height: size.height,
                ..Default::default()
            },
            ..Default::default()
        };
        FrameStep::Finish(FrameAnswer::Layout(ctx.arena.insert(f)))
    }
}

fn registry() -> SolverRegistry {
    let mut registry = SolverRegistry::new(|_, kind| Ok(Box::new(Leaf(kind.clone()))));
    register_grid(&mut registry);
    registry
}

fn run(job: &mut LayoutJob, root: NodeKey, budget: u32) -> (FragmentId, u64, u32) {
    job.start(root, ConstraintSpace::default(), Solver::Grid)
        .unwrap();
    let mut total = 0;
    let mut max = 0;
    loop {
        let mut slice = Budget::new(budget);
        let result = job.step(&mut slice);
        total += u64::from(slice.spent);
        max = max.max(slice.spent);
        match result {
            Poll::Done(accepted) => return (accepted.root, total, max),
            Poll::Refused(error) => panic!("unexpected layout refusal: {error:?}"),
            Poll::Yielded => assert!(slice.spent > 0),
            Poll::NeedsShaping(_) => panic!("leaf double performs no shaping"),
        }
    }
}

fn source(columns: Vec<GridTrackSize>, rows: Vec<GridTrackSize>) -> BoxStyle {
    BoxStyle {
        display: Display::Grid,
        grid: GridStyle { columns, rows },
        ..Default::default()
    }
}

fn fixture(style: BoxStyle, count: usize) -> (SimpleTree, NodeKey, Vec<NodeKey>) {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, style);
    let children = (0..count)
        .map(|_| tree.insert(Some(root), BoxStyle::default()))
        .collect();
    (tree, root, children)
}

fn geometry(job: &LayoutJob, root: FragmentId) -> Vec<(LayoutPoint, LayoutSize)> {
    job.arena()
        .get(root)
        .children
        .iter()
        .map(|child| (child.offset, job.arena().get(child.fragment).size))
        .collect()
}

fn run_frame(
    tree: &SimpleTree,
    root: NodeKey,
    options: GridOptions,
    kind: QuestionKind,
    arena: &FragmentArena,
) -> FrameAnswer {
    let key = match &kind {
        QuestionKind::Layout(space) | QuestionKind::Measure(space) => {
            Some((arena.intern_space(space, tree.deps(root)), tree.epoch(root)))
        }
        QuestionKind::Intrinsic(_) => None,
    };
    let mut frame = GridFrame::new(&kind, options);
    let mut ctx = StepContext {
        tree,
        arena,
        node: root,
        key,
        child: None,
        child_proof: None,
        provisional: None,
        shaping: &[],
    };
    let mut old_answer = None;
    loop {
        let mut budget = Budget::new(16);
        match frame.step(&mut ctx, &mut budget) {
            FrameStep::Continue => assert_eq!(budget.spent, 16),
            FrameStep::Ask(question) => {
                if let Some(id) = old_answer.take() {
                    arena.release(id);
                }
                let key = match &question.kind {
                    QuestionKind::Layout(space) | QuestionKind::Measure(space) => Some((
                        arena.intern_space(space, tree.deps(question.node)),
                        tree.epoch(question.node),
                    )),
                    QuestionKind::Intrinsic(_) => None,
                };
                let mut context = StepContext {
                    node: question.node,
                    key,
                    child: None,
                    ..ctx
                };
                let FrameStep::Finish(answer) =
                    Leaf(question.kind).step(&mut context, &mut Budget::new(1))
                else {
                    panic!("leaf finishes in one step");
                };
                if let Some((space, _)) = key {
                    arena.release_space(space);
                }
                if let FrameAnswer::Layout(id) = answer {
                    old_answer = Some(id);
                }
                ctx.child = Some(Ok(answer));
            }
            FrameStep::Finish(answer) => {
                if let Some(id) = old_answer {
                    arena.release(id);
                }
                if let Some((space, _)) = key {
                    arena.release_space(space);
                }
                return answer;
            }
            FrameStep::Shape(_) => panic!("grid asks children to shape"),
            FrameStep::Refuse(error) => panic!("unexpected grid refusal: {error:?}"),
        }
    }
}

fn measure(tree: &SimpleTree, root: NodeKey, options: GridOptions) -> (FragmentArena, FragmentId) {
    let arena = FragmentArena::default();
    let kind = QuestionKind::Measure(ConstraintSpace::default());
    let FrameAnswer::Layout(id) = run_frame(tree, root, options, kind, &arena) else {
        panic!("measurement must return a fragment");
    };
    (arena, id)
}

fn place(start: Option<i32>, span: u32) -> GridPlacement {
    GridPlacement { start, span }
}

#[test]
fn empty_grid_sizes_its_tracks_and_gaps() {
    let (tree, root, _) = fixture(
        BoxStyle {
            gap: [LengthValue::Px(2.), LengthValue::Px(3.)],
            ..source(vec![length(10.); 2], vec![length(20.); 3])
        },
        0,
    );
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let (id, _, _) = run(&mut job, root, 16);
    let f = job.arena().get(id);
    assert_eq!(
        f.size,
        LayoutSize {
            width: px(22),
            height: px(66)
        }
    );
    assert_eq!(f.proof, HeightProof::Measured);
}

#[test]
fn sized_tracks_fit_limits_and_stretch() {
    let columns = vec![
        length(20.),
        GridTrackSize::Length(LengthValue::Percent(0.1)),
        GridTrackSize::MinMax(Box::new((length(10.), length(30.)))),
        GridTrackSize::Fr(1.),
        GridTrackSize::Auto,
    ];
    let (mut tree, root, children) = fixture(
        BoxStyle {
            size: [LengthValue::Px(200.), LengthValue::Px(25.)],
            gap: [LengthValue::Px(5.), LengthValue::Px(0.)],
            ..source(columns, vec![length(25.)])
        },
        5,
    );
    tree.set_text(children[4], "abc".into());
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let (id, _, _) = run(&mut job, root, 16);
    let layout = geometry(&job, id);
    assert_eq!(
        layout.iter().map(|entry| entry.1.width).collect::<Vec<_>>(),
        [20, 20, 30, 80, 30].map(px)
    );
    assert_eq!(
        layout.iter().map(|entry| entry.0.x).collect::<Vec<_>>(),
        [0, 25, 50, 85, 170].map(px)
    );
    assert_eq!(job.arena().get(id).proof, HeightProof::Definite);
}

#[test]
fn fractional_tracks_partially_fill_and_freeze_minimums() {
    for (columns, expected) in [
        (vec![GridTrackSize::Fr(0.25); 2], [25, 25]),
        (
            vec![
                GridTrackSize::MinMax(Box::new((length(80.), GridTrackSize::Fr(1.)))),
                GridTrackSize::Fr(1.),
            ],
            [80, 20],
        ),
        (
            vec![
                GridTrackSize::MinMax(Box::new((length(80.), GridTrackSize::Fr(0.25)))),
                GridTrackSize::Fr(0.25),
            ],
            [80, 5],
        ),
    ] {
        let (tree, root, _) = fixture(
            BoxStyle {
                size: [LengthValue::Px(100.), LengthValue::Auto],
                justify_content: JustifyContent::Start,
                ..source(columns, vec![length(10.)])
            },
            2,
        );
        let mut job = LayoutJob::new(1, 1, tree, registry());
        let (id, _, _) = run(&mut job, root, 16);
        assert_eq!(
            geometry(&job, id)
                .iter()
                .map(|entry| entry.1.width)
                .collect::<Vec<_>>(),
            expected.map(px)
        );
    }
}

#[test]
fn spanning_contribution_and_intrinsic_min_max() {
    let (mut tree, root, children) = fixture(
        source(vec![GridTrackSize::Auto; 2], vec![length(10.); 2]),
        3,
    );
    tree.set_text(children[0], "four six".into());
    let options = || GridOptions {
        items: [(
            children[0],
            GridItemStyle {
                placement: [place(Some(0), 2), place(Some(0), 1)],
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    };
    let (arena, id) = measure(&tree, root, options());
    let f = arena.get(id);
    assert_eq!(f.size.width, px(80));
    assert_eq!(f.children.get(2).unwrap().offset, point(40, 10));
    let answer = run_frame(
        &tree,
        root,
        options(),
        QuestionKind::Intrinsic(IntrinsicInput::default()),
        &arena,
    );
    assert_eq!(
        answer,
        FrameAnswer::Intrinsic(MinMaxSizes {
            min_content: px(40),
            max_content: px(80)
        })
    );
}

#[test]
fn fit_content_cap_redistributes_span_growth() {
    let (mut tree, root, children) = fixture(source(vec![], vec![length(10.); 2]), 3);
    tree.set_text(children[0], "one two three".into());
    let options = GridOptions {
        tracks: [
            Some(vec![
                TrackSize::FitContent(LengthValue::Px(60.)),
                TrackSize::Auto,
            ]),
            None,
        ],
        items: [(
            children[0],
            GridItemStyle {
                placement: [place(Some(0), 2), place(Some(0), 1)],
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    };
    let (arena, id) = measure(&tree, root, options);
    let f = arena.get(id);
    assert_eq!(f.size.width, px(130));
    assert_eq!(f.children.get(2).unwrap().offset, point(60, 10));
}

#[test]
fn dense_placement_fills_earlier_holes_and_column_flow_transposes() {
    for (axis, packing, expected) in [
        (FlowAxis::Row, Packing::Sparse, [(0, 0), (0, 10), (20, 10)]),
        (FlowAxis::Row, Packing::Dense, [(0, 0), (0, 10), (20, 0)]),
        (FlowAxis::Column, Packing::Dense, [(0, 0), (10, 0), (0, 20)]),
    ] {
        let (tree, root, children) = fixture(source(vec![length(10.); 3], vec![length(10.); 3]), 3);
        let span = [place(None, 2), place(None, 1)];
        let options = GridOptions {
            auto_flow: AutoFlow { axis, packing },
            items: children[..2]
                .iter()
                .map(|&key| {
                    (
                        key,
                        GridItemStyle {
                            placement: if axis == FlowAxis::Row {
                                span
                            } else {
                                [span[1], span[0]]
                            },
                            ..Default::default()
                        },
                    )
                })
                .collect(),
            ..Default::default()
        };
        let (arena, id) = measure(&tree, root, options);
        let f = arena.get(id);
        assert_eq!(
            f.children.iter().map(|c| c.offset).collect::<Vec<_>>(),
            expected.map(|(x, y)| point(x, y))
        );
    }
}

#[test]
fn definite_axes_take_their_placement_phases() {
    let (tree, root, children) = fixture(source(vec![length(10.); 3], vec![length(10.); 3]), 4);
    let options = GridOptions {
        items: [
            (children[1], [place(Some(0), 2), place(Some(0), 1)]),
            (children[2], [place(None, 1), place(Some(0), 1)]),
            (children[3], [place(Some(2), 1), place(None, 1)]),
        ]
        .map(|(node, placement)| {
            (
                node,
                GridItemStyle {
                    placement,
                    ..Default::default()
                },
            )
        })
        .into(),
        ..Default::default()
    };
    let (arena, id) = measure(&tree, root, options);
    let f = arena.get(id);
    assert_eq!(
        f.children
            .iter()
            .map(|child| child.offset)
            .collect::<Vec<_>>(),
        [point(0, 10), point(0, 0), point(20, 0), point(20, 10)]
    );
}

#[test]
fn area_bases_item_alignment_and_replaced_items() {
    let (mut tree, root, children) = fixture(
        BoxStyle {
            size: [LengthValue::Px(100.), LengthValue::Px(70.)],
            justify_content: JustifyContent::SpaceBetween,
            align_content: AlignContent::Center,
            align_items: AlignItems::End,
            ..source(vec![length(30.); 2], vec![length(30.)])
        },
        2,
    );
    tree.set_style(
        children[0],
        BoxStyle {
            size: [LengthValue::Percent(0.5), LengthValue::Percent(0.5)],
            align_self: AlignSelf::Center,
            ..Default::default()
        },
    );
    tree.set_text(children[1], "x".into());
    let options = GridOptions {
        justify_items: AlignItems::Center,
        items: [(
            children[1],
            GridItemStyle {
                replaced: true,
                justify_self: AlignSelf::End,
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    };
    let (arena, id) = measure(&tree, root, options);
    let f = arena.get(id);
    let a = f.children.get(0).unwrap();
    let b = f.children.get(1).unwrap();
    assert_eq!(
        a.offset,
        LayoutPoint {
            x: LayoutUnit::from_raw(480),
            y: LayoutUnit::from_raw(1760)
        }
    );
    assert_eq!(
        arena.get(a.fragment).size,
        LayoutSize {
            width: px(15),
            height: px(15)
        }
    );
    assert_eq!(b.offset, point(90, 40));
    assert_eq!(
        arena.get(b.fragment).size,
        LayoutSize {
            width: px(10),
            height: px(10)
        }
    );
    assert_eq!(f.baselines.first, Some(LayoutUnit::from_raw(2208)));
    assert_eq!(f.baselines.last, Some(px(47)));
}

fn workload(dense: bool, columns: usize, children: usize, budget: u32) -> (Vec<u8>, u64, u32) {
    let (mut tree, root, keys) = fixture(
        BoxStyle {
            size: [LengthValue::Px((columns * 12) as f32), LengthValue::Auto],
            ..source(vec![GridTrackSize::Fr(1.); columns], vec![])
        },
        children,
    );
    for &key in &keys {
        tree.set_text(key, "x".into());
    }
    let mut solvers = registry();
    if dense {
        solvers.grid = |_, kind| {
            let mut options = GridOptions {
                auto_flow: AutoFlow {
                    axis: FlowAxis::Row,
                    packing: Packing::Dense,
                },
                ..Default::default()
            };
            // Anchor a two-cell item after an implicit row gap. Dense searches
            // still restart at the beginning for every auto-placed child.
            options.items.insert(
                NodeKey {
                    index: 1,
                    generation: 0,
                },
                GridItemStyle {
                    placement: [place(Some(1), 2), place(Some(2_100), 1)],
                    ..Default::default()
                },
            );
            Ok(Box::new(GridFrame::new(kind, options)))
        };
    }
    let mut job = LayoutJob::new(1, 1, tree, solvers);
    let (id, spent, max) = run(&mut job, root, budget);
    assert_eq!(job.arena().get(id).children.len(), children);
    (
        canonicalize_fragment_tree(job.arena(), id).to_bytes(),
        spent,
        max,
    )
}

#[test]
fn checkpointed_100_by_20_grid_matches_unlimited() {
    let (expected, _, _) = workload(false, 100, 2000, u32::MAX);
    let (actual, cost, max) = workload(false, 100, 2000, 16);
    assert_eq!(actual, expected);
    assert_eq!(max, 16);
    assert!((20_000..150_000).contains(&cost), "unexpected work {cost}");
}

#[test]
#[ignore = "hourly: compares dense placement on 2,000 items"]
fn checkpointed_dense_grid_matches_unlimited_and_charges_probes() {
    const ITEMS: usize = 2000;
    let (expected, _, _) = workload(true, 3, ITEMS, u32::MAX);
    let (actual, cost, max) = workload(true, 3, ITEMS, 16);
    let (_, sparse_cost, _) = workload(false, 3, ITEMS, 16);
    assert_eq!(actual, expected);
    assert_eq!(max, 16);
    let minimum = (ITEMS * (ITEMS - 1) / 2 / 64 - ITEMS) as u64;
    assert!(
        cost >= sparse_cost + minimum,
        "dense probe work was not charged: {cost} vs {sparse_cost}"
    );
    assert!(cost < 200_000, "unexpected work {cost}");
}

#[test]
fn changing_one_cells_text_reuses_the_other_cell_fragments() {
    let (mut tree, root, keys) = fixture(source(vec![length(40.); 4], vec![length(20.)]), 4);
    for &key in &keys {
        tree.set_text(key, "a".into());
    }
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let (before, _, _) = run(&mut job, root, 16);
    let before: Vec<_> = job
        .arena()
        .get(before)
        .children
        .iter()
        .map(|child| child.fragment)
        .collect();
    let edited = keys[1];
    job.write(move |tree| tree.set_text(edited, "changed".into()));
    let (after, _, _) = run(&mut job, root, 16);
    for (i, child) in job.arena().get(after).children.iter().enumerate() {
        assert_eq!(child.fragment == before[i], i != 1);
    }
}

#[test]
fn cyclic_percentage_tracks_resolve_after_intrinsic_container_sizing() {
    let (tree, root, _) = fixture(
        source(
            vec![
                length(40.),
                GridTrackSize::Length(LengthValue::Percent(0.5)),
            ],
            vec![length(10.)],
        ),
        2,
    );
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let (id, _, _) = run(&mut job, root, 16);
    let f = job.arena().get(id);
    assert_eq!(f.size.width, px(40));
    assert_eq!(f.overflow.width, px(60));
    assert_eq!(geometry(&job, id)[1].1.width, px(20));
}

#[test]
fn baseline_alignment_preserves_ascent_and_descent_in_auto_rows() {
    let (mut tree, root, children) = fixture(
        BoxStyle {
            align_items: AlignItems::Baseline,
            ..source(vec![length(20.); 2], vec![GridTrackSize::Auto])
        },
        2,
    );
    let mut margin = [LengthValue::Px(0.); 4];
    margin[0] = LengthValue::Px(4.);
    tree.set_style(
        children[0],
        BoxStyle {
            margin,
            ..Default::default()
        },
    );
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let (id, _, _) = run(&mut job, root, 16);
    let f = job.arena().get(id);
    assert_eq!(f.size.height, px(14));
    assert_eq!(f.baselines.first, Some(px(11)));
    assert_eq!(geometry(&job, id)[1].0, point(20, 4));
}

#[test]
fn intrinsic_track_keywords_use_distinct_child_contributions() {
    let (mut tree, root, children) = fixture(
        source(
            vec![GridTrackSize::MinContent, GridTrackSize::MaxContent],
            vec![length(10.)],
        ),
        2,
    );
    for child in children {
        tree.set_text(child, "four six".into());
    }
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let (id, _, _) = run(&mut job, root, 16);
    let layout = geometry(&job, id);
    assert_eq!(layout[0].1.width, px(40));
    assert_eq!(layout[1].0, point(40, 0));
    assert_eq!(layout[1].1.width, px(80));
}

#[test]
fn replaced_items_keep_their_ratio_under_explicit_stretch() {
    let (mut tree, root, children) = fixture(
        BoxStyle {
            align_items: AlignItems::Stretch,
            ..source(vec![length(50.)], vec![length(50.)])
        },
        1,
    );
    let child = children[0];
    tree.set_text(child, "xx".into());
    tree.set_style(
        child,
        BoxStyle {
            aspect_ratio: Some(2.),
            ..Default::default()
        },
    );
    let (arena, id) = measure(
        &tree,
        root,
        GridOptions {
            justify_items: AlignItems::Stretch,
            items: [(
                child,
                GridItemStyle {
                    replaced: true,
                    ..Default::default()
                },
            )]
            .into(),
            ..Default::default()
        },
    );
    let f = arena.get(id);
    let child = arena.get(f.children.get(0).unwrap().fragment);
    assert_eq!(
        child.size,
        LayoutSize {
            width: px(20),
            height: px(10)
        }
    );
}

#[test]
fn enormous_implicit_grid_refuses_before_reserving_tracks() {
    let expected = LayoutRefusal::GridTrackLimit {
        maximum: MAX_GRID_TRACKS,
    };
    for bad in [
        place(Some(i32::MAX), 1),
        place(Some(i32::MIN), 1),
        place(None, u32::MAX),
        place(Some(MAX_GRID_TRACKS as i32), 1),
    ] {
        let (tree, root, children) = fixture(source(vec![], vec![]), 1);
        let mut options = GridOptions::default();
        options.items.insert(
            children[0],
            GridItemStyle {
                placement: [bad, place(Some(0), 1)],
                ..GridItemStyle::default()
            },
        );
        assert_grid_refusal(tree, root, options, expected);
    }
    let (tree, root, children) = fixture(source(vec![length(1.)], vec![]), 2);
    let mut options = GridOptions::default();
    options.items.insert(
        children[0],
        GridItemStyle {
            placement: [place(Some(0), 1), place(Some(0), MAX_GRID_TRACKS as u32)],
            ..GridItemStyle::default()
        },
    );
    assert_grid_refusal(tree, root, options, expected);

    let (tree, root, _) = fixture(source(vec![length(1.); MAX_GRID_TRACKS + 1], vec![]), 0);
    assert_grid_refusal(tree, root, GridOptions::default(), expected);
}

#[test]
fn non_finite_fractional_tracks_refuse_before_layout() {
    for (factor, diagnostic) in [
        (f32::NAN, UnitDiagnostic::NanInput),
        (f32::INFINITY, UnitDiagnostic::Saturated),
        (f32::NEG_INFINITY, UnitDiagnostic::Saturated),
    ] {
        let expected = LayoutRefusal::InvalidLength(diagnostic);
        let (tree, root, _) = fixture(source(vec![GridTrackSize::Fr(factor)], vec![]), 1);
        assert_grid_refusal(tree, root, GridOptions::default(), expected);

        let (tree, root, _) = fixture(source(vec![], vec![]), 1);
        let options = GridOptions {
            tracks: [Some(vec![TrackSize::Flex(factor)]), None],
            ..GridOptions::default()
        };
        assert_grid_refusal(tree, root, options, expected);
    }
}

#[test]
fn invalid_track_override_refuses_at_resolution() {
    let (tree, root, _) = fixture(source(vec![], vec![]), 0);
    let options = GridOptions {
        tracks: [Some(vec![TrackSize::Percent(f32::NAN)]), None],
        ..GridOptions::default()
    };
    assert_grid_refusal(
        tree,
        root,
        options,
        LayoutRefusal::InvalidLength(UnitDiagnostic::NanInput),
    );
}

fn assert_grid_refusal(
    tree: SimpleTree,
    root: NodeKey,
    options: GridOptions,
    expected: LayoutRefusal,
) {
    let arena = FragmentArena::default();
    let space = ConstraintSpace::default();
    let key = arena.intern_space(&space, tree.deps(root));
    let mut frame = GridFrame::new(&QuestionKind::Layout(space), options);
    let mut context = StepContext {
        tree: &tree,
        arena: &arena,
        node: root,
        key: Some((key, tree.epoch(root))),
        child: None,
        child_proof: None,
        provisional: None,
        shaping: &[],
    };
    for _ in 0..160 {
        match frame.step(&mut context, &mut Budget::new(1)) {
            FrameStep::Continue => {}
            FrameStep::Refuse(error) => {
                assert_eq!(error, expected);
                arena.release_space(key);
                return;
            }
            _ => panic!("extent must be refused before child layout"),
        }
    }
    panic!("missing grid extent refusal");
}

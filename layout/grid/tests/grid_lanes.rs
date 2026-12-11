//! W1 specification, parity, bounded-preemption, O(1) tail-append, smooth box resize,
//! and rollback tests for CSS Grid Layout Level 3 Grid Lanes (`display: grid-lanes`).
use core::pin::pin;
use exact_layout::*;
use exact_layout_grid::*;

fn px(n: i32) -> LayoutUnit {
    LayoutUnit::from_raw(n * 64)
}

fn px_f(v: f32) -> LayoutUnit {
    LayoutUnit::saturating_from_f64(f64::from(v), Rounding::NearestAway).unwrap()
}

fn len(v: f32) -> GridTrackSize {
    GridTrackSize::Length(LengthValue::Px(v))
}

fn fr(v: f32) -> GridTrackSize {
    GridTrackSize::Fr(v)
}

struct TestLeaf(QuestionKind);

impl SolverFrame for TestLeaf {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        assert!(budget.charge(1));
        let style = ctx.tree.style(ctx.node);
        let text = ctx.tree.text(ctx.node);
        let sizes = MinMaxSizes {
            min_content: px(text.split_whitespace().map(str::len).max().unwrap_or(0) as i32 * 8),
            max_content: px(text.len() as i32 * 8),
        };
        let space = match &self.0 {
            QuestionKind::Intrinsic(_) => return FrameStep::Finish(FrameAnswer::Intrinsic(sizes)),
            QuestionKind::Layout(s) | QuestionKind::Measure(s) => s,
        };
        let w = space.fixed[0]
            .map(|(v, _)| v)
            .unwrap_or_else(|| match style.size[0] {
                LengthValue::Px(v) => px_f(v),
                _ => sizes.max_content.max(px(20)),
            });
        let h = space.fixed[1]
            .map(|(v, _)| v)
            .unwrap_or_else(|| match style.size[1] {
                LengthValue::Px(v) => px_f(v),
                _ => {
                    // Simulate variable-height wrapping card when width changes (for unequal-track tests).
                    if text.is_empty() {
                        px(20)
                    } else {
                        let chars = text.len() as i32;
                        let cols = ((w.raw() / 64) / 8).max(1);
                        let lines = (chars + cols - 1) / cols;
                        px(lines * 20)
                    }
                }
            });
        let size = LayoutSize {
            width: w,
            height: h,
        };
        let frag = Fragment {
            node: ctx.node,
            key: ctx.key.unwrap(),
            size,
            proof: HeightProof::Measured,
            baselines: Baselines {
                first: Some(px(12)),
                last: Some(px(12)),
            },
            overflow: LayoutRect {
                width: w,
                height: h,
                ..Default::default()
            },
            ..Default::default()
        };
        FrameStep::Finish(FrameAnswer::Layout(ctx.arena.insert(frag)))
    }
}

/// Built-in-grid registry using `Display::Grid` items (empty or nested) so `try_answer_cold_grid_lanes`
/// runs the fast path, while `Budget::new(1)` exercises resumable `LanesFrame`.
fn grid_registry() -> SolverRegistry {
    let mut reg = SolverRegistry::new(|_, kind| Ok(Box::new(TestLeaf(kind.clone()))));
    register_grid(&mut reg);
    reg
}

/// Built-in-grid + custom `TestLeaf` registry for intrinsic text probing tests.
fn leaf_registry() -> SolverRegistry {
    grid_registry()
}

fn lane_box(h: f32) -> BoxStyle {
    BoxStyle {
        display: Display::Grid,
        size: [LengthValue::Auto, LengthValue::Px(h)],
        ..Default::default()
    }
}

fn lanes_container(cols: Vec<GridTrackSize>, col_gap: f32, row_gap: f32) -> BoxStyle {
    let mut s = BoxStyle {
        display: Display::GridLanes,
        gap: [LengthValue::Px(col_gap), LengthValue::Px(row_gap)],
        ..Default::default()
    };
    s.grid.columns = cols;
    s.grid_container.flow_tolerance = GridFlowTolerance::Length(LengthValue::Px(0.));
    s
}

fn solve_once(
    tree: SimpleTree,
    root: NodeKey,
    width: f32,
    height: Option<f32>,
    budget_per_step: u32,
    registry: SolverRegistry,
) -> (CanonicalTree, LayoutSize, Vec<(LayoutPoint, LayoutSize)>) {
    let mut job = LayoutReleases::default().into_job(1, 1, tree, registry);
    let space = ConstraintSpace {
        available: [
            Available::Definite(px_f(width)),
            height.map_or(Available::MaxContent, |h| Available::Definite(px_f(h))),
        ],
        percent_basis: [Some(px_f(width)), height.map(px_f)],
        ..Default::default()
    };
    job.start(root, space, Solver::Grid).unwrap();
    let accepted = loop {
        let mut b = Budget::new(budget_per_step);
        match job.step(&mut b) {
            Poll::Yielded => {}
            Poll::Done(acc) => break acc,
            Poll::Refused(e) => panic!("refused: {e:?}"),
            Poll::NeedsShaping(_) => panic!("unexpected shaping"),
        }
    };
    let fid = accepted.root;
    let canon = strip_epochs(canonicalize_fragment_tree(job.arena(), fid));
    let (sz, kids) = job.arena().with(fid, |f| {
        let kids = f
            .children
            .iter()
            .map(|c| {
                let csz = job.arena().with(c.fragment, |cf| cf.size);
                (c.offset, csz)
            })
            .collect();
        (f.size, kids)
    });
    (canon, sz, kids)
}

fn strip_epochs(mut t: CanonicalTree) -> CanonicalTree {
    for f in &mut t.fragments {
        f.key.1 = Epoch(0);
    }
    t
}

#[test]
fn two_column_masonry_waterfall_and_budget_1_parity() {
    // 2 equal columns (1fr 1fr) in 410px with 10px col gap, 10px row gap -> 200px each.
    // Heights: 100, 40, 50, 30, 60.
    // Strict shortest (tolerance=0):
    //   0 (h=100) -> col 0, y=0   -> running=[100, 0]
    //   1 (h=40)  -> col 1, y=0   -> running=[100, 40]
    //   2 (h=50)  -> col 1, y=50  -> running=[100, 100]
    //   3 (h=30)  -> col 0, y=110 -> running=[140, 100] (cursor wrapped to 0!)
    //   4 (h=60)  -> col 1, y=110 -> running=[140, 170]
    let build = || {
        let mut t = SimpleTree::default();
        let root = t.insert(None, lanes_container(vec![fr(1.), fr(1.)], 10., 10.));
        for h in [100., 40., 50., 30., 60.] {
            t.insert(Some(root), lane_box(h));
        }
        (t, root)
    };
    let (t1, r1) = build();
    let (fast_canon, fast_sz, fast_kids) =
        solve_once(t1, r1, 410., None, u32::MAX, grid_registry());
    let (t2, r2) = build();
    let (slow_canon, _, _) = solve_once(t2, r2, 410., None, 1, grid_registry());

    assert_eq!(
        fast_canon, slow_canon,
        "cold inline must equal Budget::new(1) LanesFrame"
    );
    assert_eq!(
        fast_sz,
        LayoutSize {
            width: px(410),
            height: px(170)
        }
    );
    assert_eq!(
        fast_kids,
        vec![
            (
                LayoutPoint { x: px(0), y: px(0) },
                LayoutSize {
                    width: px(200),
                    height: px(100)
                }
            ),
            (
                LayoutPoint {
                    x: px(210),
                    y: px(0)
                },
                LayoutSize {
                    width: px(200),
                    height: px(40)
                }
            ),
            (
                LayoutPoint {
                    x: px(210),
                    y: px(50)
                },
                LayoutSize {
                    width: px(200),
                    height: px(50)
                }
            ),
            (
                LayoutPoint {
                    x: px(0),
                    y: px(110)
                },
                LayoutSize {
                    width: px(200),
                    height: px(30)
                }
            ),
            (
                LayoutPoint {
                    x: px(210),
                    y: px(110)
                },
                LayoutSize {
                    width: px(200),
                    height: px(60)
                }
            ),
        ]
    );
}

#[test]
fn flow_tolerance_and_forward_cursor_tie_breaking() {
    // 3 equal columns (100px each, gap 0), heights: [100, 90, 95, 20, 20].
    // With tolerance = 0: item 3 picks col 1 (90), item 4 picks col 2 (95).
    // With tolerance = 16px (Normal = 1em = 16px):
    //   After items 0,1,2: running=[100, 90, 95], cursor=0 (wrapped from 3).
    //   min_pos = 90; limit = 106 -> all 3 cols tie! Cursor is 0, so item 3 goes to col 0 (y=100),
    //   advancing cursor -> 1! Next min_pos = 90, limit = 106 -> cols 1 & 2 tie; cursor is 1 -> col 1 (y=90)!
    let make = |tol: GridFlowTolerance| {
        let mut t = SimpleTree::default();
        let mut s = lanes_container(vec![len(100.), len(100.), len(100.)], 0., 0.);
        s.grid_container.flow_tolerance = tol;
        let root = t.insert(None, s);
        for h in [100., 90., 95., 20., 20.] {
            t.insert(Some(root), lane_box(h));
        }
        (t, root)
    };
    let (t0, r0) = make(GridFlowTolerance::Length(LengthValue::Px(0.)));
    let (_, _, k0) = solve_once(t0, r0, 300., None, u32::MAX, grid_registry());
    assert_eq!(
        k0[3].0,
        LayoutPoint {
            x: px(100),
            y: px(90)
        }
    );
    assert_eq!(
        k0[4].0,
        LayoutPoint {
            x: px(200),
            y: px(95)
        }
    );

    let (t1, r1) = make(GridFlowTolerance::Normal);
    let (c1_fast, _, k1) = solve_once(t1, r1, 300., None, u32::MAX, grid_registry());
    let (t1b, r1b) = make(GridFlowTolerance::Normal);
    let (c1_slow, _, _) = solve_once(t1b, r1b, 300., None, 1, grid_registry());
    assert_eq!(c1_fast, c1_slow);
    assert_eq!(
        k1[3].0,
        LayoutPoint {
            x: px(0),
            y: px(100)
        }
    );
    assert_eq!(
        k1[4].0,
        LayoutPoint {
            x: px(100),
            y: px(90)
        }
    );

    // W1 seeded check: Normal tolerance must differ from zero tolerance here.
    assert_ne!(k0[3].0, k1[3].0);

    // Infinite tolerance: pure source-order cycling regardless of heights.
    let (ti, ri) = make(GridFlowTolerance::Infinite);
    let (_, _, ki) = solve_once(ti, ri, 300., None, u32::MAX, grid_registry());
    assert_eq!(
        ki[3].0,
        LayoutPoint {
            x: px(0),
            y: px(100)
        }
    );
    assert_eq!(
        ki[4].0,
        LayoutPoint {
            x: px(100),
            y: px(90)
        }
    );
}

#[test]
fn spanning_explicit_auto_repeat_and_row_lanes() {
    // 3 columns (100px each, gap 10px), item 2 spans 2 columns, item 3 is explicit col 3, item 4 is 1/-1 full span.
    let build = || {
        let mut t = SimpleTree::default();
        let root = t.insert(
            None,
            lanes_container(vec![len(100.), len(100.), len(100.)], 10., 10.),
        );
        t.insert(Some(root), lane_box(50.)); // col 0: [0..50]
        t.insert(Some(root), lane_box(80.)); // col 1: [0..80]
        let mut sp2 = lane_box(40.);
        sp2.grid_item.placement[0] = [GridLine::Auto, GridLine::Span(2)];
        t.insert(Some(root), sp2); // window(0..2)=max(60,90)=90, window(1..3)=max(90,0)=90 -> picks 0..2 or 1..3 by cursor (cursor=2 -> max_start=1 -> wraps to 0 -> col 0..2 at y=90, width=210!)
        let mut exp3 = lane_box(30.);
        exp3.grid_item.placement[0] = [GridLine::Line(3), GridLine::Auto];
        t.insert(Some(root), exp3); // explicit col 2 (x=220), y=0!
        let mut full = lane_box(25.);
        full.grid_item.placement[0] = [GridLine::Line(1), GridLine::Line(-1)];
        t.insert(Some(root), full); // spans all 3 cols (width=320), y = max(140, 140, 40) = 140!
        (t, root)
    };
    let (t1, r1) = build();
    let (c_fast, sz, kids) = solve_once(t1, r1, 320., None, u32::MAX, grid_registry());
    let (t2, r2) = build();
    let (c_slow, _, _) = solve_once(t2, r2, 320., None, 1, grid_registry());
    assert_eq!(c_fast, c_slow);
    assert_eq!(kids[2].1.width, px(210));
    assert_eq!(
        kids[3].0,
        LayoutPoint {
            x: px(220),
            y: px(0)
        }
    );
    assert_eq!(
        kids[4].0,
        LayoutPoint {
            x: px(0),
            y: px(140)
        }
    );
    assert_eq!(kids[4].1.width, px(320));
    assert_eq!(
        sz,
        LayoutSize {
            width: px(320),
            height: px(165)
        }
    );

    // Row lanes (grid-template-rows set, columns empty) -> stacks horizontally!
    let build_rows = || {
        let mut t = SimpleTree::default();
        let mut s = BoxStyle {
            display: Display::GridLanes,
            gap: [LengthValue::Px(10.), LengthValue::Px(10.)],
            size: [LengthValue::Auto, LengthValue::Px(210.)],
            ..Default::default()
        };
        s.grid.rows = vec![len(100.), len(100.)];
        s.grid_container.flow_tolerance = GridFlowTolerance::Length(LengthValue::Px(0.));
        let root = t.insert(None, s);
        for w in [80., 30., 40.] {
            let mut item = BoxStyle {
                display: Display::Grid,
                size: [LengthValue::Px(w), LengthValue::Auto],
                ..Default::default()
            };
            item.grid_item.align_self = GridAlignment::Standard(AlignSelf::Stretch);
            t.insert(Some(root), item);
        }
        (t, root)
    };
    let (tr1, rr1) = build_rows();
    let (rc_fast, rsz, rkids) = solve_once(tr1, rr1, 400., Some(210.), u32::MAX, grid_registry());
    let (tr2, rr2) = build_rows();
    let (rc_slow, _, _) = solve_once(tr2, rr2, 400., Some(210.), 1, grid_registry());
    assert_eq!(rc_fast, rc_slow);
    assert_eq!(rkids[0].0, LayoutPoint { x: px(0), y: px(0) });
    assert_eq!(
        rkids[1].0,
        LayoutPoint {
            x: px(0),
            y: px(110)
        }
    );
    assert_eq!(
        rkids[2].0,
        LayoutPoint {
            x: px(40),
            y: px(110)
        }
    );
    assert_eq!(rsz.height, px(210));
}

#[test]
fn intrinsic_auto_tracks_and_order_and_relative_positioning() {
    // Intrinsic `auto` tracks use LanesFrame (Budget::new(1) and u32::MAX both work).
    let mut t = SimpleTree::default();
    let mut s = BoxStyle {
        display: Display::GridLanes,
        ..Default::default()
    };
    s.grid.columns = vec![GridTrackSize::Auto, GridTrackSize::Auto];
    let root = t.insert(None, s);
    let a = t.insert(
        Some(root),
        BoxStyle {
            order: 2,
            size: [LengthValue::Auto, LengthValue::Px(40.)],
            ..Default::default()
        },
    );
    t.set_text(a, "hello".into()); // 5*8 = 40px
    let b = t.insert(
        Some(root),
        BoxStyle {
            order: 1,
            position: Position::Relative,
            inset: [
                LengthValue::Px(5.),
                LengthValue::Auto,
                LengthValue::Auto,
                LengthValue::Px(3.),
            ],
            size: [LengthValue::Auto, LengthValue::Px(60.)],
            ..Default::default()
        },
    );
    t.set_text(b, "widerword".into()); // 9*8 = 72px
    let (_, sz, kids) = solve_once(t, root, 400., None, 1, leaf_registry());
    // `auto` tracks stretch to fill 400px (200px each); `b` (order=1) in col 0 with (+3,+5), `a` (order=2) in col 1 (x=200).
    assert_eq!(kids[0].0, LayoutPoint { x: px(3), y: px(5) });
    assert_eq!(
        kids[1].0,
        LayoutPoint {
            x: px(200),
            y: px(0)
        }
    );
    assert_eq!(sz.height, px(60));
}

#[test]
fn tx_append_one_is_o1_and_matches_cold_layout_bit_for_bit() {
    let n = 400usize;
    let height_for = |i: usize| -> f32 { 40. + ((i * 37) % 140) as f32 };
    let build_tree = |count: usize| {
        let mut t = SimpleTree::default();
        let mut s = lanes_container(vec![fr(1.), fr(1.)], 12., 12.);
        s.padding = [LengthValue::Px(8.); 4];
        let root = t.insert(None, s);
        for i in 0..count {
            let mut item = lane_box(height_for(i));
            if i % 19 == 7 {
                item.grid_item.placement[0] = [GridLine::Auto, GridLine::Span(2)];
            }
            t.insert(Some(root), item);
        }
        (t, root)
    };
    let sp = ConstraintSpace {
        available: [Available::Definite(px(628)), Available::MaxContent],
        percent_basis: [Some(px(628)), None],
        ..Default::default()
    };

    let (tree, root) = build_tree(n);
    let mut job = LayoutReleases::default().into_job(1, 1, tree, grid_registry());
    let slices = LayoutCheckpoints::default();
    let roots = [(root, sp, Solver::Grid)];

    // Initial cold TX layout.
    job.begin_txn();
    {
        let mut task = pin!(job.txn_revalidate_roots(&roots, &slices));
        slices.run_to_completion(task.as_mut(), &mut Budget::new(u32::MAX))
    }
    .unwrap();
    while !job.commit_txn(&mut Budget::new(u32::MAX)) {}

    // Perform 25 sequential Append-1 turns; verify O(1) child work AND bit-for-bit equality!
    for step in 0..25 {
        let idx = n + step;
        let mut item = lane_box(height_for(idx));
        if idx % 19 == 7 {
            item.grid_item.placement[0] = [GridLine::Auto, GridLine::Span(2)];
        }
        job.begin_txn();
        job.txn_insert(Some(root), item);
        let res = {
            let mut task = pin!(job.txn_revalidate_roots(&roots, &slices));
            slices.run_to_completion(task.as_mut(), &mut Budget::new(u32::MAX))
        }
        .unwrap();
        // O(1) guarantee: appending 1 item must ask ONLY 1 child (not 400+!).
        assert!(
            res.child_questions <= 2,
            "step {step}: append-1 must be O(1), got child_questions={}",
            res.child_questions
        );
        while !job.commit_txn(&mut Budget::new(u32::MAX)) {}

        if step == 0 || step == 12 || step == 24 {
            let (ft, fr_root) = build_tree(idx + 1);
            let (fresh_canon, _, _) =
                solve_once(ft, fr_root, 628., None, u32::MAX, grid_registry());
            let tx_canon = strip_epochs(canonicalize_fragment_tree(
                job.arena(),
                job.accepted_fragment(root).unwrap(),
            ));
            assert_eq!(
                tx_canon, fresh_canon,
                "append step {step} diverged from cold"
            );
        }
    }
}

#[test]
fn tx_smooth_resize_equal_and_unequal_tracks_and_rollback() {
    let n = 160usize;
    let base_h = |i: usize| -> f32 { 50. + ((i * 29) % 110) as f32 };
    let build_tree = |tracks: Vec<GridTrackSize>, override_idx: Option<(usize, f32)>| {
        let mut t = SimpleTree::default();
        let root = t.insert(None, lanes_container(tracks, 10., 10.));
        let mut ids = Vec::with_capacity(n);
        for i in 0..n {
            let h = override_idx
                .filter(|&(k, _)| k == i)
                .map_or_else(|| base_h(i), |(_, v)| v);
            ids.push(t.insert(Some(root), lane_box(h)));
        }
        (t, root, ids)
    };
    // Test exact equal tracks (`1fr 1fr` @ 610px -> 300px each, `1fr 1fr 1fr` @ 620px -> 200px each),
    // sub-pixel 3-column tracks (`1fr 1fr 1fr` @ 610px -> 1/64px rounding), and unequal (`2fr 1fr`).
    for (label, width, tracks, exact_equal) in [
        ("equal_2col", 610, vec![fr(1.), fr(1.)], true),
        ("equal_3col_exact", 620, vec![fr(1.), fr(1.), fr(1.)], true),
        ("equal_3col_subpx", 610, vec![fr(1.), fr(1.), fr(1.)], false),
        ("unequal_2fr_1fr", 610, vec![fr(2.), fr(1.)], false),
    ] {
        let sp = ConstraintSpace {
            available: [Available::Definite(px(width)), Available::MaxContent],
            percent_basis: [Some(px(width)), None],
            ..Default::default()
        };
        let (tree, root, ids) = build_tree(tracks.clone(), None);
        let mut job = LayoutReleases::default().into_job(1, 1, tree, grid_registry());
        let slices = LayoutCheckpoints::default();
        let roots = [(root, sp, Solver::Grid)];

        job.begin_txn();
        {
            let mut task = pin!(job.txn_revalidate_roots(&roots, &slices));
            slices.run_to_completion(task.as_mut(), &mut Budget::new(u32::MAX))
        }
        .unwrap();
        while !job.commit_txn(&mut Budget::new(u32::MAX)) {}

        // 1. Small smooth resize (+4px, typically no lane flip)
        // 2. Large resize (+140px, triggers cascading lane flips!)
        // 3. Shrink back (-20px)
        // 4. Rolled-back resize (+220px)
        let target_idx = 37;
        let target = ids[target_idx];
        let edits = [
            (base_h(target_idx) + 4., true),
            (base_h(target_idx) + 140., true),
            (base_h(target_idx) - 20., true),
            (base_h(target_idx) + 220., false),
        ];
        for (new_h, commit) in edits {
            let before = strip_epochs(canonicalize_fragment_tree(
                job.arena(),
                job.accepted_fragment(root).unwrap(),
            ));
            let mut st = job.tree().style(target).clone();
            st.size[1] = LengthValue::Px(new_h);
            job.begin_txn();
            job.txn_set_style(target, st);
            let res = {
                let mut task = pin!(job.txn_revalidate_roots(&roots, &slices));
                slices.run_to_completion(task.as_mut(), &mut Budget::new(u32::MAX))
            }
            .unwrap();
            if exact_equal {
                // On equal tracks, even a +140px cascading lane flip must re-layout ONLY the 1 resized item!
                assert!(
                    res.child_questions <= 2,
                    "{label} h={new_h}: equal-track resize should relayout only 1 child, got {}",
                    res.child_questions
                );
            }
            if commit {
                while !job.commit_txn(&mut Budget::new(u32::MAX)) {}
                let (ft, fr_root, _) = build_tree(tracks.clone(), Some((target_idx, new_h)));
                let (fresh_canon, _, _) =
                    solve_once(ft, fr_root, width as f32, None, u32::MAX, grid_registry());
                let tx_canon = strip_epochs(canonicalize_fragment_tree(
                    job.arena(),
                    job.accepted_fragment(root).unwrap(),
                ));
                assert_eq!(
                    tx_canon, fresh_canon,
                    "{label} h={new_h} diverged from cold"
                );
            } else {
                while job.rollback_txn(&mut Budget::new(u32::MAX)).is_none() {}
                let after_rb = strip_epochs(canonicalize_fragment_tree(
                    job.arena(),
                    job.accepted_fragment(root).unwrap(),
                ));
                assert_eq!(after_rb, before, "{label} rollback diverged");
            }
        }
    }
}

#[test]
fn tx_short_circuited_card_overlay_preserved_across_append_and_resize() {
    // Card 0 is a fixed-height container (`height: 80px`, `border-box`) with an inner child.
    // Editing card 0's padding short-circuits at card 0 (overlay on Grid Lanes bookmark);
    // a subsequent Append-1 must preserve card 0's updated interior fragment!
    let build = |pad_x0: f32, extra_card: bool| {
        let mut t = SimpleTree::default();
        let root = t.insert(None, lanes_container(vec![fr(1.), fr(1.)], 10., 10.));
        let mut card0_style = BoxStyle {
            display: Display::Grid,
            box_sizing: BoxSizing::BorderBox,
            size: [LengthValue::Auto, LengthValue::Px(80.)],
            padding: [
                LengthValue::Px(8.),
                LengthValue::Px(pad_x0),
                LengthValue::Px(8.),
                LengthValue::Px(pad_x0),
            ],
            ..Default::default()
        };
        card0_style.grid.columns = vec![fr(1.)];
        let card0 = t.insert(Some(root), card0_style);
        t.insert(Some(card0), lane_box(20.));
        for i in 1..20 {
            t.insert(Some(root), lane_box(40. + (i % 5) as f32 * 10.));
        }
        if extra_card {
            t.insert(Some(root), lane_box(55.));
        }
        (t, root, card0)
    };
    let sp = ConstraintSpace {
        available: [Available::Definite(px(410)), Available::MaxContent],
        percent_basis: [Some(px(410)), None],
        ..Default::default()
    };
    let (tree, root, card0) = build(8., false);
    let mut job = LayoutReleases::default().into_job(1, 1, tree, grid_registry());
    let slices = LayoutCheckpoints::default();
    let roots = [(root, sp, Solver::Grid)];

    job.begin_txn();
    {
        let mut task = pin!(job.txn_revalidate_roots(&roots, &slices));
        slices.run_to_completion(task.as_mut(), &mut Budget::new(u32::MAX))
    }
    .unwrap();
    while !job.commit_txn(&mut Budget::new(u32::MAX)) {}

    // Turn 1: interior horizontal padding edit on fixed-size card0 -> short-circuits with 0 full roots!
    let mut st0 = job.tree().style(card0).clone();
    st0.padding[1] = LengthValue::Px(14.);
    st0.padding[3] = LengthValue::Px(14.);
    job.begin_txn();
    job.txn_set_style(card0, st0);
    let res1 = {
        let mut task = pin!(job.txn_revalidate_roots(&roots, &slices));
        slices.run_to_completion(task.as_mut(), &mut Budget::new(u32::MAX))
    }
    .unwrap();
    assert_eq!(
        res1.full_roots, 0,
        "interior padding edit on fixed card must short-circuit"
    );
    while !job.commit_txn(&mut Budget::new(u32::MAX)) {}

    // Turn 2: Append-1 to Grid Lanes -> must splice card0's patched overlay AND match cold!
    job.begin_txn();
    job.txn_insert(Some(root), lane_box(55.));
    let res2 = {
        let mut task = pin!(job.txn_revalidate_roots(&roots, &slices));
        slices.run_to_completion(task.as_mut(), &mut Budget::new(u32::MAX))
    }
    .unwrap();
    assert!(res2.child_questions <= 2);
    while !job.commit_txn(&mut Budget::new(u32::MAX)) {}

    let (ft, fr_root, _) = build(14., true);
    let (fresh_canon, _, _) = solve_once(ft, fr_root, 410., None, u32::MAX, grid_registry());
    let tx_canon = strip_epochs(canonicalize_fragment_tree(
        job.arena(),
        job.accepted_fragment(root).unwrap(),
    ));
    assert_eq!(
        tx_canon, fresh_canon,
        "overlay + append must match cold bit-for-bit"
    );
}

#[test]
fn grid_lanes_container_justify_and_align_items_edits_match_fresh() {
    let build = |justify: GridAlignment, align: AlignItems, extra_child: bool| {
        let mut t = SimpleTree::default();
        let mut cs = BoxStyle {
            display: Display::GridLanes,
            grid: GridStyle {
                columns: vec![len(100.), len(100.)],
                rows: vec![],
            },
            gap: [LengthValue::Px(10.), LengthValue::Px(10.)],
            align_items: align,
            ..Default::default()
        };
        cs.grid_container.justify_items = justify;
        let root = t.insert(None, cs);
        let mut kids = Vec::new();
        for _ in 0..4 {
            let mut item = lane_box(20.);
            item.size[0] = LengthValue::Px(40.);
            kids.push(t.insert(Some(root), item));
        }
        if extra_child {
            let mut item = lane_box(20.);
            item.size[0] = LengthValue::Px(40.);
            kids.push(t.insert(Some(root), item));
        }
        (t, root, kids)
    };

    let sp = ConstraintSpace {
        available: [Available::Definite(px(210)), Available::MaxContent],
        percent_basis: [Some(px(210)), None],
        ..Default::default()
    };
    let (tree, root, _kids) = build(
        GridAlignment::Standard(AlignSelf::Start),
        AlignItems::Start,
        false,
    );
    let mut job = LayoutReleases::default().into_job(1, 1, tree, grid_registry());
    let slices = LayoutCheckpoints::default();
    let roots = [(root, sp, Solver::Grid)];

    job.begin_txn();
    {
        let mut task = pin!(job.txn_revalidate_roots(&roots, &slices));
        slices.run_to_completion(task.as_mut(), &mut Budget::new(u32::MAX))
    }
    .unwrap();
    while !job.commit_txn(&mut Budget::new(u32::MAX)) {}

    // 1. Container-only justify-items change: Start -> End (must not reuse stale ChildList).
    let mut st = job.tree().style(root).clone();
    st.grid_container.justify_items = GridAlignment::Standard(AlignSelf::End);
    job.begin_txn();
    job.txn_set_style(root, st);
    {
        let mut task = pin!(job.txn_revalidate_roots(&roots, &slices));
        slices.run_to_completion(task.as_mut(), &mut Budget::new(u32::MAX))
    }
    .unwrap();
    while !job.commit_txn(&mut Budget::new(u32::MAX)) {}

    let (ft, fr_root, _) = build(
        GridAlignment::Standard(AlignSelf::End),
        AlignItems::Start,
        false,
    );
    let (fresh_canon, _, _) = solve_once(ft, fr_root, 210., None, u32::MAX, grid_registry());
    let tx_canon = strip_epochs(canonicalize_fragment_tree(
        job.arena(),
        job.accepted_fragment(root).unwrap(),
    ));
    assert_eq!(
        tx_canon, fresh_canon,
        "justify-items container edit must match fresh bit-for-bit"
    );

    // 2. Combined justify-items + align-items change with a tail append.
    let mut st2 = job.tree().style(root).clone();
    st2.grid_container.justify_items = GridAlignment::Standard(AlignSelf::Center);
    st2.align_items = AlignItems::Center;
    let mut extra = lane_box(20.);
    extra.size[0] = LengthValue::Px(40.);
    job.begin_txn();
    job.txn_set_style(root, st2);
    job.txn_insert(Some(root), extra);
    {
        let mut task = pin!(job.txn_revalidate_roots(&roots, &slices));
        slices.run_to_completion(task.as_mut(), &mut Budget::new(u32::MAX))
    }
    .unwrap();
    while !job.commit_txn(&mut Budget::new(u32::MAX)) {}

    let (ft2, fr_root2, _) = build(
        GridAlignment::Standard(AlignSelf::Center),
        AlignItems::Center,
        true,
    );
    let (fresh_canon2, _, _) = solve_once(ft2, fr_root2, 210., None, u32::MAX, grid_registry());
    let tx_canon2 = strip_epochs(canonicalize_fragment_tree(
        job.arena(),
        job.accepted_fragment(root).unwrap(),
    ));
    assert_eq!(
        tx_canon2, fresh_canon2,
        "justify-items + align-items + append must match fresh bit-for-bit"
    );
}

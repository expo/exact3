//! Parity and transactional rollback tests for `try_patch_prev_grid` across
//! Sparse (`auto` + `fr` + fixed columns) and Dense (`span 2`) grids.
use super::*;

type Snapshot = (
    LayoutSize,
    Baselines,
    LayoutRect,
    Vec<(LayoutPoint, LayoutSize)>,
);

fn layout_snapshot(job: &LayoutJob<SimpleTree>, id: FragmentId) -> Snapshot {
    let f = job.arena().get(id);
    // A nested badge can move without changing the grid or any card's size.
    let mut boxes = Vec::new();
    let mut stack = vec![id];
    while let Some(parent) = stack.pop() {
        for child in job.arena().get(parent).children.iter() {
            let live = job.published_child(child.fragment);
            boxes.push((child.offset, job.arena().get(live).size));
            stack.push(live);
        }
    }
    (f.size, f.baselines, f.overflow, boxes)
}

fn solve_unlimited(job: &mut LayoutJob<SimpleTree>, root: NodeKey, width: i32) -> FragmentId {
    let sp = ConstraintSpace {
        available: [Available::Definite(px(width)), Available::MaxContent],
        ..Default::default()
    };
    job.start(root, sp, Solver::Grid).unwrap();
    loop {
        match job.step(&mut Budget::new(u32::MAX)) {
            Poll::Done(res) => return res.root,
            Poll::Yielded => (),
            other => panic!("unexpected poll {other:?}"),
        }
    }
}

fn revalidate_grid(job: &mut LayoutJob, root: NodeKey, width: i32) -> FragmentId {
    let roots = [(
        root,
        ConstraintSpace {
            available: [Available::Definite(px(width)), Available::MaxContent],
            ..Default::default()
        },
        Solver::Grid,
    )];
    let slices = LayoutCheckpoints::default();
    {
        let mut task = job.txn_revalidate_roots(&roots, &slices);
        slices
            .run_to_completion(task.as_mut(), &mut Budget::new(u32::MAX))
            .unwrap();
    }
    job.accepted_fragment(root).unwrap()
}

fn build_sparse_grid(margin_bottom_on_15: f32) -> (SimpleTree, NodeKey, Vec<NodeKey>) {
    let cols = vec![
        length(44.),
        GridTrackSize::MinMax(Box::new((length(150.), GridTrackSize::Fr(2.)))),
        GridTrackSize::Auto,
        GridTrackSize::Fr(1.),
        GridTrackSize::Fr(1.),
        length(88.),
    ];
    let grid_style = BoxStyle {
        gap: [LengthValue::Px(4.), LengthValue::Px(6.)],
        padding: [LengthValue::Px(8.); 4],
        ..source(cols, vec![])
    };
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, grid_style);
    let mut cells = Vec::new();
    for i in 0..36 {
        let mut cs = BoxStyle {
            display: Display::Block,
            padding: [LengthValue::Px(6.); 4],
            ..Default::default()
        };
        if i % 6 == 2 {
            cs.size[0] = LengthValue::Px(if i == 2 { 110. } else { 80. });
        }
        cs.size[1] = LengthValue::Px(24. + ((i % 3) * 4) as f32);
        if i == 15 {
            cs.margin[2] = LengthValue::Px(margin_bottom_on_15);
        }
        cells.push(tree.insert(Some(root), cs));
    }
    (tree, root, cells)
}

#[test]
fn sparse_grid_row_height_and_auto_col_patch_matches_fresh_and_rolls_back() {
    let (tree, root, cells) = build_sparse_grid(0.);
    let mut job = LayoutReleases::default().into_job(1, 1, tree, registry());
    job.begin_txn();
    let base_id = revalidate_grid(&mut job, root, 900);
    while !job.commit_txn(&mut Budget::new(64)) {}
    let base_snap = layout_snapshot(&job, base_id);

    // Grow row 2 via `margin-bottom` on a `1fr` cell (shifts all rows below).
    let target = cells[15];
    let mut grown_style = job.tree().style(target).clone();
    grown_style.margin[2] = LengthValue::Px(14.);

    let (fresh_tree, fresh_root, _) = build_sparse_grid(14.);
    let mut fresh_job = LayoutReleases::default().into_job(1, 1, fresh_tree, registry());
    let fresh_id = solve_unlimited(&mut fresh_job, fresh_root, 900);
    let fresh_grown = layout_snapshot(&fresh_job, fresh_id);

    job.begin_txn();
    job.txn_set_style(target, grown_style.clone());
    let grown_id = revalidate_grid(&mut job, root, 900);
    let grown_snap = layout_snapshot(&job, grown_id);
    assert_eq!(
        grown_snap, fresh_grown,
        "sparse grid margin growth patch must match fresh layout bit-for-bit"
    );
    assert!(grown_snap.0.height > base_snap.0.height);

    // Rollback restores exact base snapshot.
    while job.rollback_txn(&mut Budget::new(64)).is_none() {}
    let restored_id = job.accepted_fragment(root).unwrap();
    assert_eq!(layout_snapshot(&job, restored_id), base_snap);

    // Commit growth, then shrink row height back (`dy < 0`).
    job.begin_txn();
    job.txn_set_style(target, grown_style);
    let _ = revalidate_grid(&mut job, root, 900);
    while !job.commit_txn(&mut Budget::new(64)) {}

    let mut shrunk_style = job.tree().style(target).clone();
    shrunk_style.margin[2] = LengthValue::Px(0.);
    job.begin_txn();
    job.txn_set_style(target, shrunk_style);
    let shrunk_id = revalidate_grid(&mut job, root, 900);
    assert_eq!(
        layout_snapshot(&job, shrunk_id),
        base_snap,
        "sparse grid row shrink patch (`dy < 0`) must match fresh layout bit-for-bit"
    );
    while !job.commit_txn(&mut Budget::new(64)) {}
}

fn build_dense_grid(badge_top: f32, badge_w: f32) -> (SimpleTree, NodeKey, NodeKey) {
    let mut grid_style = BoxStyle {
        gap: [LengthValue::Px(12.); 2],
        padding: [LengthValue::Px(16.); 4],
        ..source(vec![GridTrackSize::Fr(1.); 4], vec![])
    };
    grid_style.grid_container.auto_flow.packing = GridPacking::Dense;

    let mut tree = SimpleTree::default();
    let root = tree.insert(None, grid_style);
    let mut inner_box = None;
    for i in 0..12 {
        let mut card = BoxStyle {
            display: Display::Block,
            position: Position::Relative,
            padding: [LengthValue::Px(8.); 4],
            ..Default::default()
        };
        if i % 5 == 0 {
            card.grid_item.placement[0] = [GridLine::Auto, GridLine::Span(2)];
        } else if i % 4 == 1 {
            card.grid_item.placement[1] = [GridLine::Auto, GridLine::Span(2)];
        }
        let card_node = tree.insert(Some(root), card);
        let media = tree.insert(
            Some(card_node),
            BoxStyle {
                display: Display::Block,
                position: Position::Relative,
                size: [LengthValue::Auto, LengthValue::Px(120.)],
                ..Default::default()
            },
        );
        let badge = tree.insert(
            Some(media),
            BoxStyle {
                display: Display::Block,
                position: Position::Absolute,
                inset: [
                    LengthValue::Px(if i == 6 { badge_top } else { 6. }),
                    LengthValue::Px(6.),
                    LengthValue::Auto,
                    LengthValue::Auto,
                ],
                size: [
                    LengthValue::Px(if i == 6 { badge_w } else { 32. }),
                    LengthValue::Px(16.),
                ],
                ..Default::default()
            },
        );
        if i == 6 {
            inner_box = Some(badge);
        }
        let _footer = tree.insert(
            Some(card_node),
            BoxStyle {
                display: Display::Block,
                size: [LengthValue::Auto, LengthValue::Px(20.)],
                ..Default::default()
            },
        );
    }
    (tree, root, inner_box.unwrap())
}

#[test]
fn dense_grid_in_place_card_edit_matches_fresh_and_rolls_back() {
    let (tree, root, badge) = build_dense_grid(6., 32.);
    let mut job = LayoutReleases::default().into_job(1, 1, tree, registry());
    job.begin_txn();
    let base_id = revalidate_grid(&mut job, root, 960);
    while !job.commit_txn(&mut Budget::new(64)) {}
    let base_snap = layout_snapshot(&job, base_id);

    let (fresh_tree, fresh_root, _) = build_dense_grid(14., 48.);
    let mut fresh_job = LayoutReleases::default().into_job(1, 1, fresh_tree, registry());
    let fresh_id = solve_unlimited(&mut fresh_job, fresh_root, 960);
    let fresh_edited = layout_snapshot(&fresh_job, fresh_id);

    let mut edited_badge = job.tree().style(badge).clone();
    edited_badge.inset[0] = LengthValue::Px(14.);
    edited_badge.size[0] = LengthValue::Px(48.);

    job.begin_txn();
    job.txn_set_style(badge, edited_badge);
    let patched_id = revalidate_grid(&mut job, root, 960);
    assert_eq!(
        layout_snapshot(&job, patched_id),
        fresh_edited,
        "dense grid in-place card patch must match fresh layout bit-for-bit"
    );

    while job.rollback_txn(&mut Budget::new(64)).is_none() {}
    let restored_id = job.accepted_fragment(root).unwrap();
    assert_eq!(layout_snapshot(&job, restored_id), base_snap);
}

#[test]
fn pooled_grid_frame_resets_repeated_for_intrinsic_for_sibling_auto_fill_grids() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, source(vec![length(400.)], vec![]));
    let make_grid = |tree: &mut SimpleTree| {
        let mut gs = source(vec![GridTrackSize::Auto], vec![]);
        gs.size[0] = LengthValue::Keyword(SizeKeyword::MaxContent);
        gs.grid_container.auto_repeat[0] = Some(GridAutoRepeat {
            at: 1,
            fit: false,
            tracks: vec![length(50.)],
        });
        let g = tree.insert(Some(root), gs);
        tree.insert(
            Some(g),
            BoxStyle {
                display: Display::Block,
                size: [LengthValue::Px(250.), LengthValue::Px(20.)],
                ..Default::default()
            },
        );
        for _ in 0..4 {
            tree.insert(
                Some(g),
                BoxStyle {
                    display: Display::Block,
                    size: [LengthValue::Px(50.), LengthValue::Px(20.)],
                    ..Default::default()
                },
            );
        }
        g
    };
    let _g1 = make_grid(&mut tree);
    let _g2 = make_grid(&mut tree);

    let mut job = LayoutReleases::default().into_job(1, 1, tree, registry());
    let root_id = solve_unlimited(&mut job, root, 400);
    let root_f = job.arena().get(root_id);
    assert_eq!(root_f.children.len(), 2);
    let g1_id = root_f.children.get(0).unwrap().fragment;
    let g2_id = root_f.children.get(1).unwrap().fragment;
    let g1_size = job.arena().get(g1_id).size;
    let g2_size = job.arena().get(g2_id).size;
    assert_eq!(
        g1_size, g2_size,
        "second auto-fill grid reusing pooled GridFrame must match first grid"
    );
    assert_eq!(g1_size.height, px(20));
}

#[test]
fn grid_patcher_rejects_container_gap_and_justify_items_edits_with_last_child_edit() {
    use core::pin::pin;

    let build = |row_gap: f32, justify: GridAlignment, last_pad: f32| {
        let mut gs = source(vec![length(100.), length(100.)], vec![]);
        gs.gap = [LengthValue::Px(0.), LengthValue::Px(row_gap)];
        gs.grid_container.justify_items = justify;
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, gs);
        let mut kids = Vec::new();
        for i in 0..6 {
            let mut cs = BoxStyle {
                display: Display::Block,
                size: [LengthValue::Px(40.), LengthValue::Px(30.)],
                ..Default::default()
            };
            if i == 5 {
                cs.padding = [LengthValue::Px(last_pad); 4];
            }
            let c = tree.insert(Some(root), cs);
            kids.push(c);
        }
        (tree, root, kids)
    };

    let sp = ConstraintSpace {
        available: [Available::Definite(px(200)), Available::MaxContent],
        percent_basis: [Some(px(200)), None],
        ..Default::default()
    };
    let (tree, root, kids) = build(10., GridAlignment::Standard(AlignSelf::Start), 0.);
    let mut job = LayoutReleases::default().into_job(1, 1, tree, registry());
    let slices = LayoutCheckpoints::default();
    let roots = [(root, sp, Solver::Grid)];

    job.begin_txn();
    {
        let mut task = pin!(job.txn_revalidate_roots(&roots, &slices));
        slices.run_to_completion(task.as_mut(), &mut Budget::new(u32::MAX))
    }
    .unwrap();
    while !job.commit_txn(&mut Budget::new(u32::MAX)) {}

    let mut new_container = job.tree().style(root).clone();
    new_container.gap[1] = LengthValue::Px(30.);
    new_container.grid_container.justify_items = GridAlignment::Standard(AlignSelf::End);
    let mut new_last = job.tree().style(kids[5]).clone();
    new_last.padding = [LengthValue::Px(4.); 4];

    job.begin_txn();
    job.txn_set_style(root, new_container);
    job.txn_set_style(kids[5], new_last);
    {
        let mut task = pin!(job.txn_revalidate_roots(&roots, &slices));
        slices.run_to_completion(task.as_mut(), &mut Budget::new(u32::MAX))
    }
    .unwrap();
    while !job.commit_txn(&mut Budget::new(u32::MAX)) {}
    let patched_snap = layout_snapshot(&job, job.accepted_fragment(root).unwrap());

    let (fresh_tree, fresh_root, _) = build(30., GridAlignment::Standard(AlignSelf::End), 4.);
    let mut fresh_job = LayoutReleases::default().into_job(1, 1, fresh_tree, registry());
    let fresh_id = solve_unlimited(&mut fresh_job, fresh_root, 200);
    let fresh_snap = layout_snapshot(&fresh_job, fresh_id);

    assert_eq!(
        patched_snap, fresh_snap,
        "grid container gap + justify-items edit paired with last child edit must match fresh"
    );
}

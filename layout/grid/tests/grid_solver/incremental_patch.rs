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
    (f.size, f.baselines, f.overflow, geometry(job, id))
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
    let base_id = solve_unlimited(&mut job, root, 900);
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
    let grown_id = solve_unlimited(&mut job, root, 900);
    let grown_snap = layout_snapshot(&job, grown_id);
    assert_eq!(
        grown_snap, fresh_grown,
        "sparse grid margin growth patch must match fresh layout bit-for-bit"
    );
    assert!(grown_snap.0.height > base_snap.0.height);

    // Rollback restores exact base snapshot.
    while job.rollback_txn(&mut Budget::new(64)).is_none() {}
    let restored_id = solve_unlimited(&mut job, root, 900);
    assert_eq!(layout_snapshot(&job, restored_id), base_snap);

    // Commit growth, then shrink row height back (`dy < 0`).
    job.begin_txn();
    job.txn_set_style(target, grown_style);
    let _ = solve_unlimited(&mut job, root, 900);
    while !job.commit_txn(&mut Budget::new(64)) {}

    let mut shrunk_style = job.tree().style(target).clone();
    shrunk_style.margin[2] = LengthValue::Px(0.);
    job.begin_txn();
    job.txn_set_style(target, shrunk_style);
    let shrunk_id = solve_unlimited(&mut job, root, 900);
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
    let base_id = solve_unlimited(&mut job, root, 960);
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
    let patched_id = solve_unlimited(&mut job, root, 960);
    assert_eq!(
        layout_snapshot(&job, patched_id),
        fresh_edited,
        "dense grid in-place card patch must match fresh layout bit-for-bit"
    );

    while job.rollback_txn(&mut Budget::new(64)).is_none() {}
    let restored_id = solve_unlimited(&mut job, root, 960);
    assert_eq!(layout_snapshot(&job, restored_id), base_snap);
}

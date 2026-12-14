//! Subtree relayout boundaries, O(1) selective work at 10,000 rows,
//! resize-out-and-back soundness, and O(touched) transactional rollback.
#![forbid(unsafe_code)]
#[path = "generated/revalidate.rs"]
mod validation;
use exact_layout::*;
use exact_layout_block::{
    block_factory_without_inline, button_fits, configure_button_content, ButtonFrame,
};
use exact_layout_flex::register_flex;
use std::rc::Rc;
use validation::revalidate;

struct MonospaceLeaf(String);

impl MeasureLeaf for MonospaceLeaf {
    fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
        let font = LayoutUnit::from_raw(16 * 64);
        let adv = LayoutUnit::from_raw(8 * 64);
        let chars = self.0.chars().count() as i32;
        let max_w = LayoutUnit::from_raw(chars * adv.raw());
        let min_w = LayoutUnit::from_raw(
            self.0
                .split_whitespace()
                .map(|w| w.chars().count() as i32)
                .max()
                .unwrap_or(0)
                * adv.raw(),
        );
        let offered = known[0].unwrap_or(max_w);
        let per_line = (offered.raw() / adv.raw()).max(1);
        let lines = (chars.max(1) + per_line - 1) / per_line;
        let width = known[0].unwrap_or(max_w.min(offered));
        let height = known[1].unwrap_or(LayoutUnit::from_raw(lines * font.raw()));
        let mut m = LeafMetrics::fixed([width, height]);
        m.baseline = Some(LayoutUnit::from_raw(12 * 64).min(height));
        m.contributions[0] = MinMaxSizes {
            min_content: min_w,
            max_content: max_w,
        };
        Ok(m)
    }
}

fn registry() -> SolverRegistry {
    let mut reg = SolverRegistry::new(block_factory_without_inline);
    register_flex(&mut reg);
    reg.register_measured_leaves();
    reg
}

fn root_space(w: i32, h: i32) -> ConstraintSpace {
    ConstraintSpace {
        available: [
            Available::Definite(LayoutUnit::from_raw(w * 64)),
            Available::Definite(LayoutUnit::from_raw(h * 64)),
        ],
        percent_basis: [
            Some(LayoutUnit::from_raw(w * 64)),
            Some(LayoutUnit::from_raw(h * 64)),
        ],
        ..Default::default()
    }
}

fn build_list(n: usize) -> (LayoutSession, NodeKey, Vec<(NodeKey, NodeKey)>) {
    let mut job = LayoutReleases::default().into_job(1, 1, SimpleTree::default(), registry());
    job.begin_txn();
    let root = job.txn_insert(
        None,
        BoxStyle {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            size: [LengthValue::Px(320.), LengthValue::Auto],
            ..Default::default()
        },
    );
    let mut rows = Vec::with_capacity(n);
    for i in 0..n {
        let row = job.txn_insert(
            Some(root),
            BoxStyle {
                display: Display::Block,
                ..Default::default()
            },
        );
        let text = job.txn_insert(
            Some(row),
            BoxStyle {
                display: Display::Block,
                leaf_sizing: LeafSizing::BlockText,
                ..Default::default()
            },
        );
        job.txn_set_leaf(text, Some(Rc::new(MonospaceLeaf(format!("Note {i}")))));
        rows.push((row, text));
    }
    let res = revalidate(
        &mut job,
        &[(root, root_space(320, 640), Solver::Flex)],
        1024,
    )
    .unwrap();
    assert_eq!(res.full_roots, 1);
    assert!(job.commit_txn(&mut Budget::new(u32::MAX)));
    (job, root, rows)
}

#[test]
fn same_height_row_edit_is_constant_work_at_10_and_10000_rows() {
    let mut counts = Vec::new();
    for n in [10usize, 10_000] {
        let (mut job, root, rows) = build_list(n);
        let target_text = rows[n / 2].1;
        job.begin_txn();
        job.txn_set_leaf(
            target_text,
            Some(Rc::new(MonospaceLeaf(format!("Note {}x", n / 2)))),
        );
        let res = revalidate(
            &mut job,
            &[(root, root_space(320, 640), Solver::Flex)],
            1024,
        )
        .unwrap();
        assert!(job.commit_txn(&mut Budget::new(u32::MAX)));
        assert_eq!(res.full_roots, 0, "n={n} must not relayout root");
        assert_eq!(
            res.short_circuits, 1,
            "n={n} must short-circuit at leaf/row"
        );
        assert!(res.spent <= 64, "n={n} spent={}", res.spent);
        counts.push((res.nodes_revalidated, res.spent, res.child_questions));
    }
    assert_eq!(
        counts[0], counts[1],
        "work at 10 and 10,000 rows must be identical"
    );
}

#[test]
fn taller_row_edit_propagates_and_matches_fresh_layout() {
    let (mut job, root, rows) = build_list(20);
    let target_text = rows[5].1;
    let long = "x".repeat(60); // 60 * 8 = 480 px > 320 px -> 2 lines (32 px)
    job.begin_txn();
    job.txn_set_leaf(target_text, Some(Rc::new(MonospaceLeaf(long.clone()))));
    let res = revalidate(
        &mut job,
        &[(root, root_space(320, 640), Solver::Flex)],
        1024,
    )
    .unwrap();
    assert!(job.commit_txn(&mut Budget::new(u32::MAX)));
    assert_eq!(res.full_roots, 1);
    let root_frag = job.arena().get(job.accepted_root().unwrap());
    assert_eq!(root_frag.size.height.raw(), (19 * 16 + 32) * 64);
    assert_eq!(
        root_frag.children.get(6).unwrap().offset.y.raw(),
        (5 * 16 + 32) * 64
    );

    // Compare against a fresh LayoutJob from scratch.
    let (mut fresh, froot, frows) = build_list(20);
    fresh.begin_txn();
    fresh.txn_set_leaf(frows[5].1, Some(Rc::new(MonospaceLeaf(long))));
    revalidate(
        &mut fresh,
        &[(froot, root_space(320, 640), Solver::Flex)],
        1024,
    )
    .unwrap();
    assert!(fresh.commit_txn(&mut Budget::new(u32::MAX)));
    assert_eq!(
        canonicalize_fragment_tree(job.arena(), job.accepted_root().unwrap()),
        canonicalize_fragment_tree(fresh.arena(), fresh.accepted_root().unwrap())
    );
}

#[test]
fn resize_out_and_back_after_boundary_patch_never_reuses_stale_interior() {
    let (mut job, root, rows) = build_list(6);
    // Give row 2 a fixed height of 40 so an internal height change stays inside row 2!
    job.begin_txn();
    job.txn_set_style(
        rows[2].0,
        BoxStyle {
            display: Display::Block,
            size: [LengthValue::Auto, LengthValue::Px(40.)],
            ..Default::default()
        },
    );
    revalidate(
        &mut job,
        &[(root, root_space(320, 640), Solver::Flex)],
        1024,
    )
    .unwrap();
    assert!(job.commit_txn(&mut Budget::new(u32::MAX)));

    // Edit text inside fixed-height row 2 so text wraps to 2 lines (height 32 <= 40).
    let long = "a".repeat(60);
    job.begin_txn();
    job.txn_set_leaf(rows[2].1, Some(Rc::new(MonospaceLeaf(long))));
    let r = revalidate(
        &mut job,
        &[(root, root_space(320, 640), Solver::Flex)],
        1024,
    )
    .unwrap();
    assert!(job.commit_txn(&mut Budget::new(u32::MAX)));
    assert_eq!(r.full_roots, 0);
    assert_eq!(r.short_circuits, 1);
    let text_frag = job.arena().get(job.accepted_fragment(rows[2].1).unwrap());
    assert_eq!(text_frag.size.height.raw(), 32 * 64);

    // Resize root from 320 -> 200, then BACK to 320.
    let mut last_receipts = Vec::new();
    for w in [200, 320] {
        job.begin_txn();
        job.txn_set_style(
            root,
            BoxStyle {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                size: [LengthValue::Px(w as f32), LengthValue::Auto],
                ..Default::default()
            },
        );
        let res = revalidate(&mut job, &[(root, root_space(w, 640), Solver::Flex)], 1024).unwrap();
        last_receipts = res.receipts;
        assert!(job.commit_txn(&mut Budget::new(u32::MAX)));
    }
    // Verify the actual accepted root fragment tree has 2-line (32px) height for rows[2].1!
    let root_frag = job.arena().get(job.accepted_root().unwrap());
    let row2_frag = job.arena().get(root_frag.children.get(2).unwrap().fragment);
    let text_in_tree = job.arena().get(row2_frag.children.get(0).unwrap().fragment);
    assert_eq!(
        text_in_tree.size.height.raw(),
        32 * 64,
        "resize back to 320 must keep patched 2-line text height in fragment tree"
    );
    // And verify the receipt on resize-back updated rows[2].1 to 32px!
    let text_updated = last_receipts.iter().any(|(_, _, r)| {
        r.ops.iter().any(|op| match op {
            ReceiptOp::Update { key, geometry } => {
                key.0 == rows[2].1 && geometry.size.height.raw() == 32 * 64
            }
            ReceiptOp::Insert { key, record } => {
                key.0 == rows[2].1 && record.geometry.size.height.raw() == 32 * 64
            }
            _ => false,
        })
    });
    assert!(
        text_updated,
        "resize-back receipt must update rows[2].1 to 32px"
    );

    // Now edit rows[2].1 again at 320px: it must NOT revalidate against stale 200px constraints!
    job.begin_txn();
    job.txn_set_leaf(rows[2].1, Some(Rc::new(MonospaceLeaf("b".repeat(50)))));
    let res5 = revalidate(
        &mut job,
        &[(root, root_space(320, 640), Solver::Flex)],
        1024,
    )
    .unwrap();
    assert!(job.commit_txn(&mut Budget::new(u32::MAX)));
    // 50 chars * 8px = 400px -> 2 lines (32px) at 320px width; stays inside fixed-height row 2!
    assert_eq!(
        res5.full_roots, 0,
        "edit inside fixed-height row must not relayout root"
    );
    assert_eq!(res5.short_circuits, 1);
    let text5 = job.arena().get(job.accepted_fragment(rows[2].1).unwrap());
    assert_eq!(text5.size.height.raw(), 32 * 64);
    assert_eq!(text5.size.width.raw(), 320 * 64);
}

#[test]
fn rollback_restores_tree_and_avoids_stale_speculative_cache() {
    let (mut job, root, rows) = build_list(10);
    let before = canonicalize_fragment_tree(job.arena(), job.accepted_root().unwrap());

    // Speculative turn that grows row 3, lays out, then rolls back.
    job.begin_txn();
    job.txn_set_leaf(rows[3].1, Some(Rc::new(MonospaceLeaf("z".repeat(80)))));
    let spec = revalidate(
        &mut job,
        &[(root, root_space(320, 640), Solver::Flex)],
        1024,
    )
    .unwrap();
    assert_eq!(spec.full_roots, 1);
    job.rollback_txn(&mut Budget::new(u32::MAX)).unwrap();

    assert_eq!(
        canonicalize_fragment_tree(job.arena(), job.accepted_root().unwrap()),
        before
    );
    // Next empty turn does zero work.
    job.begin_txn();
    let idle = revalidate(
        &mut job,
        &[(root, root_space(320, 640), Solver::Flex)],
        1024,
    )
    .unwrap();
    assert!(job.commit_txn(&mut Budget::new(u32::MAX)));
    assert_eq!(idle.spent, 0);
    assert_eq!(idle.full_roots, 0);

    // Next real edit computes cleanly with a fresh monotonic epoch.
    job.begin_txn();
    job.txn_set_leaf(rows[3].1, Some(Rc::new(MonospaceLeaf("z".repeat(60)))));
    let next = revalidate(
        &mut job,
        &[(root, root_space(320, 640), Solver::Flex)],
        1024,
    )
    .unwrap();
    assert!(job.commit_txn(&mut Budget::new(u32::MAX)));
    assert_eq!(next.full_roots, 1);
    let root_frag = job.arena().get(job.accepted_root().unwrap());
    assert_eq!(root_frag.size.height.raw(), (9 * 16 + 32) * 64);
}

#[test]
fn block_text_fills_root_and_fits_inside_button_frame() {
    let mut reg = SolverRegistry::new(block_factory_without_inline);
    reg.register_measured_leaves();
    // Root text (hello shape): fills 320px width, 16px tall.
    let releases = LayoutReleases::default();
    let mut job = releases.job(1, 1, SimpleTree::default(), reg);
    job.begin_txn();
    let root = job.txn_insert(
        None,
        BoxStyle {
            display: Display::Block,
            leaf_sizing: LeafSizing::BlockText,
            ..Default::default()
        },
    );
    job.txn_set_leaf(root, Some(Rc::new(MonospaceLeaf("Hello world".into()))));
    revalidate(
        &mut job,
        &[(root, root_space(320, 640), Solver::Block)],
        1024,
    )
    .unwrap();
    assert!(job.commit_txn(&mut Budget::new(u32::MAX)));
    let f = job.arena().get(job.accepted_root().unwrap());
    assert_eq!(
        (f.size.width.raw(), f.size.height.raw()),
        (320 * 64, 16 * 64)
    );

    // Button box with BlockText child: shrinks to fit "Save" (32px)!
    let btn_node = std::rc::Rc::new(std::cell::Cell::new(None));
    let btn_capture = btn_node.clone();
    let mut reg2 =
        SolverRegistry::new(block_factory_without_inline).with_configured_factory(move |q| {
            let node = q.node;
            if btn_capture.get() == Some(node) {
                return Some(Ok(Box::new(ButtonFrame::new(&q.kind, true, move |k| {
                    block_factory_without_inline(node, k)
                }))));
            }
            None
        });
    reg2.register_measured_leaves();
    let releases = LayoutReleases::default();
    let mut job2 = releases.job(1, 1, SimpleTree::default(), reg2);
    job2.begin_txn();
    let outer = job2.txn_insert(
        None,
        BoxStyle {
            display: Display::Block,
            ..Default::default()
        },
    );
    let mut btn_style = BoxStyle {
        display: Display::Block,
        ..Default::default()
    };
    configure_button_content(&mut btn_style).unwrap();
    assert!(button_fits(&btn_style, Some(Display::Block)));
    let btn = job2.txn_insert(Some(outer), btn_style);
    btn_node.set(Some(btn));
    let label = job2.txn_insert(
        Some(btn),
        BoxStyle {
            display: Display::Block,
            leaf_sizing: LeafSizing::BlockText,
            ..Default::default()
        },
    );
    job2.txn_set_leaf(label, Some(Rc::new(MonospaceLeaf("Save".into()))));
    revalidate(
        &mut job2,
        &[(outer, root_space(320, 640), Solver::Block)],
        1024,
    )
    .unwrap();
    assert!(job2.commit_txn(&mut Budget::new(u32::MAX)));
    let btn_frag = job2.arena().get(job2.accepted_fragment(btn).unwrap());
    assert_eq!(
        (btn_frag.size.width.raw(), btn_frag.size.height.raw()),
        (32 * 64, 16 * 64)
    );
}

#[test]
fn short_circuit_reorder_then_root_relayout_emits_exact_delta() {
    let releases = LayoutReleases::default();
    let mut job = releases.job(1, 1, SimpleTree::default(), registry());
    let fixed_box = |h: f32| BoxStyle {
        display: Display::Block,
        size: [LengthValue::Px(64.), LengthValue::Px(h)],
        ..Default::default()
    };
    job.begin_txn();
    let root = job.txn_insert(
        None,
        BoxStyle {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            size: [LengthValue::Px(320.), LengthValue::Auto],
            ..Default::default()
        },
    );
    let list = job.txn_insert(
        Some(root),
        BoxStyle {
            display: Display::Block,
            ..Default::default()
        },
    );
    let a = job.txn_insert(Some(list), fixed_box(34.));
    let b = job.txn_insert(Some(list), fixed_box(34.));
    let c = job.txn_insert(Some(list), fixed_box(34.));
    let res0 = revalidate(
        &mut job,
        &[(root, root_space(320, 640), Solver::Flex)],
        1024,
    )
    .unwrap();
    assert!(job.commit_txn(&mut Budget::new(u32::MAX)));

    let mut positions: std::collections::HashMap<NodeKey, i32> = std::collections::HashMap::new();
    let apply = |positions: &mut std::collections::HashMap<NodeKey, i32>,
                 res: &RevalidationResult| {
        for (_, is_root, receipt) in &res.receipts {
            for op in &receipt.ops {
                match op {
                    ReceiptOp::Insert { key, record } if key.1 == 0 => {
                        if *is_root || key.0 != list {
                            positions.insert(key.0, record.placement.offset.y.raw());
                        }
                    }
                    ReceiptOp::Replace { key, offset, .. } if key.1 == 0 => {
                        positions.insert(key.0, offset.y.raw());
                    }
                    ReceiptOp::Remove { key } if key.1 == 0 => {
                        positions.remove(&key.0);
                    }
                    _ => {}
                }
            }
        }
    };
    apply(&mut positions, &res0);
    assert_eq!(positions[&b], 34 * 64);

    // Turn 1: reorder [a, b, c] -> [c, a, b]. Same total height -> list short-circuits!
    // b moves from y=34 -> y=68.
    job.begin_txn();
    job.txn_reparent(c, list, 0);
    let res1 = revalidate(
        &mut job,
        &[(root, root_space(320, 640), Solver::Flex)],
        1024,
    )
    .unwrap();
    assert!(job.commit_txn(&mut Budget::new(u32::MAX)));
    assert_eq!(res1.full_roots, 0);
    assert_eq!(res1.short_circuits, 1);
    apply(&mut positions, &res1);
    assert_eq!(positions[&b], 68 * 64);

    // Turn 2: move `a` to end AND append `d` -> [c, b, a, d]. Height grows -> root re-lays out!
    // `b` returns to y=34 (same as Turn 0, different from Turn 1's y=68!).
    job.begin_txn();
    job.txn_reparent(a, list, 2);
    let d = job.txn_insert(Some(list), fixed_box(34.));
    let res2 = revalidate(
        &mut job,
        &[(root, root_space(320, 640), Solver::Flex)],
        1024,
    )
    .unwrap();
    assert!(job.commit_txn(&mut Budget::new(u32::MAX)));
    assert_eq!(res2.full_roots, 1);
    apply(&mut positions, &res2);
    assert_eq!(positions[&c], 0);
    assert_eq!(
        positions[&b],
        34 * 64,
        "b must receive Replace from 68 back to 34"
    );
    assert_eq!(positions[&a], 68 * 64);
    assert_eq!(positions[&d], 102 * 64);
}

/// A text of `characters` characters.
fn text_of(characters: usize) -> Rc<dyn MeasureLeaf> {
    Rc::new(MonospaceLeaf("a".repeat(characters)))
}

/// A chain of `levels` blocks under a root, over a row of a fixed size that holds a
/// text: the row is a boundary that holds `levels` boxes down. The first layout is
/// committed.
fn build_chain(levels: usize, first: &Rc<dyn MeasureLeaf>) -> (LayoutSession, NodeKey, NodeKey) {
    let mut job = LayoutReleases::default().into_job(1, 1, SimpleTree::default(), registry());
    let block = || BoxStyle {
        display: Display::Block,
        ..Default::default()
    };
    job.begin_txn();
    let root = job.txn_insert(None, block());
    let mut bottom = root;
    for _ in 0..levels {
        bottom = job.txn_insert(Some(bottom), block());
    }
    let row = BoxStyle {
        display: Display::Flex,
        size: [LengthValue::Px(100.), LengthValue::Px(20.)],
        ..Default::default()
    };
    let row = job.txn_insert(Some(bottom), row);
    let text = BoxStyle {
        leaf_sizing: LeafSizing::BlockText,
        ..block()
    };
    let text = job.txn_insert(Some(row), text);
    job.txn_set_leaf(text, Some(first.clone()));
    revalidate(
        &mut job,
        &[(root, root_space(320, 640), Solver::Block)],
        1024,
    )
    .unwrap();
    assert!(job.commit_txn(&mut Budget::new(u32::MAX)));
    (job, root, text)
}

/// The turns of the chain's law, each the characters of the text and the root's width:
/// the text made longer twice, so that the row holds first with no fragment of its own
/// recorded and then with one; the root given another width, which lays it out whole
/// and takes the row's recorded fragment back; and the text made shorter.
const CHAIN_TURNS: [(usize, i32); 4] = [(4, 320), (6, 320), (6, 300), (2, 300)];

/// One turn's edit and its revalidation, polled `units` a poll for `polls` polls at
/// most: the polls taken and the answer, or none where the polls were spent and the
/// revalidation dropped.
fn chain_turn(
    job: &mut LayoutJob,
    (root, text): (NodeKey, NodeKey),
    (leaf, width): (&Rc<dyn MeasureLeaf>, i32),
    (units, polls): (u32, usize),
) -> Option<(usize, RevalidationResult)> {
    job.begin_txn();
    job.txn_set_leaf(text, Some(leaf.clone()));
    let roots = [(root, root_space(width, 640), Solver::Block)];
    let slices = LayoutCheckpoints::default();
    let mut task = job.txn_revalidate_roots(&roots, &slices);
    (1..=polls).find_map(
        |taken| match slices.poll(task.as_mut(), &mut Budget::new(units)) {
            std::task::Poll::Ready(result) => Some((taken, result.unwrap())),
            std::task::Poll::Pending => None,
        },
    )
}

/// A revalidation's walks above a boundary keep their place across a checkpoint each
/// 64 levels (LLP 1186 §3.3). Under a chain of 200 levels a turn polled a unit a poll
/// leaves the job, written out whole, and gives the receipts that the same turn
/// offered every unit at each poll does, in as many polls: a poll takes one charge
/// whatever it is offered (§3.1). A revalidation dropped after its polls and rolled
/// back a unit a call leaves the job it began from, whichever poll was its last: each
/// one where the turn takes under 128, and otherwise the first 16, the last 112 and
/// every thirteenth between. The jobs hold one leaf between them, since a job written
/// out names its leaves by their place in memory.
#[test]
fn a_revalidation_under_a_deep_chain_is_the_same_polled_a_unit_and_whole_and_rolls_back() {
    let first = text_of(1);
    let (mut unit, root, text) = build_chain(200, &first);
    let (mut whole, ..) = build_chain(200, &first);
    let (mut job, ..) = build_chain(200, &first);
    let at = (root, text);
    assert_eq!(unit.state_text(), whole.state_text());
    let (mut held, mut laid_out, mut dropped) = (0, 0, 0);
    for (characters, width) in CHAIN_TURNS {
        let turn = (&text_of(characters), width);
        let (polls, stepped) = chain_turn(&mut unit, at, turn, (1, usize::MAX)).unwrap();
        let (offered, once) = chain_turn(&mut whole, at, turn, (u32::MAX, usize::MAX)).unwrap();
        assert_eq!(
            offered, polls,
            "a poll takes one charge whatever its budget"
        );
        assert_eq!(
            format!("{:?}", stepped.receipts),
            format!("{:?}", once.receipts)
        );
        let counts = |r: &RevalidationResult| (r.short_circuits, r.full_roots);
        assert_eq!(counts(&stepped), counts(&once));
        assert_eq!(unit.state_text(), whole.state_text(), "laid out");
        assert!(unit.commit_txn(&mut Budget::new(u32::MAX)));
        assert!(whole.commit_txn(&mut Budget::new(u32::MAX)));
        assert_eq!(unit.state_text(), whole.state_text(), "kept");
        held += stepped.short_circuits;
        laid_out += stepped.full_roots;

        let before = job.state_text();
        let sampled =
            |last: &usize| polls < 128 || *last < 16 || last % 13 == 0 || last + 112 > polls;
        for last in (0..polls).filter(sampled) {
            assert!(chain_turn(&mut job, at, turn, (1, last)).is_none());
            while job.rollback_txn(&mut Budget::new(1)).is_none() {}
            assert_eq!(job.state_text(), before, "dropped after {last} polls");
            dropped += 1;
        }
        let (taken, _) = chain_turn(&mut job, at, turn, (1, usize::MAX)).unwrap();
        assert_eq!(taken, polls);
        assert!(job.commit_txn(&mut Budget::new(u32::MAX)));
    }
    // The row held in every turn, the root was laid out whole in the third, and the
    // revalidations were dropped at every checkpoint of the walks.
    assert_eq!((held, laid_out), (4, 1));
    assert!(dropped > 300, "{dropped} revalidations dropped");
}

/// `rows` rows of a fixed size, each over a text, under a column that keeps its
/// finished layout; then every text given `second` in one turn, so that every row is a
/// boundary that held and an overlay on the column's bookmark. Both turns are
/// committed.
fn build_rows(rows: usize, leaves: [&Rc<dyn MeasureLeaf>; 2]) -> (LayoutSession, NodeKey) {
    let mut job = LayoutReleases::default().into_job(1, 1, SimpleTree::default(), registry());
    job.begin_txn();
    let root = job.txn_insert(
        None,
        BoxStyle {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            ..Default::default()
        },
    );
    let texts: Vec<NodeKey> = (0..rows).map(|_| insert_row(&mut job, root)).collect();
    for (turn, leaf) in leaves.into_iter().enumerate() {
        if turn == 1 {
            job.begin_txn();
        }
        for &text in &texts {
            job.txn_set_leaf(text, Some(leaf.clone()));
        }
        let roots = [(root, root_space(320, 640), Solver::Flex)];
        let held = revalidate(&mut job, &roots, 1024).unwrap().short_circuits;
        assert_eq!(held as usize, turn * rows);
        assert!(job.commit_txn(&mut Budget::new(u32::MAX)));
    }
    (job, root)
}

/// A row of a fixed size under `root`, over a box for a text: the text's box.
fn insert_row(job: &mut LayoutJob, root: NodeKey) -> NodeKey {
    let row = BoxStyle {
        display: Display::Flex,
        size: [LengthValue::Px(100.), LengthValue::Px(20.)],
        ..Default::default()
    };
    let row = job.txn_insert(Some(root), row);
    let text = BoxStyle {
        display: Display::Block,
        leaf_sizing: LeafSizing::BlockText,
        ..Default::default()
    };
    job.txn_insert(Some(row), text)
}

/// One turn that puts a row at the end of the column and revalidates, polled `units`
/// a poll for `polls` polls at most: the polls taken and the answer, or none where the
/// polls were spent and the revalidation dropped.
fn row_turn(
    job: &mut LayoutJob,
    root: NodeKey,
    (units, polls): (u32, usize),
) -> Option<(usize, RevalidationResult)> {
    job.begin_txn();
    insert_row(job, root);
    let roots = [(root, root_space(320, 640), Solver::Flex)];
    let slices = LayoutCheckpoints::default();
    let mut task = job.txn_revalidate_roots(&roots, &slices);
    (1..=polls).find_map(
        |taken| match slices.poll(task.as_mut(), &mut Budget::new(units)) {
            std::task::Poll::Ready(result) => Some((taken, result.unwrap())),
            std::task::Poll::Pending => None,
        },
    )
}

/// A column laid out again from the layout it kept reads the rows that held since, its
/// bookmark's overlays, a part a charge, and its frame waits meanwhile (LLP 1186 §3.3).
/// Over 600 such rows a turn that adds a row, polled a unit a poll, leaves the job,
/// written out whole, and gives the receipts that the same turn offered every unit a poll
/// does, and the layout a job that never held a bookmark gives the same tree; and a
/// revalidation dropped after any of its polls, those its frame waits in among them,
/// and rolled back leaves the job it began from, with the column's bookmark standing
/// until its frame is asked and consumed from then on.
#[test]
fn a_column_resumed_over_600_held_rows_is_the_same_polled_a_unit_and_whole_and_rolls_back() {
    let leaves = [text_of(1), text_of(3)];
    let leaves = [&leaves[0], &leaves[1]];
    let (mut unit, root) = build_rows(600, leaves);
    let (mut whole, _) = build_rows(600, leaves);
    let (mut job, _) = build_rows(600, leaves);
    // The same tree in a job whose column is laid out whole: its rows hold the second
    // text from their first layout, and the row the turn adds holds none.
    let (mut fresh, fresh_root) = build_rows(0, leaves);
    fresh.begin_txn();
    for _ in 0..600 {
        let text = insert_row(&mut fresh, fresh_root);
        fresh.txn_set_leaf(text, Some(leaves[1].clone()));
    }
    insert_row(&mut fresh, fresh_root);
    let roots = [(fresh_root, root_space(320, 640), Solver::Flex)];
    revalidate(&mut fresh, &roots, 1024).unwrap();
    assert!(fresh.commit_txn(&mut Budget::new(u32::MAX)));

    assert_eq!(unit.state_text(), whole.state_text());
    let (polls, stepped) = row_turn(&mut unit, root, (1, usize::MAX)).unwrap();
    let (same, once) = row_turn(&mut whole, root, (u32::MAX, usize::MAX)).unwrap();
    assert_eq!(
        polls, same,
        "a poll takes one charge whatever it is offered"
    );
    assert_eq!(
        format!("{:?}", stepped.receipts),
        format!("{:?}", once.receipts)
    );
    assert_eq!((stepped.full_roots, once.full_roots), (1, 1));
    assert_eq!(unit.state_text(), whole.state_text(), "laid out");
    // The column was laid out from its bookmark and kept the layout it finished.
    let (resumed, _, kept) = unit.accepted_child_layout(root).unwrap();
    assert!(kept && stepped.child_questions < 8, "{stepped:?}");
    assert!(unit.commit_txn(&mut Budget::new(u32::MAX)));
    assert!(whole.commit_txn(&mut Budget::new(u32::MAX)));
    assert_eq!(unit.state_text(), whole.state_text(), "kept");
    // Every box's size and place, whatever turn its fragment was made in.
    let boxes = |job: &LayoutJob, root: FragmentId| {
        let (mut boxes, mut next) = (vec![], vec![(root, LayoutPoint::default())]);
        while let Some((id, offset)) = next.pop() {
            let fragment = job.arena().get(id);
            boxes.push((fragment.node, offset, fragment.size, fragment.overflow));
            next.extend(fragment.children.iter().map(|c| (c.fragment, c.offset)));
        }
        boxes
    };
    assert!(
        boxes(&unit, resumed) == boxes(&fresh, fresh.accepted_root().unwrap()),
        "the resumed layout is not the fresh one"
    );

    let before = job.state_text();
    // Until the poll its frame is asked in, the third, a turn given up leaves the column its
    // bookmark, and from then on none: what the column saved is used once.
    const ASKED: usize = 3;
    let sampled = |last: &usize| *last < 8 || last % 13 == 0;
    for last in (0..polls).filter(sampled) {
        assert!(row_turn(&mut job, root, (1, last)).is_none());
        job.rollback_txn(&mut Budget::new(u32::MAX)).unwrap();
        assert_eq!(job.state_text(), before, "dropped after {last} polls");
        let saved = job.accepted_child_layout(root).unwrap().2;
        assert_eq!(saved, last < ASKED, "dropped after {last} polls");
        if saved {
            continue;
        }
        // The turn made again lays the column out whole: to the same layout.
        let (_, again) = row_turn(&mut job, root, (1, usize::MAX)).unwrap();
        assert!(again.child_questions > 600, "dropped after {last} polls");
        let whole = job.accepted_child_layout(root).unwrap().0;
        assert!(boxes(&job, whole) == boxes(&unit, resumed));
        job = build_rows(600, leaves).0;
        assert_eq!(job.state_text(), before);
    }
}

#[test]
fn equal_geometry_replaces_the_held_answer_in_the_measurement_poll() {
    let (mut job, root, rows) = build_list(10);
    let label = rows[3].1;
    let at = |w| [(root, root_space(w, 640), Solver::Flex)];
    let roots = at(320);
    let old = job.accepted_fragment(label).unwrap();
    for commit in [false, true] {
        job.begin_txn();
        job.txn_set_leaf(label, Some(text_of(30)));
        let slices = LayoutCheckpoints::default();
        let (polls, result) = {
            let mut task = job.txn_revalidate_roots(&roots, &slices);
            (1..=50)
                .find_map(|n| match slices.poll(task.as_mut(), &mut Budget::new(1)) {
                    std::task::Poll::Ready(result) => Some((n, result.unwrap())),
                    std::task::Poll::Pending => None,
                })
                .unwrap()
        };
        assert_eq!(result.short_circuits, 1, "{result:?}");
        assert!(result.receipts.is_empty());
        let now = job.accepted_fragment(label).unwrap();
        assert_ne!(now, old);
        assert_eq!(job.arena().get(now).key.1, job.tree().epoch(label));
        // The root, dirty list and node each take one poll before the solver runs.
        assert_eq!(polls, 3 + result.spent as usize, "{result:?}");
        #[cfg(debug_assertions)]
        {
            assert_eq!(result.peak_question_slots, 2, "{result:?}");
            assert_eq!(result.box_cursors, 0, "{result:?}");
        }
        if commit {
            assert!(job.commit_txn(&mut Budget::new(u32::MAX)));
        } else {
            job.rollback_txn(&mut Budget::new(u32::MAX)).unwrap();
            assert_eq!(job.accepted_fragment(label), Some(old));
        }
    }
    job.begin_txn();
    let mut style = job.tree().style(root).clone();
    style.size[0] = LengthValue::Px(160.);
    job.txn_set_style(root, style);
    let narrow = at(160);
    let resized = revalidate(&mut job, &narrow, 1).unwrap();
    assert_eq!(resized.full_roots, 1);
    let wrapped = job.arena().get(job.accepted_fragment(label).unwrap());
    assert_eq!(wrapped.size.height.raw(), 32 * 64);
}

#[test]
fn dropping_a_partly_answered_boundary_releases_only_the_solved_fragments() {
    let (mut job, root, rows) = build_list(10);
    let roots = [(root, root_space(320, 640), Solver::Flex)];
    let before = job.state_text();
    let arena = job.arena().clone();

    // Stop between a measurement and a layout, between leaves and after both.
    for limit in 0..32 {
        job.begin_txn();
        for &(_, label) in &rows[2..4] {
            job.txn_set_leaf(label, Some(text_of(30)));
        }
        let complete = {
            let slices = LayoutCheckpoints::default();
            let mut task = job.txn_revalidate_roots(&roots, &slices);
            (0..limit).any(|_| {
                if let std::task::Poll::Ready(result) =
                    slices.poll(task.as_mut(), &mut Budget::new(1))
                {
                    assert_eq!(result.unwrap().short_circuits, 2);
                    return true;
                }
                false
            })
        };
        while job.rollback_txn(&mut Budget::new(1)).is_none() {}
        // Cached fragments for a retired epoch can still have legitimate owners.
        // The job snapshot checks each reference against those owners.
        assert_eq!(job.state_text(), before, "after {limit} polls");
        if complete {
            let owner = job.retire();
            while !owner.step(&mut Budget::new(1)) {}
            assert_eq!(arena.fragment_count(), 0);
            return;
        }
    }
    panic!("two isolated leaves did not finish");
}

#[test]
fn a_refused_leaf_restores_the_previous_answers_on_rollback() {
    struct BadSize;
    impl MeasureLeaf for BadSize {
        fn measure(&self, _: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
            Ok(LeafMetrics::fixed([LayoutUnit::from_raw(-1); 2]))
        }
    }

    let (mut job, root, rows) = build_list(10);
    let roots = [(root, root_space(320, 640), Solver::Flex)];
    let before = job.state_text();
    let arena = job.arena().clone();
    job.begin_txn();
    // At equal depth the larger key runs first. Replace both its answers
    // before the second label returns an invalid size.
    job.txn_set_leaf(rows[3].1, Some(text_of(30)));
    job.txn_set_leaf(rows[2].1, Some(Rc::new(BadSize)));
    assert_eq!(
        revalidate(&mut job, &roots, 1).unwrap_err(),
        LayoutRefusal::Leaf(LeafFailure::InvalidReply)
    );
    assert_eq!(
        arena.get(job.accepted_fragment(rows[3].1).unwrap()).key.1,
        job.tree().epoch(rows[3].1)
    );
    while job.rollback_txn(&mut Budget::new(1)).is_none() {}
    assert_eq!(job.state_text(), before);
    let owner = job.retire();
    while !owner.step(&mut Budget::new(1)) {}
    assert_eq!(arena.fragment_count(), 0);
}

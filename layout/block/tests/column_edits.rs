//! An edit to one child of a multi-column container cuts the columns from
//! that child's first piece on and takes the rest back from the record of
//! the last cut once a continuation is a recorded one; and an edited layout
//! equals a fresh layout of the same tree.
mod common;

use common::{block, px, space};
use exact_layout::*;
use std::num::NonZeroU16;

fn registry() -> SolverRegistry {
    let mut registry = common::registry();
    exact_layout_columns::register_columns(&mut registry);
    registry
}

/// `n` columns of 9 px holding one 9 px box each, which no break enters.
fn fixture(n: u16) -> (SimpleTree, NodeKey, Vec<NodeKey>) {
    let mut tree = SimpleTree::default();
    let mut style = common::sized(400., 9.);
    style.column_style_mut().count = NonZeroU16::new(n);
    style.column_style_mut().gap = LengthValue::Px(0.);
    style.column_style_mut().fill = ColumnFill::Auto;
    let root = tree.insert(None, style);
    let leaf = BoxStyle {
        size: [LengthValue::Auto, LengthValue::Px(9.)],
        overflow: [Overflow::Hidden; 2],
        ..block()
    };
    let children = (0..n)
        .map(|_| tree.insert(Some(root), leaf.clone()))
        .collect();
    (tree, root, children)
}

/// Lays out to completion: the root, and the columns cut, the pieces of
/// cut columns placed and the pieces taken back.
fn read(job: &mut LayoutJob, root: NodeKey) -> (FragmentId, [u32; 3]) {
    job.start(root, space(400), Solver::Block).unwrap();
    let mut work = [0; 3];
    loop {
        let mut budget = Budget::new(8);
        let answer = job.step(&mut budget);
        // Work is counted in development builds only.
        #[cfg(debug_assertions)]
        {
            let w = budget.layout_work;
            work[0] += w.column_answers;
            work[1] += w.column_placements;
            work[2] += w.column_retained;
        }
        match answer {
            Poll::Done(layout) => return (layout.root, work),
            Poll::Yielded => (),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let shaped = DeterministicShaper::default().shape(&input.request());
                    job.deliver_shaping(ticket, Ok(shaped)).unwrap();
                }
            }
            other => panic!("{other:?}"),
        }
    }
}

/// The canonical fragment tree with each fragment's subtree epoch left
/// out: two sessions number their turns differently.
fn canonical(job: &LayoutJob, id: FragmentId) -> CanonicalTree {
    let mut tree = canonicalize_fragment_tree(job.arena(), id);
    for fragment in &mut tree.fragments {
        fragment.key.1 = Epoch(0);
    }
    tree
}

fn fresh(tree: SimpleTree, root: NodeKey) -> CanonicalTree {
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let (id, _) = read(&mut job, root);
    canonical(&job, id)
}

type Edit = fn(&mut SimpleTree, NodeKey);

const EDITS: [(&str, Edit); 2] = [
    ("width", |tree, node| {
        let mut style = tree.style(node).clone();
        style.size[0] = LengthValue::Px(3.);
        tree.set_style(node, style);
    }),
    ("height", |tree, node| {
        let mut style = tree.style(node).clone();
        style.size[1] = LengthValue::Px(5.);
        tree.set_style(node, style);
    }),
];

/// The law: an edit to one child cuts at most the column holding that
/// child's first piece and the one after it, whatever the column count;
/// every other column is taken back. Counted at 8 and 64 columns for an
/// edit in the first, a middle and the last column, each layout equal to a
/// fresh one. Seed: the record discarded before the edit, so every column
/// is cut again; the same bound refuses it.
#[cfg(debug_assertions)]
#[test]
fn an_edit_cuts_only_the_columns_it_changes() {
    for n in [8u16, 64] {
        for at in [0, usize::from(n / 2), usize::from(n) - 1] {
            for (name, edit) in EDITS {
                for seeded in [false, true] {
                    let (tree, root, children) = fixture(n);
                    let mut job = LayoutJob::new(1, 1, tree, registry());
                    let (_, cold) = read(&mut job, root);
                    assert_eq!(cold[0], u32::from(n));
                    let node = children[at];
                    assert_eq!(
                        job.write(move |tree| edit(tree, node)),
                        WriteDisposition::Applied
                    );
                    if seeded {
                        job.arena().set_column_record(root, None);
                    }
                    let (id, work) = read(&mut job, root);
                    let (mut edited, _, _) = fixture(n);
                    edit(&mut edited, node);
                    assert_eq!(canonical(&job, id), fresh(edited, root), "{n} {at} {name}");
                    let holds = work[0] <= 3;
                    println!("{n} columns, {name} edit in column {at}, seeded {seeded}: cut, placed, taken back {work:?}");
                    assert_eq!(holds, !seeded, "{n} {at} {name} {work:?}");
                }
            }
        }
    }
}

/// A small generator of multi-column trees and edits.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

fn child_style(r: &mut Random) -> BoxStyle {
    let mut style = block();
    if r.below(3) > 0 {
        style.size[1] = LengthValue::Px(4. + r.below(60) as f32);
    }
    if r.below(4) == 0 {
        style.margin[0] = LengthValue::Px(r.below(12) as f32);
    }
    if r.below(5) == 0 {
        style.padding[0] = LengthValue::Px(3.);
        style.border.bottom = px(2);
    }
    style.column_style_mut().breaks[0] =
        [ColumnBreak::Auto, ColumnBreak::Avoid, ColumnBreak::Force]
            [r.below(3) as usize * usize::from(r.below(3) == 0)];
    style.column_style_mut().avoid_inside = r.below(6) == 0;
    style
}

fn text_style() -> TextStyle {
    TextStyle {
        white_space: WhiteSpace::PreWrap,
        line_height: Some(px(20)),
        ..Default::default()
    }
}

fn add_child(tree: &mut SimpleTree, parent: NodeKey, r: &mut Random) -> NodeKey {
    let node = tree.insert(Some(parent), child_style(r));
    match r.below(3) {
        0 => {
            tree.set_style(node, block());
            tree.set_text_style(node, text_style());
            tree.set_text(node, vec!["xx"; 1 + r.below(7) as usize].join("\n"));
        }
        1 => {
            for _ in 0..1 + r.below(3) {
                let leaf = tree.insert(Some(node), child_style(r));
                let mut style = tree.style(leaf).clone();
                style.size[1] = LengthValue::Px(5. + r.below(40) as f32);
                tree.set_style(leaf, style);
            }
        }
        _ => (),
    }
    node
}

/// One generated edit: its kind, the child it picks and a parameter.
#[derive(Clone, Copy)]
struct Op {
    kind: u64,
    pick: usize,
    extra: u64,
}

fn build(seed: u64) -> (SimpleTree, NodeKey, Vec<NodeKey>, Random) {
    let mut r = Random(seed);
    let mut tree = SimpleTree::default();
    let mut style = common::sized(300., 40. + r.below(120) as f32);
    style.column_style_mut().count = NonZeroU16::new(2 + r.below(3) as u16);
    style.column_style_mut().fill = if r.below(2) == 0 {
        ColumnFill::Auto
    } else {
        ColumnFill::Balance
    };
    let root = tree.insert(None, style);
    tree.set_text_style(root, text_style());
    let children = (0..3 + r.below(6))
        .map(|_| add_child(&mut tree, root, &mut r))
        .collect();
    (tree, root, children, r)
}

fn apply(tree: &mut SimpleTree, root: NodeKey, children: &mut Vec<NodeKey>, op: Op) {
    let pick = children[op.pick % children.len()];
    match op.kind {
        0 if tree.children(pick).is_empty() => {
            tree.set_text_style(pick, text_style());
            tree.set_text(pick, vec!["x"; 1 + op.extra as usize % 6].join("\n"));
        }
        1 => {
            let mut r = Random(op.extra);
            let child = add_child(tree, root, &mut r);
            children.push(child);
        }
        2 if children.len() > 2 => {
            tree.remove(pick);
            children.retain(|&c| c != pick);
        }
        3 => {
            let mut style = tree.style(pick).clone();
            style.column_style_mut().breaks[1] = if op.extra % 2 == 0 {
                ColumnBreak::Force
            } else {
                ColumnBreak::Auto
            };
            tree.set_style(pick, style);
        }
        _ => {
            let mut style = tree.style(root).clone();
            style.size[0] = LengthValue::Px(200. + (op.extra % 200) as f32);
            style.size[1] = LengthValue::Px(30. + (op.extra % 150) as f32);
            tree.set_style(root, style);
        }
    }
}

/// Fresh against edited: generated sequences of edits (text changed, a
/// child added and removed, a break property changed, the container
/// resized), each laid out incrementally in one session and compared with
/// a fresh session's layout of the same tree.
#[test]
fn edited_columns_equal_fresh_columns() {
    let (mut compared, mut taken_back) = (0, 0);
    for seed in 0..40u64 {
        let (tree, root, mut children, mut r) = build(seed);
        let mut job = LayoutJob::new(1, 1, tree, registry());
        read(&mut job, root);
        let mut ops = Vec::new();
        for step in 0..8 {
            let op = Op {
                kind: r.below(5),
                pick: r.below(64) as usize,
                extra: r.below(1000),
            };
            ops.push(op);
            let mut shadow = children.clone();
            assert_eq!(
                job.write(move |t| apply(t, root, &mut shadow, op)),
                WriteDisposition::Applied
            );
            let (id, work) = read(&mut job, root);
            taken_back += work[2];
            let (mut expected, _, mut fresh_children, _) = build(seed);
            for &op in &ops {
                apply(&mut expected, root, &mut fresh_children, op);
            }
            children = fresh_children;
            let (edited, fresh) = (canonical(&job, id), fresh(expected, root));
            if edited != fresh {
                let first = edited
                    .fragments
                    .iter()
                    .zip(&fresh.fragments)
                    .find(|(a, b)| a != b);
                panic!(
                    "seed {seed} step {step} edit {}: {} and {} fragments; first difference {first:#?}",
                    op.kind,
                    edited.fragments.len(),
                    fresh.fragments.len()
                );
            }
            compared += 1;
        }
    }
    assert_eq!(compared, 320);
    // The comparisons cover columns taken back, not only columns cut.
    println!("{compared} edited layouts equal fresh ones; {taken_back} pieces taken back");
    if cfg!(debug_assertions) {
        assert!(taken_back >= 100, "{taken_back}");
    }
}

/// A layout cancelled by a second edit, then finished, equals a fresh
/// layout of both edits, and so does the layout after a third edit, which
/// takes columns back from whatever record the cancelled job left.
#[cfg(debug_assertions)]
#[test]
fn a_cancelled_layout_leaves_a_record_the_next_layout_can_trust() {
    let (tree, root, children) = fixture(64);
    let mut job = LayoutJob::new(1, 1, tree, registry());
    read(&mut job, root);
    let widen = |node: NodeKey, width: f32| {
        move |tree: &mut SimpleTree| {
            let mut style = tree.style(node).clone();
            style.size[0] = LengthValue::Px(width);
            style.size[1] = LengthValue::Px(4.);
            tree.set_style(node, style);
        }
    };
    let (a, b, c) = (children[10], children[40], children[63]);
    assert_eq!(job.write(widen(a, 5.)), WriteDisposition::Applied);
    job.start(root, space(400), Solver::Block).unwrap();
    let mut slices = 0;
    while slices < 6 {
        match job.step(&mut Budget::new(8)) {
            Poll::Yielded => slices += 1,
            other => panic!("the first edit's layout finished early: {other:?}"),
        }
    }
    assert_eq!(job.write(widen(b, 7.)), WriteDisposition::Applied);
    let (id, _) = read(&mut job, root);
    let (mut expected, _, _) = fixture(64);
    widen(a, 5.)(&mut expected);
    widen(b, 7.)(&mut expected);
    assert_eq!(canonical(&job, id), fresh(expected, root));
    assert_eq!(job.write(widen(c, 9.)), WriteDisposition::Applied);
    let (id, work) = read(&mut job, root);
    let (mut expected, _, _) = fixture(64);
    widen(a, 5.)(&mut expected);
    widen(b, 7.)(&mut expected);
    widen(c, 9.)(&mut expected);
    assert_eq!(canonical(&job, id), fresh(expected, root));
    if cfg!(debug_assertions) {
        assert!(work[0] <= 3 && work[2] > 0, "{work:?}");
    }
}

/// A zero-height box after a margin, alone in balanced columns: a break
/// inside it gives it a second piece, numbered after the first.
#[test]
fn a_zero_height_box_after_a_margin_has_one_piece() {
    let mut tree = SimpleTree::default();
    let mut style = common::sized(400., 51.);
    style.column_style_mut().count = NonZeroU16::new(2);
    let root = tree.insert(None, style);
    let mut flex = block();
    flex.display = Display::Flex;
    flex.margin[0] = LengthValue::Px(10.);
    let child = tree.insert(Some(root), flex);
    tree.insert(Some(child), block());
    tree.insert(Some(child), block());
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let (id, _) = read(&mut job, root);
    let pieces: Vec<_> = job
        .arena()
        .get(id)
        .children
        .iter()
        .map(|c| {
            (
                job.arena().get(c.fragment).node,
                job.arena().get(c.fragment).index,
            )
        })
        .collect();
    let indices: Vec<u32> = pieces.iter().map(|&(_, index)| index).collect();
    assert_eq!(
        indices,
        (0..pieces.len() as u32).collect::<Vec<_>>(),
        "{pieces:?}"
    );
}

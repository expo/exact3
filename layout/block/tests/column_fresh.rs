//! Edited against fresh where it can go wrong: generated multi-column
//! documents with floats, paragraphs at depth, negative margins, overlapping
//! siblings, forced and avoided breaks, orphans and widows, sequential and
//! balanced fill and spanners, under every kind of edit. After each edit
//! the session's layout is compared byte for byte (canonical fragment tree)
//! with a fresh session's layout of the same tree, a refusal with a
//! refusal. The readers' counter-examples run by name.
mod common;

use common::{block, px, space};
use exact_layout::*;
use std::num::NonZeroU16;

fn registry() -> SolverRegistry {
    let mut registry = common::registry();
    exact_layout_columns::register_columns(&mut registry);
    registry
}

type Outcome = Result<CanonicalTree, LayoutRefusal>;

/// Lays out to completion: the canonical tree or the refusal, and the
/// columns cut and taken back (development builds only).
fn read(job: &mut LayoutJob, root: NodeKey) -> (Outcome, [u32; 2]) {
    // A write queued behind a running layout applies when that layout
    // ends: finish it, then lay the written tree out.
    while job.start(root, space(300), Solver::Block) == Err(LayoutRefusal::Busy) {
        let _ = read_current(job);
    }
    read_current(job)
}

fn read_current(job: &mut LayoutJob) -> (Outcome, [u32; 2]) {
    let mut work = [0; 2];
    loop {
        let mut budget = Budget::new(8);
        let answer = job.step(&mut budget);
        #[cfg(debug_assertions)]
        {
            work[0] += budget.layout_work.column_answers;
            work[1] += budget.layout_work.column_retained;
        }
        match answer {
            Poll::Done(layout) => {
                let mut tree = canonicalize_fragment_tree(job.arena(), layout.root);
                for fragment in &mut tree.fragments {
                    fragment.key.1 = Epoch(0);
                }
                return (Ok(tree), work);
            }
            Poll::Refused(refusal) => return (Err(refusal), work),
            Poll::Yielded => (),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let shaped = DeterministicShaper::default().shape(&input.request());
                    job.deliver_shaping(ticket, Ok(shaped)).unwrap();
                }
            }
        }
    }
}

fn fresh(tree: SimpleTree, root: NodeKey) -> (Outcome, [u32; 2]) {
    let mut job = LayoutJob::new(1, 1, tree, registry());
    read(&mut job, root)
}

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

fn set_break(style: &mut BoxStyle, side: usize, value: ColumnBreak) {
    style.column_style_mut().breaks[side] = value;
}

fn set_count(style: &mut BoxStyle, count: u16, fill: ColumnFill) {
    style.column_style_mut().count = NonZeroU16::new(count);
    style.column_style_mut().fill = fill;
}

fn set_spans(style: &mut BoxStyle) {
    style.column_style_mut().spans_all = true;
}

fn text_style(r: &mut Random) -> TextStyle {
    let lines = |r: &mut Random| LineCount(std::num::NonZeroU8::new(1 + r.below(4) as u8).unwrap());
    TextStyle {
        white_space: WhiteSpace::PreWrap,
        line_height: Some(px(20)),
        orphans: lines(r),
        widows: lines(r),
        ..Default::default()
    }
}

fn breaks(style: &mut BoxStyle, r: &mut Random) {
    for side in 0..2 {
        let value = match r.below(6) {
            0 => ColumnBreak::Force,
            1 => ColumnBreak::Avoid,
            _ => ColumnBreak::Auto,
        };
        set_break(style, side, value);
    }
}

fn paragraph(tree: &mut SimpleTree, parent: NodeKey, r: &mut Random) -> NodeKey {
    let mut style = block();
    breaks(&mut style, r);
    let node = tree.insert(Some(parent), style);
    tree.set_text_style(node, text_style(r));
    tree.set_text(node, vec!["xx"; 1 + r.below(9) as usize].join("\n"));
    node
}

fn leaf(r: &mut Random) -> BoxStyle {
    let mut style = block();
    style.size[1] = LengthValue::Px(4. + r.below(70) as f32);
    if r.below(3) == 0 {
        style.margin[0] = LengthValue::Px(r.below(20) as f32 - 10.);
    }
    if r.below(4) == 0 {
        style.padding[0] = LengthValue::Px(3.);
        style.border.bottom = px(2);
    }
    breaks(&mut style, r);
    style
}

/// One child of the column content, of one of five kinds.
fn add_child(tree: &mut SimpleTree, parent: NodeKey, r: &mut Random, depth: u32) -> NodeKey {
    match r.below(6) {
        0 | 1 => paragraph(tree, parent, r),
        2 if depth < 3 => {
            let mut style = leaf(r);
            style.size[1] = LengthValue::Auto;
            let node = tree.insert(Some(parent), style);
            for _ in 0..1 + r.below(3) {
                add_child(tree, node, r, depth + 1);
            }
            node
        }
        3 => {
            let mut style = leaf(r);
            style.float = if r.below(2) == 0 {
                FloatSide::Left
            } else {
                FloatSide::Right
            };
            style.size[0] = LengthValue::Px(30. + r.below(100) as f32);
            style.size[1] = LengthValue::Px(4. + r.below(30) as f32);
            tree.insert(Some(parent), style)
        }
        4 if depth == 0 && r.below(3) == 0 => {
            let mut style = leaf(r);
            set_spans(&mut style);
            tree.insert(Some(parent), style)
        }
        _ => tree.insert(Some(parent), leaf(r)),
    }
}

fn build(seed: u64) -> (SimpleTree, NodeKey) {
    let mut r = Random(seed);
    let mut tree = SimpleTree::default();
    let height = if r.below(3) == 0 {
        LengthValue::Auto
    } else {
        LengthValue::Px(40. + r.below(140) as f32)
    };
    let mut style = common::sized(300., 0.);
    style.size[1] = height;
    let fill = if r.below(2) == 0 {
        ColumnFill::Auto
    } else {
        ColumnFill::Balance
    };
    set_count(&mut style, 2 + r.below(3) as u16, fill);
    let root = tree.insert(None, style);
    for _ in 0..3 + r.below(7) {
        add_child(&mut tree, root, &mut r, 0);
    }
    (tree, root)
}

/// Every node below the root, in document order.
fn descendants(tree: &SimpleTree, root: NodeKey) -> Vec<NodeKey> {
    let mut out = Vec::new();
    let mut stack: Vec<NodeKey> = tree.children(root).iter().rev().copied().collect();
    while let Some(node) = stack.pop() {
        out.push(node);
        stack.extend(tree.children(node).iter().rev().copied());
    }
    out
}

pub const KINDS: [&str; 14] = [
    "text",
    "width",
    "height",
    "margin",
    "float",
    "break",
    "orphans-widows",
    "add",
    "remove",
    "move",
    "container-inline",
    "container-block",
    "cancelled",
    "two-edits",
];

#[derive(Clone, Copy, Debug)]
struct Op {
    kind: usize,
    pick: usize,
    extra: u64,
}

fn restyle(tree: &mut SimpleTree, node: NodeKey, f: impl FnOnce(&mut BoxStyle)) {
    let mut style = tree.style(node).clone();
    f(&mut style);
    tree.set_style(node, style);
}

fn apply(tree: &mut SimpleTree, root: NodeKey, op: Op) {
    let nodes = descendants(tree, root);
    let pick = nodes[op.pick % nodes.len()];
    let extra = op.extra;
    match op.kind {
        0 => {
            if tree.children(pick).is_empty() {
                let mut r = Random(extra);
                tree.set_text_style(pick, text_style(&mut r));
                tree.set_text(pick, vec!["x"; 1 + extra as usize % 8].join("\n"));
            }
        }
        1 => restyle(tree, pick, |s| {
            s.size[0] = LengthValue::Px(20. + (extra % 200) as f32)
        }),
        2 => restyle(tree, pick, |s| {
            s.size[1] = LengthValue::Px(2. + (extra % 120) as f32)
        }),
        3 => restyle(tree, pick, |s| {
            s.margin[extra as usize % 2 * 2] = LengthValue::Px((extra % 30) as f32 - 15.)
        }),
        4 => restyle(tree, pick, |s| {
            s.float = match extra % 3 {
                0 => FloatSide::None,
                1 => FloatSide::Left,
                _ => FloatSide::Right,
            };
            if s.size[0] == LengthValue::Auto {
                s.size[0] = LengthValue::Px(60.);
            }
        }),
        5 => restyle(tree, pick, |s| {
            let value =
                [ColumnBreak::Auto, ColumnBreak::Avoid, ColumnBreak::Force][extra as usize % 3];
            set_break(s, extra as usize / 3 % 2, value)
        }),
        6 => {
            let mut style = tree.text_style(pick).clone();
            style.orphans = LineCount(std::num::NonZeroU8::new(1 + extra as u8 % 5).unwrap());
            style.widows = LineCount(std::num::NonZeroU8::new(1 + (extra / 5) as u8 % 5).unwrap());
            tree.set_text_style(pick, style);
        }
        7 => {
            let mut r = Random(extra);
            let parent = if extra % 2 == 0 { root } else { pick };
            add_child(tree, parent, &mut r, 1);
        }
        8 => {
            if nodes.len() > 2 {
                tree.remove(pick);
            }
        }
        9 => {
            let parent = tree.parent(pick).unwrap();
            let to = if extra % 2 == 0 { root } else { parent };
            let room = tree.children(to).len() - usize::from(tree.parent(pick) == Some(to));
            tree.reparent(pick, to, extra as usize % (room + 1));
        }
        10 => restyle(tree, root, |s| {
            s.size[0] = LengthValue::Px(150. + (extra % 150) as f32)
        }),
        _ => restyle(tree, root, |s| {
            s.size[1] = match extra % 4 {
                0 => LengthValue::Auto,
                _ => LengthValue::Px(30. + (extra % 150) as f32),
            }
        }),
    }
}

/// The ops of one generated step: one edit, or for the last two kinds a
/// pair of edits (the first's layout cancelled midway, or never started).
fn step_ops(r: &mut Random) -> (usize, Vec<Op>) {
    let kind = r.below(KINDS.len() as u64) as usize;
    let mut op = || Op {
        kind: r.below(12) as usize,
        pick: r.below(1 << 20) as usize,
        extra: r.below(1 << 20),
    };
    let ops = match kind {
        12 | 13 => vec![op(), op()],
        _ => {
            let mut one = op();
            one.kind = kind;
            vec![one]
        }
    };
    (kind, ops)
}

#[derive(Default, Debug)]
struct Tally {
    compared: u32,
    refused: u32,
    reasons: std::collections::BTreeMap<String, u32>,
    differing: Vec<(u64, usize, &'static str)>,
    edited_cuts: u64,
    fresh_cuts: u64,
    taken_back: u64,
}

fn run(seeds: std::ops::Range<u64>, steps: usize) -> Tally {
    let mut tally = Tally::default();
    for seed in seeds {
        let (tree, root) = build(seed);
        let mut job = LayoutJob::new(1, 1, tree, registry());
        let _ = read(&mut job, root);
        let mut r = Random(seed ^ 0x5eed);
        let mut history = Vec::new();
        for step in 0..steps {
            let (kind, ops) = step_ops(&mut r);
            if kind == 12 {
                let first = ops[0];
                assert_eq!(
                    job.write(move |t| apply(t, root, first)),
                    WriteDisposition::Applied
                );
                job.start(root, space(300), Solver::Block).unwrap();
                for _ in 0..1 + step % 5 {
                    if !matches!(job.step(&mut Budget::new(8)), Poll::Yielded) {
                        break;
                    }
                }
                let second = ops[1];
                assert_eq!(
                    job.write(move |t| apply(t, root, second)),
                    WriteDisposition::Applied
                );
            } else {
                for &op in &ops {
                    assert_eq!(
                        job.write(move |t| apply(t, root, op)),
                        WriteDisposition::Applied
                    );
                }
            }
            history.extend(ops);
            // A layout that panics differs from the fresh one; the session
            // is spent, so the sequence ends there.
            let attempt =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(&mut job, root)));
            let Ok((edited, work)) = attempt else {
                tally.compared += 1;
                tally.differing.push((seed, step, KINDS[kind]));
                break;
            };
            let (mut expected, _) = build(seed);
            for &op in &history {
                apply(&mut expected, root, op);
            }
            let (fresh, fresh_work) = fresh(expected, root);
            tally.edited_cuts += u64::from(work[0]);
            tally.fresh_cuts += u64::from(fresh_work[0]);
            tally.taken_back += u64::from(work[1]);
            tally.compared += 1;
            if let Err(refusal) = &fresh {
                tally.refused += 1;
                *tally.reasons.entry(format!("{refusal:?}")).or_default() += 1;
            }
            if edited != fresh {
                tally.differing.push((seed, step, KINDS[kind]));
            }
        }
    }
    tally
}

/// The generated sequences: every edited layout equals the fresh one.
#[test]
fn generated_edits_equal_fresh_layouts() {
    let tally = run(0..120, 10);
    let mut by_kind = std::collections::BTreeMap::new();
    for (_, _, kind) in &tally.differing {
        *by_kind.entry(*kind).or_insert(0) += 1;
    }
    println!(
        "compared {}, refused {} {:?}, differing {} {by_kind:?}; columns cut edited {} fresh {}, pieces taken back {}",
        tally.compared,
        tally.refused,
        tally.reasons,
        tally.differing.len(),
        tally.edited_cuts,
        tally.fresh_cuts,
        tally.taken_back
    );
    assert_eq!(tally.compared, 1200);
    // The generator feeds the check: most documents are accepted.
    assert!(tally.refused * 2 < tally.compared, "{}", tally.refused);
    assert!(tally.differing.is_empty(), "{:?}", tally.differing);
}

fn sequential(height: f32) -> (SimpleTree, NodeKey) {
    let mut tree = SimpleTree::default();
    let mut style = common::sized(300., height);
    set_count(&mut style, 3, ColumnFill::Auto);
    style.column_style_mut().gap = LengthValue::Px(0.);
    let root = tree.insert(None, style);
    (tree, root)
}

/// Lays out the tree `make` builds, applies `edit` to the node it names,
/// and compares the edited layout with a fresh one of the edited tree.
fn edited_equals_fresh(
    make: fn() -> (SimpleTree, NodeKey, NodeKey),
    edit: fn(&mut SimpleTree, NodeKey),
) -> [u32; 2] {
    let (tree, root, node) = make();
    let mut job = LayoutJob::new(1, 1, tree, registry());
    let (before, _) = read(&mut job, root);
    assert_eq!(job.write(move |t| edit(t, node)), WriteDisposition::Applied);
    let (edited, work) = read(&mut job, root);
    let (mut expected, _, _) = make();
    edit(&mut expected, node);
    let (fresh, _) = fresh(expected, root);
    println!("before the edit {:?}", before.as_ref().err());
    assert_eq!(edited, fresh);
    work
}

/// A tall float first and a block beside it: the block's width changes.
#[test]
fn a_block_beside_a_tall_float_is_cut_again() {
    let _ = edited_equals_fresh(
        || {
            let (mut tree, root) = sequential(50.);
            let float = BoxStyle {
                float: FloatSide::Left,
                size: [LengthValue::Px(40.), LengthValue::Px(150.)],
                ..block()
            };
            tree.insert(Some(root), float);
            let beside = tree.insert(Some(root), common::sized(30., 10.));
            (tree, root, beside)
        },
        |t, beside| restyle(t, beside, |s| s.size[0] = LengthValue::Px(20.)),
    );
}

/// A paragraph that crosses a column boundary: its text changes without
/// moving the boundary.
#[test]
fn a_paragraph_across_a_boundary_is_cut_again() {
    let _ = edited_equals_fresh(
        || {
            let (mut tree, root) = sequential(50.);
            tree.insert(Some(root), common::sized(30., 10.));
            let p = tree.insert(Some(root), block());
            let mut r = Random(1);
            let mut text = text_style(&mut r);
            text.orphans = LineCount(std::num::NonZeroU8::new(1).unwrap());
            text.widows = LineCount(std::num::NonZeroU8::new(1).unwrap());
            tree.set_text_style(p, text);
            tree.set_text(p, "aa\nbb\ncc\ndd".into());
            tree.insert(Some(root), common::sized(30., 10.));
            (tree, root, p)
        },
        |t, p| t.set_text(p, "aa\nbb\nzzzz\ndd".into()),
    );
}

/// A float that crosses a column boundary: its height changes while the
/// boundary stays.
#[test]
fn a_float_across_a_boundary_is_cut_again() {
    let _ = edited_equals_fresh(
        || {
            let (mut tree, root) = sequential(50.);
            let float = BoxStyle {
                float: FloatSide::Left,
                size: [LengthValue::Px(40.), LengthValue::Px(70.)],
                ..block()
            };
            let f = tree.insert(Some(root), float);
            for _ in 0..4 {
                tree.insert(Some(root), common::sized(300., 30.));
            }
            (tree, root, f)
        },
        |t, f| restyle(t, f, |s| s.size[1] = LengthValue::Px(80.)),
    );
}

/// A divisible child that grows from one column to eight.
#[test]
fn a_divisible_child_that_grows_is_cut_again() {
    let work = edited_equals_fresh(
        || {
            let (mut tree, root) = sequential(9.);
            let child = tree.insert(Some(root), common::sized(300., 9.));
            (tree, root, child)
        },
        |t, child| restyle(t, child, |s| s.size[1] = LengthValue::Px(72.)),
    );
    // The edit law's count: the eight columns it now fills, none taken back.
    if cfg!(debug_assertions) {
        assert_eq!(work, [8, 0], "columns cut, pieces taken back");
    }
}

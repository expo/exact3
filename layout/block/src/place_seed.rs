//! The work of placing positioned boxes in inline runs (W10): a positioned
//! child after inline content of its run, or an inline-level one, stays in
//! the run and reads nothing ahead; a block-level one before any inline
//! content costs one read of each sibling up to the inline content after
//! the run of positioned children, once for that run; a line that holds a
//! positioned box costs one read of its atomics.
//! Seeded: a look-ahead that rescans for every positioned child, one that
//! runs to its end in a single step, and a line read again for every
//! positioned box on it.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Excess {
    Rescan,
    Reread,
    /// The look-ahead runs to its end in one frame step.
    Whole,
}

/// `n` inline-level positioned boxes each followed by a span of text,
/// after the container's own text, or `n` block-level positioned boxes
/// followed by one span, all on one line.
fn reads(n: usize, interleaved: bool, excess: Option<Excess>) -> (u32, usize) {
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        BoxStyle {
            display: Display::Block,
            size: [LengthValue::Px(100_000.), LengthValue::Auto],
            position: Position::Relative,
            ..Default::default()
        },
    );
    if interleaved {
        tree.set_text(root, "XX".into());
    }
    let positioned = BoxStyle {
        display: Display::Block,
        position: Position::Absolute,
        hypothetical_inline: interleaved,
        size: [LengthValue::Px(4.), LengthValue::Px(4.)],
        ..Default::default()
    };
    let span = BoxStyle {
        display: Display::Inline,
        ..Default::default()
    };
    for i in 0..n {
        tree.insert(Some(root), positioned.clone());
        if interleaved || i + 1 == n {
            let text = tree.insert(Some(root), span.clone());
            tree.set_text(text, "Y".into());
        }
    }
    let registry = SolverRegistry::new(block_factory).with_configured_factory(move |q| {
        (q.solver == Solver::Block).then(|| {
            let mut frame = BlockFrame::new(&q.kind);
            frame.place_excess = excess;
            Ok(Box::new(frame) as Box<dyn SolverFrame>)
        })
    });
    let releases = LayoutReleases::default();
    let mut job = releases.job(1, 1, tree, registry);
    let available = [
        Available::Definite(U::from_raw(100_000 * 64)),
        Available::MaxContent,
    ];
    job.start(
        root,
        ConstraintSpace::root(available, EnvRevision(1)),
        Solver::Block,
    )
    .unwrap();
    let mut work = 0;
    loop {
        let mut budget = Budget::new(64);
        let poll = job.step(&mut budget);
        work += budget.layout_work.positioned_place_reads;
        match poll {
            Poll::Done(accepted) => {
                let arena = job.arena();
                let root = arena.get(accepted.root);
                let lines = root
                    .lines
                    .map_or(0, |l| lines::line_boxes(&arena.lines(l)).len());
                return (work, lines);
            }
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

/// Interleaved, no sibling is read ahead and one line has `n` atomics: `n`.
/// Grouped, the first positioned child reads the other `n - 1` and the
/// span, and the line has `n` atomics: `2n`. Both at 16 and 128 boxes; each
/// seed exceeds the bound at both.
#[test]
fn placing_positioned_boxes_on_a_line_reads_each_sibling_and_atomic_once() {
    for n in [16, 128] {
        let start = std::time::Instant::now();
        let (interleaved, lines) = reads(n, true, None);
        assert_eq!(lines, 1);
        let bound = n as u32;
        assert_eq!(interleaved, bound, "{n} interleaved");
        let (grouped, lines) = reads(n, false, None);
        assert_eq!(lines, 1);
        let grouped_bound = 2 * n as u32;
        assert_eq!(grouped, grouped_bound, "{n} grouped");
        println!(
            "{n} positioned boxes: {interleaved} and {grouped} reads in {:?}",
            start.elapsed()
        );
        let (reread, _) = reads(n, true, Some(Excess::Reread));
        assert!(reread > bound, "{n}: reread {reread} within {bound}");
        let (rescan, _) = reads(n, false, Some(Excess::Rescan));
        assert!(
            rescan > grouped_bound,
            "{n}: rescan {rescan} within {grouped_bound}"
        );
        println!("{n} seeded: {reread} rereads, {rescan} rescans");
    }
}

/// One block-level positioned box in each of `n` sibling `display: contents`
/// elements, then one span of text: the reads of each slice of 64 charges,
/// and the lines.
fn wrapped_reads(n: usize, excess: Option<Excess>) -> (Vec<u32>, usize) {
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        BoxStyle {
            display: Display::Block,
            size: [LengthValue::Px(100_000.), LengthValue::Auto],
            position: Position::Relative,
            ..Default::default()
        },
    );
    let wrapper = BoxStyle {
        display: Display::Contents,
        ..Default::default()
    };
    let positioned = BoxStyle {
        display: Display::Block,
        position: Position::Absolute,
        size: [LengthValue::Px(4.), LengthValue::Px(4.)],
        ..Default::default()
    };
    for _ in 0..n {
        let wrapper = tree.insert(Some(root), wrapper.clone());
        tree.insert(Some(wrapper), positioned.clone());
    }
    let text = tree.insert(
        Some(root),
        BoxStyle {
            display: Display::Inline,
            ..Default::default()
        },
    );
    tree.set_text(text, "Y".into());
    let registry = SolverRegistry::new(block_factory).with_configured_factory(move |q| {
        (q.solver == Solver::Block).then(|| {
            let mut frame = BlockFrame::new(&q.kind);
            frame.place_excess = excess;
            Ok(Box::new(frame) as Box<dyn SolverFrame>)
        })
    });
    let releases = LayoutReleases::default();
    let mut job = releases.job(1, 1, tree, registry);
    let available = [
        Available::Definite(U::from_raw(100_000 * 64)),
        Available::MaxContent,
    ];
    job.start(
        root,
        ConstraintSpace::root(available, EnvRevision(1)),
        Solver::Block,
    )
    .unwrap();
    let mut slices = Vec::new();
    loop {
        let mut budget = Budget::new(64);
        let poll = job.step(&mut budget);
        slices.push(budget.layout_work.positioned_place_reads);
        match poll {
            Poll::Done(accepted) => {
                let arena = job.arena();
                let root = arena.get(accepted.root);
                let lines = root
                    .lines
                    .map_or(0, |l| lines::line_boxes(&arena.lines(l)).len());
                return (slices, lines);
            }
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

/// The look-ahead of a run of positioned boxes is made once, whatever
/// their parents: its answer stands for the positioned boxes the scan read
/// past, met in the order it read them. `n` boxes, each in a `display: contents` element of its
/// own, then a span: the first box reads the other `n - 1` elements, the box
/// in each and the span, `2n - 1`, and the line has `n` atomics: `3n - 1`
/// at 64, 1,024 and 16,384 boxes. The scan reads one sibling a charge, so
/// no slice of 64 charges reads more than 64 of them. Seeded: a scan made
/// again for every box, which is quadratic, and a scan run to its end in
/// one step.
#[test]
fn a_look_ahead_through_contents_elements_is_made_once_a_run() {
    for n in [64usize, 1_024, 16_384] {
        let start = std::time::Instant::now();
        let (slices, lines) = wrapped_reads(n, None);
        assert_eq!(lines, 1);
        let reads: u32 = slices.iter().sum();
        let bound = 3 * n as u32 - 1;
        assert_eq!(reads, bound, "{n} boxes");
        // The line's atomics are read in the slice that lays it out.
        let scanning = |slices: &[u32]| {
            let line = slices.iter().rposition(|&reads| reads > 0).unwrap();
            slices[..line].iter().copied().max().unwrap_or(0)
        };
        let widest = scanning(&slices);
        assert!(widest <= 64, "{n} boxes: a slice reads {widest} siblings");
        println!(
            "{n} boxes in contents elements: {reads} reads, at most {widest} a slice, in {:?}",
            start.elapsed()
        );
        if n > 1_024 {
            continue;
        }
        let (rescan, _) = wrapped_reads(n, Some(Excess::Rescan));
        let rescan: u32 = rescan.iter().sum();
        assert_eq!(rescan, (n * n + n) as u32, "{n} boxes rescanned");
        assert!(rescan > bound);
        let (whole, _) = wrapped_reads(n, Some(Excess::Whole));
        assert_eq!(whole.iter().sum::<u32>(), bound);
        let unyielding = scanning(&whole);
        assert!(unyielding > 64, "{n} boxes: the whole scan in {unyielding}");
        println!("{n} seeded: {rescan} reads rescanning, {unyielding} in one slice unyielding");
    }
}

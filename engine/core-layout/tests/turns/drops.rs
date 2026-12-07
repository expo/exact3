//! A job, a driver, a lookup and a release owner dropped at every unfinished return of
//! every operation that takes several calls.
use super::heap;
use super::page::{space, Page};
use super::stage::Stage;
use super::worlds::sized;
use exact_core::layout_seam::LayoutDriver;
use exact_layout::*;

/// The most blocks one step of a release owner frees here: 32 records, each of at most
/// a few blocks, or a page of a table.
const STEP: usize = 512;

/// Steps `owner` a unit at a time until nothing waits in it, and drops it. The steps.
pub fn drained(owner: LayoutReleases) -> usize {
    let mut steps = 0;
    loop {
        let mut unit = Budget::new(1);
        let (ended, freed) = heap::freed(|| owner.step(&mut unit));
        assert!(freed <= STEP, "a step of the owner frees {freed} blocks");
        if ended {
            return steps;
        }
        assert_eq!(unit.remaining, 0, "an unfinished step takes its charge");
        steps += 1;
        assert!(steps < 100_000, "the owner does not end");
    }
}

/// An operation that takes several calls, as its caller polls it.
#[derive(Clone, Copy, Debug)]
enum Op {
    /// A plain layout that shapes a text and publishes a line of 300 parts.
    Layout,
    Paint,
    PaintSpans,
    /// A layout that holds 150 writes behind it to its end.
    Held,
    /// A layout that holds 150 writes until it waits on shaping, which cancels it.
    Waiting,
    /// 150 queued writes with no layout to wait for.
    Queue,
    /// A layout begun behind 150 queued writes.
    Behind,
    /// A revalidation of a turn of every edit, with a layout to report as gone.
    Revalidation,
    /// A removal of a box with 150 children.
    Removal,
    Commit,
    Rollback,
    WideUndo,
    /// The rollback of a turn whose revalidation was dropped half way.
    Given,
    /// A lookup of lines the arena does not hold, and of lines it does.
    Lookup,
    Found,
    /// The release owner of a job dropped while a turn of it is open.
    Owner,
    Flush,
    Unmount,
    DriverCommit,
    DriverRollback,
    /// The rollback of a driver's turn whose flush was dropped half way.
    DriverGiven,
    MountText,
    ReplaceText,
    /// The release owner of a driver closed while a turn of it is open.
    DriverOwner,
}
use Op::*;

/// Calls `poll` until it answers that the operation is finished, `n` times at most.
/// Whether it was still unfinished after the last.
pub fn unfinished(n: usize, mut poll: impl FnMut() -> bool) -> bool {
    (0..n).all(|_| !poll())
}

/// One call of a layout, its shaping answered.
fn stepped(job: &mut LayoutJob) -> bool {
    match job.step(&mut Budget::new(1)) {
        Poll::Yielded => {}
        Poll::NeedsShaping(batch) => {
            for (ticket, input) in batch.requests {
                let run = DeterministicShaper::default().shape(&input.request());
                // A reply to a layout the writes behind it cancelled is late.
                let _ = job.deliver_shaping(ticket, Ok(run));
            }
        }
        Poll::Done(_) => return true,
        Poll::Refused(refusal) => panic!("the layout is refused: {refusal:?}"),
    }
    false
}

/// 150 writes behind a layout of `root` whose host has cancelled two before it.
fn held(page: &mut Page, root: NodeKey) {
    for _ in 0..3 {
        page.job.cancel();
        let started = page.job.start(root, space(390), Solver::Block);
        started.unwrap();
        assert!(!stepped(&mut page.job));
    }
    for _ in 0..150 {
        let annex = page.annex;
        let edit = move |tree: &mut SimpleTree| {
            tree.insert(Some(annex), sized(1., 1.));
        };
        assert_eq!(page.job.write(edit), WriteDisposition::Queued);
    }
}

/// A turn of every edit, laid out, and edited again with a removal of many children, of
/// a boundary that held and of a root.
fn busy(page: &mut Page) {
    page.job.begin_txn();
    page.edit(0);
    page.flush(1, usize::MAX).unwrap().unwrap();
    page.restyle(9.);
    for node in [page.wide, page.rows[2], page.annex] {
        page.remove(node);
    }
}

/// Half the polls of a flush.
const HALF: usize = 300;

/// The operation on a job, stopped after `n` calls of it, and the job dropped there.
/// Whether it was unfinished.
fn job(op: Op, n: usize) -> bool {
    let mut page = Page::new();
    let unit = || Budget::new(1);
    let stopped = match op {
        Layout => {
            let started = page.job.start(page.text, space(390), Solver::Block);
            started.unwrap();
            unfinished(n, || stepped(&mut page.job))
        }
        Paint => {
            let root = page.text;
            assert_eq!(
                page.job
                    .write(move |tree| tree.set_text(root, "x".repeat(2_048))),
                WriteDisposition::Applied
            );
            page.job.start(root, space(390), Solver::Block).unwrap();
            unfinished(n, || stepped(&mut page.job))
        }
        PaintSpans => {
            let root = page.text;
            let edit = move |tree: &mut SimpleTree| {
                tree.set_text(root, String::new());
                let nowrap = TextStyle {
                    white_space: WhiteSpace::Nowrap,
                    ..Default::default()
                };
                tree.set_text_style(root, nowrap.clone());
                for _ in 0..768 {
                    let child = tree.insert(
                        Some(root),
                        BoxStyle {
                            display: Display::Inline,
                            ..Default::default()
                        },
                    );
                    tree.set_text(child, "x".into());
                    tree.set_text_style(child, nowrap.clone());
                }
            };
            assert_eq!(page.job.write(edit), WriteDisposition::Applied);
            page.job.start(root, space(390), Solver::Block).unwrap();
            unfinished(n, || stepped(&mut page.job))
        }
        Held => {
            let root = page.plain;
            held(&mut page, root);
            let stopped = unfinished(n, || stepped(&mut page.job));
            assert!(stopped || page.job.queued_writes() == 0);
            stopped
        }
        Waiting | Queue => {
            let root = page.text;
            held(&mut page, root);
            if let Queue = op {
                page.job.cancel();
            }
            unfinished(n, || {
                assert!(!stepped(&mut page.job));
                page.job.queued_writes() == 0
            })
        }
        Behind => {
            let root = page.text;
            held(&mut page, root);
            page.job.cancel();
            let started = page.job.start(root, space(390), Solver::Block);
            started.unwrap();
            unfinished(n, || stepped(&mut page.job))
        }
        Revalidation => {
            page.job.begin_txn();
            page.edit(0);
            for node in [page.wide, page.rows[2], page.annex] {
                page.remove(node);
            }
            page.flush(1, n).is_none()
        }
        Removal => {
            page.job.begin_txn();
            page.restyle(7.);
            page.flush(1, usize::MAX).unwrap().unwrap();
            page.job.txn_remove_begin(page.wide);
            unfinished(n, || page.job.txn_remove_step())
        }
        Commit => {
            busy(&mut page);
            page.flush(1, usize::MAX).unwrap().unwrap();
            unfinished(n, || page.job.commit_txn(&mut unit()))
        }
        Rollback => {
            busy(&mut page);
            unfinished(n, || page.job.rollback_txn(&mut unit()).is_some())
        }
        WideUndo => {
            let root = page.plain;
            assert_eq!(
                page.job.write(move |tree| {
                    for _ in 0..512 {
                        tree.insert(Some(root), sized(1., 1.));
                    }
                }),
                WriteDisposition::Applied
            );
            page.job.begin_txn();
            for _ in 0..10 {
                let children = page.job.tree().children(root);
                let (first, last) = (children[0], children.len() - 1);
                page.job.txn_reparent(first, root, last);
            }
            unfinished(n, || page.job.rollback_txn(&mut unit()).is_some())
        }
        Given => {
            busy(&mut page);
            assert!(page.flush(1, HALF).is_none());
            unfinished(n, || page.job.rollback_txn(&mut unit()).is_some())
        }
        Owner => {
            busy(&mut page);
            let arena = page.job.arena().clone();
            let owner = page.job.retire();
            let stopped = unfinished(n, || owner.step(&mut unit()));
            drop(owner);
            assert_eq!(arena.fragment_count(), 0);
            return stopped;
        }
        _ => unreachable!("{op:?}"),
    };
    page.drop_bounded();
    stopped
}

/// The operation on a driver, stopped after `n` calls of it, and the driver closed there.
fn driver(op: Op, n: usize) -> bool {
    let mut stage = Stage::new();
    stage.driver.begin();
    stage.edit(0);
    let unit = || Budget::new(1);
    let stopped = match op {
        Flush => stage.flush_until(1, n).is_none(),
        Unmount => {
            stage.flush(1);
            let wide = stage.wide;
            unfinished(n, || stage.driver.unmount(wide).unwrap())
        }
        DriverCommit => {
            stage.unmount(stage.wide);
            stage.flush(1);
            unfinished(n, || stage.driver.commit_step(&mut unit()))
        }
        DriverRollback => {
            stage.flush(1);
            stage.unmount(stage.wide);
            unfinished(n, || stage.driver.rollback_step(&mut unit()).is_some())
        }
        DriverGiven => {
            stage.unmount(stage.wide);
            assert!(stage.flush_until(1, HALF).is_none());
            unfinished(n, || stage.driver.rollback_step(&mut unit()).is_some())
        }
        MountText | ReplaceText => {
            use exact_core::{layout_seam::LayoutKind, style_ir::ComputedStyle, SlotId};
            let text: String = (1..=1400)
                .map(|len| format!("{}\n", "x".repeat(len)))
                .collect();
            let id = stage.texts[0];
            let style = ComputedStyle::default();
            unfinished(n, || {
                match op {
                    MountText => stage.driver.mount(
                        SlotId::initial(900),
                        Some(stage.root),
                        LayoutKind::Text,
                        &style,
                        &text,
                        None,
                    ),
                    ReplaceText => stage.driver.set_text(id, &text),
                    _ => unreachable!(),
                }
                .unwrap()
            })
        }
        DriverOwner => {
            stage.flush(1);
            stage.unmount(stage.wide);
            let owner = stage.driver.retire();
            return unfinished(n, || owner.step(&mut unit()));
        }
        _ => unreachable!("{op:?}"),
    };
    stage.drop_bounded();
    stopped
}

#[test]
fn public_equal_text_writes_allocate_nothing_and_preserve_turn_order() {
    use exact_core::layout_seam::{Constraints, LayoutKind, SessionInputs};
    let mut inputs = SessionInputs::from(1);
    inputs.driver = Some(exact_core_layout::driver_all_without_inline);
    let mut session = inputs.session();
    for len in [128 << 10, 1 << 20] {
        let original = "x".repeat(len);
        let reposted = original.clone();
        let slot = session
            .turn(|turn| {
                turn.layout_node(
                    &original,
                    None,
                    LayoutKind::Text,
                    Constraints::new(390 * 64, 640 * 64),
                    Default::default(),
                )
            })
            .unwrap();
        let revision = session.take_revision().unwrap();
        session.acknowledge(revision.epoch).unwrap();

        let start = std::time::Instant::now();
        session
            .turn(|turn| {
                let (result, bytes) = heap::allocated(|| turn.set_text(slot, &reposted));
                assert_eq!(bytes, 0, "an equal public write copied text");
                result
            })
            .unwrap();
        println!(
            "{len} bytes reposted into a fresh turn, {} ns",
            start.elapsed().as_nanos()
        );
        assert!(session.take_revision().is_none());

        session
            .turn(|turn| {
                turn.set_text(slot, "changed")?;
                let (result, bytes) = heap::allocated(|| turn.set_text(slot, "changed"));
                assert_eq!(bytes, 0, "an equal staged write copied text");
                result?;
                turn.set_text(slot, &reposted)
            })
            .unwrap();
        assert!(session.take_revision().is_none());
        assert!(session.reader().get(slot).unwrap().text == original.as_str());
        let refused = session.turn(|turn| -> Result<(), exact_core::CoreFault> {
            turn.set_text(slot, "refused")?;
            Err(exact_core::CoreFault::InvalidPlan)
        });
        assert!(refused.is_err());
        assert!(session.reader().get(slot).unwrap().text == original.as_str());
        assert!(session.take_revision().is_none());
        session
            .turn(|turn| {
                turn.set_text(slot, &reposted)?;
                turn.set_text(slot, "final")
            })
            .unwrap();
        assert!(session.reader().get(slot).unwrap().text == "final");
        let revision = session.take_revision().unwrap();
        session.acknowledge(revision.epoch).unwrap();
    }
}

#[test]
fn reposting_an_identical_long_text_allocates_nothing_and_publishes_nothing() {
    use exact_core::{layout_seam::LayoutKind, style_ir::ComputedStyle};
    let mut stage = Stage::new();
    for len in [128 << 10, 1 << 20] {
        let original = "x".repeat(len);
        let reposted = original.clone();
        stage.driver.begin();
        let slot = stage.mount(None, LayoutKind::Text, &ComputedStyle::default(), &original);
        assert!(stage.flush(1).iter().any(|delta| delta.id == slot));
        while !stage.driver.commit_step(&mut Budget::new(1)) {}
        stage.driver.begin();
        let start = std::time::Instant::now();
        let (polls, bytes) = heap::allocated(|| {
            (1..)
                .find(|_| stage.driver.set_text(slot, &reposted).unwrap())
                .unwrap()
        });
        assert_eq!(bytes, 0);
        assert_eq!(polls, len / 4096);
        assert!(stage.flush(1).is_empty());
        while !stage.driver.commit_step(&mut Budget::new(1)) {}
        println!(
            "{len} bytes, {polls} comparisons, {bytes} allocated, {} ns",
            start.elapsed().as_nanos()
        );
    }
    stage.drop_bounded();
}

/// The operation of an arena that holds the same lines, or others, dropped after `n`
/// calls of it: the drop of one begun and not finished frees no more than a step does.
fn lookup(op: Op, n: usize) -> bool {
    let lines = |at: usize| -> Vec<_> {
        let range = LineTextRange {
            character: 'a',
            source: 0..1,
            position: LayoutPoint::default(),
            width: LayoutUnit::from_raw(at as i32),
        };
        let line = |_| LineRecord {
            text_ranges: vec![range.clone()],
            ..Default::default()
        };
        (0..700).map(line).collect()
    };
    let arena = FragmentArena::default();
    if let Found = op {
        let mut first = LineIntern::of(lines(1));
        while arena.poll_lines(&mut first, &mut Budget::new(1)).is_none() {}
    }
    let mut lookup = LineIntern::of(lines(1));
    let stopped = unfinished(n, || {
        arena.poll_lines(&mut lookup, &mut Budget::new(1)).is_some()
    });
    let ((), freed) = heap::freed(|| drop(lookup));
    let begun = stopped && n > 0;
    assert!(!begun || freed <= STEP, "its drop frees {freed} blocks");
    while arena.release_queue().drain(1) != 0 {}
    stopped
}

/// Drops at every unfinished return of `op`: each leaves the thread's heap holding what
/// it held before. The returns.
fn every_return<O: Copy + std::fmt::Debug>(op: O, run: fn(O, usize) -> bool) -> usize {
    run(op, 0);
    let before = heap::held();
    for n in 0.. {
        let stopped = run(op, n);
        assert_eq!(heap::held(), before, "{op:?} dropped after {n} calls leaks");
        if !stopped {
            return n;
        }
    }
    unreachable!()
}

pub fn dropped<O: Copy + std::fmt::Debug>(ops: &[O], run: fn(O, usize) -> bool) {
    for &op in ops {
        let returns = every_return(op, run);
        println!("DROPS {returns} unfinished returns of {op:?}");
        assert!(returns > 1, "{op:?} takes {returns} calls");
    }
}

#[test]
fn a_job_dropped_at_any_unfinished_return_of_a_layout_or_a_write_leaks_nothing() {
    dropped(&[Layout, Held, Waiting, Queue, Behind], job);
    dropped(&[Lookup, Found], lookup);
}

#[test]
fn a_job_dropped_at_every_unfinished_return_of_a_long_line_releases_its_slots_in_parts() {
    dropped(&[Paint, PaintSpans], job);
}

#[test]
fn a_job_dropped_at_any_unfinished_return_of_a_revalidation_leaks_nothing() {
    dropped(&[Revalidation], job);
}

#[test]
fn a_job_dropped_at_any_unfinished_return_of_a_turns_end_leaks_nothing() {
    dropped(&[Removal, Commit, Rollback, WideUndo, Given, Owner], job);
}

#[test]
fn a_driver_dropped_at_any_unfinished_return_of_a_flush_leaks_nothing() {
    dropped(&[Flush], driver);
}

#[test]
fn a_driver_dropped_at_any_unfinished_return_of_its_other_operations_leaks_nothing() {
    let ops = [
        Unmount,
        DriverCommit,
        DriverRollback,
        DriverGiven,
        MountText,
        ReplaceText,
        DriverOwner,
    ];
    dropped(&ops, driver);
}

/// A removal holds its box out of the tree, with the references its record will own.
#[test]
fn a_job_dropped_inside_a_removal_releases_the_box() {
    let mut page = Page::new();
    page.job.begin_txn();
    page.job.txn_remove_begin(page.wide);
    assert!(!page.job.txn_remove_step());
    page.drop_bounded();
}

/// A root a turn removed is held until a flush has reported its layout's boxes gone.
#[test]
fn a_job_dropped_before_a_removed_root_is_reported_releases_its_layout() {
    let mut page = Page::new();
    page.job.begin_txn();
    page.remove(page.annex);
    page.drop_bounded();
}

/// A turn that edited 65,536 boxes and asked for no layout: the owner frees the list of
/// them, and their boxes, a bounded part a step.
#[test]
fn a_job_dropped_before_its_edits_are_laid_out_frees_their_list_a_part_a_step() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, sized(1., 1.));
    let nodes = (0..65_536).map(|_| tree.insert(Some(root), sized(1., 1.)));
    let nodes: Vec<_> = nodes.collect();
    let mut job = LayoutReleases::default().into_job(1, 1, tree, super::page::solvers());
    job.begin_txn();
    for node in nodes {
        job.mark_dirty(node);
    }
    drained(job.retire());
}

#[test]
fn sparse_turn_marks_retire_a_bounded_part_per_owner_step() {
    for size in [8_191u32, 65_535] {
        let before = heap::held();
        let mut tree = SimpleTree::default();
        let parent = tree.insert(None, BoxStyle::default());
        let mut job = LayoutReleases::default().into_job(1, 1, tree, super::page::solvers());
        job.begin_txn();
        for generation in 0..size {
            let key = job.txn_insert(Some(parent), BoxStyle::default());
            assert_eq!(
                key,
                NodeKey {
                    index: 1,
                    generation
                }
            );
            if generation + 1 != size {
                job.txn_remove_begin(key);
                assert!(job.txn_remove_step());
            }
        }
        let start = std::time::Instant::now();
        let steps = drained(job.retire());
        let elapsed = start.elapsed();
        assert!(steps > size as usize / 32);
        assert_eq!(heap::held(), before, "retired sparse marks leak");
        println!("{size} sparse child marks, {steps} release steps in {elapsed:?}");
    }
}

#[test]
fn a_whitespace_scan_can_be_cancelled_at_each_checkpoint() {
    for bytes in [131_072, 1_048_576] {
        let before = heap::held();
        let checkpoints = bytes / 16_384;
        let start = || {
            let mut tree = SimpleTree::default();
            let root = tree.insert(None, BoxStyle::default());
            tree.set_text(root, " ".repeat(bytes));
            let mut job = LayoutReleases::default().into_job(1, 1, tree, super::page::solvers());
            job.start(root, space(390), Solver::Block).unwrap();
            job
        };
        for stop in 1..checkpoints {
            let mut job = start();
            for _ in 0..stop {
                let mut unit = Budget::new(1);
                assert!(matches!(job.step(&mut unit), Poll::Yielded));
                assert_eq!(unit.spent, 1);
            }
            assert!(job.accepted_root().is_none());
            if stop % 2 == 0 {
                job.cancel();
                let mut unit = Budget::new(1);
                assert!(matches!(job.step(&mut unit), Poll::Yielded));
                assert_eq!(unit.spent, 1);
                assert_eq!(job.drain_releases(1), 0);
                assert_eq!(job.arena().fragment_count(), 0);
            }
            drained(job.retire());
        }
        let mut job = start();
        let start = std::time::Instant::now();
        let mut until = 0;
        while !stepped(&mut job) {
            until += 1;
            assert!(until <= checkpoints + 8, "the text scan did not advance");
        }
        assert!(
            until >= checkpoints,
            "the text scan finished in {until} polls"
        );
        let elapsed = start.elapsed();
        drained(job.retire());
        assert_eq!(heap::held(), before, "the text scan leaks after drop");
        println!("{bytes} whitespace bytes, {until} unfinished polls in {elapsed:?}");
    }
}

#[test]
fn rollback_after_an_interrupted_whitespace_scan_restores_the_text() {
    let before = heap::held();
    let mut tree = SimpleTree::default();
    let root = tree.insert(None, BoxStyle::default());
    let mut job = LayoutReleases::default().into_job(1, 1, tree, super::page::solvers());
    job.begin_txn();
    job.txn_set_text(root, " ".repeat(1_048_576));
    let roots = [(root, space(390), Solver::Block)];
    let slices = LayoutCheckpoints::default();
    let mut flush = job.txn_revalidate_roots(&roots, &slices);
    for _ in 0..32 {
        assert!(slices
            .poll(flush.as_mut(), &mut Budget::new(1))
            .is_pending());
    }
    drop(flush);
    while job.rollback_txn(&mut Budget::new(1)).is_none() {}
    assert_eq!(job.tree().text(root), "");
    assert_eq!(job.arena().fragment_count(), 0);
    job.start(root, space(390), Solver::Block).unwrap();
    while !stepped(&mut job) {}
    drained(job.retire());
    assert_eq!(heap::held(), before);
}

#[test]
fn cancelling_a_hidden_root_releases_its_published_fragment() {
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        BoxStyle {
            display: Display::None,
            ..Default::default()
        },
    );
    let mut job = LayoutReleases::default().into_job(1, 1, tree, super::page::solvers());
    let arena = job.arena().clone();
    let before = arena.fragment_count();
    job.start(root, space(390), Solver::Block).unwrap();
    let mut published = false;
    for _ in 0..8 {
        assert!(matches!(job.step(&mut Budget::new(1)), Poll::Yielded));
        if arena.fragment_count() > before {
            published = true;
            break;
        }
    }
    assert!(published, "the hidden root did not publish");
    assert!(job.accepted_root().is_none());
    job.cancel();
    while job.drain_releases(1) != 0 {}
    drained(job.retire());
    assert_eq!(arena.fragment_count(), before);
}

#[test]
fn sparse_revalidation_marks_are_released_in_parts() {
    use std::task::Poll;

    for (generations, live) in [(8_191, 160), (65_535, 1_280)] {
        let mut completed_in = None;
        for abandon in [false, true] {
            let baseline = heap::held();
            let mut tree = SimpleTree::default();
            let mut retired = Vec::new();
            for generation in 0..generations {
                let key = tree.insert(None, BoxStyle::default());
                assert_eq!(key.generation, generation);
                tree.remove(key);
                retired.push(key);
            }
            // One root per mark word even when the roots have adjacent slot indices.
            let roots: Vec<_> = (0..live)
                .map(|i| {
                    for _ in 0..i % 64 {
                        let key = tree.insert(None, BoxStyle::default());
                        tree.remove(key);
                    }
                    (
                        tree.insert(None, BoxStyle::default()),
                        space(390),
                        Solver::Block,
                    )
                })
                .collect();
            let mut job = LayoutReleases::default().into_job(1, 1, tree, super::page::solvers());
            let slices = LayoutCheckpoints::default();
            // Revalidate standing layouts so the receipts have no scene operations of
            // their own to free when the second future is dropped.
            job.begin_txn();
            let mut warm = job.txn_revalidate_roots(&roots, &slices);
            loop {
                if let Poll::Ready(answer) = slices.poll(warm.as_mut(), &mut Budget::new(1)) {
                    assert_eq!(answer.unwrap().full_roots, live as u32);
                    break;
                }
            }
            drop(warm);
            while !job.commit_txn(&mut Budget::new(1)) {}
            job.begin_txn();
            for key in retired
                .into_iter()
                .chain(roots.iter().map(|&(key, ..)| key))
            {
                job.mark_dirty(key);
            }
            let mut run = job.txn_revalidate_roots(&roots, &slices);
            let start = std::time::Instant::now();
            let mut polls = 0;
            let mut peak = 0;
            let dropped = loop {
                if abandon && Some(polls + 1) == completed_in {
                    let ((), freed) = heap::freed(|| drop(run));
                    // The active frame and small mark buffers can drop a few blocks.
                    assert!(
                        freed <= 12,
                        "abandoning {generations} generations freed {freed} blocks"
                    );
                    break Some(freed);
                }
                let (answer, freed) =
                    heap::freed(|| slices.poll(run.as_mut(), &mut Budget::new(1)));
                peak = peak.max(freed);
                polls += 1;
                assert!(
                    freed <= 32,
                    "revalidating {generations} generations freed {freed} blocks in one poll"
                );
                assert!(
                    polls <= 64 * live + generations as usize,
                    "revalidation did not finish"
                );
                if let Poll::Ready(answer) = answer {
                    assert!(!abandon, "the replay completed before the drop");
                    let answer = answer.unwrap();
                    assert_eq!(answer.full_roots, live as u32);
                    assert!(answer
                        .receipts
                        .iter()
                        .all(|(_, _, receipt)| receipt.ops.is_empty()));
                    drop(answer);
                    assert!(
                        freed <= 8,
                        "completing {generations} generations freed {freed} blocks"
                    );
                    completed_in = Some(polls);
                    drop(run);
                    break None;
                }
            };
            let elapsed = start.elapsed();
            drained(job.retire());
            drop(roots);
            assert_eq!(heap::held(), baseline, "sparse revalidation leaked blocks");
            if let Some(freed) = dropped {
                println!(
                    "{generations} generations: drop freed {freed} blocks after {polls} polls"
                );
            } else {
                println!(
                    "{generations} generations: {polls} polls, peak {peak} frees in {elapsed:?}"
                );
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum InlineWork {
    FailedReply,
    Marks,
    Atomics,
}

fn inline_work(op: InlineWork, n: usize) -> bool {
    use super::worlds;
    let world = match op {
        InlineWork::FailedReply => {
            let mut world = worlds::shifted(1);
            world.tree.set_text(world.edits[0], "Ḋ".repeat(1450));
            world
        }
        InlineWork::Marks => worlds::marks(1030),
        InlineWork::Atomics => worlds::atomics(70),
    };
    let root = world.roots[0];
    let owner = LayoutReleases::default();
    let mut job = owner.job(1, 1, world.tree, super::page::solvers());
    job.start(root, space(390), Solver::Block).unwrap();
    let mut failed_run = false;
    let stopped = unfinished(n, || match job.step(&mut Budget::new(1)) {
        Poll::Yielded => false,
        Poll::NeedsShaping(batch) => {
            for (ticket, input) in batch.requests {
                let result = if matches!(op, InlineWork::FailedReply) {
                    failed_run |= input.target.len() > 4096;
                    Err(ShapeFailure::Unavailable)
                } else {
                    Ok(DeterministicShaper::default().shape(&input.request()))
                };
                job.deliver_shaping(ticket, result).unwrap();
            }
            false
        }
        Poll::Done(_) => true,
        Poll::Refused(refusal) => panic!("layout refused: {refusal:?}"),
    });
    let ((), freed) = heap::freed(|| drop(job));
    assert!(freed <= STEP, "{op:?} after {n} calls frees {freed} blocks");
    assert!(stopped || !matches!(op, InlineWork::FailedReply) || failed_run);
    drained(owner);
    stopped
}

#[test]
fn inline_preparation_and_fallback_release_every_unfinished_return() {
    dropped(
        &[
            InlineWork::FailedReply,
            InlineWork::Marks,
            InlineWork::Atomics,
        ],
        inline_work,
    );
}

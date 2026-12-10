//! What a host does with a job, the same in every world: a job that lays out, is
//! written, cancelled and dropped; one whose shaping replies fail; one that is laid out
//! and read; and a job kept across turns, each kind of edit made in a turn that is
//! flushed and rolled back, abandoned half way through its flush, and flushed and
//! committed. Every call is one bracket of the counter. Beside them: the same job and
//! the same turns with every call offered a large budget, the call that ends each of
//! them read apart, and a layout cancelled where its cancellation costs most.
use super::fallback::Fallback;
use super::worlds::{leaf, leaf_of, shifted, sized, World};
use super::{Call, Trace};
use exact_layout::*;
use std::cell::Cell;
use std::rc::Rc;

fn solvers() -> SolverRegistry {
    let mut r = SolverRegistry::new(exact_layout_block::block_factory);
    exact_layout_flex::register_flex(&mut r);
    exact_layout_grid::register_grid(&mut r);
    exact_layout_columns::register_columns(&mut r);
    r.register_measured_leaves();
    r
}

/// The frame the current poll stepped last, by its solver and its question; and of the
/// frames offered what their boxes saved, the calls that answered no since one last
/// answered yes, those that were followed by a yes, and the yeses; and the questions the
/// last revalidation that was laid out asked of children.
#[derive(Default)]
struct Seen {
    stepped: Cell<Option<&'static str>>,
    offered: Cell<(u32, u32, u32)>,
    questions: Cell<u32>,
}

/// Names the frame a poll steps, and is that frame in everything else.
struct Named {
    inner: Box<dyn SolverFrame>,
    name: &'static str,
    seen: Rc<Seen>,
}
impl SolverFrame for Named {
    fn finished_children(&self, run: CompletedChildren<'_>) {
        self.inner.finished_children(run)
    }
    fn resume(&mut self, saved: &SavedChildren<'_>) -> bool {
        let resumed = self.inner.resume(saved);
        let (no, waited, yes) = self.seen.offered.get();
        self.seen.offered.set(match resumed {
            true => (0, waited + no, yes + 1),
            false => (no + 1, waited, yes),
        });
        resumed
    }
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        self.seen.stepped.set(Some(self.name));
        self.inner.step(ctx, budget)
    }
}

fn frame_name(solver: Solver, kind: &QuestionKind) -> &'static str {
    let names = match solver {
        Solver::Block => ["block.layout", "block.measure", "block.intrinsic"],
        Solver::Flex => ["flex.layout", "flex.measure", "flex.intrinsic"],
        Solver::Grid => ["grid.layout", "grid.measure", "grid.intrinsic"],
        Solver::Columns => ["columns.layout", "columns.measure", "columns.intrinsic"],
        _ => ["other.layout", "other.measure", "other.intrinsic"],
    };
    match kind {
        QuestionKind::Layout(_) => names[0],
        QuestionKind::Measure(_) => names[1],
        QuestionKind::Intrinsic(_) => names[2],
    }
}

/// Every solver, each frame wrapped to name itself when stepped: a poll's reading says
/// which frame it stepped, or that it stepped none (the receipt's diff, a batch being
/// posted, queued writes being applied, reclamation). A measured leaf's frame is the
/// job's own and is not named. With `fallback`, a block frame has the host's font
/// services.
fn registry(fallback: bool) -> (SolverRegistry, Rc<Seen>) {
    let seen = Rc::new(Seen::default());
    let (inner, named) = (solvers(), seen.clone());
    let registry = solvers().with_configured_factory(move |q| {
        let name = frame_name(q.solver, &q.kind);
        let frame = if fallback && q.solver == Solver::Block {
            let block = exact_layout_block::BlockFrame::new(&q.kind);
            Ok(Box::new(block.with_font_services(Box::new(Fallback))) as Box<dyn SolverFrame>)
        } else {
            (inner.factory(q.solver))(q.node, &q.kind)
        };
        Some(frame.map(|inner| {
            let seen = named.clone();
            Box::new(Named { inner, name, seen }) as Box<dyn SolverFrame>
        }))
    });
    (registry, seen)
}

impl Seen {
    /// Names the bracket just read by the frame it stepped.
    fn name(&self, t: &mut Trace) {
        t.detail(self.stepped.take().unwrap_or("no frame"));
    }
}

pub fn space(width: i32) -> ConstraintSpace {
    ConstraintSpace::root(
        [
            Available::Definite(LayoutUnit::from_raw(width * 64)),
            Available::MaxContent,
        ],
        EnvRevision(1),
    )
}

/// The polls one layout is given at most: a job that never answers ends its script.
const POLLS: usize = 20_000_000;

/// How a layout's polls ended, with the polls taken where it was accepted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ended {
    Done(usize),
    Refused,
    /// The polls allowed were spent.
    Stopped,
    /// The job cancelled it: a batch was posted with writes queued.
    Cancelled,
}

/// Polls the layout in flight a unit a poll, for `limit` polls at most, answering each
/// batch with shaped runs, or with failures where `fail` is set. The poll that ends
/// the layout is read as that too.
fn polls(job: &mut LayoutJob, seen: &Seen, t: &mut Trace, limit: usize, fail: bool) -> Ended {
    let (step, delivery) = match fail {
        true => (Call::StepUnshaped, Call::ReplyFailed),
        false => (Call::Step, Call::Reply),
    };
    polled(job, seen, t, limit, (step, Some(delivery), 1))
}

/// `polls`, each poll read as `step` and offered `units`, and each reply as `delivery`
/// where it is read.
fn polled(
    job: &mut LayoutJob,
    seen: &Seen,
    t: &mut Trace,
    limit: usize,
    (step, delivery, units): (Call, Option<Call>, u32),
) -> Ended {
    polled_with(job, seen, t, limit, (step, delivery, units), |input| {
        if step == Call::StepUnshaped {
            Err(ShapeFailure::Unavailable)
        } else {
            Ok(DeterministicShaper::default().shape(&input.request()))
        }
    })
}

fn polled_with(
    job: &mut LayoutJob,
    seen: &Seen,
    t: &mut Trace,
    limit: usize,
    (step, delivery, units): (Call, Option<Call>, u32),
    mut shape: impl FnMut(&ShapeInput) -> Result<ShapedRun, ShapeFailure>,
) -> Ended {
    for taken in 1..=limit.min(POLLS) {
        let poll = t.read(step, || job.step(&mut Budget::new(units)));
        seen.name(t);
        if step == Call::Step && matches!(poll, Poll::Done(_) | Poll::Refused(_)) {
            t.also(Call::StepLast);
        }
        match poll {
            Poll::Done(_) => return Ended::Done(taken),
            Poll::Refused(_) => return Ended::Refused,
            Poll::Yielded => {}
            Poll::NeedsShaping(batch) => {
                let mut stale = false;
                for (ticket, input) in batch.requests {
                    let reply = shape(&input);
                    let delivered = match delivery {
                        Some(call) => t.read(call, || job.deliver_shaping(ticket, reply)),
                        None => job.deliver_shaping(ticket, reply),
                    };
                    stale |= delivered.is_err();
                }
                if stale {
                    return Ended::Cancelled;
                }
            }
        }
    }
    Ended::Stopped
}

fn layout(
    job: &mut LayoutJob,
    (root, solver, seen): (NodeKey, Solver, &Seen),
    width: i32,
    t: &mut Trace,
    limit: usize,
) -> Ended {
    match t.read(Call::Start, || job.start(root, space(width), solver)) {
        Ok(()) => polls(job, seen, t, limit, false),
        Err(_) => Ended::Refused,
    }
}

/// With no layout in flight, asks the job for one release and then polls it, until a
/// release finds nothing left. A poll of an idle job releases 256 times what the one
/// call does, so most of what is released here is released by the polls.
fn reclaim(job: &mut LayoutJob, t: &mut Trace) {
    while t.read(Call::Release, || job.drain_releases(1)) != 0 {
        t.read(Call::Step, || job.step(&mut Budget::new(1)));
        t.detail("idle");
    }
}

/// With no layout in flight, asks the job for one release at a time until nothing is
/// left: every release is a call of its own.
fn release(job: &mut LayoutJob, t: &mut Trace) {
    while t.read(Call::Release, || job.drain_releases(1)) != 0 {}
}

/// The accepted layout's longest list of lines, and a copy of it.
fn longest_lines(job: &LayoutJob) -> Option<(LinesId, Vec<LineRecord>)> {
    let arena = job.arena();
    let mut fragments = vec![job.accepted_root()?];
    let mut longest: Option<(LinesId, Rc<Vec<LineRecord>>)> = None;
    while let Some(id) = fragments.pop() {
        let fragment = arena.get(id);
        if let Some((id, lines)) = fragment.lines.map(|id| (id, arena.lines(id))) {
            if longest.as_ref().is_none_or(|l| l.1.len() < lines.len()) {
                longest = Some((id, lines));
            }
        }
        fragments.extend(fragment.children.iter().map(|child| child.fragment));
    }
    longest.map(|(id, lines)| (id, lines.to_vec()))
}

/// What a host reads of an accepted layout: the accessors, the two projections, the
/// job written out, and a list of lines offered to the arena again, a poll a call.
fn reads<O: std::borrow::Borrow<LayoutReleases>>(
    job: &mut LiveJob<SimpleTree, O>,
    target: NodeKey,
    t: &mut Trace,
) {
    t.read(Call::Accessors, || std::ptr::from_ref(job.releases()));
    t.read(Call::Accessors, || job.arena().fragment_count());
    t.read(Call::Accessors, || job.tree().contains(target));
    t.read(Call::Accessors, || job.accepted_root());
    t.read(Call::Accessors, || job.consecutive_cancellations());
    t.read(Call::Accessors, || job.queued_writes());
    t.read(Call::Accessors, || job.accepted_fragment(target));
    t.read(Call::Accessors, || job.accepted_child_layout(target));
    let plain = |_| PaintStyle {
        z_index: None,
        isolates: false,
    };
    let _ = t.read(Call::PaintOrder, || job.paint_order(plain));
    let viewport = LayoutSize {
        width: LayoutUnit::from_raw(390 * 64),
        height: LayoutUnit::from_raw(844 * 64),
    };
    let _ = t.read(Call::Sticky, || {
        job.sticky_constraints(viewport, LayoutPoint::default())
    });
    t.read(Call::StateText, || job.state_text());
    match longest_lines(job) {
        Some(lines) => offer(job, lines, (Call::InternLines, 1), t),
        None => t.skip(&[Call::InternLines], "the accepted layout holds no lines"),
    }
}

/// A list the arena holds, its lines offered again: the lookup made, and each of its
/// polls, read as `call` and offered `units`, until one answers, with that list.
pub fn offer(
    job: &LayoutJob,
    (held, lines): (LinesId, Vec<LineRecord>),
    (call, units): (Call, u32),
    t: &mut Trace,
) {
    let mut lookup = t.read(call, || LineIntern::of(lines));
    let id = loop {
        let poll = || job.arena().poll_lines(&mut lookup, &mut Budget::new(units));
        if let Some(id) = t.read(call, poll) {
            break id;
        }
    };
    assert_eq!(id, held, "the list is found again");
    job.arena().release_lines(id);
}

/// `offer`, with every poll of the lookup inside one bracket: what a call that
/// interned a list whole would read.
pub fn offer_whole(job: &LayoutJob, (held, lines): (LinesId, Vec<LineRecord>), t: &mut Trace) {
    let mut lookup = LineIntern::of(lines);
    let id = t.read(Call::InternLines, || loop {
        if let Some(id) = job.arena().poll_lines(&mut lookup, &mut Budget::new(1)) {
            break id;
        }
    });
    assert_eq!(id, held, "the list is found again");
    job.arena().release_lines(id);
}

/// A lookup of `lines` lines, each with a list of its own, dropped after its first poll,
/// and the arena it began in, polled for what the lookup left a charge's releases a call.
pub fn lookup_dropped(lines: usize, t: &mut Trace) {
    let range = LineTextRange {
        character: 'a',
        source: 0..1,
        position: LayoutPoint::default(),
        width: LayoutUnit::ZERO,
    };
    let line = |_| LineRecord {
        text_ranges: vec![range.clone()],
        ..Default::default()
    };
    let arena = FragmentArena::default();
    let mut lookup = LineIntern::of((0..lines).map(line).collect());
    let poll = || arena.poll_lines(&mut lookup, &mut Budget::new(1));
    assert!(t.read(Call::InternLines, poll).is_none());
    t.read(Call::Drop, || drop(lookup));
    let mut queue = arena.release_queue();
    while t.read(Call::Release, || queue.drain(RELEASE_PER_CHARGE)) != 0 {}
}

/// A job whose first root is laid out, and its longest list of lines.
pub fn accepted(world: World) -> (LayoutSession, (LinesId, Vec<LineRecord>)) {
    let (registry, seen) = registry(world.fallback);
    let mut job = LayoutReleases::default().into_job(1, 1, world.tree, registry);
    let at = (world.roots[0], world.solver, &*seen);
    let laid_out = layout(&mut job, at, 390, &mut Trace::unread(), usize::MAX);
    assert!(matches!(laid_out, Ended::Done(_)), "the world is laid out");
    let lines = longest_lines(&job).expect("the accepted layout holds lines");
    (job, lines)
}

/// A job that lays out the first root and is then read, each read a call.
pub fn read(world: World, t: &mut Trace) {
    let (root, target) = (world.roots[0], world.edits[0]);
    let (registry, seen) = registry(world.fallback);
    let owner = LayoutReleases::default();
    let mut job = owner.job(1, 1, world.tree, registry);
    let at = (root, world.solver, &*seen);
    match layout(&mut job, at, 390, &mut Trace::unread(), usize::MAX) {
        Ended::Done(_) => reads(&mut job, target, t),
        _ => t.skip(&Call::READS, "the world's layout is refused"),
    }
}

/// A job that lays out the first root twice with a write between, is cancelled part
/// of the way through eight more layouts, takes the world's queue of writes behind
/// another, and is dropped half way through a last one.
pub fn plain(world: World, t: &mut Trace) {
    let (root, target, queued) = (world.roots[0], world.edits[0], world.queued);
    let (registry, seen) = registry(world.fallback);
    let at = (root, world.solver, &*seen);
    let owner = t.read(Call::Owner, LayoutReleases::default);
    let mut job = t.read(Call::Job, || owner.job(1, 1, world.tree, registry));
    layout(&mut job, at, 390, t, usize::MAX);
    reclaim(&mut job, t);
    let _ = t.read(Call::Write, || job.write(move |tree| tree.touch(target)));
    let whole = match layout(&mut job, at, 430, t, usize::MAX) {
        Ended::Done(polls) => polls,
        _ => 2,
    };
    reclaim(&mut job, t);
    // Cancelled at each eighth of its polls and at nine tenths of them: what a frame
    // holds at that point is released by the calls that follow, a release a call after
    // the second and the sixth eighth and by the polls after the others.
    let parts = (1..8)
        .map(|eighth| whole * eighth / 8)
        .chain([whole * 9 / 10]);
    for (width, part) in (410..).zip(parts) {
        layout(&mut job, at, width, t, part.max(1));
        t.read(Call::Cancel, || job.cancel());
        match width {
            411 | 415 => release(&mut job, t),
            _ => reclaim(&mut job, t),
        }
    }
    // After two cancellations with no layout accepted between, a write waits behind
    // the layout in flight.
    for width in [395, 396] {
        layout(&mut job, at, width, t, 1);
        t.read(Call::Cancel, || job.cancel());
    }
    let mut in_flight = layout(&mut job, at, 397, t, 1) == Ended::Stopped;
    for _ in 0..queued {
        let _ = t.read(Call::Write, || job.write(move |tree| tree.touch(target)));
    }
    t.queued = job.queued_writes();
    // The host polls, and starts a layout whenever none is in flight, until one is
    // accepted with the queue empty.
    for _ in 0..queued + 8 {
        if !in_flight && layout(&mut job, at, 397, t, 0) == Ended::Refused {
            break;
        }
        in_flight = false;
        match polls(&mut job, &seen, t, usize::MAX, false) {
            Ended::Done(_) if job.queued_writes() == 0 => break,
            Ended::Refused => break,
            _ => {}
        }
    }
    reclaim(&mut job, t);
    layout(&mut job, at, 405, t, (whole / 2).max(1));
    t.read(Call::Drop, || drop(job));
    while !t.read(Call::OwnerStep, || owner.step(&mut Budget::new(1))) {}
    t.read(Call::OwnerDrop, || drop(owner));
}

/// An accepted layout's canonical tree, which holds nothing of the job it is of.
fn output(job: &LayoutJob) -> CanonicalTree {
    let mut tree = canonicalize_fragment_tree(job.arena(), job.accepted_root().unwrap());
    // The arena shares its lists of lines: one kept would be freed by no call after.
    for lines in &mut tree.lines {
        *lines = Rc::new(lines.to_vec());
    }
    tree
}

/// A job that lays out the first root once, each poll offered `units`, and is dropped,
/// its owner polled empty a unit a step: every call of one layout, and what the layout
/// gave where it was accepted.
pub fn once(world: World, units: u32, t: &mut Trace) -> Option<CanonicalTree> {
    let (registry, seen) = registry(world.fallback);
    let owner = t.read(Call::Owner, LayoutReleases::default);
    let mut job = t.read(Call::Job, || owner.job(1, 1, world.tree, registry));
    let (root, solver) = (world.roots[0], world.solver);
    let mut given = None;
    if t.read(Call::Start, || job.start(root, space(390), solver))
        .is_ok()
    {
        let read = (Call::Step, Some(Call::Reply), units);
        if let Ended::Done(_) = polled(&mut job, &seen, t, usize::MAX, read) {
            given = Some(output(&job));
        }
    }
    t.read(Call::Drop, || drop(job));
    while !t.read(Call::OwnerStep, || owner.step(&mut Budget::new(1))) {}
    t.read(Call::OwnerDrop, || drop(owner));
    given
}

/// What a cancellation after `polls` polls of a layout of `width` costs at the most: the
/// layout begun, cancelled there, and what it held given back a release a call, each
/// call read as `cancel` or `release`.
fn cancel_at(
    job: &mut LayoutJob,
    at: (NodeKey, Solver, &Seen),
    (width, polls): (i32, usize),
    (cancel, release): (Call, Call),
    t: &mut Trace,
) -> usize {
    layout(job, at, width, &mut Trace::unread(), polls.max(1));
    t.read(cancel, || job.cancel());
    let mut records = 0;
    while t.read(release, || job.drain_releases(1)) != 0 {
        records += 1;
    }
    records
}

/// A job that lays out the first root for `polls` polls, is cancelled there, gives
/// back what the layout held a release a call, and is dropped, its owner polled empty.
/// The most blocks of `size` bytes that one of those releases freed.
pub fn cancelled(world: World, polls: usize, size: usize, t: &mut Trace) -> usize {
    let (registry, seen) = registry(world.fallback);
    let owner = LayoutReleases::default();
    let mut job = owner.job(1, 1, world.tree, registry);
    let at = (world.roots[0], world.solver, &*seen);
    layout(&mut job, at, 390, &mut Trace::unread(), polls.max(1));
    t.read(Call::Cancel, || job.cancel());
    let (mut freed, mut waiting) = (0, super::resident::waiting(size));
    loop {
        let left = t.read(Call::Release, || job.drain_releases(1));
        let after = super::resident::waiting(size);
        freed = freed.max(after.saturating_sub(waiting));
        waiting = after;
        if left == 0 {
            break;
        }
    }
    t.read(Call::Drop, || drop(job));
    while !t.read(Call::OwnerStep, || owner.step(&mut Budget::new(1))) {}
    freed
}

/// A job that lays out the first root twice, and then begins a layout that is cancelled
/// after `polls` polls, where there are any, and gives back what that held a release a
/// call. The polls a layout takes, where the world's is not refused.
fn warm(world: World) -> Option<(LayoutSession, (NodeKey, Solver, Rc<Seen>), usize)> {
    let (registry, seen) = registry(world.fallback);
    let mut job = LayoutReleases::default().into_job(1, 1, world.tree, registry);
    let at = (world.roots[0], world.solver, &*seen);
    // The first layout leaves the job its shaped runs, so every layout after it takes
    // the polls the one read does.
    let mut whole = 0;
    for width in [390, 391] {
        let ended = layout(&mut job, at, width, &mut Trace::unread(), usize::MAX);
        let Ended::Done(polls) = ended else {
            return None;
        };
        whole = polls;
        reclaim(&mut job, &mut Trace::unread());
    }
    Some((job, (at.0, at.1, seen), whole))
}

fn cancelled_warm(world: World, polls: Option<usize>, t: &mut Trace) -> Option<usize> {
    let (mut job, (root, solver, seen), whole) = warm(world)?;
    if let Some(polls) = polls {
        let read = (Call::CancelPeak, Call::ReleasePeak);
        cancel_at(&mut job, (root, solver, &seen), (389, polls), read, t);
    }
    Some(whole)
}

/// Read both public release paths at the same cancellation as the direct drain.
pub fn public_release_at(build: &dyn Fn() -> World, polls: usize, t: &mut Trace) {
    let (mut job, (root, solver, seen), _) = warm(build()).expect("warm layout");
    let read = (Call::CancelPeak, Call::ReleasePeak);
    let records = cancel_at(&mut job, (root, solver, &seen), (389, polls), read, t);
    assert!(records > 0, "the cancelled layout had no release work");
    drop(job);

    for owner in [false, true] {
        let (mut job, (root, solver, seen), _) = warm(build()).expect("warm layout");
        let at = (root, solver, &*seen);
        assert!(matches!(
            layout(&mut job, at, 389, &mut Trace::unread(), polls.max(1)),
            Ended::Stopped
        ));
        t.read(Call::CancelPeak, || job.cancel());
        if owner {
            let releases = t.read(Call::Retire, || job.retire());
            while !t.read(Call::OwnerStep, || releases.step(&mut Budget::new(1))) {}
            t.read(Call::OwnerDrop, || drop(releases));
        } else {
            for _ in 0..records.div_ceil(RELEASE_PER_CHARGE) {
                let mut unit = Budget::new(1);
                assert!(matches!(
                    t.read(Call::Step, || job.step(&mut unit)),
                    Poll::Yielded
                ));
                assert_eq!(unit.spent, 1);
            }
            assert_eq!(job.drain_releases(1), 0, "job release is unfinished");
        }
    }
}

/// A layout cancelled where its cancellation costs most, and what it held given back
/// a release a call. `peak` is the number of polls after which that is, searched for
/// once in a world at a size, by the pass that finds it empty: the layout is cancelled
/// after each sixteenth of the polls a whole layout takes, and then at each sixty-fourth
/// about the dearest of those. A candidate is the script read, in a world of its own,
/// and is judged as that is (`thrice`); one that reads near the dearest before it is no
/// dearer, so that the noise of a reading does not choose between two. A frame is one
/// release however much it holds, so a list a frame frees whole when it is cancelled is
/// read here at its longest.
pub fn peaked(world: World, again: &dyn Fn() -> World, peak: &Cell<Option<usize>>, t: &mut Trace) {
    if peak.get().is_none() {
        let Some(whole) = cancelled_warm(again(), None, &mut Trace::unread()) else {
            let calls = [Call::CancelPeak, Call::ReleasePeak];
            return t.skip(&calls, "the world's layout is refused");
        };
        let dearest = |candidates: &mut dyn Iterator<Item = usize>| {
            let mut best = (1, 0);
            for polls in candidates {
                let calls = super::thrice(|t| {
                    cancelled_warm(again(), Some(polls), t);
                });
                let read = calls.iter().map(|call| call.1).max().unwrap_or(0);
                if read > best.1 && !super::table::near(read, best.1) {
                    best = (polls, read);
                }
            }
            best.0
        };
        let first = dearest(&mut (1..16).map(|part| whole * part / 16));
        let near = |part: isize| first.saturating_add_signed(whole as isize * part / 64);
        peak.set(Some(dearest(&mut (-3..=3).map(near))));
    }
    cancelled_warm(world, peak.get(), t);
}

/// A job whose every shaping reply is a failure: the paragraph is laid out from runs
/// the job makes itself.
pub fn failed(world: World, t: &mut Trace) {
    failed_layout(world, t);
}

pub fn failed_layout(world: World, t: &mut Trace) -> bool {
    let (registry, seen) = registry(world.fallback);
    let owner = LayoutReleases::default();
    let mut job = owner.job(1, 1, world.tree, registry);
    let (root, solver) = (world.roots[0], world.solver);
    let accepted = t
        .read(Call::Start, || job.start(root, space(390), solver))
        .is_ok()
        && matches!(polls(&mut job, &seen, t, usize::MAX, true), Ended::Done(_));
    t.read(Call::Drop, || drop(job));
    while !t.read(Call::OwnerStep, || owner.step(&mut Budget::new(1))) {}
    t.read(Call::OwnerDrop, || drop(owner));
    accepted
}

pub const FAILED_LINE_SUFFIX: &str = " tail";

pub fn failed_line(word: usize, t: &mut Trace) {
    let mut world = shifted(1);
    let text = format!("{}{FAILED_LINE_SUFFIX}", "a".repeat(word));
    world.tree.set_text(world.edits[0], text);
    let (registry, seen) = registry(false);
    let owner = LayoutReleases::default();
    let mut job = owner.job(1, 1, world.tree, registry);
    t.read(Call::Start, || {
        job.start(world.roots[0], space(390), world.solver)
    })
    .unwrap();
    let mut failed = 0;
    let ended = polled_with(
        &mut job,
        &seen,
        t,
        usize::MAX,
        (Call::StepUnshaped, Some(Call::ReplyFailed), 1),
        |input| {
            if input.target == (0..word) {
                failed += 1;
                return Err(ShapeFailure::Unavailable);
            }
            let mut run = DeterministicShaper::default().shape(&input.request());
            run.unsafe_to_break = None;
            run.unsafe_to_concat = None;
            Ok(run)
        },
    );
    assert!(matches!(ended, Ended::Done(_)));
    assert_eq!(failed, 1);
    t.read(Call::Drop, || drop(job));
    while !t.read(Call::OwnerStep, || owner.step(&mut Budget::new(1))) {}
    t.read(Call::OwnerDrop, || drop(owner));
}

/// A job whose every call is offered a large budget: one layout, its longest list of
/// lines offered to the arena again, and the job dropped, its owner polled. A call that
/// takes every charge it is offered reads here as the whole of what it does.
pub fn whole(world: World, t: &mut Trace) {
    let (registry, seen) = registry(world.fallback);
    let owner = LayoutReleases::default();
    let mut job = owner.job(1, 1, world.tree, registry);
    let (root, solver) = (world.roots[0], world.solver);
    // The replies between two polls are the plain job's, and are not read again.
    let read = (Call::StepWhole, None, u32::MAX);
    let started = job.start(root, space(390), solver).is_ok();
    let done = started && {
        let ended = polled(&mut job, &seen, t, usize::MAX, read);
        matches!(ended, Ended::Done(_))
    };
    match done.then(|| longest_lines(&job)).flatten() {
        Some(lines) => offer(&job, lines, (Call::InternLinesWhole, u32::MAX), t),
        None => t.skip(
            &[Call::InternLinesWhole],
            "the accepted layout holds no lines",
        ),
    }
    drop(job);
    while !t.read(Call::OwnerStepWhole, || {
        owner.step(&mut Budget::new(u32::MAX))
    }) {}
}

/// The edit a kept job's turn makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// None: the first layout is the turn read.
    First,
    SetStyle,
    SetSharedStyle,
    SetText,
    SetLeaf,
    Insert,
    InsertShared,
    Reparent,
    Remove,
    MarkDirty,
    InternCalc,
}
impl Kind {
    /// Each kind with the name of its script, and of that script with every call
    /// offered a large budget.
    pub const ALL: [(Kind, &'static str, &'static str); 11] = [
        (Kind::First, "kept:first-layout", "whole:first-layout"),
        (Kind::SetStyle, "kept:txn_set_style", "whole:txn_set_style"),
        (
            Kind::SetSharedStyle,
            "kept:txn_set_shared_style",
            "whole:txn_set_shared_style",
        ),
        (Kind::SetText, "kept:txn_set_text", "whole:txn_set_text"),
        (Kind::SetLeaf, "kept:txn_set_leaf", "whole:txn_set_leaf"),
        (Kind::Insert, "kept:txn_insert", "whole:txn_insert"),
        (
            Kind::InsertShared,
            "kept:txn_insert_shared",
            "whole:txn_insert_shared",
        ),
        (Kind::Reparent, "kept:txn_reparent", "whole:txn_reparent"),
        (Kind::Remove, "kept:txn_remove", "whole:txn_remove"),
        (Kind::MarkDirty, "kept:mark_dirty", "whole:mark_dirty"),
        (Kind::InternCalc, "kept:intern_calc", "whole:intern_calc"),
    ];
}

type Roots = [(NodeKey, ConstraintSpace, Solver)];

/// One revalidation: the call that makes it, each poll, and its drop, after `limit`
/// polls where it has not answered by then. The polls taken, where it answered. A poll
/// is offered a unit, and the one that ends the revalidation is read as that too; or,
/// `whole`, each is offered a large budget and only the polls are read.
fn flush(
    job: &mut LayoutJob,
    (roots, seen, whole): (&Roots, &Seen, bool),
    t: &mut Trace,
    limit: usize,
) -> Option<usize> {
    let slices = LayoutCheckpoints::default();
    let (units, poll) = match whole {
        true => (u32::MAX, Call::RevalidatePollWhole),
        false => (1, Call::RevalidatePoll),
    };
    let mut quiet = Trace::unread();
    let around = if whole { &mut quiet } else { &mut *t };
    let mut work = around.read(Call::Revalidate, || {
        job.txn_revalidate_roots(roots, &slices)
    });
    let mut taken = 0;
    let answer = loop {
        if taken == limit {
            break None;
        }
        taken += 1;
        let poll = t.read(poll, || slices.poll(work.as_mut(), &mut Budget::new(units)));
        seen.name(t);
        if let std::task::Poll::Ready(answer) = poll {
            if !whole {
                t.also(Call::RevalidateLast);
            }
            break Some(answer);
        }
    };
    let around = if whole { &mut quiet } else { &mut *t };
    around.read(Call::RevalidateDrop, || drop(work));
    let laid_out = answer?.ok()?;
    seen.questions.set(laid_out.child_questions);
    Some(taken)
}

/// A turn ended, committed or rolled back a unit a call, the call that ends it read as
/// that too; or, `whole`, each call offered a large budget.
fn end(job: &mut LayoutJob, t: &mut Trace, commit: bool, whole: bool) {
    let units = if whole { u32::MAX } else { 1 };
    let (call, last) = match (commit, whole) {
        (true, false) => (Call::Commit, Some(Call::CommitLast)),
        (false, false) => (Call::Rollback, Some(Call::RollbackLast)),
        (true, true) => (Call::CommitWhole, None),
        (false, true) => (Call::RollbackWhole, None),
    };
    loop {
        let done = t.read(call, || match commit {
            true => job.commit_txn(&mut Budget::new(units)),
            false => job.rollback_txn(&mut Budget::new(units)).is_some(),
        });
        if done {
            return last.into_iter().for_each(|last| t.also(last));
        }
    }
}

/// The edits of one turn. `turn` varies what is written, so that a turn after a
/// rollback or a commit still changes each box.
fn edit(job: &mut LayoutJob, kind: Kind, world: &Handles, t: &mut Trace, turn: usize) {
    let varied = turn as f32;
    match kind {
        Kind::First => {}
        Kind::SetStyle | Kind::SetSharedStyle => {
            for &node in &world.edits {
                let mut style = job.tree().style(node).clone();
                style.padding[0] = LengthValue::Px(7. + varied);
                if kind == Kind::SetStyle {
                    t.read(Call::SetStyle, || job.txn_set_style(node, style));
                } else {
                    let style = Rc::new(style);
                    t.read(Call::SetSharedStyle, || {
                        job.txn_set_shared_style(node, style)
                    });
                }
            }
        }
        Kind::SetText => {
            for &node in &world.edits {
                // Equal to the text held but for its last character.
                let mut text = job.tree().text(node).to_string();
                text.pop();
                text.push(world.endings[turn % 3]);
                t.read(Call::SetText, || job.txn_set_text(node, text));
            }
        }
        Kind::SetLeaf => {
            for &node in &world.edits {
                if !job.tree().children(node).is_empty() {
                    t.skip(&[Call::SetLeaf], "the box edited has children");
                    continue;
                }
                let source = match world.tall {
                    true => leaf_of(10, 20 + turn as i32),
                    false => leaf(20 + turn as i32),
                };
                t.read(Call::SetLeaf, || job.txn_set_leaf(node, Some(source)));
            }
        }
        Kind::Insert => {
            for _ in 0..world.inserts.1 {
                let style = sized(3., 4.);
                t.read(Call::Insert, || {
                    job.txn_insert(Some(world.inserts.0), style)
                });
            }
        }
        Kind::InsertShared => {
            let shared = Rc::new(sized(3., 4.));
            for _ in 0..world.inserts.1 {
                let style = shared.clone();
                t.read(Call::InsertShared, || {
                    job.txn_insert_shared(Some(world.inserts.0), style)
                });
            }
        }
        Kind::Reparent => {
            let (node, parent, index) = world.mover;
            t.read(Call::Reparent, || job.txn_reparent(node, parent, index));
        }
        Kind::Remove => {
            let node = world.edits[0];
            t.read(Call::RemoveBegin, || job.txn_remove_begin(node));
            while !t.read(Call::RemoveStep, || job.txn_remove_step()) {}
        }
        Kind::MarkDirty => {
            for &node in &world.edits {
                t.read(Call::MarkDirty, || job.mark_dirty(node));
            }
        }
        Kind::InternCalc => {
            let value = CalcExpression {
                px: -1. - f64::from(varied),
                fraction: 0.25,
                ..Default::default()
            };
            t.read(Call::InternCalc, || job.intern_calc(value));
        }
    }
}

struct Handles {
    tall: bool,
    edits: Vec<NodeKey>,
    mover: (NodeKey, NodeKey, usize),
    inserts: (NodeKey, usize),
    /// The last character a turn's text write puts in place of the held one's, by turn.
    endings: [char; 3],
}

/// Visible endings, so a text written ends in a character that renders.
const VISIBLE: [char; 3] = ['y', 'z', 'w'];

/// What a kept job's turns did with the layouts their boxes kept.
#[derive(Default)]
pub struct Kept {
    /// The polls a frame waited in before it was laid out from its kept layout.
    pub waits: u32,
    /// The frames that took one to lay out from, each in a turn that was answered.
    pub resumed: u32,
    /// The questions that turn asked of children: a frame that took what its box kept and
    /// then laid it out whole asks one a child.
    pub questions: u32,
    /// Whether a turn that is not dropped was refused, and rolled back as it began.
    pub refused: bool,
}
impl Kept {
    /// Takes what a turn that is not dropped did with them, as its frames tell it.
    fn answered(&mut self, seen: &Seen, answered: bool) {
        let (_, waits, resumed) = seen.offered.take();
        self.refused |= !answered;
        if answered {
            (self.waits, self.resumed) = (self.waits + waits, self.resumed + resumed);
            self.questions = seen.questions.get();
        }
    }
}

/// A job kept across turns. Its first layout is a turn of its own, read where `kind`
/// is `First`. Then three turns make the same edits: one flushed and rolled back, one
/// whose flush is dropped half way and which is rolled back, one flushed and committed.
pub fn kept(world: World, kind: Kind, t: &mut Trace) {
    turns(world, kind, false, VISIBLE, t);
}

/// `kept` of text writes whose turns each write the text held with `ending` last.
pub fn kept_writing(world: World, ending: char, t: &mut Trace) {
    turns(world, Kind::SetText, false, [ending; 3], t);
}

pub fn wide_undo(world: World, t: &mut Trace) {
    let (registry, _) = registry(world.fallback);
    let mut job = LayoutReleases::default().into_job(1, 1, world.tree, registry);
    let (child, parent, target) = world.mover;
    let before = job.tree().children(parent).to_vec();
    assert_eq!(before[0], child);

    job.begin_txn();
    t.read(Call::RemoveBegin, || job.txn_remove_begin(child));
    while !t.read(Call::RemoveStep, || job.txn_remove_step()) {}
    assert_eq!(job.tree().children(parent), &before[1..]);
    end(&mut job, t, false, false);
    assert_eq!(job.tree().children(parent), before);

    job.begin_txn();
    t.read(Call::Reparent, || job.txn_reparent(child, parent, target));
    assert_eq!(job.tree().child_index(child), Some(target));
    end(&mut job, t, false, false);
    assert_eq!(job.tree().children(parent), before);
}

pub fn narrow_undo(depth: usize, t: &mut Trace) {
    let mut tree = SimpleTree::default();
    let roots = [(); 2].map(|()| tree.insert(None, sized(3., 4.)));
    let tips = roots.map(|mut parent| {
        for _ in 1..depth {
            parent = tree.insert(Some(parent), sized(3., 4.));
        }
        parent
    });
    let mut refusing = sized(3., 4.);
    refusing.writing.mode = WritingMode::SidewaysRl;
    let leaf = tree.insert(Some(tips[0]), refusing);
    let mut job = LayoutReleases::default().into_job(1, 1, tree, solvers());
    job.begin_txn();
    for i in 0..32 {
        job.txn_reparent(leaf, tips[1 - i % 2], 0);
    }
    end(&mut job, t, false, false);
    assert_eq!(job.tree().parent(leaf), Some(tips[0]));
    assert_eq!(
        job.tree().check_subtree(roots[0]),
        Err(LayoutRefusal::UnsupportedWritingMode)
    );
    assert_eq!(job.tree().check_subtree(roots[1]), Ok(()));
}

pub fn refusal(world: World, t: &mut Trace) -> LayoutRefusal {
    let (registry, _) = registry(world.fallback);
    let mut job = LayoutReleases::default().into_job(1, 1, world.tree, registry);
    let roots = [(world.roots[0], space(390), world.solver)];
    let slices = LayoutCheckpoints::default();
    job.begin_txn();
    let mut work = job.txn_revalidate_roots(&roots, &slices);
    let refusal = loop {
        let polled = t.read(Call::RevalidatePoll, || {
            slices.poll(work.as_mut(), &mut Budget::new(1))
        });
        if let std::task::Poll::Ready(result) = polled {
            break result.err().expect("the fixture must refuse");
        }
    };
    drop(work);
    end(&mut job, t, false, false);
    refusal
}

/// `kept`, and what its first turn did with the layouts its boxes kept.
pub fn resumed(world: World, kind: Kind, t: &mut Trace) -> Kept {
    turns(world, kind, false, VISIBLE, t)
}

/// `kept`, every poll of a revalidation and every call that ends a turn offered a
/// large budget, and only those read: the first layout where `kind` is `First`, and
/// otherwise the edits in a turn flushed and rolled back and in one flushed and
/// committed.
pub fn kept_whole(world: World, kind: Kind, t: &mut Trace) {
    turns(world, kind, true, VISIBLE, t);
}

fn turns(world: World, kind: Kind, whole: bool, endings: [char; 3], t: &mut Trace) -> Kept {
    let handles = Handles {
        tall: world.tall,
        edits: world.edits,
        mover: world.mover,
        inserts: world.inserts,
        endings,
    };
    let roots = world.roots.iter();
    let roots: Vec<_> = roots.map(|&r| (r, space(390), world.solver)).collect();
    let (registry, seen) = registry(world.fallback);
    let roots = (&roots[..], &*seen, whole);
    let owner = LayoutReleases::default();
    let mut unread = Trace::unread();
    // Only the polls and the calls that end a turn are read of a job offered a large
    // budget: its other calls are the kept job's.
    let mut job = match whole {
        true => owner.into_job(1, 1, world.tree, registry),
        false => t.read(Call::IntoJob, || owner.into_job(1, 1, world.tree, registry)),
    };
    let first = if kind == Kind::First {
        &mut *t
    } else {
        &mut unread
    };
    match whole {
        true => job.begin_txn(),
        false => first.read(Call::Begin, || job.begin_txn()),
    }
    let laid_out = flush(&mut job, roots, first, usize::MAX).is_some();
    end(&mut job, first, laid_out, whole);
    if !laid_out {
        let calls = [Call::Commit, Call::CommitLast, Call::CommitWhole];
        t.skip(&calls, "the world's layout is refused");
    }
    if laid_out && !world.prelude.is_empty() {
        job.begin_txn();
        for &node in &world.prelude {
            job.txn_set_leaf(node, Some(leaf(12)));
        }
        let held = flush(&mut job, roots, &mut unread, usize::MAX);
        assert!(
            held.is_some(),
            "the turn the world is prepared by is laid out"
        );
        end(&mut job, &mut unread, true, whole);
    }
    // What the turns that follow are offered is the edits', not the ones that prepare them.
    seen.offered.take();
    let mut kept = Kept::default();
    if kind != Kind::First && whole {
        for (turn, commit) in [(0, false), (2, true)] {
            job.begin_txn();
            edit(&mut job, kind, &handles, &mut unread, turn);
            let flushed = flush(&mut job, roots, t, usize::MAX).is_some();
            kept.refused |= !flushed;
            end(&mut job, t, commit && flushed, whole);
        }
    } else if kind != Kind::First {
        t.read(Call::Begin, || job.begin_txn());
        edit(&mut job, kind, &handles, t, 0);
        let flushed = flush(&mut job, roots, t, usize::MAX);
        kept.answered(&seen, flushed.is_some());
        let polls = flushed.unwrap_or(2);
        end(&mut job, t, false, false);
        t.read(Call::Begin, || job.begin_txn());
        edit(&mut job, kind, &handles, t, 1);
        flush(&mut job, roots, t, polls / 2);
        end(&mut job, t, false, false);
        t.read(Call::Begin, || job.begin_txn());
        edit(&mut job, kind, &handles, t, 2);
        let flushed = flush(&mut job, roots, t, usize::MAX).is_some();
        kept.refused |= !flushed;
        end(&mut job, t, flushed, false);
    }
    if whole {
        let owner = job.retire();
        while !owner.step(&mut Budget::new(u32::MAX)) {}
        return kept;
    }
    let owner = t.read(Call::Retire, || job.retire());
    while !t.read(Call::OwnerStep, || owner.step(&mut Budget::new(1))) {}
    t.read(Call::OwnerDrop, || drop(owner));
    kept
}

/// A kept job retired with a revalidation of an edit dropped behind it, `kept` polls of
/// it made or, where that is `None`, all but the one that would have answered: the
/// retirement and each step of its owner. The steps.
pub fn abandoned(world: World, kind: Kind, kept: Option<usize>, t: &mut Trace) -> usize {
    let handles = Handles {
        tall: world.tall,
        edits: world.edits,
        mover: world.mover,
        inserts: world.inserts,
        endings: VISIBLE,
    };
    let roots = world.roots.iter();
    let roots: Vec<_> = roots.map(|&r| (r, space(390), world.solver)).collect();
    let (registry, seen) = registry(world.fallback);
    let roots = (&roots[..], &*seen, false);
    let mut unread = Trace::unread();
    let mut job = LayoutReleases::default().into_job(1, 1, world.tree, registry);
    job.begin_txn();
    let laid_out = flush(&mut job, roots, &mut unread, usize::MAX);
    assert!(laid_out.is_some(), "the world is laid out");
    end(&mut job, &mut unread, true, false);
    // The turn rolled back tells the polls that the same turn takes again.
    job.begin_txn();
    edit(&mut job, kind, &handles, &mut unread, 0);
    let polls = flush(&mut job, roots, &mut unread, usize::MAX).expect("the turn is laid out");
    end(&mut job, &mut unread, false, false);
    job.begin_txn();
    edit(&mut job, kind, &handles, &mut unread, 0);
    let answered = flush(&mut job, roots, &mut unread, kept.unwrap_or(polls - 1));
    assert!(answered.is_none(), "the revalidation has not answered");
    let owner = t.read(Call::Retire, || job.retire());
    let mut steps = 1;
    while !t.read(Call::OwnerStep, || owner.step(&mut Budget::new(1))) {
        steps += 1;
    }
    steps
}

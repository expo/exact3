//! `1186/bounded-runs`: the longest run of retired instructions between two returns of
//! the layout job interface to its caller (LLP 1186 §3.2, §3.3), on fifteen trees of
//! one size each. How a call's run grows along each size of its input is the growth
//! matrix's question (`engine/core-layout/tests/growth.rs`), which is the property's
//! instrument; this file keeps what the matrix does not read: every call bracketed on
//! real trees, on four passes and a cold one, each judged on every reading.
//!
//! A poll with one unit of budget returns at the next checkpoint, so the instructions of
//! one such poll are one run, and so is every other call a host makes on a job, none of
//! which it can interrupt: `new`, `start`, `write`, a shaping reply, `cancel`, one
//! release asked of the job, its drop, each poll of its retirement and the drop of the
//! owner once drained; and, on a job kept across turns, the opening of a transaction,
//! an edit, a call that removes a box and a step of its commit or rollback. Each tree
//! is laid out at 390 px and then at 430 px, a unit a poll, with a write between the
//! layouts and a kept job's turn after them, and a bracket of `engine/cost`'s counter
//! around every such call. A poll of a kept job's revalidation and a transaction over
//! the list's boxes are read by the endings. The host's shaping call runs outside the
//! brackets. A frame of each solver is wrapped to name the box it steps, so a run is
//! attributed to a solver, a question and a box; a poll that steps no frame is the
//! receipt's diff once the root has answered, validation after a reply, or reclamation.
//!
//! The property excludes four things, and this file judges none of them as its own: the
//! host's shaping; the drop of a release owner with work still queued, which frees the
//! whole queue in one call and is read with the core's turns
//! (`engine/core-layout/tests/bounded_runs`, `1190/bounded-turns`); a panic unwinding
//! through a job, which is the runtime's unwinder (the tests named `unwind` read it and
//! hold it to the same figure, the property's command skips them and the hourly unit
//! runs them); and column cutting. The destructor of a job is in the property whoever
//! calls it, an unwind included.
//!
//! A run is read four times and judged on each undisturbed reading, since the bound is
//! on the longest run a host meets: it is past the bound when one such reading is. A run
//! past it is excused only by the entry of `awaited.toml` that names that run.
//!
//! A reading carries its disturbance marker: the system time billed to the process
//! inside the same bracket, from the two records that give the instructions. The counter
//! bills the kernel's work on a page to the bracket that touches it, and that work
//! shows as system time. A bracket's own system time is the least any pass shows, and a
//! reading more than `DISTURBED` above it is disturbed. A disturbed reading is neither
//! judged nor excused: the tree is read again, up to `REREADS` times, until every
//! bracket has `UNDISTURBED` undisturbed readings, and a bracket that cannot have them
//! fails as `UNQUIET`, which says the machine was not quiet and judges no bound. A run's
//! own instructions are spent in user mode and leave the marker as it was, so a run
//! whose own cost varies between passes is judged on its dear reading.
//!
//! The counter exists on macOS, and the bound is stated for arm64, so the file compiles
//! only there.
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[allow(dead_code)]
#[path = "../../../engine/core-cost/src/harness/counter.rs"]
mod counter;
#[path = "../../../engine/core-cost/src/harness/resident.rs"]
mod resident;

use exact_layout::*;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// LLP 1186 §3.3, "Longest run".
const BOUND: u64 = 1_000_000;
/// What an awaited run may exceed its recorded reading by. Two readings of one tree
/// differ: a table's growth moves its entries under another hash seed.
const NOISE: f64 = 0.05;
/// The readings of each run.
const READINGS: usize = 4;
/// The passes a tree may be read again for a bracket short of undisturbed readings.
const REREADS: usize = 4;
/// The passes of one tree at most: its readings, and one cold pass.
const PASSES: usize = READINGS + REREADS + 1;
/// The variable that makes this process the reader of one cold pass: the tree, the
/// seed, the polls before a cancellation and the file its readings go to.
const COLD: &str = "EXACT_BOUNDED_RUNS_COLD";
/// The undisturbed readings a bracket is judged on, at least.
const UNDISTURBED: usize = 2;
/// Runs past the bound, each with where its checkpoint is missing and what closes it.
const AWAITED: &str = include_str!("../awaited.toml");

#[path = "bounded_runs/calibration.rs"]
mod calibration;
#[path = "bounded_runs/trees.rs"]
mod trees;
use trees::{block, build, Tree};

/// What a run was spent in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Site {
    /// `LayoutReleases::job`.
    New,
    /// `LayoutJob::start`, which applies the queued writes and asks the root question.
    Start,
    /// `LayoutJob::write`.
    Write,
    /// A solver's frame for a layout, measure or intrinsic question.
    Frame(&'static str, &'static str),
    /// A poll that stepped no frame after the root answered: the receipt's diff.
    Diff,
    /// A shaping reply delivered to the job.
    Reply,
    /// A poll between host delivery and the solver's next step.
    PostReply,
    /// A poll that stepped no frame, before the root answered or while idle.
    Reclamation,
    /// `cancel`.
    Cancel,
    /// One release asked of the job outside a poll (`drain_releases(1)`).
    Release,
    /// The job's actual destructor, including the transfer of its remaining work.
    Drop,
    /// A poll of the host's queue after the job has been dropped.
    Retirement,
    /// The final drop of the host's drained queue.
    OwnerDrop,
    /// `begin_txn`, which opens a turn of a job kept across layouts.
    Begin,
    /// An edit made inside a transaction (`txn_set_style`).
    Edit,
    /// One call of a box's removal: `txn_remove_begin` or a `txn_remove_step`.
    Unmount,
    /// One step of a transaction's rollback.
    Rollback,
    /// One step of a transaction's commit.
    Commit,
}
impl std::fmt::Display for Site {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Site::New => f.write_str("new"),
            Site::Start => f.write_str("start"),
            Site::Write => f.write_str("write"),
            Site::Frame(solver, question) => write!(f, "{solver}.{question}"),
            Site::Diff => f.write_str("diff"),
            Site::Reply => f.write_str("reply"),
            Site::PostReply => f.write_str("post-reply"),
            Site::Reclamation => f.write_str("reclamation"),
            Site::Cancel => f.write_str("cancel"),
            Site::Release => f.write_str("release"),
            Site::Drop => f.write_str("drop"),
            Site::Retirement => f.write_str("retirement"),
            Site::OwnerDrop => f.write_str("owner-drop"),
            Site::Begin => f.write_str("begin"),
            Site::Edit => f.write_str("edit"),
            Site::Unmount => f.write_str("unmount"),
            Site::Rollback => f.write_str("rollback"),
            Site::Commit => f.write_str("commit"),
        }
    }
}
fn solver_name(solver: Solver) -> &'static str {
    match solver {
        Solver::Block => "block",
        Solver::Flex => "flex",
        Solver::Grid => "grid",
        Solver::Table => "table",
        Solver::Sticky => "sticky",
        Solver::Columns => "columns",
        Solver::Shapes => "shapes",
        Solver::Balance => "balance",
    }
}

/// The frame the current poll stepped, and how many frames are on the job's stack.
#[derive(Default)]
struct Seen {
    frame: Cell<Option<(Site, NodeKey)>>,
    depth: Cell<usize>,
    /// A seeded defect: a frame dropped from now on costs 6,000,000 instructions.
    costly_drop: Cell<bool>,
}

/// Names the frame a poll steps, and steps it.
struct Named {
    inner: Box<dyn SolverFrame>,
    site: Site,
    node: NodeKey,
    seen: Rc<Seen>,
}
impl SolverFrame for Named {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        self.seen.frame.set(Some((self.site, self.node)));
        let next = self.inner.step(ctx, budget);
        if matches!(next, FrameStep::Finish(_) | FrameStep::Refuse(_)) {
            self.seen.depth.set(self.seen.depth.get() - 1);
        }
        next
    }
}

impl Drop for Named {
    fn drop(&mut self) {
        if self.seen.costly_drop.get() {
            burn();
        }
    }
}

/// 6,000,000 instructions of the caller's own, in user mode.
fn burn() {
    let mut n = 0u64;
    for i in 0..1_000_000u64 {
        n = std::hint::black_box(n ^ i);
    }
}

/// Kernel work the caller did not ask for on other passes: `pages` of a fresh mapping,
/// each written once, then unmapped.
fn fault(pages: usize) {
    const PAGE: usize = 1 << 14;
    let (len, access) = (pages * PAGE, libc::PROT_READ | libc::PROT_WRITE);
    let flags = libc::MAP_PRIVATE | libc::MAP_ANON;
    unsafe {
        let at = libc::mmap(std::ptr::null_mut(), len, access, flags, -1, 0);
        assert_ne!(at, libc::MAP_FAILED, "mmap");
        for page in (0..len).step_by(PAGE) {
            at.cast::<u8>().add(page).write_volatile(1);
        }
        assert_eq!(libc::munmap(at, len), 0, "munmap");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seed {
    None,
    /// Frames with their checkpoints removed.
    Unyielding,
    /// Frames that are costly to drop once their job is cancelled: each release that
    /// reclaims the cancelled layout drops one.
    Release,
    /// The same frames, dropped with the job: nothing is reclaimed first.
    Drop,
    /// A root frame whose first step costs 6,000,000 instructions of its own.
    Costly,
    /// A root frame whose first step faults on 512 fresh pages.
    Faulting,
    /// A root frame whose first step costs 6,000,000 instructions of its own and faults
    /// on 32 fresh pages: system time in which the kernel cannot have retired them.
    Both,
    /// A root frame whose first step costs 6,000,000 instructions of its own in the
    /// first layout the process makes with this seed, and nothing after.
    First,
    /// `LayoutJob::start` with 6,000,000 instructions of its own before it asks.
    Starting,
}

const SEEDS: [Seed; 9] = [
    Seed::None,
    Seed::Unyielding,
    Seed::Release,
    Seed::Drop,
    Seed::Costly,
    Seed::Faulting,
    Seed::Both,
    Seed::First,
    Seed::Starting,
];

/// Spent once a process: a path only its first layout takes.
static FIRST: std::sync::Once = std::sync::Once::new();

/// A seeded root frame: its first step burns or faults, then it is the frame.
struct Rooted {
    inner: Box<dyn SolverFrame>,
    seed: Seed,
    stepped: bool,
}
impl SolverFrame for Rooted {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        if !std::mem::replace(&mut self.stepped, true) {
            match self.seed {
                Seed::Costly => burn(),
                Seed::First => FIRST.call_once(burn),
                Seed::Both => {
                    burn();
                    fault(32);
                }
                _ => fault(512),
            }
        }
        self.inner.step(ctx, budget)
    }
}

/// A frame with its checkpoints removed. It runs from one question, shaping request or
/// answer to the next under a budget of its own, for one charge.
struct Unyielding(Box<dyn SolverFrame>);
impl SolverFrame for Unyielding {
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
        if !budget.charge(1) {
            return FrameStep::Continue;
        }
        loop {
            match self.0.step(ctx, &mut Budget::new(u32::MAX)) {
                FrameStep::Continue => {}
                next => return next,
            }
        }
    }
}

fn solvers() -> SolverRegistry {
    let mut r = SolverRegistry::new(exact_layout_block::block_factory);
    exact_layout_flex::register_flex(&mut r);
    exact_layout_grid::register_grid(&mut r);
    r.balance = |_, kind| {
        let policy = exact_text::lines::BalancePolicy {
            select: exact_text_balance::search,
            max_lines: 6,
        };
        let frame = exact_layout_block::BlockFrame::new(kind);
        Ok(Box::new(frame.with_inline_policies(None, Some(policy))))
    };
    r
}

fn registry(seen: &Rc<Seen>, seed: Seed) -> SolverRegistry {
    let (inner, seen) = (solvers(), seen.clone());
    solvers().with_configured_factory(move |q| {
        let question = match q.kind {
            QuestionKind::Layout(_) => "layout",
            QuestionKind::Measure(_) => "measure",
            QuestionKind::Intrinsic(_) => "intrinsic",
        };
        Some((inner.factory(q.solver))(q.node, &q.kind).map(|frame| {
            let inner: Box<dyn SolverFrame> = match seed {
                Seed::Unyielding => Box::new(Unyielding(frame)),
                // A frame made with none on the stack is a layout's root.
                Seed::Costly | Seed::Faulting | Seed::Both | Seed::First
                    if seen.depth.get() == 0 =>
                {
                    Box::new(Rooted {
                        inner: frame,
                        seed,
                        stepped: false,
                    })
                }
                _ => frame,
            };
            seen.depth.set(seen.depth.get() + 1);
            Box::new(Named {
                inner,
                site: Site::Frame(solver_name(q.solver), question),
                node: q.node,
                seen: seen.clone(),
            }) as Box<dyn SolverFrame>
        }))
    })
}

fn space(width: i32) -> ConstraintSpace {
    ConstraintSpace::root(
        [
            Available::Definite(LayoutUnit::from_raw(width * 64)),
            Available::MaxContent,
        ],
        EnvRevision(1),
    )
}

/// One reading of one run: its instructions, and its disturbance marker, the system time
/// billed to the process inside the same bracket.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Sample {
    instructions: u64,
    system: u64,
    /// The largest block the bracket asked the allocator for, in bytes: the witness of a
    /// table that grew.
    asked: u64,
}

/// One bracket of the counter around `f`.
fn bracket<T>(f: impl FnOnce() -> T) -> (T, Sample) {
    resident::asked();
    let (value, cost, system) = counter::marked(f);
    let sample = Sample {
        instructions: cost.instructions,
        system,
        asked: resident::asked() as u64,
    };
    (value, sample)
}

/// One reading of one run, where it was spent and the box stepped.
type Raw = (Sample, Site, Option<NodeKey>);

struct Reading<'owner> {
    job: LiveJob<SimpleTree, &'owner LayoutReleases>,
    seen: Rc<Seen>,
    /// A layout is in flight.
    started: bool,
    after_reply: bool,
    runs: Vec<Raw>,
}
impl Reading<'_> {
    fn start(&mut self, root: NodeKey, width: i32, solver: Solver, seed: Seed) {
        let (started, cost) = bracket(|| {
            if seed == Seed::Starting {
                burn();
            }
            self.job.start(root, space(width), solver)
        });
        started.unwrap();
        self.runs.push((cost, Site::Start, None));
        self.started = true;
    }
    /// One poll of one unit.
    fn poll(&mut self) -> Poll {
        self.seen.frame.set(None);
        let answered = self.started && self.seen.depth.get() == 0;
        let (poll, cost) = bracket(|| self.job.step(&mut Budget::new(1)));
        let (site, node) = match self.seen.frame.take() {
            Some((site, node)) => {
                self.after_reply = false;
                (site, Some(node))
            }
            None if answered => (Site::Diff, None),
            None if self.started && self.after_reply => (Site::PostReply, None),
            None => (Site::Reclamation, None),
        };
        self.runs.push((cost, site, node));
        poll
    }
    /// Polls until the layout is accepted, or for `limit` polls; the polls taken.
    fn layout(&mut self, limit: usize) -> Option<usize> {
        for polls in 1..=limit {
            match self.poll() {
                Poll::Done(_) => {
                    self.started = false;
                    return Some(polls);
                }
                Poll::Refused(error) => panic!("layout refused: {error:?}"),
                Poll::Yielded => {}
                Poll::NeedsShaping(batch) => {
                    for (ticket, input) in batch.requests {
                        let shaped = DeterministicShaper::default().shape(&input.request());
                        let (reply, cost) =
                            bracket(|| self.job.deliver_shaping(ticket, Ok(shaped)));
                        reply.expect("the job takes its own ticket");
                        self.runs.push((cost, Site::Reply, None));
                        self.after_reply = true;
                    }
                }
            }
        }
        None
    }
    /// A turn of a job kept across layouts (§3.4), each call a run: a transaction that
    /// takes a box out a call at a time (the root's first child, or the root where it
    /// has none) and is rolled back a step at a time, which leaves the tree as it was;
    /// then one that restyles the root and is committed a step at a time.
    fn kept(&mut self, root: NodeKey) {
        let (job, runs) = (&mut self.job, &mut self.runs);
        let mut run = |site, cost| runs.push((cost, site, None));
        run(Site::Begin, bracket(|| job.begin_txn()).1);
        let gone = job.tree().children(root).first().copied().unwrap_or(root);
        run(Site::Unmount, bracket(|| job.txn_remove_begin(gone)).1);
        loop {
            let (done, cost) = bracket(|| job.txn_remove_step());
            run(Site::Unmount, cost);
            if done {
                break;
            }
        }
        loop {
            let (done, cost) = bracket(|| job.rollback_txn(&mut Budget::new(1)).is_some());
            run(Site::Rollback, cost);
            if done {
                break;
            }
        }
        run(Site::Begin, bracket(|| job.begin_txn()).1);
        let mut style = job.tree().style(root).clone();
        style.padding[0] = LengthValue::Px(7.);
        run(Site::Edit, bracket(|| job.txn_set_style(root, style)).1);
        loop {
            let (done, cost) = bracket(|| job.commit_txn(&mut Budget::new(1)));
            run(Site::Commit, cost);
            if done {
                break;
            }
        }
    }
    /// With no layout in flight, asks the job for one release and then polls it, until a
    /// release finds nothing left. The release is a run as the poll is.
    fn reclaim(&mut self) {
        loop {
            let (released, cost) = bracket(|| self.job.drain_releases(1));
            self.runs.push((cost, Site::Release, None));
            if released == 0 {
                break;
            }
            self.poll();
        }
    }
}

/// Every run of one tree, in order: its job's creation, its two layouts with a write
/// between them, its releases, a kept job's turn (`Reading::kept`) and its drop; where
/// the second layout begins; and the polls the second layout took. A job cancelled
/// after `cancel` polls of its second layout is read from its creation like any other.
/// The runs are written to `into`.
fn read(tree: Tree, seed: Seed, cancel: Option<usize>, into: Vec<Raw>) -> (Vec<Raw>, usize, usize) {
    // The kernel does not age wired memory, so it takes no page of the job's back.
    resident::WIRED.store(true, std::sync::atomic::Ordering::Relaxed);
    let (t, root, solver) = build(tree);
    let seen = Rc::new(Seen::default());
    let registry = registry(&seen, seed);
    let (releases, owner_cost) = bracket(LayoutReleases::default);
    let (job, cost) = bracket(|| releases.job(1, 1, t, registry));
    let mut r = Reading {
        job,
        seen,
        started: false,
        after_reply: false,
        runs: into,
    };
    r.runs.push((owner_cost, Site::New, None));
    r.runs.push((cost, Site::New, None));
    r.start(root, 390, solver, seed);
    r.layout(usize::MAX).unwrap();
    r.reclaim();
    // A write between the layouts, on every tree: the removal's takes its first child
    // out, and every other tree's touches its root. A long queue of writes is read
    // along its length by the growth matrix (`engine/core-layout/tests/growth.rs`).
    let (result, cost) = if tree == Tree::Removal {
        bracket(|| r.job.write(move |t| t.remove(t.children(root)[0])))
    } else {
        bracket(|| r.job.write(move |t| t.touch(root)))
    };
    assert_eq!(result, WriteDisposition::Applied);
    r.runs.push((cost, Site::Write, None));
    let second = r.runs.len();
    r.start(root, 430, solver, seed);
    let mut polls = cancel.unwrap_or(usize::MAX);
    if cancel.is_some() {
        let ended = r.layout(polls);
        assert!(ended.is_none(), "the layout ends before it is cancelled");
        r.seen
            .costly_drop
            .set(matches!(seed, Seed::Release | Seed::Drop));
        let ((), cost) = bracket(|| r.job.cancel());
        r.runs.push((cost, Site::Cancel, None));
        r.started = false;
        r.seen.depth.set(0);
    } else {
        polls = r.layout(polls).unwrap();
    }
    // The seeded drop reads a job dropped with its frames unreleased, so it makes no
    // turn that would release them. Every other reading releases what its layouts
    // left, makes a kept job's turn and releases what that left.
    if seed != Seed::Drop {
        r.reclaim();
        r.kept(root);
        r.reclaim();
    }
    let mut runs = std::mem::take(&mut r.runs);
    if seed == Seed::Drop {
        // Seed the synchronous destruction of the cancelled job in the drop bracket.
        let ((), cost) = bracket(|| {
            drop(r);
            while !releases.step(&mut Budget::new(1)) {}
        });
        runs.push((cost, Site::Drop, None));
    } else {
        let ((), cost) = bracket(|| drop(r));
        runs.push((cost, Site::Drop, None));
        loop {
            let (finished, cost) = bracket(|| releases.step(&mut Budget::new(1)));
            runs.push((cost, Site::Retirement, None));
            if finished {
                break;
            }
        }
        let ((), cost) = bracket(|| drop(releases));
        runs.push((cost, Site::OwnerDrop, None));
    }
    (runs, second, polls)
}

/// Which run of a tree: the layout it belongs to, where it was spent, the box stepped,
/// and its place among the runs of that layout at that site and box.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct At {
    pass: u8,
    site: Site,
    node: Option<u32>,
    step: usize,
}
impl std::fmt::Display for At {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} pass {}", self.site, self.pass)?;
        if let Some(node) = self.node {
            write!(f, " box {node}")?;
        }
        write!(f, " step {}", self.step)
    }
}

/// One run in each pass read. Each undisturbed reading is judged, so the dearest of
/// them decides.
#[derive(Clone, Copy, Debug)]
struct Run {
    at: At,
    readings: [Sample; PASSES],
    passes: usize,
    /// The bracket's own system time: the least any pass shows. It holds the kernel work
    /// the run asks for on every pass, which therefore disturbs no reading.
    own: u64,
    /// Whether the last reading is the cold pass.
    cold: bool,
    /// The runs of its layout at its frame and box that come after it.
    after: usize,
}
impl Run {
    /// Whether reading `r` holds system time its bracket does not show on every pass,
    /// beyond what an undisturbed reading may.
    fn disturbed(&self, r: usize) -> bool {
        let Sample {
            instructions,
            system,
            ..
        } = self.readings[r];
        calibration::disturbed(instructions, system, self.own)
    }
    /// The readings that show the run's instructions whole: the one at the bracket's own
    /// system time is among them.
    fn undisturbed(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.passes).filter(|r| !self.disturbed(*r))
    }
    /// Whether the bracket has the undisturbed readings that give its figure.
    fn quiet(&self) -> bool {
        self.undisturbed().count() >= UNDISTURBED
    }
    /// The least reading `r` can hold of the run's own instructions: the reading less the
    /// most the kernel can have retired in its system time above the bracket's own. At
    /// the bracket's own system time it is the reading.
    fn own_instructions(&self, r: usize) -> u64 {
        let Sample {
            instructions,
            system,
            ..
        } = self.readings[r];
        calibration::own_instructions(instructions, system, self.own)
    }
    /// The cheapest undisturbed reading.
    fn least(&self) -> u64 {
        let whole = self.undisturbed().map(|r| self.readings[r].instructions);
        whole.min().unwrap()
    }
    /// The most any reading shows of the run's own instructions, which is judged.
    fn most(&self) -> u64 {
        let own = (0..self.passes).map(|r| self.own_instructions(r));
        own.max().unwrap()
    }
    /// Whether reading `r`, disturbed or not, shows the run's own instructions past
    /// `limit`.
    fn past(&self, r: usize, limit: f64) -> bool {
        self.own_instructions(r) as f64 > limit
    }
    fn exceeds(&self, limit: f64) -> bool {
        self.most() as f64 > limit
    }
    /// Each reading as the counter gave it: its instructions and its system time.
    fn raw(&self) -> Vec<(u64, u64)> {
        let read = self.readings[..self.passes].iter();
        read.map(|s| (s.instructions, s.system)).collect()
    }
    /// Whether a reading under the bound raw stands beside every reading past it
    /// (`calibration::crossings`).
    fn resolved(&self) -> bool {
        calibration::crossings(&self.raw(), BOUND).1
    }
    /// The readings past the bound that the kernel can have carried there: they refuse
    /// nothing and show nothing.
    fn unread(&self) -> usize {
        let over = |r: &usize| self.readings[*r].instructions > BOUND;
        let carried = (0..self.passes).filter(over);
        carried.filter(|r| !self.past(*r, BOUND as f64)).count()
    }
}

/// The runs of the readings of one tree, each `(runs, where the second layout begins)`:
/// every reading takes the same polls, so a run is named by the first.
fn fold(readings: &[(Vec<Raw>, usize)]) -> Vec<Run> {
    let (first, second) = &readings[0];
    let mut steps = BTreeMap::new();
    let mut runs: Vec<Run> = first
        .iter()
        .enumerate()
        .map(|(i, &(_, site, node))| {
            let pass = 1 + u8::from(i >= *second);
            let node = node.map(|n| n.index);
            let step = steps.entry((pass, site, node)).or_insert(0);
            *step += 1;
            let at = At {
                pass,
                site,
                node,
                step: *step,
            };
            Run {
                at,
                readings: [Sample::default(); PASSES],
                passes: readings.len(),
                own: u64::MAX,
                cold: false,
                after: 0,
            }
        })
        .collect();
    for run in &mut runs {
        run.after = steps[&(run.at.pass, run.at.site, run.at.node)] - run.at.step;
    }
    for (reading, (next, _)) in readings.iter().enumerate() {
        assert_eq!(next.len(), runs.len(), "polls differ");
        for (run, &(sample, site, node)) in runs.iter_mut().zip(next) {
            assert_eq!((run.at.site, run.at.node), (site, node.map(|n| n.index)));
            run.readings[reading] = sample;
            run.own = run.own.min(sample.system);
        }
    }
    runs
}

/// The polls after which the list's second layout is cancelled: nine tenths of them,
/// when its root holds most of its rows.
fn cancel(tree: Tree, seed: Seed) -> Option<usize> {
    (tree == Tree::Release).then(|| read(Tree::List, seed, None, vec![]).2 * 9 / 10)
}

/// The runs of a tree, pass `p` read under `seed(p)`. The tree is read `READINGS` times,
/// and again while a bracket is short of undisturbed readings, up to `REREADS` times.
fn passes(tree: Tree, seed: impl Fn(usize) -> Seed) -> Vec<Run> {
    let cancel = cancel(tree, Seed::None);
    // The counter includes the kernel's work on a page the process touches first. One
    // unread pass leaves the process holding the blocks a reading uses (`resident.rs`),
    // and each reading writes its runs into a list sized beforehand, so the job's
    // blocks are the ones it had and a reading has no memory to ask the kernel for.
    // The first reading settles what the lists displaced: where it asks the platform
    // for a block, its marker shows it.
    let warm = [Seed::None, Seed::First][usize::from(seed(0) == Seed::First)];
    let polls = read(tree, warm, cancel, vec![]).0.len();
    // Every list is taken before the first reading. One taken between two passes takes
    // a block the job freed, and the job then asks the platform for another inside a
    // bracket.
    let mut lists: Vec<Vec<Raw>> = (0..PASSES).map(|_| Vec::with_capacity(polls)).collect();
    let mut readings = vec![];
    loop {
        let (seed, into) = (seed(readings.len()), lists.pop().unwrap());
        let (runs, second, _) = read(tree, seed, cancel, into);
        readings.push((runs, second));
        if readings.len() < READINGS {
            continue;
        }
        let quiet = fold(&readings).iter().all(Run::quiet);
        if readings.len() == READINGS + REREADS || quiet {
            break;
        }
    }
    // The cold pass is the last reading: what only a first layout takes is in it.
    let names = &readings[0].0;
    let (cold, second) = cold(tree, seed(0), cancel);
    assert_eq!(
        (cold.len(), second),
        (names.len(), readings[0].1),
        "polls differ"
    );
    let named = cold
        .iter()
        .zip(names)
        .map(|(&(sample, node), &(_, site, named))| {
            assert_eq!(node, named.map_or(u32::MAX, |n| n.index), "polls differ");
            (sample, site, named)
        });
    let named = named.collect();
    readings.push((named, second));
    let mut runs = fold(&readings);
    runs.iter_mut().for_each(|run| run.cold = true);
    runs
}

/// One pass of `tree` in a process of its own: no pass ran before it and its allocator
/// holds nothing, as when a host lays a document out for the first time. Each run's
/// reading and box, and where the second layout begins.
fn cold(tree: Tree, seed: Seed, cancel: Option<usize>) -> (Vec<(Sample, u32)>, usize) {
    let file = format!("exact-bounded-runs-{}-{}", std::process::id(), tree.name());
    let file = std::env::temp_dir().join(file);
    let tree = Tree::ALL.iter().position(|t| *t == tree).unwrap();
    let seed = SEEDS.iter().position(|s| *s == seed).unwrap();
    let cancel = cancel.map_or(-1, |polls| polls as i64);
    let reader = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_cold_pass_is_read_in_a_process_of_its_own"])
        .args(["--ignored", "--test-threads=1", "--nocapture"])
        .env(COLD, format!("{tree} {seed} {cancel} {}", file.display()))
        .output()
        .expect("the reader runs");
    let said = String::from_utf8_lossy(&reader.stdout);
    assert!(reader.status.success(), "the cold reader failed:\n{said}");
    let bytes = std::fs::read(&file).expect("the cold reader wrote its readings");
    std::fs::remove_file(&file).unwrap();
    let word = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
    let runs = (8..bytes.len()).step_by(32).map(|at| {
        let sample = Sample {
            instructions: word(at),
            system: word(at + 8),
            asked: word(at + 16),
        };
        (sample, word(at + 24) as u32)
    });
    (runs.collect(), word(0) as usize)
}

/// With `COLD` set, this process reads one pass and writes it for the process that
/// asked. Without it, the test is that a cold pass is cold: the word laid out in a new
/// process shows more system time than in one that has laid it out before.
#[test]
#[ignore = "release arm64 macOS instruction readings; run alone"]
fn a_cold_pass_is_read_in_a_process_of_its_own() {
    refuse_a_debug_build();
    let Ok(asked) = std::env::var(COLD) else {
        read(Tree::Word, Seed::None, None, vec![]);
        let (warm, _, _) = read(Tree::Word, Seed::None, None, vec![]);
        let (cold, _) = cold(Tree::Word, Seed::None, None);
        assert_eq!(cold.len(), warm.len());
        let warm: u64 = warm.iter().map(|run| run.0.system).sum();
        let cold: u64 = cold.iter().map(|run| run.0.system).sum();
        assert!(
            cold > warm,
            "a cold pass shows {cold} units and a warm one {warm}"
        );
        println!("COLD word {cold} units of system time, {warm} after a pass");
        return;
    };
    let mut asked = asked.splitn(4, ' ');
    let mut number = || asked.next().unwrap().parse::<i64>().expect("a number");
    let (tree, seed, cancel) = (number(), number(), number());
    let cancel = usize::try_from(cancel).ok();
    let (tree, seed) = (Tree::ALL[tree as usize], SEEDS[seed as usize]);
    let (runs, second, _) = read(tree, seed, cancel, vec![]);
    let mut bytes = (second as u64).to_le_bytes().to_vec();
    for (sample, _, node) in runs {
        let node = node.map_or(u32::MAX, |n| n.index) as u64;
        for word in [sample.instructions, sample.system, sample.asked, node] {
            bytes.extend(word.to_le_bytes());
        }
    }
    std::fs::write(asked.next().unwrap(), bytes).unwrap();
}

fn runs(tree: Tree) -> Vec<Run> {
    passes(tree, |_| Seed::None)
}

/// One reading of a seeded tree, judged as four that agree: a seed is far past the bound.
fn seeded(tree: Tree, seed: Seed) -> Vec<Run> {
    let (runs, second, _) = read(tree, seed, cancel(tree, seed), vec![]);
    fold(&[(); READINGS].map(|()| (runs.clone(), second)))
}

/// The longest run at each site of a tree, and the runs there.
fn longest(runs: &[Run]) -> BTreeMap<Site, (Run, usize)> {
    let mut by_site: BTreeMap<Site, (Run, usize)> = BTreeMap::new();
    for run in runs {
        let entry = by_site.entry(run.at.site).or_insert((*run, 0));
        entry.1 += 1;
        if run.most() > entry.0.most() {
            entry.0 = *run;
        }
    }
    by_site
}

struct Awaited {
    run: u64,
    /// For a run whose poll the hash seed chooses: the layout and the boxes it falls in.
    wanders: Option<(u8, std::ops::RangeInclusive<u32>)>,
    /// What a reading shows of the entry's cause, and for `block` the bytes asked for.
    witness: String,
    asked: u64,
}

/// Whether reading `r` of `run` shows the cause an entry awaits. An entry excuses a run
/// that is past the bound for its cause, and no other run that happens to bear its name.
fn witnessed(a: &Awaited, run: &Run, r: usize) -> bool {
    match a.witness.as_str() {
        // The poll asked the allocator for a block as large as the table it grew or
        // the buffer it filled.
        "block" => run.readings[r].asked >= a.asked,
        // The poll before its frame's last: a place, where the cause is not located.
        "end" => run.after == 1,
        // The call itself is the cause.
        "reply" => run.at.site == Site::Reply,
        "drop" => run.at.site == Site::Drop,
        "balance" => matches!(run.at.site, Site::Frame("balance", _)),
        other => panic!("no witness `{other}`"),
    }
}

/// The awaited runs. `[causes]` states each cause once: where the checkpoint is missing
/// and what closes it. An entry of `[runs]` is one line: the run as `verdict` names it,
/// its recorded reading and its cause. A run named `tree.wanders pass P boxes A..B` is
/// one run a reading of that layout, at any frame stepping a box from A to B.
fn awaited(table: &str) -> BTreeMap<String, Awaited> {
    let (mut causes, mut used) = (BTreeMap::new(), BTreeSet::new());
    let mut entries = BTreeMap::new();
    let mut section = "";
    for line in table.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            section = line;
            continue;
        }
        let (key, value) = line.split_once(" = ").expect("an entry is `key = { ... }`");
        let key = key.trim_matches('"').to_string();
        let field = |name: &str| {
            let at = value.find(name);
            let rest = &value[at.unwrap_or_else(|| panic!("{key}: no {name}"))..];
            rest[name.len()..].trim_start()
        };
        if section == "[causes]" {
            for text in ["reason = \"", "until = \""] {
                assert!(!field(text).starts_with('"'), "{key}: an empty {text}");
            }
            let witness = field("witness = \"").split('"').next().unwrap();
            let stated = causes.insert(key, witness.to_string());
            assert!(stated.is_none(), "a cause is stated once");
            continue;
        }
        assert_eq!(section, "[runs]", "{key}");
        let number = |name: &str| {
            let digits = field(name)
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '_')
                .filter(char::is_ascii_digit);
            let digits: String = digits.collect();
            digits
                .parse()
                .unwrap_or_else(|_| panic!("{key}: no {name}"))
        };
        let run = number("run =");
        let cause = field("cause = \"").split('"').next().unwrap();
        let witness = causes.get(cause);
        let witness = witness.unwrap_or_else(|| panic!("{key}: no cause `{cause}`"));
        let asked = if witness == "block" {
            number("asked =")
        } else {
            0
        };
        let witness = witness.clone();
        used.insert(cause.to_string());
        let wanders = key.split_once(".wanders pass ").map(|(_, at)| {
            let (pass, boxes) = at.split_once(" boxes ").expect("pass P boxes A..B");
            let (from, to) = boxes.split_once("..").expect("boxes A..B");
            let number = |text: &str| text.parse().expect("a box");
            (number(pass) as u8, number(from)..=number(to))
        });
        let entry = Awaited {
            run,
            wanders,
            witness,
            asked,
        };
        assert!(entries.insert(key, entry).is_none());
    }
    let causes: BTreeSet<String> = causes.into_keys().collect();
    assert_eq!(causes, used, "every cause has a run");
    entries
}

/// One line a failure. Each undisturbed reading is judged (`Run::past`): a run past the
/// bound on any of them needs the entry that names it, and an entry excuses that run
/// alone. A named run that grew past its recorded reading or now meets the bound fails,
/// and so does an entry that names no run of the tree. A bracket short of undisturbed
/// readings is judged against nothing: its line begins `UNQUIET` and is the machine's.
fn verdict(tree: Tree, runs: &[Run], awaited: &BTreeMap<String, Awaited>) -> Vec<String> {
    let mut failures = vec![];
    let mut named = BTreeSet::new();
    // The runs past the bound that no entry names, a reading each.
    let mut unnamed = vec![];
    for run in runs {
        let key = format!("{}.{}", tree.name(), run.at);
        if !run.quiet() {
            let read = &run.readings[..run.passes];
            failures.push(format!(
                "UNQUIET {key}: {} of {} readings are undisturbed (instructions {:?} with \
                 system time {:?}, the bracket's own {}); the machine was not quiet and no \
                 bound is judged; run the row again",
                run.undisturbed().count(),
                run.passes,
                read.iter().map(|s| s.instructions).collect::<Vec<_>>(),
                read.iter().map(|s| s.system).collect::<Vec<_>>(),
                run.own
            ));
            named.insert(key);
            continue;
        }
        let most = run.most();
        let over = |r: usize| run.past(r, BOUND as f64);
        match awaited.get(&key) {
            // The allowance alone never carries a run: one that crossed raw has a
            // reading under the bound raw, or nothing was read of it.
            None if !run.exceeds(BOUND as f64) && !run.resolved() => failures.push(format!(
                "UNRESOLVED {key}: every reading is past {BOUND} as the counter gave it \
                 ({:?}) and the allowance alone brings it under; nothing was read of the run",
                run.raw()
            )),
            None if !run.exceeds(BOUND as f64) => {}
            None => {
                let past = (0..run.passes).filter(|r| run.past(*r, BOUND as f64));
                unnamed.extend(past.map(|reading| (reading, run)));
            }
            Some(a) if !run.exceeds(BOUND as f64) => failures.push(format!(
                "{key}: {most} instructions meet {BOUND}; delete the awaited entry of {}",
                a.run
            )),
            Some(a) if !(0..run.passes).any(|r| over(r) && witnessed(a, run, r)) => {
                failures.push(format!(
                    "{key}: no reading past the bound shows the cause of the awaited entry \
                     ({}); {most} instructions between two checkpoints exceed {BOUND} and \
                     no entry names this run",
                    a.witness
                ))
            }
            Some(a) if run.exceeds(a.run as f64 * (1. + NOISE)) => failures.push(format!(
                "{key}: {most} instructions exceed the awaited {}; the run grew",
                a.run
            )),
            Some(_) => {}
        }
        named.insert(key);
    }
    let prefix = format!("{}.", tree.name());
    for (key, a) in awaited.iter().filter(|(k, _)| k.starts_with(&prefix)) {
        let Some((pass, boxes)) = &a.wanders else {
            if !named.contains(key) {
                failures.push(format!("{key}: the awaited entry names no run of the tree"));
            }
            continue;
        };
        let mut most = 0;
        for reading in 0..PASSES {
            let mine = unnamed.iter().position(|(r, run): &(usize, &Run)| {
                let inside = run.at.node.is_some_and(|node| boxes.contains(&node));
                *r == reading && run.at.pass == *pass && inside && witnessed(a, run, *r)
            });
            if let Some(mine) = mine {
                most = most.max(unnamed.remove(mine).1.own_instructions(reading));
            }
        }
        // Every reading of the run may be one the kernel carried past the bound: then
        // nothing was read of it, and nothing is said of the entry.
        let carried = runs.iter().any(|run| {
            let inside = run.at.node.is_some_and(|node| boxes.contains(&node));
            run.at.pass == *pass && inside && run.unread() > 0
        });
        if most == 0 && carried {
            failures.push(format!(
                "UNQUIET {key}: every reading of the run was disturbed; the machine was \
                 not quiet and no bound is judged; run the row again"
            ));
            continue;
        }
        if most == 0 {
            failures.push(format!(
                "{key}: no reading has an unnamed run past {BOUND} there; delete the awaited \
                 entry of {}",
                a.run
            ));
        } else if most as f64 > a.run as f64 * (1. + NOISE) {
            failures.push(format!(
                "{key}: {most} instructions exceed the awaited {}; the run grew",
                a.run
            ));
        }
    }
    let mut told = BTreeSet::new();
    for (_, run) in unnamed {
        if told.insert(run.at) {
            let resolved = if run.resolved() {
                ""
            } else {
                "; unresolved, no reading of it is under the bound raw"
            };
            failures.push(format!(
                "{}.{}: {} instructions between two checkpoints exceed {BOUND} and no entry \
                 names this run; add the checkpoint the loop lacks{resolved}",
                tree.name(),
                run.at,
                run.most()
            ));
        }
    }
    failures
}

/// The bound is stated for a release build, so a reading of any other build is refused.
fn refuse_a_debug_build() {
    if cfg!(debug_assertions) {
        panic!("the bound is stated for a release build: cargo test --release");
    }
}

#[path = "bounded_runs/checks.rs"]
mod checks;

#[path = "bounded_runs/endings.rs"]
mod endings;

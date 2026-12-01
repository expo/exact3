//! A session runs one stack of solver frames between mutation turns.
use crate::*;
use std::{
    collections::{HashMap, LinkedList, VecDeque},
    rc::Rc,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Budget {
    pub remaining: u32,
    pub spent: u32,
    #[cfg(debug_assertions)]
    pub flex_paths: Option<FlexPathCounts>,
    #[cfg(debug_assertions)]
    pub layout_work: LayoutWork,
}
impl Budget {
    pub fn new(units: u32) -> Self {
        Self {
            remaining: units,
            spent: 0,
            #[cfg(debug_assertions)]
            flex_paths: None,
            #[cfg(debug_assertions)]
            layout_work: LayoutWork::default(),
        }
    }
    pub fn charge(&mut self, units: u32) -> bool {
        if units > self.remaining {
            return false;
        }
        self.remaining -= units;
        self.spent = self.spent.saturating_add(units);
        true
    }
}
#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlexPathCounts {
    pub node: NodeKey,
    pub stack: u32,
    pub general: u32,
}
/// Actual solver visits in a development layout budget.
#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayoutWork {
    pub line_boxes: u32,
    pub inline_pieces: u32,
    pub grid_ratio_items: u32,
    pub grid_limit_tracks: u32,
    pub flex_items: u32,
    pub flex_baseline_items: u32,
    pub child_questions: u32,
    pub cyclic_leaf_maxima: u32,
    pub cyclic_leaf_preferred: u32,
    pub aligned_block_records: u32,
    pub scroll_rectangles: u32,
    pub exclusion_visits: u32,
    pub column_answers: u32,
    pub column_placements: u32,
    pub column_overflow_tracks: u32,
    pub column_static_probes: u32,
    pub column_static_anchors: u32,
    pub column_position_probes: u32,
    pub column_position_pieces: u32,
    /// Pieces of columns taken back from the container's column record.
    pub column_retained: u32,
    /// Siblings a block frame reads to keep positioned boxes in an inline
    /// run, and atomics of each line that holds one.
    pub positioned_place_reads: u32,
}
#[derive(Debug)]
pub struct AcceptedLayout {
    pub root: FragmentId,
    pub receipt: LayoutReceipt,
}
#[derive(Debug)]
pub enum Poll {
    Yielded,
    NeedsShaping(ShapeBatch),
    Done(AcceptedLayout),
    Refused(LayoutRefusal),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestionKind {
    Layout(ConstraintSpace),
    Measure(ConstraintSpace),
    Intrinsic(IntrinsicInput),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameAnswer {
    Layout(FragmentId),
    Intrinsic(MinMaxSizes),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutRefusal {
    UnlinkedSolver(&'static str),
    UnsupportedSpace,
    UnsupportedFragmentation(&'static str),
    Busy,
    UnknownNode,
    UnsupportedWritingMode,
    MisplacedFlexItemKeywords,
    GridTrackLimit { maximum: usize },
    InvalidLength(UnitDiagnostic),
    Leaf(LeafFailure),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Solver {
    Block,
    Flex,
    Grid,
    Table,
    Sticky,
    Columns,
    Shapes,
    Balance,
}
#[derive(Clone, Debug)]
pub struct Question {
    pub solver: Solver,
    pub node: NodeKey,
    pub kind: QuestionKind,
}
pub type SolverFactory = fn(NodeKey, &QuestionKind) -> Result<Box<dyn SolverFrame>, LayoutRefusal>;
type LeafFrameFactory = fn(&QuestionKind, Option<Rc<dyn MeasureLeaf>>) -> Box<dyn SolverFrame>;
struct LeafFactory {
    frame: LeafFrameFactory,
    apply_offer: fn(&dyn LayoutTree, NodeKey, &mut ConstraintSpace) -> Result<(), LayoutRefusal>,
}
type ConfiguredFactory = dyn Fn(&Question) -> Option<Result<Box<dyn SolverFrame>, LayoutRefusal>>;
pub struct SolverRegistry {
    pub block: SolverFactory,
    pub flex: SolverFactory,
    pub grid: SolverFactory,
    pub table: SolverFactory,
    pub sticky: SolverFactory,
    pub columns: SolverFactory,
    pub shapes: SolverFactory,
    pub balance: SolverFactory,
    configured: Option<Box<ConfiguredFactory>>,
    leaf: Option<&'static LeafFactory>,
}
impl SolverRegistry {
    pub fn new(block: SolverFactory) -> Self {
        Self {
            block,
            flex: |_, _| Err(LayoutRefusal::UnlinkedSolver("flex")),
            grid: |_, _| Err(LayoutRefusal::UnlinkedSolver("grid")),
            table: |_, _| Err(LayoutRefusal::UnlinkedSolver("table")),
            sticky: |_, _| Err(LayoutRefusal::UnlinkedSolver("sticky")),
            columns: |_, _| Err(LayoutRefusal::UnlinkedSolver("columns")),
            shapes: |_, _| Err(LayoutRefusal::UnlinkedSolver("shapes")),
            balance: |_, _| Err(LayoutRefusal::UnlinkedSolver("balance")),
            configured: None,
            leaf: None,
        }
    }
    /// Supply per-job options and services for the questions that need them.
    pub fn with_configured_factory(
        mut self,
        factory: impl Fn(&Question) -> Option<Result<Box<dyn SolverFrame>, LayoutRefusal>> + 'static,
    ) -> Self {
        self.configured = Some(Box::new(factory));
        self
    }

    pub fn register_measured_leaves(&mut self) {
        self.leaf = Some(&LeafFactory {
            frame: crate::leaf::frame,
            apply_offer: crate::leaf::apply_block_offer,
        });
    }

    fn frame(
        &self,
        tree: &impl LayoutTree,
        question: &Question,
    ) -> Result<Box<dyn SolverFrame>, LayoutRefusal> {
        // A tree that never held a measured leaf has no table to consult. A leaf
        // answers block, flex and grid questions; any other goes to its solver.
        if tree.has_leaf_storage() {
            if matches!(question.solver, Solver::Block | Solver::Flex | Solver::Grid) {
                if let Some(source) = tree.leaf_source(question.node) {
                    let create = self
                        .leaf
                        .ok_or(LayoutRefusal::UnlinkedSolver("measured leaf"))?;
                    return Ok((create.frame)(&question.kind, source.cloned()));
                }
            }
        }
        if let Some(result) = self
            .configured
            .as_ref()
            .and_then(|factory| factory(question))
        {
            return result;
        }
        (self.factory(question.solver))(question.node, &question.kind)
    }

    pub fn factory(&self, solver: Solver) -> SolverFactory {
        match solver {
            Solver::Block => self.block,
            Solver::Flex => self.flex,
            Solver::Grid => self.grid,
            Solver::Table => self.table,
            Solver::Sticky => self.sticky,
            Solver::Columns => self.columns,
            Solver::Shapes => self.shapes,
            Solver::Balance => self.balance,
        }
    }
}
impl From<UnitDiagnostic> for LayoutRefusal {
    fn from(error: UnitDiagnostic) -> Self {
        Self::InvalidLength(error)
    }
}
impl From<UnitDiagnostic> for FrameStep {
    fn from(error: UnitDiagnostic) -> Self {
        Self::Refuse(LayoutRefusal::InvalidLength(error))
    }
}
pub trait SolverFrame {
    /// Keep a finished layout only when each direct child's offer is independent.
    fn finished_children(&self, _: CompletedChildren<'_>) {}
    /// Prepare a run from that layout under the same constraint space.
    fn resume(&mut self, _: &SavedChildren<'_>) -> bool {
        false
    }
    fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeFailure {
    Unavailable,
    SessionClosed,
    InvalidReply,
}
pub type ShapeResult = Result<Rc<ShapedRun>, ShapeFailure>;
pub struct StepContext<'a> {
    pub prior: Option<ChildAnswers<'a>>,
    pub tree: &'a dyn LayoutTree,
    pub arena: &'a FragmentArena,
    pub node: NodeKey,
    pub key: Option<(SpaceId, Epoch)>,
    /// Borrowed until the frame asks its next question or returns.
    pub child: Option<Result<FrameAnswer, LayoutRefusal>>,
    pub child_proof: Option<HeightProof>,
    pub provisional: Option<EstimateRevision>,
    /// Batch order, including any previously cached runs.
    pub shaping: &'a [ShapeResult],
}
pub enum FrameStep {
    Continue,
    Ask(Question),
    Shape(Vec<(NodeKey, ShapeInput)>),
    /// A layout answer transfers one arena reference to the runner.
    Finish(FrameAnswer),
    Refuse(LayoutRefusal),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stale;
#[derive(Clone, Copy)]
pub(crate) enum CacheInput {
    Box(CacheKind, SpaceId, Epoch),
    Intrinsic(IntrinsicInput),
}
pub(crate) struct ActiveFrame {
    pub(crate) solver_id: Solver,
    pub(crate) node: NodeKey,
    pub(crate) caller: Option<(NodeKey, Solver, Epoch, u64)>,
    pub(crate) run_serial: u64,
    pub(crate) input: CacheInput,
    pub(crate) solver: Box<dyn SolverFrame>,
    pub(crate) shaping: Vec<ShapeResult>,
    pub(crate) provisional: Option<EstimateRevision>,
}
type Answer = Result<FrameAnswer, LayoutRefusal>;
#[derive(Default)]
pub(crate) struct Work {
    pub(crate) stack: Vec<ActiveFrame>,
    pub(crate) answer: Option<Answer>,
    pub(crate) diff: Option<ReceiptDiffJob>,
    pub(crate) root: Option<FragmentId>,
    pub(crate) preserve_layout_root: bool,
    pub(crate) record_observations: bool,
    pub(crate) next_run: u32,
    pub(crate) requested: usize,
    pub(crate) received: usize,
}
impl Work {
    pub(crate) fn clear_answer(&mut self, arena: &FragmentArena) {
        if let Some(Ok(FrameAnswer::Layout(id))) = self.answer.take() {
            arena.release(id)
        }
    }
    fn retire_one(&mut self, arena: &FragmentArena) -> bool {
        if self
            .stack
            .last_mut()
            .is_some_and(|f| f.shaping.pop().is_some())
        {
            return false;
        }
        if let Some(frame) = self.stack.pop() {
            if let CacheInput::Box(_, space, _) = frame.input {
                arena.release_space(space)
            }
            return false;
        }
        if let Some(diff) = &mut self.diff {
            if !diff.retire_one() {
                return false;
            }
            self.diff = None
        }
        self.clear_answer(arena);
        if let Some(root) = self.root.take() {
            arena.release(root)
        }
        true
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use = "a tree can defer or refuse a write"]
pub enum WriteDisposition {
    Applied,
    Queued,
    ReadOnly,
}
type Write<T> = Box<dyn FnOnce(&mut T)>;
pub struct LayoutJob<T: LayoutTree = SimpleTree> {
    pub(crate) tree: T,
    pub(crate) registry: SolverRegistry,
    pub(crate) writes: VecDeque<Write<T>>,
    pub(crate) state: JobState,
}

#[derive(Default)]
pub(crate) struct JobState {
    pub(crate) session: u64,
    pub(crate) generation: u64,
    pub(crate) serial: u64,
    pub(crate) arena: FragmentArena,
    /// A box's answers and what its parent asked it are held apart from their tables,
    /// whose spare room is then a pointer wide.
    pub(crate) caches: HashMap<NodeKey, Box<NodeCache>>,
    pub(crate) observed: HashMap<NodeKey, Box<crate::incremental::ObservedNode>>,
    pub(crate) accepted_roots: HashMap<NodeKey, (SpaceId, Solver, FragmentId)>,
    pub(crate) patched_live: crate::receipt::PatchedLive,
    /// For each node above a patched boundary, how many lie below it.
    pub(crate) patched_above: HashMap<NodeKey, u32>,
    pub(crate) txn: crate::incremental::TxnState,
    pub(crate) bookmarks: HashMap<NodeKey, crate::incremental::Bookmark>,
    pub(crate) pass_serial: u64,
    pub(crate) last_root_run_serial: u64,
    pub(crate) current: Option<Work>,
    pub(crate) retired: LinkedList<Work>,
    pub(crate) reclaim_next: bool,
    pub(crate) accepted: Option<FragmentId>,
    pub(crate) cancellations: u32,
    pub(crate) pending: HashMap<ShapeTicket, (usize, ShapeInput)>,
    pub(crate) shapes: HashMap<Rc<ShapeInput>, Rc<ShapedRun>>,
    pub(crate) shape_order: VecDeque<Rc<ShapeInput>>,
}

impl LayoutJob {
    /// Start an empty session whose tree is populated by mutation turns.
    #[inline(never)]
    pub fn empty(session: u64, generation: u64, registry: SolverRegistry) -> Self {
        Self::new(session, generation, SimpleTree::default(), registry)
    }
}
impl<T: LayoutTree> LayoutJob<T> {
    pub fn new(session: u64, generation: u64, mut tree: T, registry: SolverRegistry) -> Self {
        if let Some(edits) = tree.mutations() {
            edits.removed_nodes();
        }
        Self {
            tree,
            registry,
            writes: VecDeque::new(),
            state: JobState::new(session, generation),
        }
    }
    pub fn arena(&self) -> &FragmentArena {
        &self.state.arena
    }
    pub fn tree(&self) -> &T {
        &self.tree
    }
    pub fn accepted_root(&self) -> Option<FragmentId> {
        self.state.accepted
    }
    pub fn consecutive_cancellations(&self) -> u32 {
        self.state.cancellations
    }
    pub fn start(
        &mut self,
        node: NodeKey,
        space: ConstraintSpace,
        solver: Solver,
    ) -> Result<(), LayoutRefusal> {
        if self.state.current.is_some() {
            return Err(LayoutRefusal::Busy);
        }
        self.apply_writes();
        self.state.serial = self
            .state
            .serial
            .checked_add(1)
            .expect("job counter exhausted");
        let mut work = Work::default();
        self.ask(
            &mut work,
            Question {
                solver,
                node,
                kind: QuestionKind::Layout(space),
            },
        )?;
        self.state.current = Some(work);
        Ok(())
    }
    /// The epoch `node` is asked at. A boundary that held below `node` left every
    /// answer cached for it, at any space, holding what the boundary replaced: the first
    /// question after that retires them all by advancing the node's own epoch.
    fn retire_patched(&mut self, node: NodeKey) -> Epoch {
        let patched = self.state.observed.get(&node);
        if patched.is_some_and(|o| o.has_patched_descendant) {
            self.save_observed_for_txn(node);
            self.state
                .observed
                .get_mut(&node)
                .unwrap()
                .has_patched_descendant = false;
            let old_epoch = self.tree.epoch(node);
            let edits = self.tree.mutations().expect("patched trees accept writes");
            if old_epoch != edits.turn() {
                if self.state.txn.active {
                    let undo = crate::incremental::TxnUndo::Epoch {
                        key: node,
                        old_epoch,
                    };
                    self.state.txn.undo.push(undo);
                }
                edits.touch_local(node);
            }
        }
        self.tree.epoch(node)
    }

    pub(crate) fn ask(&mut self, work: &mut Work, mut q: Question) -> Result<(), LayoutRefusal> {
        if !self.tree.contains(q.node) {
            return Err(LayoutRefusal::UnknownNode);
        }
        if work.stack.is_empty() && self.tree.has_unread_keywords(q.node) {
            return Err(LayoutRefusal::MisplacedFlexItemKeywords);
        }
        let writing = match &q.kind {
            QuestionKind::Layout(space) | QuestionKind::Measure(space) => space.writing,
            QuestionKind::Intrinsic(input) => input.writing,
        };
        if writing.mode != WritingMode::HorizontalTb {
            return Err(LayoutRefusal::UnsupportedWritingMode);
        }
        self.tree.check_subtree(q.node)?;
        // A column container and the block flow it measures at the same
        // node answer different questions, including on a cache hit.
        if q.solver == Solver::Block
            && self.tree.style(q.node).establishes_columns()
            && !work
                .stack
                .last()
                .is_some_and(|caller| caller.node == q.node)
        {
            q.solver = Solver::Columns;
        }
        let caller = work
            .stack
            .last()
            .map(|f| (f.node, f.solver_id, self.tree.epoch(f.node), f.run_serial));
        let kind = if matches!(q.kind, QuestionKind::Measure(_)) {
            CacheKind::Measure
        } else {
            CacheKind::Layout
        };
        if let QuestionKind::Layout(space) | QuestionKind::Measure(space) = &mut q.kind {
            if !(work.preserve_layout_root && work.stack.is_empty()) {
                space.layout_root = work.stack.is_empty();
            }
            if let Some(leaf) = self.registry.leaf.filter(|_| self.tree.has_leaf_storage()) {
                (leaf.apply_offer)(&self.tree, q.node, space)?;
            }
        }
        let epoch = self.retire_patched(q.node);
        let input = match &mut q.kind {
            QuestionKind::Layout(space) | QuestionKind::Measure(space) => {
                let deps = self.tree.deps(q.node);
                // The grid's row sizing reads the minimum offer even without a percentage.
                let grid_reads;
                let deps =
                    if q.solver == Solver::Grid && space.available[1] == Available::MinContent {
                        grid_reads = SubtreeDeps {
                            available_block: 1,
                            ..*deps
                        };
                        &grid_reads
                    } else {
                        deps
                    };
                let id = self.state.arena.intern_space(space, deps);
                CacheInput::Box(kind, id, epoch)
            }
            QuestionKind::Intrinsic(i) => {
                i.epoch = epoch;
                CacheInput::Intrinsic(*i)
            }
        };
        let cached = self
            .state
            .caches
            .get(&q.node)
            .and_then(|cache| match input {
                CacheInput::Box(kind, space, epoch) => cache
                    .lookup(q.solver, kind, (space, epoch))
                    .map(|(id, _)| FrameAnswer::Layout(id)),
                CacheInput::Intrinsic(key) => {
                    cache.intrinsic(q.solver, key).map(FrameAnswer::Intrinsic)
                }
            });
        if let Some(answer) = cached {
            if work.record_observations && caller.is_some() {
                self.record_observation(caller, q.node, q.solver, input, answer, None);
            }
            if let (CacheInput::Box(_, space, _), FrameAnswer::Layout(id)) = (input, answer) {
                self.state.arena.release_space(space);
                self.state.arena.retain(id);
            }
            work.answer = Some(Ok(answer));
            return Ok(());
        }
        if let (
            CacheInput::Box(_, id, _),
            QuestionKind::Layout(space) | QuestionKind::Measure(space),
        ) = (input, &mut q.kind)
        {
            *space = self.state.arena.space(id);
        }
        let frame = self.registry.frame(&self.tree, &q);
        match frame {
            Ok(mut solver) => {
                self.state
                    .caches
                    .entry(q.node)
                    .or_insert_with(|| Box::new(NodeCache::new(&self.state.arena, q.node)));
                let run_serial = if work.record_observations
                    && matches!(input, CacheInput::Box(CacheKind::Layout, _, _))
                {
                    let CacheInput::Box(_, space, _) = input else {
                        unreachable!()
                    };
                    self.resume_children(&mut *solver, q.node, space)
                        .unwrap_or_else(|| {
                            self.state.pass_serial = self.state.pass_serial.wrapping_add(1).max(1);
                            self.state.pass_serial
                        })
                } else {
                    0
                };
                self.state.bookmarks.remove(&q.node);
                self.state.txn.isolated.remove(&q.node);
                work.stack.push(ActiveFrame {
                    solver_id: q.solver,
                    node: q.node,
                    caller,
                    run_serial,
                    input,
                    solver,
                    shaping: Vec::new(),
                    provisional: None,
                });
                Ok(())
            }
            Err(e) => {
                if let CacheInput::Box(_, id, _) = input {
                    self.state.arena.release_space(id)
                }
                Err(e)
            }
        }
    }
    pub fn cancel(&mut self) {
        if let Some(work) = self.state.current.take() {
            self.state.retired.push_back(work);
            self.state.cancellations = self.state.cancellations.saturating_add(1)
        }
    }
    /// Call only for a layout- or text-affecting turn. Paint writes run independently.
    ///
    /// ```compile_fail
    /// #![deny(unused_must_use)]
    /// use exact_layout::{LayoutJob, LayoutTree};
    /// fn edit<T: LayoutTree>(job: &mut LayoutJob<T>) {
    ///     job.write(|_| ());
    /// }
    /// ```
    pub fn write(&mut self, edit: impl FnOnce(&mut T) + 'static) -> WriteDisposition {
        self.state.bookmarks.clear();
        if self.tree.mutations().is_none() {
            return WriteDisposition::ReadOnly;
        }
        self.writes.push_back(Box::new(edit));
        if self.state.cancellations >= 2
            && self
                .state
                .current
                .as_ref()
                .is_some_and(|w| w.requested == w.received)
        {
            return WriteDisposition::Queued;
        }
        self.cancel();
        self.apply_writes();
        WriteDisposition::Applied
    }
    fn apply_writes(&mut self) {
        if !self.writes.is_empty() {
            self.tree
                .mutations()
                .expect("queued writes require a mutable tree")
                .begin_turn();
        }
        for edit in self.writes.drain(..) {
            edit(&mut self.tree)
        }
        if let Some(edits) = self.tree.mutations() {
            for node in edits.removed_nodes().drain(..) {
                self.state.caches.remove(&node);
                if let Some(mut obs) = self.state.observed.remove(&node) {
                    obs.release_all(&self.state.arena);
                }
            }
        }
        let tree = &self.tree;
        self.state.arena.evict_column_records(|node| {
            tree.contains(node) && tree.style(node).establishes_columns()
        });
    }
    pub fn drain_releases(&mut self, limit: usize) -> usize {
        self.state.drain_releases(limit)
    }
    fn shape(&mut self, w: &mut Work, inputs: Vec<(NodeKey, ShapeInput)>) -> ShapeBatch {
        let mut batch = ShapeBatch::default();
        let frame = w.stack.last_mut().unwrap();
        let shaping = &mut frame.shaping;
        shaping.clear();
        w.requested = inputs.len();
        w.received = 0;
        for (index, (node, input)) in inputs.into_iter().enumerate() {
            if !input.request().is_valid() {
                shaping.push(Err(ShapeFailure::InvalidReply));
                frame.provisional = Some(EstimateRevision(self.state.serial));
                w.received += 1;
                continue;
            }
            if let Some(hit) = self.state.shapes.get(&input) {
                shaping.push(Ok(hit.clone()));
                w.received += 1;
                continue;
            }
            shaping.push(Err(ShapeFailure::Unavailable));
            let run_index = w.next_run;
            w.next_run = w.next_run.checked_add(1).expect("job run index exhausted");
            let ticket = ShapeTicket {
                session: self.state.session,
                generation: self.state.generation,
                job_id: self.state.serial,
                node,
                epoch: self.tree.epoch(node),
                run_index,
            };
            assert!(
                self.state
                    .pending
                    .insert(ticket, (index, input.clone()))
                    .is_none(),
                "duplicate run ticket"
            );
            batch.requests.push((ticket, input));
        }
        batch
    }
    pub fn deliver_shaping(
        &mut self,
        ticket: ShapeTicket,
        result: Result<ShapedRun, ShapeFailure>,
    ) -> Result<(), Stale> {
        let (idx, input) = self.state.pending.remove(&ticket).ok_or(Stale)?;
        let result = result.and_then(|run| {
            if !input.request().accepts(&run) {
                return Err(ShapeFailure::InvalidReply);
            }
            let run = Rc::new(run);
            if !self.state.shapes.contains_key(&input) {
                const CAPACITY: usize = 256;
                if self.state.shape_order.len() == CAPACITY {
                    let oldest = self.state.shape_order.pop_front().unwrap();
                    self.state.shapes.remove(&oldest);
                }
                let input = Rc::new(input);
                self.state.shape_order.push_back(input.clone());
                self.state.shapes.insert(input, run.clone());
            }
            Ok(run)
        });
        if ticket.job_id != self.state.serial
            || !self.tree.contains(ticket.node)
            || self.tree.epoch(ticket.node) != ticket.epoch
        {
            return Err(Stale);
        }
        let work = self.state.current.as_mut().ok_or(Stale)?;
        let frame = work.stack.last_mut().unwrap();
        if result.is_err() {
            frame.provisional = Some(EstimateRevision(self.state.serial))
        }
        frame.shaping[idx] = result;
        work.received += 1;
        Ok(())
    }
    fn refuse(&mut self, work: Work, error: LayoutRefusal) -> Poll {
        self.state.retired.push_back(work);
        Poll::Refused(error)
    }

    /// While waiting, subsequent polls issue an empty batch. An issued ticket is delivered once.
    pub fn step(&mut self, budget: &mut Budget) -> Poll {
        while budget.remaining > 0 {
            let Some(mut w) = self.state.current.take() else {
                if budget.charge(1) {
                    self.drain_releases(RELEASE_PER_CHARGE);
                }
                return Poll::Yielded;
            };
            if w.received < w.requested {
                self.state.current = Some(w);
                return Poll::NeedsShaping(ShapeBatch::default());
            }
            if w.stack.is_empty() && w.diff.is_none() {
                let Some(Ok(FrameAnswer::Layout(root))) = w.answer.take() else {
                    unreachable!("root must answer a layout question")
                };
                w.root = Some(root);
                w.diff = Some(ReceiptDiffJob::new(
                    &self.state.arena,
                    self.state.accepted,
                    root,
                ));
            }
            if let Some(diff) = &mut w.diff {
                if let Some(receipt) = diff.step(budget) {
                    let root = w.root.take().unwrap();
                    if let Some(old) = self.state.accepted.replace(root) {
                        self.state.arena.release(old)
                    }
                    drop(w);
                    self.state.cancellations = 0;
                    self.apply_writes();
                    return Poll::Done(AcceptedLayout { root, receipt });
                }
                self.state.current = Some(w);
                return Poll::Yielded;
            }
            if self.state.reclaim_next
                && (!self.state.retired.is_empty() || !self.state.arena.release_queue().is_empty())
            {
                budget.charge(1);
                self.drain_releases(RELEASE_PER_CHARGE);
                self.state.reclaim_next = false;
                self.state.current = Some(w);
                continue;
            }
            self.state.reclaim_next = true;
            let frame = w.stack.last_mut().unwrap();
            let key = match frame.input {
                CacheInput::Box(_, s, e) => Some((s, e)),
                _ => None,
            };
            let proof = match w.answer {
                Some(Ok(FrameAnswer::Layout(id))) => Some(self.state.arena.get(id).proof),
                _ => None,
            };
            let mut ctx = StepContext {
                prior: None,
                tree: &self.tree,
                arena: &self.state.arena,
                node: frame.node,
                key,
                child: w.answer,
                child_proof: proof,
                provisional: frame.provisional,
                shaping: &frame.shaping,
            };
            let remaining = budget.remaining;
            let next = frame.solver.step(&mut ctx, budget);
            if remaining == budget.remaining {
                budget.charge(1);
            }
            match next {
                FrameStep::Continue => {}
                FrameStep::Ask(q) => {
                    #[cfg(debug_assertions)]
                    {
                        budget.layout_work.child_questions += 1;
                    }
                    w.clear_answer(&self.state.arena);
                    if let Err(e) = self.ask(&mut w, q) {
                        return self.refuse(w, e);
                    }
                }
                FrameStep::Refuse(error) => return self.refuse(w, error),
                FrameStep::Shape(inputs) => {
                    let batch = self.shape(&mut w, inputs);
                    if !batch.requests.is_empty() {
                        self.state.current = Some(w);
                        if !self.writes.is_empty() {
                            self.cancel();
                            self.apply_writes();
                        }
                        return Poll::NeedsShaping(batch);
                    }
                }
                FrameStep::Finish(mut answer) => {
                    w.clear_answer(&self.state.arena);
                    let frame = w.stack.pop().unwrap();
                    let cache = self.state.caches.get_mut(&frame.node).unwrap();
                    let mut provisional = frame.provisional;
                    match (answer, frame.input) {
                        (FrameAnswer::Layout(id), CacheInput::Box(kind, space, epoch)) => {
                            let f = self.state.arena.get(id);
                            assert_eq!(f.key, (space, epoch));
                            provisional = f.provisional.or(provisional);
                            let id = if provisional != f.provisional {
                                let stamped = self.state.arena.insert(Fragment {
                                    provisional,
                                    ..(*f).clone()
                                });
                                self.state.arena.release(id);
                                answer = FrameAnswer::Layout(stamped);
                                stamped
                            } else {
                                id
                            };
                            cache.store(frame.solver_id, kind, id);
                            self.state.arena.release_space(space)
                        }
                        (FrameAnswer::Intrinsic(s), CacheInput::Intrinsic(k)) => {
                            if provisional.is_none() {
                                cache.store_intrinsic(frame.solver_id, k, s)
                            }
                        }
                        _ => panic!("solver answered a different question"),
                    }
                    if let Some(parent) = w.stack.last_mut() {
                        parent.provisional = parent.provisional.max(provisional)
                    }
                    w.answer = Some(Ok(answer));
                }
            }
            self.state.current = Some(w);
        }
        Poll::Yielded
    }
}
impl<T: LayoutTree> Drop for LayoutJob<T> {
    fn drop(&mut self) {
        self.state.retire_session();
    }
}
impl JobState {
    fn new(session: u64, generation: u64) -> Self {
        Self {
            session,
            generation,
            ..Default::default()
        }
    }
    pub fn drain_releases(&mut self, limit: usize) -> usize {
        let mut spent = 0;
        while spent < limit {
            let Some(work) = self.retired.front_mut() else {
                break;
            };
            if work.retire_one(&self.arena) {
                self.retired.pop_front();
            }
            spent += 1;
        }
        spent + self.arena.release_queue().drain(limit - spent)
    }
    fn retire_session(&mut self) {
        if let Some(work) = self.current.take() {
            self.retired.push_back(work);
        }
        self.txn.clear(&self.arena);
        if let Some(id) = self.accepted.take() {
            self.arena.release(id)
        }
        for (_, (s, _, f)) in self.accepted_roots.drain() {
            self.arena.release_space(s);
            self.arena.release(f);
        }
        for (_, (f, _)) in self.patched_live.drain() {
            self.arena.release(f);
        }
        for (_, mut obs) in self.observed.drain() {
            obs.release_all(&self.arena);
        }
        self.caches.clear();
        while self.drain_releases(RELEASE_PER_CHARGE) > 0 {}
    }
}

pub trait Job {
    fn step(&mut self, budget: &mut Budget) -> Poll;
    fn deliver_shaping(
        &mut self,
        ticket: ShapeTicket,
        result: Result<ShapedRun, ShapeFailure>,
    ) -> Result<(), Stale>;
    fn cancel(self);
}
impl<T: LayoutTree> Job for &mut LayoutJob<T> {
    fn step(&mut self, budget: &mut Budget) -> Poll {
        LayoutJob::step(self, budget)
    }
    fn deliver_shaping(
        &mut self,
        ticket: ShapeTicket,
        result: Result<ShapedRun, ShapeFailure>,
    ) -> Result<(), Stale> {
        LayoutJob::deliver_shaping(self, ticket, result)
    }
    fn cancel(self) {
        LayoutJob::cancel(self)
    }
}

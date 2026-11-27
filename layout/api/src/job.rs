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
}
impl Budget {
    pub fn new(units: u32) -> Self {
        Self {
            remaining: units,
            spent: 0,
            #[cfg(debug_assertions)]
            flex_paths: None,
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
    Busy,
    UnknownNode,
    UnsupportedWritingMode,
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
    apply_offer: fn(&SimpleTree, NodeKey, &mut ConstraintSpace) -> Result<(), LayoutRefusal>,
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
        tree: &SimpleTree,
        question: &Question,
    ) -> Result<Box<dyn SolverFrame>, LayoutRefusal> {
        // A tree that never held a measured leaf has no table to consult. A leaf
        // answers block, flex and grid questions; any other goes to its solver.
        if let Some(table) = &tree.leaves {
            if matches!(question.solver, Solver::Block | Solver::Flex | Solver::Grid) {
                if let Some(source) = table.get(question.node) {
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
enum CacheInput {
    Box(CacheKind, SpaceId, Epoch),
    Intrinsic(IntrinsicInput),
}
struct ActiveFrame {
    solver_id: Solver,
    node: NodeKey,
    input: CacheInput,
    solver: Box<dyn SolverFrame>,
    shaping: Vec<ShapeResult>,
    provisional: Option<EstimateRevision>,
}
type Answer = Result<FrameAnswer, LayoutRefusal>;
#[derive(Default)]
struct Work {
    stack: Vec<ActiveFrame>,
    answer: Option<Answer>,
    diff: Option<ReceiptDiffJob>,
    root: Option<FragmentId>,
    next_run: u32,
    requested: usize,
    received: usize,
}
impl Work {
    fn clear_answer(&mut self, arena: &FragmentArena) {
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
pub enum WriteDisposition {
    Applied,
    Queued,
}
type Write = Box<dyn FnOnce(&mut SimpleTree)>;
pub struct LayoutJob {
    session: u64,
    generation: u64,
    serial: u64,
    tree: SimpleTree,
    registry: SolverRegistry,
    arena: FragmentArena,
    caches: HashMap<NodeKey, NodeCache>,
    current: Option<Work>,
    retired: LinkedList<Work>,
    reclaim_next: bool,
    accepted: Option<FragmentId>,
    cancellations: u32,
    writes: VecDeque<Write>,
    pending: HashMap<ShapeTicket, (usize, ShapeInput)>,
    shapes: HashMap<Rc<ShapeInput>, Rc<ShapedRun>>,
    shape_order: VecDeque<Rc<ShapeInput>>,
}
impl LayoutJob {
    pub fn new(
        session: u64,
        generation: u64,
        mut tree: SimpleTree,
        registry: SolverRegistry,
    ) -> Self {
        tree.removed = Some(Vec::new());
        Self {
            session,
            generation,
            serial: 0,
            tree,
            registry,
            arena: FragmentArena::default(),
            caches: HashMap::new(),
            current: None,
            retired: LinkedList::new(),
            reclaim_next: false,
            accepted: None,
            cancellations: 0,
            writes: VecDeque::new(),
            pending: HashMap::new(),
            shapes: HashMap::new(),
            shape_order: VecDeque::new(),
        }
    }
    pub fn arena(&self) -> &FragmentArena {
        &self.arena
    }
    pub fn tree(&self) -> &SimpleTree {
        &self.tree
    }
    pub fn accepted_root(&self) -> Option<FragmentId> {
        self.accepted
    }
    pub fn consecutive_cancellations(&self) -> u32 {
        self.cancellations
    }
    pub fn start(
        &mut self,
        node: NodeKey,
        space: ConstraintSpace,
        solver: Solver,
    ) -> Result<(), LayoutRefusal> {
        if self.current.is_some() {
            return Err(LayoutRefusal::Busy);
        }
        self.apply_writes();
        self.serial = self.serial.checked_add(1).expect("job counter exhausted");
        let mut work = Work::default();
        self.ask(
            &mut work,
            Question {
                solver,
                node,
                kind: QuestionKind::Layout(space),
            },
        )?;
        self.current = Some(work);
        Ok(())
    }
    fn ask(&mut self, work: &mut Work, mut q: Question) -> Result<(), LayoutRefusal> {
        if !self.tree.contains(q.node) {
            return Err(LayoutRefusal::UnknownNode);
        }
        if self.tree.deps(q.node).nan_lengths != 0 {
            return Err(LayoutRefusal::InvalidLength(UnitDiagnostic::NanInput));
        }
        let cache = self.caches.get(&q.node);
        let kind = if matches!(q.kind, QuestionKind::Measure(_)) {
            CacheKind::Measure
        } else {
            CacheKind::Layout
        };
        let input = match &mut q.kind {
            QuestionKind::Layout(space) | QuestionKind::Measure(space) => {
                if let Some(leaf) = self.registry.leaf.filter(|_| self.tree.leaves.is_some()) {
                    (leaf.apply_offer)(&self.tree, q.node, space)?;
                }
                let id = self.arena.intern_space(space, self.tree.deps(q.node));
                let epoch = self.tree.epoch(q.node);
                if let Some((hit, _)) = cache.and_then(|c| c.lookup(q.solver, kind, (id, epoch))) {
                    self.arena.release_space(id);
                    self.arena.retain(hit);
                    work.answer = Some(Ok(FrameAnswer::Layout(hit)));
                    return Ok(());
                }
                *space = self.arena.space(id);
                CacheInput::Box(kind, id, epoch)
            }
            QuestionKind::Intrinsic(i) => {
                i.epoch = self.tree.epoch(q.node);
                if let Some(hit) = cache.and_then(|c| c.intrinsic(q.solver, *i)) {
                    work.answer = Some(Ok(FrameAnswer::Intrinsic(hit)));
                    return Ok(());
                }
                CacheInput::Intrinsic(*i)
            }
        };
        match self.registry.frame(&self.tree, &q) {
            Ok(solver) => {
                self.caches
                    .entry(q.node)
                    .or_insert_with(|| NodeCache::new(&self.arena, q.node));
                work.stack.push(ActiveFrame {
                    solver_id: q.solver,
                    node: q.node,
                    input,
                    solver,
                    shaping: Vec::new(),
                    provisional: None,
                });
                Ok(())
            }
            Err(e) => {
                if let CacheInput::Box(_, id, _) = input {
                    self.arena.release_space(id)
                }
                Err(e)
            }
        }
    }
    pub fn cancel(&mut self) {
        if let Some(work) = self.current.take() {
            self.retired.push_back(work);
            self.cancellations = self.cancellations.saturating_add(1)
        }
    }
    /// Call only for a layout- or text-affecting turn. Paint writes run independently.
    pub fn write(&mut self, edit: impl FnOnce(&mut SimpleTree) + 'static) -> WriteDisposition {
        self.writes.push_back(Box::new(edit));
        if self.cancellations >= 2
            && self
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
            self.tree.begin_turn();
        }
        for edit in self.writes.drain(..) {
            edit(&mut self.tree)
        }
        if let Some(removed) = &mut self.tree.removed {
            for node in removed.drain(..) {
                self.caches.remove(&node);
            }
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
                frame.provisional = Some(EstimateRevision(self.serial));
                w.received += 1;
                continue;
            }
            if let Some(hit) = self.shapes.get(&input) {
                shaping.push(Ok(hit.clone()));
                w.received += 1;
                continue;
            }
            shaping.push(Err(ShapeFailure::Unavailable));
            let run_index = w.next_run;
            w.next_run = w.next_run.checked_add(1).expect("job run index exhausted");
            let ticket = ShapeTicket {
                session: self.session,
                generation: self.generation,
                job_id: self.serial,
                node,
                epoch: self.tree.epoch(node),
                run_index,
            };
            assert!(
                self.pending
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
        let (idx, input) = self.pending.remove(&ticket).ok_or(Stale)?;
        let result = result.and_then(|run| {
            if !input.request().accepts(&run) {
                return Err(ShapeFailure::InvalidReply);
            }
            let run = Rc::new(run);
            if !self.shapes.contains_key(&input) {
                const CAPACITY: usize = 256;
                if self.shape_order.len() == CAPACITY {
                    let oldest = self.shape_order.pop_front().unwrap();
                    self.shapes.remove(&oldest);
                }
                let input = Rc::new(input);
                self.shape_order.push_back(input.clone());
                self.shapes.insert(input, run.clone());
            }
            Ok(run)
        });
        if ticket.job_id != self.serial
            || !self.tree.contains(ticket.node)
            || self.tree.epoch(ticket.node) != ticket.epoch
        {
            return Err(Stale);
        }
        let work = self.current.as_mut().ok_or(Stale)?;
        let frame = work.stack.last_mut().unwrap();
        if result.is_err() {
            frame.provisional = Some(EstimateRevision(self.serial))
        }
        frame.shaping[idx] = result;
        work.received += 1;
        Ok(())
    }
    fn refuse(&mut self, work: Work, error: LayoutRefusal) -> Poll {
        self.retired.push_back(work);
        Poll::Refused(error)
    }

    /// While waiting, subsequent polls issue an empty batch. An issued ticket is delivered once.
    pub fn step(&mut self, budget: &mut Budget) -> Poll {
        while budget.remaining > 0 {
            let Some(mut w) = self.current.take() else {
                if budget.charge(1) {
                    self.drain_releases(RELEASE_PER_CHARGE);
                }
                return Poll::Yielded;
            };
            if w.received < w.requested {
                self.current = Some(w);
                return Poll::NeedsShaping(ShapeBatch::default());
            }
            if w.stack.is_empty() && w.diff.is_none() {
                let Some(Ok(FrameAnswer::Layout(root))) = w.answer.take() else {
                    unreachable!("root must answer a layout question")
                };
                w.root = Some(root);
                w.diff = Some(ReceiptDiffJob::new(&self.arena, self.accepted, root));
            }
            if let Some(diff) = &mut w.diff {
                if let Some(receipt) = diff.step(budget) {
                    let root = w.root.take().unwrap();
                    if let Some(old) = self.accepted.replace(root) {
                        self.arena.release(old)
                    }
                    drop(w);
                    self.cancellations = 0;
                    self.apply_writes();
                    return Poll::Done(AcceptedLayout { root, receipt });
                }
                self.current = Some(w);
                return Poll::Yielded;
            }
            if self.reclaim_next
                && (!self.retired.is_empty() || !self.arena.release_queue().is_empty())
            {
                budget.charge(1);
                self.drain_releases(RELEASE_PER_CHARGE);
                self.reclaim_next = false;
                self.current = Some(w);
                continue;
            }
            self.reclaim_next = true;
            let frame = w.stack.last_mut().unwrap();
            let key = match frame.input {
                CacheInput::Box(_, s, e) => Some((s, e)),
                _ => None,
            };
            let proof = match w.answer {
                Some(Ok(FrameAnswer::Layout(id))) => Some(self.arena.get(id).proof),
                _ => None,
            };
            let mut ctx = StepContext {
                tree: &self.tree,
                arena: &self.arena,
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
                    w.clear_answer(&self.arena);
                    if let Err(e) = self.ask(&mut w, q) {
                        return self.refuse(w, e);
                    }
                }
                FrameStep::Refuse(error) => return self.refuse(w, error),
                FrameStep::Shape(inputs) => {
                    let batch = self.shape(&mut w, inputs);
                    if !batch.requests.is_empty() {
                        self.current = Some(w);
                        if !self.writes.is_empty() {
                            self.cancel();
                            self.apply_writes();
                        }
                        return Poll::NeedsShaping(batch);
                    }
                }
                FrameStep::Finish(mut answer) => {
                    w.clear_answer(&self.arena);
                    let frame = w.stack.pop().unwrap();
                    let cache = self.caches.get_mut(&frame.node).unwrap();
                    let mut provisional = frame.provisional;
                    match (answer, frame.input) {
                        (FrameAnswer::Layout(id), CacheInput::Box(kind, space, epoch)) => {
                            let f = self.arena.get(id);
                            assert_eq!(f.key, (space, epoch));
                            provisional = f.provisional.or(provisional);
                            let id = if provisional != f.provisional {
                                let stamped = self.arena.insert(Fragment {
                                    provisional,
                                    ..(*f).clone()
                                });
                                self.arena.release(id);
                                answer = FrameAnswer::Layout(stamped);
                                stamped
                            } else {
                                id
                            };
                            cache.store(frame.solver_id, kind, id);
                            self.arena.release_space(space)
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
            self.current = Some(w);
        }
        Poll::Yielded
    }
}
impl Drop for LayoutJob {
    fn drop(&mut self) {
        self.cancel();
        if let Some(id) = self.accepted.take() {
            self.arena.release(id)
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
impl Job for &mut LayoutJob {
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

//! Immutable fragments. Each allocation, cache entry and accepted root owns a reference.
use crate::no_std_collections::HashMap;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::{child_list::*, space::*, types::*, LineRecord};
use alloc::{collections::VecDeque, rc::Rc};
use core::cell::RefCell;
use exact_layout_unit::*;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Fragment {
    pub node: NodeKey,
    /// Zero-based fragment order for this node. Inline pieces use line order.
    pub index: u32,
    pub key: (SpaceId, Epoch),
    pub size: LayoutSize,
    pub children: ChildList,
    pub lines: Option<LinesId>,
    pub overflow: LayoutRect,
    pub scroll: Option<crate::ScrollGeometry>,
    pub baselines: Baselines,
    pub padding: LayoutSides,
    pub border: LayoutSides,
    pub bfc_block_offset: Option<LayoutUnit>,
    pub self_collapsing: bool,
    pub end_margin_strut: MarginStrut,
    pub exclusions_out: Option<ExclusionSpaceId>,
    pub break_token: Option<BreakTokenId>,
    pub out_of_flow: Box<[OutOfFlow]>,
    pub proof: HeightProof,
    pub provisional: Option<EstimateRevision>,
}

impl Fragment {
    /// The child's contribution to its parent's overflow (CSS Overflow 3 §2.2).
    pub fn overflow_for_parent(&self, style: &crate::BoxStyle) -> LayoutRect {
        use crate::Overflow;
        let [inline, block] = style.overflow;
        let [x, y] = if style.writing.mode == WritingMode::HorizontalTb {
            [inline, block]
        } else {
            [block, inline]
        };
        let mut rect = self.overflow;
        if x != Overflow::Visible {
            rect.x = LayoutUnit::ZERO;
            rect.width = self.size.width;
        }
        if y != Overflow::Visible {
            rect.y = LayoutUnit::ZERO;
            rect.height = self.size.height;
        }
        rect
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct IntrinsicInput {
    pub writing: Writing,
    pub epoch: Epoch,
    pub env: EnvRevision,
    pub percent_basis: [Option<LayoutUnit>; 2],
    pub definite_block: Option<LayoutUnit>,
    /// Ask for inline content with the box's preferred inline size ignored.
    pub ignore_preferred_inline_size: bool,
    /// Measure the inline content before applying the box's inline min/max.
    pub ignore_inline_bounds: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MinMaxSizes {
    pub min_content: LayoutUnit,
    pub max_content: LayoutUnit,
}

/// Queued work that frees one value a step. A list is boxed behind this one method, so
/// a queue of them holds no other code for a list's type.
pub(crate) trait Steps {
    /// Frees one value; whether there was one.
    fn step(&mut self) -> bool;
}
impl<I: Iterator> Steps for I {
    fn step(&mut self) -> bool {
        self.next().is_some()
    }
}

enum Release {
    Items(Box<dyn Steps>),
    Fragment(FragmentId),
    Children(crate::child_list::Released),
    Directory(Vec<Rc<crate::child_list::Chunk>>),
    Space(SpaceId),
    Exclusions(ExclusionSpaceId),
    Break(BreakTokenId),
    Lines(LinesId),
    Chunk(Rc<crate::child_list::Chunk>, usize),
}
/// The releases the queue's first list holds, and each chunk after it: more than the
/// queue of an ordinary turn, so that only a bulk turn's queue spills.
const QUEUED: usize = 4096;

/// Release work in the order it was queued. The first `QUEUED` are one list, which a
/// drain reads; what is queued while that list is full goes after it in chunks of
/// `QUEUED`, each of which becomes the list in its turn. Queueing a release so moves at
/// most a list of `QUEUED`, and a turn that queues one for each of its boxes grows the
/// queue a chunk at a time (LLP 1186 §3.3).
struct Pending {
    first: VecDeque<Release>,
    spilled: alloc::collections::LinkedList<VecDeque<Release>>,
    /// The releases in `spilled`.
    after: usize,
    /// The length `first` may reach: `QUEUED`, or nothing while a chunk comes after it.
    room: usize,
}
impl Default for Pending {
    fn default() -> Self {
        Self {
            first: VecDeque::new(),
            spilled: Default::default(),
            after: 0,
            room: QUEUED,
        }
    }
}
impl Pending {
    #[inline]
    fn push_back(&mut self, work: Release) {
        if self.first.len() < self.room {
            self.first.push_back(work)
        } else {
            self.spill(work)
        }
    }
    #[inline(never)]
    fn spill(&mut self, work: Release) {
        let full = |chunk: &VecDeque<Release>| chunk.len() == QUEUED;
        if self.spilled.back().is_none_or(full) {
            self.spilled.push_back(VecDeque::with_capacity(QUEUED));
        }
        self.spilled.back_mut().unwrap().push_back(work);
        (self.after, self.room) = (self.after + 1, 0);
    }
    #[inline]
    fn pop_front(&mut self) -> Option<Release> {
        match self.first.pop_front() {
            None if self.after != 0 => self.refill(),
            work => work,
        }
    }
    #[inline(never)]
    fn refill(&mut self) -> Option<Release> {
        self.first = self.spilled.pop_front()?;
        self.after -= self.first.len();
        if self.after == 0 {
            self.room = QUEUED;
        }
        self.first.pop_front()
    }
    fn is_empty(&self) -> bool {
        self.first.is_empty() && self.after == 0
    }
    fn len(&self) -> usize {
        self.first.len() + self.after
    }
}

#[derive(Default)]
pub(crate) struct Storage {
    next: u32,
    fragments: crate::pages::Pages<(Rc<Fragment>, usize)>,
    pending: Pending,
    spaces: SpaceInterner,
    exclusions: ExclusionSpaceInterner,
    lines: Option<Box<dyn crate::lines::LineTable>>,
    breaks: Interner<Vec<u8>>,
    /// Column records by container; none in an arena that never held one.
    /// Behind a trait object made only where a record is set, so an arena
    /// that never holds one links none of the table's code.
    columns: Option<Box<dyn ColumnTable>>,
}

/// The column records of an arena.
trait ColumnTable {
    fn get(&self, node: NodeKey) -> Option<Rc<ColumnRecord>>;
    fn put(&mut self, node: NodeKey, record: Option<ColumnRecord>) -> Option<Rc<ColumnRecord>>;
    fn containers(&self) -> Vec<NodeKey>;
    /// Takes a record out: the steps that free it, a reference or a column a step.
    fn retire(&mut self, store: &Store) -> Option<Box<dyn Steps>>;
}

impl ColumnTable for HashMap<NodeKey, Rc<ColumnRecord>> {
    fn get(&self, node: NodeKey) -> Option<Rc<ColumnRecord>> {
        HashMap::get(self, &node).cloned()
    }
    fn put(&mut self, node: NodeKey, record: Option<ColumnRecord>) -> Option<Rc<ColumnRecord>> {
        match record {
            Some(record) => self.insert(node, Rc::new(record)),
            None => self.remove(&node),
        }
    }
    fn containers(&self) -> Vec<NodeKey> {
        self.keys().copied().collect()
    }
    fn retire(&mut self, store: &Store) -> Option<Box<dyn Steps>> {
        let node = *self.keys().next()?;
        let record = Rc::unwrap_or_clone(self.remove(&node)?);
        let pieces = record.columns.into_iter().flat_map(|column| {
            let pieces = column.pieces.into_iter();
            pieces.map(|piece| Some(piece.fragment)).chain([None])
        });
        // The queue the steps wait in is the arena's own.
        let store = Rc::downgrade(store);
        let held = pieces.chain([Some(record.content)]);
        Some(Box::new(held.map(move |id| {
            if let Some((id, store)) = id.zip(store.upgrade()) {
                FragmentArena { store }.release(id);
            }
        })))
    }
}

/// What a multi-column container's last layout cut, kept so the next
/// layout of the same container can take back the columns an edit left
/// alone. A cache, never a source of truth: a solver takes a column back
/// only where every box with a piece in it is unchanged. The record holds a
/// reference to its content and to every piece, is bound to its container
/// and arena, and goes when the container is removed or stops establishing
/// columns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnRecord {
    pub node: NodeKey,
    /// The unbroken column content the columns were cut from.
    pub content: FragmentId,
    pub column_width: LayoutUnit,
    pub block_size: LayoutUnit,
    pub columns: Vec<RecordedColumn>,
}

/// One recorded column: its pieces, offset from the column's top, the
/// solver's encoding of where the next column resumes, and the band of the
/// unbroken content its cut read, from `start` to `reach` inclusive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedColumn {
    pub pieces: Vec<PlacedChild>,
    pub next: Option<Vec<u8>>,
    pub start: LayoutUnit,
    pub reach: LayoutUnit,
}

impl ColumnRecord {
    fn ids(&self) -> impl Iterator<Item = FragmentId> + '_ {
        core::iter::once(self.content).chain(
            self.columns
                .iter()
                .flat_map(|column| column.pieces.iter().map(|p| p.fragment)),
        )
    }
}
impl Storage {
    fn retain(&mut self, id: FragmentId) {
        self.fragments.get_mut(&id).expect("unknown fragment").1 += 1
    }
    fn release_space(&mut self, id: SpaceId) {
        let space = self.spaces.get(id).expect("unknown space");
        let (exclusions, token) = (space.exclusions, space.incoming_break);
        self.spaces.release(id);
        if let Some(e) = exclusions {
            self.pending.push_back(Release::Exclusions(e));
        }
        if let Some(t) = token {
            self.pending.push_back(Release::Break(t));
        }
    }
    fn retain_space_edges(&mut self, id: SpaceId) {
        let space = self.spaces.get(id).expect("unknown space");
        if let Some(e) = space.exclusions {
            self.exclusions.retain(e)
        }
        if let Some(t) = space.incoming_break {
            self.breaks.retain(t.0)
        }
    }
    /// The last reference frees the list a line a step: the table, which only an arena
    /// that held lines has, hands back the steps.
    fn release_lines(&mut self, id: LinesId) {
        if let Some(steps) = self.lines.as_mut().unwrap().release(id.0) {
            self.pending.push_back(Release::Items(steps));
        }
    }
    /// A step frees one value; a list of at most eight is freed here.
    fn retire_values<T: 'static>(&mut self, values: impl Iterator<Item = T> + 'static) {
        if let Some(steps) = steps_of(values) {
            self.pending.push_back(Release::Items(steps));
        }
    }
    fn release_one(&mut self, work: Release) {
        match work {
            Release::Items(_) => unreachable!("drained outside the arena borrow"),
            Release::Space(id) => self.release_space(id),
            Release::Exclusions(e) => {
                self.exclusions.release(e);
            }
            Release::Break(t) => {
                self.breaks.release(t.0);
            }
            Release::Lines(l) => self.release_lines(l),
            Release::Directory(mut directory) => {
                directory.pop();
                if !directory.is_empty() {
                    self.pending.push_back(Release::Directory(directory))
                }
            }
            Release::Fragment(id) => {
                let (_, refs) = self.fragments.get_mut(&id).expect("unknown fragment");
                *refs -= 1;
                if *refs != 0 {
                    return;
                }
                let (f, _) = self.fragments.remove(&id).unwrap();
                self.pending.push_back(Release::Space(f.key.0));
                if let Some(e) = f.exclusions_out {
                    self.pending.push_back(Release::Exclusions(e));
                }
                if let Some(t) = f.break_token {
                    self.pending.push_back(Release::Break(t));
                }
                if let Some(l) = f.lines {
                    self.pending.push_back(Release::Lines(l));
                }
                if !f.children.is_empty() {
                    self.pending
                        .push_back(Release::Children(f.children.released()))
                }
            }
            Release::Children(mut children) => {
                if let Some(chunk) = children.take_last_chunk() {
                    if chunk.release() {
                        self.pending.push_back(Release::Chunk(chunk, 0))
                    }
                    if !children.is_empty() {
                        self.pending.push_back(Release::Children(children))
                    } else if let Some(directory) = children.take_directory() {
                        if !directory.is_empty() {
                            self.pending.push_back(Release::Directory(directory))
                        }
                    }
                }
            }
            Release::Chunk(chunk, i) => {
                let id = chunk[i].fragment;
                if i + 1 < chunk.len() {
                    self.pending.push_back(Release::Chunk(chunk, i + 1))
                }
                self.release_one(Release::Fragment(id));
            }
        }
    }
}
pub(crate) type Store = Rc<RefCell<Storage>>;
/// An arena as a lookup of lines names it.
pub(crate) type Within = alloc::rc::Weak<RefCell<Storage>>;
#[derive(Clone)]
pub struct FragmentArena {
    pub(crate) store: Store,
}
impl Default for FragmentArena {
    fn default() -> Self {
        let mut store = Storage::default();
        // Space zero is the session's permanent unconstrained space.
        store
            .spaces
            .intern(&ConstraintSpace::default(), &SubtreeDeps::default());
        Self {
            store: Rc::new(RefCell::new(store)),
        }
    }
}
impl FragmentArena {
    pub fn insert(&self, mut f: Fragment) -> FragmentId {
        f.children.hold(self);
        f.children.give();
        if f.scroll.is_some() {
            let clamp = |baseline: LayoutUnit| baseline.clamp(LayoutUnit::ZERO, f.size.height);
            f.baselines.first = f.baselines.first.map(clamp);
            f.baselines.last = f.baselines.last.map(clamp);
        }
        let mut s = self.store.borrow_mut();
        s.spaces.retain(f.key.0);
        s.retain_space_edges(f.key.0);
        if let Some(e) = f.exclusions_out {
            s.exclusions.retain(e)
        }
        if let Some(l) = f.lines {
            s.lines.as_mut().unwrap().retain(l.0)
        }
        if let Some(t) = f.break_token {
            s.breaks.retain(t.0)
        }
        let id = FragmentId(s.next);
        s.next = s.next.checked_add(1).expect("fragment arena exhausted");
        s.fragments.get_or_insert_with(id, || (Rc::new(f), 1));
        id
    }
    pub fn get(&self, id: FragmentId) -> Rc<Fragment> {
        self.store
            .borrow()
            .fragments
            .get(&id)
            .expect("unknown fragment")
            .0
            .clone()
    }
    /// Each fragment held with its references, and the fragments each distinct child
    /// list holds one reference to: for a check that every reference has an owner.
    pub(crate) fn references(&self) -> (Vec<(FragmentId, usize)>, Vec<FragmentId>, usize) {
        let s = self.store.borrow();
        let mut counts: Vec<_> = s
            .fragments
            .iter()
            .map(|(slot, (_, n))| (FragmentId(slot as u32), *n))
            .collect();
        counts.sort();
        let mut lists = crate::no_std_collections::HashSet::new();
        let mut held = Vec::new();
        for (_, (fragment, _)) in s.fragments.iter() {
            for chunk in fragment.children.chunks() {
                if lists.insert(chunk.as_ptr()) {
                    held.extend(chunk.iter().map(|child| child.fragment));
                }
            }
        }
        (counts, held, s.pending.len())
    }
    /// How many fragments the arena holds: what a session retains. Public for tests.
    pub fn fragment_count(&self) -> usize {
        self.store.borrow().fragments.len()
    }
    pub fn contains(&self, id: FragmentId) -> bool {
        self.store.borrow().fragments.get(&id).is_some()
    }
    pub fn retain(&self, id: FragmentId) {
        self.store.borrow_mut().retain(id)
    }
    pub fn release(&self, id: FragmentId) {
        let mut s = self.store.borrow_mut();
        let refs = &mut s.fragments.get_mut(&id).expect("unknown fragment").1;
        if *refs > 1 {
            *refs -= 1
        } else {
            s.pending.push_back(Release::Fragment(id))
        }
    }
    /// Release records containing owned allocations alongside the fragment edges: a
    /// step takes one from the iterator and drops it. An iterator that yields at most
    /// eight is drained here.
    pub fn retire_values<T: 'static>(
        &self,
        values: impl IntoIterator<Item = T, IntoIter: Iterator + 'static>,
    ) {
        if let Some(steps) = steps_of(values.into_iter()) {
            self.queue(steps);
        }
    }
    /// `retire_values` for a list its holder owns: one of more than eight is queued to
    /// be freed a value a step, and a shorter one is dropped as any list is, by the
    /// code its holder already has for it.
    pub fn retire_list<T: 'static>(&self, list: Vec<T>) {
        if list.len() > 8 {
            self.queue(Box::new(list.into_iter()));
        }
    }
    /// Owns `chunk`: one that held no references takes one for each of its children.
    pub(crate) fn own(&self, chunk: &crate::child_list::Chunk) {
        if chunk.retain(&self.store) {
            let mut s = self.store.borrow_mut();
            for child in chunk.iter() {
                s.retain(child.fragment)
            }
        }
    }
    /// Owns `chunk` no longer.
    pub(crate) fn disown(&self, chunk: Rc<crate::child_list::Chunk>) {
        if chunk.release() {
            self.later(Release::Chunk(chunk, 0))
        }
    }
    /// Releases a list that owns its chunks, a chunk a step.
    pub(crate) fn retire_children(&self, list: crate::child_list::Released) {
        self.later(Release::Children(list))
    }
    pub(crate) fn retire_steps(&self, steps: impl Steps + 'static) {
        self.queue(Box::new(steps));
    }
    fn queue(&self, steps: Box<dyn Steps>) {
        self.later(Release::Items(steps))
    }
    /// One body for every list: a caller holds only the call.
    #[inline(never)]
    fn later(&self, work: Release) {
        self.store.borrow_mut().pending.push_back(work);
    }
    #[inline]
    pub(crate) fn fragment_proof(&self, id: FragmentId) -> HeightProof {
        self.store
            .borrow()
            .fragments
            .get(&id)
            .expect("unknown fragment")
            .0
            .proof
    }
    #[inline]
    pub(crate) fn fragment_key_and_provisional(
        &self,
        id: FragmentId,
    ) -> ((SpaceId, Epoch), Option<EstimateRevision>) {
        let s = self.store.borrow();
        let f = &s.fragments.get(&id).expect("unknown fragment").0;
        (f.key, f.provisional)
    }
    /// Public for tests.
    pub fn release_queue(&self) -> ReleaseQueue {
        ReleaseQueue(self.clone())
    }
    #[inline]
    pub(crate) fn has_pending_releases(&self) -> bool {
        !self.store.borrow().pending.is_empty()
    }
    /// Public for tests.
    pub fn intern_space(&self, v: &ConstraintSpace, deps: &SubtreeDeps) -> SpaceId {
        let mut s = self.store.borrow_mut();
        let id = s.spaces.intern(v, deps);
        if v.exclusions.is_some() || v.incoming_break.is_some() {
            s.retain_space_edges(id);
        }
        id
    }
    pub(crate) fn intern_space_in_place(
        &self,
        v: &mut ConstraintSpace,
        deps: &SubtreeDeps,
    ) -> SpaceId {
        v.normalize_in_place(deps);
        let mut s = self.store.borrow_mut();
        let id = s.spaces.intern_normalized(v);
        if v.exclusions.is_some() || v.incoming_break.is_some() {
            s.retain_space_edges(id);
        }
        id
    }
    pub fn space(&self, id: SpaceId) -> ConstraintSpace {
        self.store
            .borrow()
            .spaces
            .get(id)
            .expect("unknown space")
            .clone()
    }
    /// Public for tests.
    pub fn release_space(&self, id: SpaceId) {
        self.store.borrow_mut().release_space(id)
    }
    pub(crate) fn retain_space(&self, id: SpaceId) {
        let mut s = self.store.borrow_mut();
        s.spaces.retain(id);
        s.retain_space_edges(id);
    }
    pub fn intern_exclusions(&self, v: ExclusionSpace) -> Option<ExclusionSpaceId> {
        self.store.borrow_mut().exclusions.intern(v)
    }
    pub fn exclusions(&self, id: ExclusionSpaceId) -> ExclusionSpace {
        self.store
            .borrow()
            .exclusions
            .get(id)
            .expect("unknown exclusions")
            .clone()
    }
    pub fn release_exclusions(&self, id: ExclusionSpaceId) {
        self.store.borrow_mut().exclusions.release(id);
    }
    /// One poll of a lookup of lines: the lookup takes its hash where it was offered
    /// without one, then compares, and answers with the list's id once it is interned.
    /// A poll takes one charge whatever budget it is offered, 256 parts hashed or
    /// compared, so the arena has no call that interns a list whole. The polls of one
    /// lookup are all this arena's (LLP 1186 §3.1).
    pub fn poll_lines(
        &self,
        lookup: &mut crate::LineIntern,
        budget: &mut crate::Budget,
    ) -> Option<LinesId> {
        let began_here = lookup.began_in(&self.store);
        debug_assert!(
            began_here,
            "a lookup of lines polled in another arena than it began in"
        );
        let mut store = self.store.borrow_mut();
        let id = store
            .lines
            .get_or_insert_with(|| Box::<crate::lines::InternedLines>::default())
            .poll(lookup, budget)?;
        // An equal list was held already: the offered one goes a line a step.
        if let Some(offered) = lookup.take_records() {
            store.retire_values(offered.into_iter());
        }
        Some(id)
    }
    pub fn lines(&self, id: LinesId) -> Rc<Vec<LineRecord>> {
        self.store
            .borrow()
            .lines
            .as_ref()
            .and_then(|table| table.records(id.0))
            .expect("unknown lines")
    }
    pub fn with_lines<R>(&self, id: LinesId, read: impl FnOnce(&[LineRecord]) -> R) -> R {
        read(&self.lines(id))
    }
    pub fn release_lines(&self, id: LinesId) {
        self.store.borrow_mut().release_lines(id);
    }
    /// Public for tests.
    pub fn intern_break(&self, bytes: Vec<u8>) -> BreakTokenId {
        BreakTokenId(self.store.borrow_mut().breaks.intern(bytes))
    }
    pub(crate) fn break_token(&self, id: BreakTokenId) -> Vec<u8> {
        self.store
            .borrow()
            .breaks
            .get(id.0)
            .expect("unknown break")
            .clone()
    }
    /// The record of `node`'s last column cut, if any.
    pub fn column_record(&self, node: NodeKey) -> Option<Rc<ColumnRecord>> {
        self.store.borrow().columns.as_ref()?.get(node)
    }
    /// Replaces `node`'s column record, holding its fragments and releasing
    /// those of the record it replaces. `None` removes the record. A record
    /// for another container, or naming a fragment this arena does not hold
    /// or a content fragment of another node, is refused whole and changes
    /// nothing.
    pub fn set_column_record(&self, node: NodeKey, record: Option<ColumnRecord>) -> bool {
        if let Some(record) = &record {
            let store = self.store.borrow();
            let held = record.ids().all(|id| store.fragments.get(&id).is_some());
            if record.node != node
                || !held
                || store
                    .fragments
                    .get(&record.content)
                    .expect("held column content")
                    .0
                    .node
                    != node
            {
                return false;
            }
        }
        if let Some(record) = &record {
            for id in record.ids() {
                self.retain(id);
            }
        }
        let old = {
            let mut store = self.store.borrow_mut();
            match record {
                Some(record) => store
                    .columns
                    .get_or_insert_with(|| Box::new(HashMap::<NodeKey, Rc<ColumnRecord>>::new()))
                    .put(node, Some(record)),
                None => store
                    .columns
                    .as_mut()
                    .and_then(|table| table.put(node, None)),
            }
        };
        if let Some(old) = old {
            for id in old.ids() {
                self.release(id);
            }
        }
        true
    }
    /// Takes out one container's record and queues the release of what it holds;
    /// whether there was one.
    pub(crate) fn retire_column_record(&self) -> bool {
        let mut store = self.store.borrow_mut();
        let columns = store.columns.as_mut();
        let Some(steps) = columns.and_then(|table| table.retire(&self.store)) else {
            return false;
        };
        store.pending.push_back(Release::Items(steps));
        true
    }
    /// Removes the records of every container `keep` refuses; nothing to
    /// visit in an arena that never held a record.
    pub(crate) fn evict_column_records(&self, keep: impl Fn(NodeKey) -> bool) {
        let gone: Vec<NodeKey> = match &self.store.borrow().columns {
            Some(table) => table
                .containers()
                .into_iter()
                .filter(|&node| !keep(node))
                .collect(),
            None => return,
        };
        for node in gone {
            let old = self
                .store
                .borrow_mut()
                .columns
                .as_mut()
                .and_then(|t| t.put(node, None));
            if let Some(old) = old {
                for id in old.ids() {
                    self.release(id);
                }
            }
        }
    }
}
/// The steps that free a list a value at a time, or none for a list of at most eight,
/// which is freed here.
pub(crate) fn steps_of<T: 'static>(
    values: impl Iterator<Item = T> + 'static,
) -> Option<Box<dyn Steps>> {
    if values.size_hint().1.is_none_or(|most| most > 8) {
        return Some(Box::new(values));
    }
    values.for_each(drop);
    None
}
pub const RELEASE_PER_CHARGE: usize = 256;
pub struct ReleaseQueue(FragmentArena);
impl ReleaseQueue {
    pub fn is_empty(&self) -> bool {
        self.0.store.borrow().pending.is_empty()
    }
    pub fn drain(&mut self, limit: usize) -> usize {
        let mut storage = self.0.store.borrow_mut();
        for i in 0..limit {
            let Some(work) = storage.pending.pop_front() else {
                return i;
            };
            if let Release::Items(mut items) = work {
                drop(storage);
                let more = items.step();
                storage = self.0.store.borrow_mut();
                if more {
                    storage.pending.push_back(Release::Items(items));
                }
            } else {
                storage.release_one(work);
            }
        }
        limit
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheKind {
    Layout,
    Measure,
}
type Key = (SpaceId, Epoch);
type Entry = ((crate::Solver, Key), FragmentId);
pub struct NodeCache {
    pub(crate) observed: Option<Box<crate::incremental::ObservedNode>>,
    arena: FragmentArena,
    node: NodeKey,
    layouts: [Option<Entry>; 2],
    measure: Option<Entry>,
    /// Made when a parent first asks the box an intrinsic question: most boxes are
    /// asked none.
    intrinsics: Option<Box<[Intrinsic; 2]>>,
}
type Intrinsic = Option<((crate::Solver, IntrinsicInput), MinMaxSizes)>;
fn put<K: Copy + Eq, V: Copy>(slots: &mut [Option<(K, V)>], key: K, value: V) -> Option<V> {
    let end = slots
        .iter()
        .position(|v| v.is_some_and(|(k, _)| k == key))
        .unwrap_or(slots.len() - 1);
    let old = slots[end].map(|(_, v)| v);
    slots[..=end].rotate_right(1);
    slots[0] = Some((key, value));
    old
}
impl NodeCache {
    pub fn new(arena: &FragmentArena, node: NodeKey) -> Self {
        Self {
            arena: arena.clone(),
            observed: None,
            node,
            layouts: [None; 2],
            measure: None,
            intrinsics: None,
        }
    }
    pub fn store(&mut self, solver: crate::Solver, kind: CacheKind, id: FragmentId) {
        let f = self.arena.get(id);
        assert_eq!(f.node, self.node);
        if f.provisional.is_some() {
            return;
        }
        let slots = match kind {
            CacheKind::Layout => &mut self.layouts[..],
            CacheKind::Measure => core::slice::from_mut(&mut self.measure),
        };
        self.arena.retain(id);
        if let Some(old) = put(slots, (solver, f.key), id) {
            self.arena.release(old)
        }
    }
    /// The fragments the cache holds a reference to.
    pub(crate) fn held(&self) -> impl Iterator<Item = FragmentId> + '_ {
        self.layouts
            .iter()
            .chain([&self.measure])
            .flatten()
            .map(|(_, id)| *id)
    }
    /// A borrowed cache answer. Retain the id when giving it to another owner.
    pub fn lookup(
        &self,
        solver: crate::Solver,
        kind: CacheKind,
        key: Key,
    ) -> Option<(FragmentId, HeightProof)> {
        let slots = match kind {
            CacheKind::Layout => &self.layouts[..],
            CacheKind::Measure => core::slice::from_ref(&self.measure),
        };
        let (_, id) = slots.iter().flatten().find(|(k, _)| *k == (solver, key))?;
        Some((*id, self.arena.get(*id).proof))
    }
    pub fn store_intrinsic(
        &mut self,
        solver: crate::Solver,
        key: IntrinsicInput,
        sizes: MinMaxSizes,
    ) {
        let slots = self.intrinsics.get_or_insert_with(|| Box::new([None; 2]));
        put(&mut slots[..], (solver, key), sizes);
    }
    pub fn intrinsic(&self, solver: crate::Solver, key: IntrinsicInput) -> Option<MinMaxSizes> {
        self.intrinsics
            .iter()
            .flat_map(|slots| slots.iter())
            .flatten()
            .find(|(k, _)| *k == (solver, key))
            .map(|(_, s)| *s)
    }
}
// The observation and the solver's cached answers have the same node key.
impl crate::pages::Pages<Box<NodeCache>> {
    pub(crate) fn cache_for(&mut self, arena: &FragmentArena, node: NodeKey) -> &mut NodeCache {
        self.get_or_insert_with(node, || Box::new(NodeCache::new(arena, node)))
    }
    pub(crate) fn observation(&self, node: &NodeKey) -> Option<&crate::incremental::ObservedNode> {
        self.get(node)?.observed.as_deref()
    }
    pub(crate) fn observation_mut(
        &mut self,
        node: &NodeKey,
    ) -> Option<&mut crate::incremental::ObservedNode> {
        self.get_mut(node)?.observed.as_deref_mut()
    }
    pub(crate) fn take_observation(
        &mut self,
        node: &NodeKey,
    ) -> Option<Box<crate::incremental::ObservedNode>> {
        self.get_mut(node)?.observed.take()
    }
}
impl Drop for NodeCache {
    fn drop(&mut self) {
        if let Some(observation) = &mut self.observed {
            observation.release_all(&self.arena);
        }
        for (_, id) in self.layouts.iter().chain([&self.measure]).flatten() {
            self.arena.release(*id)
        }
    }
}

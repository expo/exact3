//! Immutable fragments. Each allocation, cache entry and accepted root owns a reference.
use crate::{child_list::*, space::*, types::*, LineRecord, LinesHash};
use exact_layout_unit::*;
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    rc::Rc,
};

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

enum Release {
    Fragment(FragmentId),
    Children(ChildList),
    Directory(Vec<Rc<[PlacedChild]>>),
    Space(SpaceId),
    Exclusions(ExclusionSpaceId),
    Break(BreakTokenId),
    Lines(LinesId),
    Chunk(Rc<[PlacedChild]>, usize),
}
#[derive(Default)]
struct Storage {
    next: u32,
    fragments: HashMap<FragmentId, (Rc<Fragment>, usize)>,
    chunks: HashMap<*const PlacedChild, usize>,
    pending: VecDeque<Release>,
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
        std::iter::once(self.content).chain(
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
    fn release_one(&mut self, work: Release) {
        match work {
            Release::Space(id) => self.release_space(id),
            Release::Exclusions(e) => {
                self.exclusions.release(e);
            }
            Release::Break(t) => {
                self.breaks.release(t.0);
            }
            Release::Lines(l) => {
                self.lines.as_mut().unwrap().release(l.0);
            }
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
                        .push_back(Release::Children(f.children.clone()))
                }
            }
            Release::Children(mut children) => {
                if let Some(chunk) = children.take_last_chunk() {
                    let ptr = chunk.as_ptr();
                    let refs = self.chunks.get_mut(&ptr).unwrap();
                    *refs -= 1;
                    if *refs == 0 {
                        self.chunks.remove(&ptr);
                        self.pending.push_back(Release::Chunk(chunk, 0))
                    }
                    if !children.is_empty() {
                        self.pending.push_back(Release::Children(children))
                    } else if let Some(directory) = children.into_directory() {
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
#[derive(Clone)]
pub struct FragmentArena {
    store: Rc<RefCell<Storage>>,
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
        for chunk in f.children.chunks() {
            let refs = s.chunks.entry(chunk.as_ptr()).or_default();
            *refs += 1;
            if *refs == 1 {
                for child in chunk.iter() {
                    s.retain(child.fragment)
                }
            }
        }
        let id = FragmentId(s.next);
        s.next = s.next.checked_add(1).expect("fragment arena exhausted");
        s.fragments.insert(id, (Rc::new(f), 1));
        id
    }
    pub fn get(&self, id: FragmentId) -> Rc<Fragment> {
        self.store.borrow().fragments[&id].0.clone()
    }
    /// Each fragment held with its references, and the fragments each distinct child
    /// list holds one reference to: for a check that every reference has an owner.
    pub(crate) fn references(&self) -> (Vec<(FragmentId, usize)>, Vec<FragmentId>, usize) {
        let s = self.store.borrow();
        let mut counts: Vec<_> = s.fragments.iter().map(|(id, (_, n))| (*id, *n)).collect();
        counts.sort();
        let mut lists = std::collections::HashSet::new();
        let mut held = Vec::new();
        for (fragment, _) in s.fragments.values() {
            for chunk in fragment.children.chunks() {
                if lists.insert(chunk.as_ptr()) {
                    held.extend(chunk.iter().map(|child| child.fragment));
                }
            }
        }
        (counts, held, s.pending.len())
    }
    /// How many fragments the arena holds: what a session retains.
    pub fn fragment_count(&self) -> usize {
        self.store.borrow().fragments.len()
    }
    pub fn contains(&self, id: FragmentId) -> bool {
        self.store.borrow().fragments.contains_key(&id)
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
    pub fn release_queue(&self) -> ReleaseQueue {
        ReleaseQueue(self.clone())
    }
    pub fn intern_space(&self, v: &ConstraintSpace, deps: &SubtreeDeps) -> SpaceId {
        let mut s = self.store.borrow_mut();
        let id = s.spaces.intern(v, deps);
        s.retain_space_edges(id);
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
    pub fn release_space(&self, id: SpaceId) {
        self.store.borrow_mut().release_space(id)
    }
    pub fn retain_space(&self, id: SpaceId) {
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
    pub fn intern_lines(&self, records: Vec<LineRecord>) -> LinesId {
        let hash = LinesHash::of(&records);
        self.intern_hashed_lines(records, &hash)
    }
    /// Interns `records` under `hash`, which holds every one of them.
    pub fn intern_hashed_lines(&self, records: Vec<LineRecord>, hash: &LinesHash) -> LinesId {
        debug_assert_eq!(hash.finish(), LinesHash::of(&records).finish());
        let mut store = self.store.borrow_mut();
        let table = store
            .lines
            .get_or_insert_with(|| Box::<Interner<Vec<LineRecord>>>::default());
        LinesId(table.insert(records, hash.finish()))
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
        self.store
            .borrow_mut()
            .lines
            .as_mut()
            .unwrap()
            .release(id.0);
    }
    pub fn intern_break(&self, bytes: Vec<u8>) -> BreakTokenId {
        BreakTokenId(self.store.borrow_mut().breaks.intern(bytes))
    }
    pub fn break_token(&self, id: BreakTokenId) -> Vec<u8> {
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
            let held = record.ids().all(|id| store.fragments.contains_key(&id));
            if record.node != node || !held || store.fragments[&record.content].0.node != node {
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
    /// Removes the records of every container `keep` refuses; nothing to
    /// visit in an arena that never held a record.
    pub fn evict_column_records(&self, keep: impl Fn(NodeKey) -> bool) {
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
    pub fn release_break(&self, id: BreakTokenId) {
        self.store.borrow_mut().breaks.release(id.0);
    }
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
            storage.release_one(work);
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
            CacheKind::Measure => std::slice::from_mut(&mut self.measure),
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
            CacheKind::Measure => std::slice::from_ref(&self.measure),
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
impl Drop for NodeCache {
    fn drop(&mut self) {
        for (_, id) in self.layouts.iter().chain([&self.measure]).flatten() {
            self.arena.release(*id)
        }
    }
}

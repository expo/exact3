//! A scene transition between two immutable roots in the same arena.
use crate::no_std_collections::HashMap;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::*;
use alloc::{collections::BinaryHeap, rc::Rc};
pub type SceneKey = (NodeKey, u32);
fn key(f: &Fragment) -> SceneKey {
    (f.node, f.index)
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Geometry {
    pub size: LayoutSize,
    pub overflow: LayoutRect,
    pub scroll: Option<ScrollGeometry>,
    pub padding: LayoutSides,
    pub border: LayoutSides,
    pub lines: Option<LinesId>,
    pub baselines: Baselines,
}
impl From<&Fragment> for Geometry {
    fn from(f: &Fragment) -> Self {
        Self {
            size: f.size,
            overflow: f.overflow,
            scroll: f.scroll,
            padding: f.padding,
            border: f.border,
            lines: f.lines,
            baselines: f.baselines,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Placement {
    pub parent: Option<SceneKey>,
    pub offset: LayoutPoint,
    pub ordinal: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneRecord {
    pub geometry: Geometry,
    pub placement: Placement,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReceiptOp {
    Insert {
        key: SceneKey,
        record: SceneRecord,
    },
    Update {
        key: SceneKey,
        geometry: Geometry,
    },
    /// Re-place a box relative to its parent's border box.
    Replace {
        key: SceneKey,
        parent: Option<SceneKey>,
        offset: LayoutPoint,
    },
    Remove {
        key: SceneKey,
    },
    Reorder {
        key: SceneKey,
        ordinal: usize,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutReceipt {
    pub base_root: Option<FragmentId>,
    pub new_root: FragmentId,
    pub ops: Vec<ReceiptOp>,
}
#[derive(Clone, Copy)]
struct Visit {
    id: FragmentId,
    place: Placement,
}
#[derive(Default)]
struct Pair {
    old: Option<Visit>,
    new: Option<Visit>,
}
struct Children {
    old: Option<Rc<Fragment>>,
    new: Option<Rc<Fragment>>,
    index: usize,
}
impl Children {
    fn child(f: &Option<Rc<Fragment>>, index: usize) -> Option<Visit> {
        let f = f.as_ref()?;
        let c = f.children.get(index)?;
        Some(Visit {
            id: c.fragment,
            place: Placement {
                parent: Some(key(f)),
                ordinal: index,
                offset: c.offset,
            },
        })
    }
}
/// The boundaries patched since the fragments being compared were made: the live
/// fragment of each, and for each node above one how many lie below it. Lent by the
/// job for one comparison, so a comparison costs what it visits, not what is patched.
struct DiffOverrides<'a> {
    live: &'a PatchedLive,
    above: &'a Pages<u32>,
    consumed: &'a mut Vec<NodeKey>,
}
pub(crate) type PatchedLive = Pages<(FragmentId, Vec<NodeKey>)>;
/// Growing the receipt moves at most a chunk. Once its length is known, each
/// remaining charge copies one chunk into the flat public receipt.
#[derive(Default)]
struct Operations {
    chunks: Vec<Vec<ReceiptOp>>,
    tail: Vec<ReceiptOp>,
    collected: Vec<ReceiptOp>,
    next: usize,
}
impl Operations {
    const CHUNK: usize = 128;

    fn push(&mut self, op: ReceiptOp) {
        if self.tail.len() == Self::CHUNK {
            self.chunks.push(core::mem::replace(
                &mut self.tail,
                Vec::with_capacity(Self::CHUNK),
            ));
        }
        self.tail.push(op);
    }

    fn collect_one(&mut self) -> Option<Vec<ReceiptOp>> {
        if self.chunks.is_empty() {
            return Some(core::mem::take(&mut self.tail));
        }
        if self.next == 0 {
            self.collected
                .reserve_exact(self.chunks.len() * Self::CHUNK + self.tail.len());
        }
        if let Some(chunk) = self.chunks.get_mut(self.next) {
            self.collected.append(&mut core::mem::take(chunk));
            self.next += 1;
            return None;
        }
        self.collected.append(&mut self.tail);
        Some(core::mem::take(&mut self.collected))
    }
}

pub struct ReceiptDiffJob {
    arena: FragmentArena,
    base: Option<FragmentId>,
    root: FragmentId,
    ops: Operations,
    initial: Option<Pair>,
    lists: Vec<Children>,
    unmatched: Pages<Pair>,
    // Parents are allocated after their children. Expand unmatched parents first so a
    // reparented subtree can meet its other incoming edge before either side walks it.
    by_id: BinaryHeap<(FragmentId, SceneKey)>,
    finished: bool,
}
impl ReceiptDiffJob {
    pub fn new(arena: &FragmentArena, base: Option<FragmentId>, root: FragmentId) -> Self {
        if let Some(id) = base {
            arena.retain(id)
        }
        arena.retain(root);
        let visit = |id| Visit {
            id,
            place: Placement::default(),
        };
        Self {
            arena: arena.clone(),
            base,
            root,
            ops: Operations::default(),
            initial: Some(Pair {
                old: base.map(visit),
                new: Some(visit(root)),
            }),
            lists: vec![],
            unmatched: Pages::default(),
            by_id: BinaryHeap::new(),
            finished: false,
        }
    }
    /// Compare against the current boundary replacements, borrowing them in place.
    pub(crate) async fn diff_with_patches(
        arena: &FragmentArena,
        base: Option<FragmentId>,
        root: FragmentId,
        live: &PatchedLive,
        above: &Pages<u32>,
        slices: &LayoutCheckpoints,
    ) -> (LayoutReceipt, Vec<NodeKey>) {
        let mut diff = Self::new(arena, base, root);
        let mut consumed = Vec::new();
        let mut patches = (!live.is_empty()).then_some(DiffOverrides {
            live,
            above,
            consumed: &mut consumed,
        });
        let receipt = slices
            .advance(|budget| diff.step_patched(budget, &mut patches))
            .await;
        (receipt, consumed)
    }

    fn has_patched_descendant(&self, id: FragmentId, patches: &Option<DiffOverrides<'_>>) -> bool {
        let Some(ov) = patches else { return false };
        let f = self.arena.get(id);
        ov.above.contains_key(&f.node)
    }
    fn unmatched(&mut self, visit: Visit, old: bool, patches: &mut Option<DiffOverrides<'_>>) {
        let k = key(&self.arena.get(visit.id));
        if let Some(mut pair) = self.unmatched.remove(&k) {
            if old {
                pair.old = Some(visit)
            } else {
                pair.new = Some(visit)
            }
            self.compare(pair, patches);
        } else {
            self.by_id.push((visit.id, k));
            self.unmatched.insert(
                k,
                if old {
                    Pair {
                        old: Some(visit),
                        new: None,
                    }
                } else {
                    Pair {
                        old: None,
                        new: Some(visit),
                    }
                },
            );
        }
    }
    fn match_entries(
        &mut self,
        old: Option<Visit>,
        new: Option<Visit>,
        patches: &mut Option<DiffOverrides<'_>>,
    ) {
        if self.base.is_none() {
            self.compare(Pair { old, new }, patches);
            return;
        }
        if let (Some(a), Some(b)) = (old, new) {
            if a.id == b.id && a.place == b.place && !self.has_patched_descendant(a.id, patches) {
                return;
            }
            if a.id == b.id || key(&self.arena.get(a.id)) == key(&self.arena.get(b.id)) {
                self.compare(Pair { old, new }, patches);
                return;
            }
        }
        if let Some(a) = old {
            self.unmatched(a, true, patches)
        }
        if let Some(b) = new {
            self.unmatched(b, false, patches)
        }
    }
    fn compare(&mut self, pair: Pair, patches: &mut Option<DiffOverrides<'_>>) {
        let old = pair.old.map(|v| self.arena.get(v.id));
        let new = pair.new.map(|v| self.arena.get(v.id));
        match (pair.old, pair.new) {
            (Some(a), Some(b)) => {
                let k = key(new.as_ref().unwrap());
                if a.place.parent != b.place.parent || a.place.offset != b.place.offset {
                    self.ops.push(ReceiptOp::Replace {
                        key: k,
                        parent: b.place.parent,
                        offset: b.place.offset,
                    })
                }
                if a.place.ordinal != b.place.ordinal {
                    self.ops.push(ReceiptOp::Reorder {
                        key: k,
                        ordinal: b.place.ordinal,
                    })
                }
                if a.id == b.id {
                    if !self.has_patched_descendant(a.id, patches) {
                        return;
                    }
                } else {
                    let geometry = Geometry::from(new.as_deref().unwrap());
                    if geometry != Geometry::from(old.as_deref().unwrap()) {
                        self.ops.push(ReceiptOp::Update { key: k, geometry })
                    }
                }
            }
            (_, Some(b)) => {
                let f = new.as_deref().unwrap();
                self.ops.push(ReceiptOp::Insert {
                    key: key(f),
                    record: SceneRecord {
                        geometry: f.into(),
                        placement: b.place,
                    },
                })
            }
            (Some(_), None) => self.ops.push(ReceiptOp::Remove {
                key: key(old.as_deref().unwrap()),
            }),
            (None, None) => unreachable!(),
        }
        if old.iter().chain(&new).any(|f| !f.children.is_empty()) {
            self.lists.push(Children { old, new, index: 0 })
        }
    }
    fn advance(&mut self, patches: &mut Option<DiffOverrides<'_>>) {
        if let Some(cursor) = self.lists.last_mut() {
            let idx = cursor.index;
            let len = cursor
                .old
                .iter()
                .chain(&cursor.new)
                .map(|f| f.children.len())
                .max()
                .unwrap();
            let old_has_patch = cursor.old.as_ref().is_some_and(|f| {
                patches
                    .as_ref()
                    .is_some_and(|ov| ov.above.contains_key(&f.node))
            });
            if idx % CHUNK_SIZE == 0
                && !old_has_patch
                && cursor
                    .old
                    .as_ref()
                    .zip(cursor.new.as_ref())
                    .is_some_and(|(a, b)| a.children.chunk_ptr_eq(&b.children, idx / CHUNK_SIZE))
            {
                cursor.index += CHUNK_SIZE;
                if cursor.index >= len {
                    self.lists.pop();
                }
                return;
            }
            let (mut a, b) = (
                Children::child(&cursor.old, idx),
                Children::child(&cursor.new, idx),
            );
            cursor.index += 1;
            if cursor.index == len {
                self.lists.pop();
            }
            if let (Some(visit), Some(ov)) = (&mut a, patches.as_mut()) {
                let f = self.arena.get(visit.id);
                if f.index == 0 {
                    if let Some(&(live_id, _)) = ov.live.get(&f.node) {
                        visit.id = live_id;
                        ov.consumed.push(f.node);
                    }
                }
            }
            self.match_entries(a, b, patches);
            return;
        }
        if let Some((id, k)) = self.by_id.pop() {
            // Its opposite may already have met this edge. Consuming a stale
            // heap entry costs one visit, just as expanding a live one does.
            if self
                .unmatched
                .get(&k)
                .is_some_and(|pair| pair.old.or(pair.new).unwrap().id == id)
            {
                let pair = self.unmatched.remove(&k).unwrap();
                self.compare(pair, patches);
            }
        }
    }
    /// Each charge admits at most 256 entries or fragment visits.
    pub fn step(&mut self, budget: &mut Budget) -> Option<LayoutReceipt> {
        self.step_patched(budget, &mut None)
    }
    /// Takes back the receipt this diff has just returned, for a job that applies the
    /// writes queued behind its layout before it accepts it: the diff holds the receipt
    /// as a list it has not finished, and `kept` returns it.
    pub(crate) fn keep(&mut self, receipt: LayoutReceipt) {
        self.arena
            .retire_values(core::mem::take(&mut self.ops.chunks));
        self.ops.tail = receipt.ops;
        self.finished = false;
    }
    /// The receipt `keep` took back.
    pub(crate) fn kept(&mut self) -> LayoutReceipt {
        self.finished = true;
        LayoutReceipt {
            base_root: self.base,
            new_root: self.root,
            ops: core::mem::take(&mut self.ops.tail),
        }
    }
    fn step_patched(
        &mut self,
        budget: &mut Budget,
        patches: &mut Option<DiffOverrides<'_>>,
    ) -> Option<LayoutReceipt> {
        if self.finished {
            return None;
        }
        while budget.charge(1) {
            if let Some(pair) = self.initial.take() {
                self.match_entries(pair.old, pair.new, patches)
            }
            for _ in 0..256 {
                if self.lists.is_empty() && self.unmatched.is_empty() {
                    break;
                }
                self.advance(patches);
            }
            if self.lists.is_empty() && self.unmatched.is_empty() {
                if let Some(ops) = self.ops.collect_one() {
                    self.finished = true;
                    return Some(LayoutReceipt {
                        base_root: self.base,
                        new_root: self.root,
                        ops,
                    });
                }
            }
        }
        None
    }
}
impl Drop for ReceiptDiffJob {
    fn drop(&mut self) {
        if !self.finished {
            self.arena.retire_values(core::mem::take(&mut self.lists));
            core::mem::take(&mut self.unmatched).retire(&self.arena);
            self.arena
                .retire_values(core::mem::take(&mut self.ops.chunks));
        }
        if let Some(id) = self.base {
            self.arena.release(id)
        }
        self.arena.release(self.root)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SceneModel {
    pub root: Option<FragmentId>,
    pub records: HashMap<SceneKey, SceneRecord>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapshotRequired;
pub fn apply_receipt(
    scene: &mut SceneModel,
    receipt: &LayoutReceipt,
) -> Result<(), SnapshotRequired> {
    if scene.root != receipt.base_root {
        return Err(SnapshotRequired);
    }
    // A move across unmatched ancestors may retire and insert the same key in one transition.
    for op in &receipt.ops {
        if let ReceiptOp::Remove { key } = op {
            scene.records.remove(key);
        }
    }
    for op in &receipt.ops {
        match *op {
            ReceiptOp::Insert { key, record } => {
                scene.records.insert(key, record);
            }
            ReceiptOp::Update { key, geometry } => {
                scene.records.get_mut(&key).unwrap().geometry = geometry
            }
            ReceiptOp::Replace {
                key,
                parent,
                offset,
            } => {
                let p = &mut scene.records.get_mut(&key).unwrap().placement;
                p.parent = parent;
                p.offset = offset;
            }
            ReceiptOp::Reorder { key, ordinal } => {
                scene.records.get_mut(&key).unwrap().placement.ordinal = ordinal
            }
            ReceiptOp::Remove { .. } => {}
        }
    }
    scene.root = Some(receipt.new_root);
    Ok(())
}
pub fn fresh_walk(arena: &FragmentArena, root: FragmentId) -> SceneModel {
    let mut records = HashMap::new();
    let mut stack = vec![(root, Placement::default())];
    while let Some((id, placement)) = stack.pop() {
        let f = arena.get(id);
        records.insert(
            key(&f),
            SceneRecord {
                geometry: Geometry::from(f.as_ref()),
                placement,
            },
        );
        for (ordinal, c) in f.children.iter().enumerate() {
            stack.push((
                c.fragment,
                Placement {
                    parent: Some(key(&f)),
                    offset: c.offset,
                    ordinal,
                },
            ))
        }
    }
    SceneModel {
        root: Some(root),
        records,
    }
}

//! A scene transition between two immutable roots in the same arena.
use crate::*;
use std::{
    collections::{BTreeMap, HashMap},
    rc::Rc,
};
pub type SceneKey = (NodeKey, u32);
fn key(f: &Fragment) -> SceneKey {
    (f.node, f.index)
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Geometry {
    pub size: LayoutSize,
    pub overflow: LayoutRect,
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
pub struct ReceiptDiffJob {
    arena: FragmentArena,
    base: Option<FragmentId>,
    root: FragmentId,
    ops: Vec<ReceiptOp>,
    initial: Option<Pair>,
    lists: Vec<Children>,
    unmatched: HashMap<SceneKey, Pair>,
    // Parents are allocated after their children. Expand unmatched parents first so a
    // reparented subtree can meet its other incoming edge before either side walks it.
    by_id: BTreeMap<FragmentId, SceneKey>,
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
            ops: vec![],
            initial: Some(Pair {
                old: base.map(visit),
                new: Some(visit(root)),
            }),
            lists: vec![],
            unmatched: HashMap::new(),
            by_id: BTreeMap::new(),
            finished: false,
        }
    }
    fn unmatched(&mut self, visit: Visit, old: bool) {
        let k = key(&self.arena.get(visit.id));
        if let Some(mut pair) = self.unmatched.remove(&k) {
            self.by_id.remove(&pair.old.or(pair.new).unwrap().id);
            if old {
                pair.old = Some(visit)
            } else {
                pair.new = Some(visit)
            }
            self.compare(pair);
        } else {
            self.by_id.insert(visit.id, k);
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
    fn match_entries(&mut self, old: Option<Visit>, new: Option<Visit>) {
        if self.base.is_none() {
            self.compare(Pair { old, new });
            return;
        }
        if let (Some(a), Some(b)) = (old, new) {
            if a.id == b.id && a.place == b.place {
                return;
            }
            if a.id == b.id || key(&self.arena.get(a.id)) == key(&self.arena.get(b.id)) {
                self.compare(Pair { old, new });
                return;
            }
        }
        if let Some(a) = old {
            self.unmatched(a, true)
        }
        if let Some(b) = new {
            self.unmatched(b, false)
        }
    }
    fn compare(&mut self, pair: Pair) {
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
                    return;
                }
                let geometry = Geometry::from(new.as_deref().unwrap());
                if geometry != Geometry::from(old.as_deref().unwrap()) {
                    self.ops.push(ReceiptOp::Update { key: k, geometry })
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
    fn advance(&mut self) {
        if let Some(cursor) = self.lists.last_mut() {
            let idx = cursor.index;
            let len = cursor
                .old
                .iter()
                .chain(&cursor.new)
                .map(|f| f.children.len())
                .max()
                .unwrap();
            if idx % CHUNK_SIZE == 0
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
            let (a, b) = (
                Children::child(&cursor.old, idx),
                Children::child(&cursor.new, idx),
            );
            cursor.index += 1;
            if cursor.index == len {
                self.lists.pop();
            }
            self.match_entries(a, b);
            return;
        }
        if let Some((_, k)) = self.by_id.pop_last() {
            let pair = self.unmatched.remove(&k).unwrap();
            self.compare(pair)
        }
    }
    /// Each charge admits at most 256 entries or fragment visits.
    pub fn step(&mut self, budget: &mut Budget) -> Option<LayoutReceipt> {
        if self.finished {
            return None;
        }
        while budget.charge(1) {
            if let Some(pair) = self.initial.take() {
                self.match_entries(pair.old, pair.new)
            }
            for _ in 0..256 {
                self.advance();
                if self.lists.is_empty() && self.unmatched.is_empty() {
                    self.finished = true;
                    return Some(LayoutReceipt {
                        base_root: self.base,
                        new_root: self.root,
                        ops: std::mem::take(&mut self.ops),
                    });
                }
            }
        }
        None
    }
}
impl Drop for ReceiptDiffJob {
    fn drop(&mut self) {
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

impl ReceiptDiffJob {
    pub(crate) fn retire_one(&mut self) -> bool {
        if self.lists.pop().is_some() {
            return false;
        }
        if let Some((_, key)) = self.by_id.pop_last() {
            self.unmatched.remove(&key);
            return false;
        }
        self.ops.pop().is_none()
    }
}

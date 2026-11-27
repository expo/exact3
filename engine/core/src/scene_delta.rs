//! Persistent radix directories for the immutable reader and the dirty suffix.
//! Slice 1 text nodes are siblings at the scene root, ordered by stable slot.
use crate::splices::{
    coalesce_splices, ChildOrder, D2Splice, PendingSplices, SceneBase, SpliceEdit, TurnSplices,
};
use crate::{
    shared::{Handle, Pool},
    slot::{SlotId, SLOT_LIMIT},
    CoreFault,
};
#[cfg(debug_assertions)]
use alloc::rc::Rc;
use alloc::{string::String, vec::Vec};
#[cfg(debug_assertions)]
use core::cell::Cell;
use core::fmt;

#[derive(Clone)]
pub struct Text(pub(crate) Handle<String>);
impl Text {
    pub fn try_string(&self) -> Result<String, CoreFault> {
        self.0.read(|s| owned_text(s))
    }
    fn len(&self) -> usize {
        self.0.read(String::len)
    }
}
pub(crate) fn owned_text(s: &str) -> Result<String, CoreFault> {
    let mut text = String::new();
    text.try_reserve_exact(s.len())?;
    text.push_str(s);
    Ok(text)
}
impl PartialEq for Text {
    fn eq(&self, other: &Self) -> bool {
        self.0.identical(&other.0) || self.0.read(|a| other.0.read(|b| a == b))
    }
}
impl Eq for Text {}
impl PartialEq<&str> for Text {
    fn eq(&self, other: &&str) -> bool {
        self.0.read(|s| s == *other)
    }
}
impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.try_string().map_err(|_| fmt::Error)?.fmt(f)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextNode {
    pub id: SlotId,
    pub text: Text,
    pub layout: Option<crate::layout_seam::LayoutOutput>,
}

#[derive(Default, Copy, Clone, Debug, PartialEq, Eq)]
pub struct CoreCounters {
    pub window_row_visits: u64,
    pub arena_row_visits: u64,
    pub settlement_row_visits: u64,
    pub journal_replays: u64,
    pub directory_visits: u64,
    pub pages_prepared: u64,
    pub reader_row_reads: u64,
    pub delta_row_reads: u64,
    pub published_bytes: u64,
    pub wakes: u64,
}

const WIDTH: usize = 16;
const ROOT_SHIFT: u32 = 12;
const _: () = assert!(SLOT_LIMIT == 1 << (ROOT_SHIFT + 4));
#[derive(Clone)]
struct Link<T> {
    page: Handle<Page<T>>,
    len: u32,
}
#[derive(Clone)]
enum Page<T> {
    Branch([Option<Link<T>>; WIDTH]),
    Leaf {
        occupied: u16,
        rows: [Option<Handle<T>>; WIDTH],
    },
}
struct Tree<T> {
    pool: Pool<Page<T>>,
    values: Pool<T>,
    #[cfg(debug_assertions)]
    row_reads: Rc<Cell<u64>>,
    root: Option<Link<T>>,
}
impl<T: Clone> Clone for Tree<T> {
    fn clone(&self) -> Self {
        Self {
            pool: self.pool.clone(),
            values: self.values.clone(),
            #[cfg(debug_assertions)]
            row_reads: self.row_reads.clone(),
            root: self.root.clone(),
        }
    }
}
impl<T> Default for Tree<T> {
    fn default() -> Self {
        Self {
            pool: Pool::default(),
            values: Pool::default(),
            #[cfg(debug_assertions)]
            row_reads: Rc::default(),
            root: None,
        }
    }
}
impl<T: Clone> Tree<T> {
    fn empty_like(&self) -> Self {
        Self {
            pool: self.pool.clone(),
            values: self.values.clone(),
            #[cfg(debug_assertions)]
            row_reads: self.row_reads.clone(),
            root: None,
        }
    }
    fn read_row(&self, value: &Handle<T>) -> T {
        #[cfg(debug_assertions)]
        self.row_reads.set(self.row_reads.get().saturating_add(1));
        value.read(Clone::clone)
    }
    fn len(&self) -> u32 {
        self.root.as_ref().map_or(0, |r| r.len)
    }
    fn get(&self, slot: u32) -> Option<T> {
        if slot >= SLOT_LIMIT {
            return None;
        }
        let mut link = self.root.clone()?;
        for shift in [12, 8, 4] {
            link = link.page.read(|p| match p {
                Page::Branch(b) => b[((slot >> shift) & 15) as usize].clone(),
                _ => None,
            })?;
        }
        link.page.read(|p| match p {
            Page::Leaf { rows, .. } => rows[(slot & 15) as usize]
                .as_ref()
                .map(|r| self.read_row(r)),
            _ => None,
        })
    }
    fn rank(&self, slot: u32) -> u32 {
        let mut rank = 0;
        let mut link = self.root.clone();
        for shift in [12, 8, 4, 0] {
            let Some(current) = link else { break };
            let i = ((slot >> shift) & 15) as usize;
            link = current.page.read(|p| match p {
                Page::Branch(b) => {
                    rank += b[..i].iter().flatten().map(|l| l.len).sum::<u32>();
                    b[i].clone()
                }
                Page::Leaf { occupied, .. } => {
                    rank += (occupied & ((1 << i) - 1)).count_ones();
                    None
                }
            });
        }
        rank
    }
    fn set(
        &mut self,
        slot: u32,
        value: Option<T>,
        #[cfg(debug_assertions)] counts: &mut CoreCounters,
    ) -> Result<(), CoreFault> {
        if slot >= SLOT_LIMIT {
            return Err(CoreFault::OutOfBounds);
        }
        self.root = self.replace(
            self.root.as_ref(),
            ROOT_SHIFT,
            slot,
            value,
            #[cfg(debug_assertions)]
            counts,
        )?;
        Ok(())
    }
    fn replace(
        &self,
        old: Option<&Link<T>>,
        shift: u32,
        slot: u32,
        value: Option<T>,
        #[cfg(debug_assertions)] counts: &mut CoreCounters,
    ) -> Result<Option<Link<T>>, CoreFault> {
        #[cfg(debug_assertions)]
        {
            counts.directory_visits += 1;
        }
        let mut page = old
            .map(|link| link.page.read(Clone::clone))
            .unwrap_or_else(|| {
                if shift == 0 {
                    Page::Leaf {
                        occupied: 0,
                        rows: core::array::from_fn(|_| None),
                    }
                } else {
                    Page::Branch(core::array::from_fn(|_| None))
                }
            });
        let i = ((slot >> shift) & 15) as usize;
        let len = match &mut page {
            Page::Branch(b) => {
                b[i] = self.replace(
                    b[i].as_ref(),
                    shift - 4,
                    slot,
                    value,
                    #[cfg(debug_assertions)]
                    counts,
                )?;
                b.iter().flatten().map(|c| c.len).sum()
            }
            Page::Leaf { occupied, rows } => {
                rows[i] = value.map(|v| self.values.put(v)).transpose()?;
                let bit = 1 << i;
                *occupied = (*occupied & !bit) | if rows[i].is_some() { bit } else { 0 };
                occupied.count_ones()
            }
        };
        if len == 0 {
            return Ok(None);
        }
        let page = self.pool.put(page)?;
        #[cfg(debug_assertions)]
        {
            counts.pages_prepared += 1;
        }
        Ok(Some(Link { len, page }))
    }
    fn select(&self, mut index: u32) -> Option<T> {
        let mut link = self.root.clone()?;
        for _ in 0..3 {
            link = link.page.read(|p| {
                let Page::Branch(b) = p else { return None };
                b.iter()
                    .flatten()
                    .find(|l| {
                        if index < l.len {
                            true
                        } else {
                            index -= l.len;
                            false
                        }
                    })
                    .cloned()
            })?;
        }
        link.page.read(|p| match p {
            Page::Leaf { occupied, rows } => {
                let mut remaining = *occupied;
                for _ in 0..index {
                    remaining &= remaining.checked_sub(1)?;
                }
                rows.get(remaining.trailing_zeros() as usize)?
                    .as_ref()
                    .map(|r| self.read_row(r))
            }
            _ => None,
        })
    }
}

#[derive(Clone, Default)]
pub struct ReaderProjection {
    pub(crate) epoch: u64,
    nodes: Tree<TextNode>,
    directed: Option<Tree<SlotId>>,
    orders: crate::directory::Directory<ChildOrder>,
}
impl ReaderProjection {
    pub fn child_order(&self, parent: SlotId) -> ChildOrder {
        self.orders.get(parent.bits()).cloned().unwrap_or_default()
    }
    fn directed(&self, id: SlotId) -> bool {
        self.directed.as_ref().and_then(|t| t.get(id.slot)) == Some(id)
    }
    pub(crate) fn set_directed(
        &mut self,
        id: SlotId,
        directed: bool,
        #[cfg(debug_assertions)] counts: &mut CoreCounters,
    ) -> Result<(), CoreFault> {
        if directed != self.directed(id) {
            self.directed.get_or_insert_with(Default::default).set(
                id.slot,
                directed.then_some(id),
                #[cfg(debug_assertions)]
                counts,
            )?
        }
        Ok(())
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    pub fn len(&self) -> u32 {
        self.nodes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, id: SlotId) -> Option<TextNode> {
        self.nodes.get(id.slot).filter(|n| n.id == id)
    }
    pub fn node_at(&self, index: u32) -> Option<TextNode> {
        self.nodes.select(index)
    }
    pub(crate) fn set(
        &mut self,
        slot: u32,
        node: Option<TextNode>,
        #[cfg(debug_assertions)] counts: &mut CoreCounters,
    ) -> Result<(), CoreFault> {
        self.nodes.set(
            slot,
            node,
            #[cfg(debug_assertions)]
            counts,
        )
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeEdit {
    Created(TextNode),
    Updated(TextNode),
    Removed(SlotId),
}
impl NodeEdit {
    fn id(&self) -> SlotId {
        match self {
            Self::Created(n) | Self::Updated(n) => n.id,
            Self::Removed(id) => *id,
        }
    }
    // Tag, slot and generation, optional length-prefixed UTF-8 and optional root splice index.
    fn encoded_len(&self) -> usize {
        match self {
            Self::Created(n) => 17 + n.text.len() + n.layout.map_or(0, |_| 38),
            Self::Updated(n) => 13 + n.text.len() + n.layout.map_or(0, |_| 38),
            Self::Removed(_) => 13,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildSplice {
    pub index: u32,
    pub remove_count: u32,
    pub inserted: Option<SlotId>,
}
pub(crate) struct SpliceBatch {
    pub base: SceneBase,
    pub parent: SlotId,
    pub edits: Vec<SpliceEdit>,
}
#[derive(Clone, PartialEq, Eq)]
struct EditRecord {
    edit: NodeEdit,
    directed: bool,
    promoted: bool,
}
impl EditRecord {
    fn bytes(&self) -> usize {
        self.edit.encoded_len() + usize::from(self.promoted) * 4
            - usize::from(self.directed && !matches!(self.edit, NodeEdit::Updated(_))) * 4
    }
}
#[derive(Clone, Default)]
pub(crate) struct Pending {
    edits: Tree<EditRecord>,
    children: Option<Tree<PendingSplices>>,
    bytes: usize,
}
impl Pending {
    pub fn any(&self) -> bool {
        self.edits.len() != 0 || self.children.as_ref().is_some_and(|t| t.len() != 0)
    }
    pub fn empty_like(&self) -> Self {
        Self {
            edits: Tree {
                pool: self.edits.pool.clone(),
                values: self.edits.values.clone(),
                #[cfg(debug_assertions)]
                row_reads: self.edits.row_reads.clone(),
                root: None,
            },
            children: self.children.as_ref().map(Tree::empty_like),
            bytes: 0,
        }
    }
    pub fn splice(
        &mut self,
        batch: &SpliceBatch,
        reader: &mut ReaderProjection,
        epoch: u64,
        #[cfg(debug_assertions)] counts: &mut CoreCounters,
    ) -> Result<(), CoreFault> {
        let children = self.children.get_or_insert_with(Default::default);
        let old = children.get(batch.parent.slot);
        let mut p = old.clone().unwrap_or_else(|| {
            PendingSplices::new(batch.base, batch.parent, reader.child_order(batch.parent))
        });
        // Acknowledging a flight changes the named base, but the suffix already
        // references precisely that order. Other parents may have advanced the epoch.
        p.base = batch.base;
        let next = coalesce_splices(
            &p,
            TurnSplices {
                base: batch.base,
                parent: batch.parent,
                head: epoch,
                anchors: &[],
                edits: &batch.edits,
            },
        )?;
        let bytes = next.encoded_len();
        self.bytes = (self.bytes - old.map_or(0, |p| p.encoded_len()))
            .checked_add(bytes)
            .ok_or(CoreFault::IntegerOverflow)?;
        if next.order().is_empty() {
            reader.orders.remove(batch.parent.bits())
        } else {
            reader.orders.put(batch.parent.bits(), next.order().clone())
        }
        children.set(
            batch.parent.slot,
            (bytes != 0).then_some(next),
            #[cfg(debug_assertions)]
            counts,
        )
    }
    pub fn compose(
        &mut self,
        base: &ReaderProjection,
        id: SlotId,
        new: Option<TextNode>,
        directed: bool,
        #[cfg(debug_assertions)] counts: &mut CoreCounters,
    ) -> Result<(), CoreFault> {
        let old = base.get(id);
        let old_directed = base.directed(id);
        let promoted = old_directed && new.is_some() && !directed;
        let directed = directed || (old_directed && new.is_none());
        let edit = match (old, new) {
            (None, None) => None,
            (Some(old), None) => Some(NodeEdit::Removed(old.id)),
            (None, Some(new)) => Some(NodeEdit::Created(new)),
            (Some(old), Some(new)) if old != new => Some(NodeEdit::Updated(new)),
            _ => None,
        };
        let edit = edit.map(|edit| EditRecord {
            edit,
            directed,
            promoted,
        });
        let previous = self.edits.get(id.slot);
        if edit == previous {
            return Ok(());
        }
        let bytes = (self.bytes - previous.as_ref().map_or(0, EditRecord::bytes))
            .checked_add(edit.as_ref().map_or(0, EditRecord::bytes))
            .ok_or(CoreFault::AllocationRefused)?;
        self.edits.set(
            id.slot,
            edit,
            #[cfg(debug_assertions)]
            counts,
        )?;
        self.bytes = bytes;
        Ok(())
    }
}

/// Each record and its root-child splice apply in ascending slot order.
#[derive(Clone)]
pub struct SceneDelta {
    pending: Pending,
    head: ReaderProjection,
}
impl SceneDelta {
    pub fn records(&self) -> impl Iterator<Item = (NodeEdit, Option<ChildSplice>)> + '_ {
        (0..self.pending.edits.len()).filter_map(|i| {
            let EditRecord {
                edit,
                directed,
                promoted,
            } = self.pending.edits.select(i)?;
            let id = edit.id();
            let splice = match edit {
                _ if directed => None,
                NodeEdit::Updated(_) if !promoted => None,
                _ => Some(ChildSplice {
                    index: self.head.nodes.rank(id.slot)
                        - self.head.directed.as_ref().map_or(0, |t| t.rank(id.slot)),
                    remove_count: u32::from(matches!(edit, NodeEdit::Removed(_))),
                    inserted: (promoted || matches!(edit, NodeEdit::Created(_))).then_some(id),
                }),
            };
            Some((edit, splice))
        })
    }
    pub fn child_splices(&self) -> impl Iterator<Item = D2Splice> + '_ {
        self.pending
            .children
            .iter()
            .flat_map(|t| (0..t.len()).flat_map(|i| t.select(i).unwrap().records()))
    }
    pub fn encode(&self) -> Result<Vec<u8>, CoreFault> {
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(self.pending.bytes)?;
        for (edit, splice) in self.records() {
            let id = edit.id();
            bytes.push(match edit {
                NodeEdit::Created(ref n) if splice.is_none() => {
                    if n.layout.is_some() {
                        7
                    } else {
                        6
                    }
                }
                NodeEdit::Removed(_) if splice.is_none() => 8,
                NodeEdit::Updated(_) if splice.is_some() => 10,
                NodeEdit::Created(ref n) if n.layout.is_some() => 4,
                NodeEdit::Updated(ref n) if n.layout.is_some() => 5,
                NodeEdit::Created(_) => 1,
                NodeEdit::Updated(_) => 2,
                NodeEdit::Removed(_) => 3,
            });
            bytes.extend_from_slice(&id.slot.to_le_bytes());
            bytes.extend_from_slice(&id.generation.to_le_bytes());
            if let NodeEdit::Created(n) | NodeEdit::Updated(n) = edit {
                bytes.extend_from_slice(
                    &u32::try_from(n.text.len())
                        .map_err(|_| CoreFault::OutOfBounds)?
                        .to_le_bytes(),
                );
                n.text.0.read(|v| bytes.extend_from_slice(v.as_bytes()));
                if let Some(layout) = n.layout {
                    let parent = layout.parent.unwrap_or(SlotId {
                        slot: u32::MAX,
                        generation: 0,
                    });
                    bytes.extend_from_slice(&parent.slot.to_le_bytes());
                    bytes.extend_from_slice(&parent.generation.to_le_bytes());
                    for v in [
                        layout.rect.x,
                        layout.rect.y,
                        layout.rect.width,
                        layout.rect.height,
                        layout.baseline,
                        layout.font_size,
                    ] {
                        bytes.extend_from_slice(&v.to_le_bytes());
                    }
                    bytes.extend_from_slice(&layout.color.to_le_bytes());
                    bytes.extend_from_slice(&[layout.direction as u8, layout.display as u8]);
                }
            }
            if let Some(s) = splice {
                bytes.extend_from_slice(&s.index.to_le_bytes());
            }
        }
        for s in self.child_splices() {
            bytes.push(9);
            for v in [
                s.parent.slot,
                s.parent.generation,
                s.index,
                s.remove_count,
                s.inserted_slice.len() as u32,
            ] {
                bytes.extend_from_slice(&v.to_le_bytes())
            }
            for id in s.inserted_slice {
                bytes.extend_from_slice(&id.slot.to_le_bytes());
                bytes.extend_from_slice(&id.generation.to_le_bytes())
            }
        }
        debug_assert_eq!(bytes.len(), self.pending.bytes);
        Ok(bytes)
    }
}
pub struct PublishedRevision {
    pub base: u64,
    pub epoch: u64,
    pub delta: SceneDelta,
}
#[derive(Default)]
pub(crate) struct Scene {
    pub reader: ReaderProjection,
    pub acked: ReaderProjection,
    flight: Option<ReaderProjection>,
    pub pending: Pending,
}
impl Scene {
    #[cfg(debug_assertions)]
    pub fn counters(&self, mut counters: CoreCounters) -> CoreCounters {
        counters.reader_row_reads = self.reader.nodes.row_reads.get()
            + self
                .reader
                .directed
                .as_ref()
                .map_or(0, |t| t.row_reads.get());
        counters.delta_row_reads = self.pending.edits.row_reads.get()
            + self
                .pending
                .children
                .as_ref()
                .map_or(0, |t| t.row_reads.get());
        counters
    }
    pub fn splice_base(&self) -> SceneBase {
        SceneBase {
            acknowledged: self.acked.epoch,
            frozen: self.flight.as_ref().map(|r| r.epoch),
            head: self.reader.epoch,
        }
    }
    pub fn base(&self) -> &ReaderProjection {
        self.flight.as_ref().unwrap_or(&self.acked)
    }
    pub fn visible(&self, id: SlotId) -> bool {
        self.acked.get(id).is_some() || self.flight.as_ref().is_some_and(|r| r.get(id).is_some())
    }
    pub fn take(
        &mut self,
        #[cfg(debug_assertions)] counts: &mut CoreCounters,
    ) -> Option<PublishedRevision> {
        if self.flight.is_some() || !self.pending.any() {
            return None;
        }
        let empty = self.pending.empty_like();
        let pending = core::mem::replace(&mut self.pending, empty);
        #[cfg(debug_assertions)]
        {
            counts.published_bytes += pending.bytes as u64;
        }
        #[cfg(debug_assertions)]
        {
            counts.wakes += 1;
        }
        self.flight = Some(self.reader.clone());
        Some(PublishedRevision {
            base: self.acked.epoch,
            epoch: self.reader.epoch,
            delta: SceneDelta {
                pending,
                head: self.reader.clone(),
            },
        })
    }
    pub fn ack(&mut self, epoch: u64) -> Result<(), CoreFault> {
        if self.flight.as_ref().is_none_or(|r| r.epoch != epoch) {
            return Err(CoreFault::StaleBase);
        }
        self.acked = self.flight.take().ok_or(CoreFault::StaleBase)?;
        Ok(())
    }
}

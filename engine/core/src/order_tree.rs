//! Counted B+ tree. Occurrences address their leaf directly. Only moving an
//! entry between two blocks changes its locator.
pub use crate::splices::coalesce_splices;
use crate::{directory::Directory, CoreFault, SlotId};
use alloc::{vec, vec::Vec};
#[cfg(debug_assertions)]
use core::cell::Cell;
use core::slice;

const FANOUT: usize = 32;
const MIN: usize = FANOUT / 2;
#[derive(Default, Copy, Clone, Debug, PartialEq, Eq)]
pub struct OrderCounters {
    pub tree_steps: u64,
    pub nodes_split_or_merged: u64,
}
#[derive(Default, Copy, Clone)]
struct Counts {
    logical_count: u32,
    rendered_count: u32,
}
impl Counts {
    fn add(&mut self, b: Self) {
        self.logical_count += b.logical_count;
        self.rendered_count += b.rendered_count;
    }
}
#[derive(Copy, Clone, PartialEq, Eq)]
enum Target {
    Child(u64),
    Row(SlotId),
}
#[derive(Copy, Clone)]
struct Entry {
    target: Target,
    counts: Counts,
}
#[derive(Clone, Default)]
struct Block {
    parent: Option<u64>,
    entries: Vec<Entry>,
}
impl Block {
    fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for e in &self.entries {
            c.add(e.counts);
        }
        c
    }
}
#[derive(Clone)]
pub struct CountedOrderTree {
    blocks: Directory<Block>,
    locations: Directory<u64>,
    root: u64,
    next: u64,
    counts: Counts,
    #[cfg(debug_assertions)]
    work: Cell<OrderCounters>,
}
impl Default for CountedOrderTree {
    fn default() -> Self {
        let mut blocks = Directory::default();
        blocks.put(0, Block::default());
        Self {
            blocks,
            locations: Directory::default(),
            root: 0,
            next: 1,
            counts: Counts::default(),
            #[cfg(debug_assertions)]
            work: Cell::default(),
        }
    }
}
impl CountedOrderTree {
    pub fn len(&self) -> u32 {
        self.counts.logical_count
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn rendered_len(&self) -> u32 {
        self.counts.rendered_count
    }
    pub fn counters(&self) -> OrderCounters {
        #[cfg(debug_assertions)]
        {
            self.work.get()
        }
        #[cfg(not(debug_assertions))]
        {
            Default::default()
        }
    }
    fn block(&self, id: u64) -> &Block {
        #[cfg(debug_assertions)]
        {
            let mut work = self.work.get();
            work.tree_steps += 1;
            self.work.set(work);
        }
        self.blocks.get(id).expect("live order block")
    }
    fn edit(&mut self, id: u64) -> &mut Block {
        self.blocks.get_mut(id).expect("live order block")
    }
    fn locate(&self, handle: SlotId) -> Result<(u64, usize), CoreFault> {
        let leaf = *self
            .locations
            .get(handle.slot.into())
            .ok_or(CoreFault::StaleBase)?;
        self.block(leaf)
            .entries
            .iter()
            .position(|e| e.target == Target::Row(handle))
            .map(|pos| (leaf, pos))
            .ok_or(CoreFault::StaleBase)
    }
    fn ranks(&self, handle: SlotId) -> Result<Counts, CoreFault> {
        let (mut id, mut i) = self.locate(handle)?;
        let mut c = Counts::default();
        loop {
            let b = self.block(id);
            for e in &b.entries[..i] {
                c.add(e.counts);
            }
            let Some(parent) = b.parent else { return Ok(c) };
            i = self.child_index(parent, id);
            id = parent;
        }
    }
    fn child_index(&self, parent: u64, id: u64) -> usize {
        self.block(parent)
            .entries
            .iter()
            .position(|e| e.target == Target::Child(id))
            .expect("parent link")
    }
    pub fn rank_rendered(&self, id: SlotId) -> Result<u32, CoreFault> {
        Ok(self.ranks(id)?.rendered_count)
    }
    pub fn rank_logical(&self, id: SlotId) -> Result<u32, CoreFault> {
        Ok(self.ranks(id)?.logical_count)
    }
    fn seek(&self, mut n: u32, rendered: bool) -> Option<(u64, usize, u32)> {
        let mut id = self.root;
        loop {
            let block = self.block(id);
            let mut entries = block.entries.iter().enumerate();
            let (i, e) = entries.find(|(_, e)| {
                let width = if rendered {
                    e.counts.rendered_count
                } else {
                    e.counts.logical_count
                };
                if n < width {
                    true
                } else {
                    n -= width;
                    false
                }
            })?;
            match e.target {
                Target::Child(child) => id = child,
                Target::Row(_) => return Some((id, i, n)),
            }
        }
    }
    fn select(&self, n: u32, rendered: bool) -> Result<(SlotId, u32), CoreFault> {
        let (id, i, offset) = self.seek(n, rendered).ok_or(CoreFault::OutOfBounds)?;
        let Target::Row(h) = self.block(id).entries[i].target else {
            unreachable!()
        };
        Ok((h, offset))
    }
    pub fn select_rendered(&self, n: u32) -> Result<(SlotId, u32), CoreFault> {
        self.select(n, true)
    }
    pub fn select_logical(&self, n: u32) -> Result<SlotId, CoreFault> {
        Ok(self.select(n, false)?.0)
    }
    fn allocate(&mut self, b: Block) -> u64 {
        let id = self.next;
        self.next += 1;
        self.blocks.put(id, b);
        id
    }
    fn adopt(&mut self, id: u64, entries: &[Entry]) {
        for e in entries {
            match e.target {
                Target::Row(h) => self.locations.put(h.slot.into(), id),
                Target::Child(c) => self.edit(c).parent = Some(id),
            }
        }
    }
    fn child(&self, id: u64) -> Entry {
        Entry {
            target: Target::Child(id),
            counts: self.block(id).counts(),
        }
    }
    fn rebalance(&mut self, mut id: u64) {
        loop {
            let b = self.block(id);
            let (len, parent) = (b.entries.len(), b.parent);
            if len > FANOUT {
                let right = self.edit(id).entries.split_off(MIN);
                let sibling = self.allocate(Block {
                    parent,
                    entries: Vec::new(),
                });
                self.adopt(sibling, &right);
                self.edit(sibling).entries = right;
                let (left, right) = (self.child(id), self.child(sibling));
                id = if let Some(p) = parent {
                    let i = self.child_index(p, id);
                    self.edit(p).entries.splice(i..=i, [left, right]);
                    p
                } else {
                    let p = self.allocate(Block {
                        parent: None,
                        entries: vec![left, right],
                    });
                    self.edit(id).parent = Some(p);
                    self.edit(sibling).parent = Some(p);
                    self.root = p;
                    p
                };
                self.structural_change();
            } else if let Some(p) = parent {
                let i = self.child_index(p, id);
                if len < MIN {
                    let a = i.saturating_sub(1);
                    let (Target::Child(left), Target::Child(right)) = (
                        self.block(p).entries[a].target,
                        self.block(p).entries[a + 1].target,
                    ) else {
                        unreachable!()
                    };
                    let mut merged = core::mem::take(&mut self.edit(left).entries);
                    merged.append(&mut self.edit(right).entries);
                    if merged.len() <= FANOUT {
                        self.adopt(left, &merged);
                        self.edit(left).entries = merged;
                        self.blocks.remove(right);
                        self.edit(p).entries.remove(a + 1);
                        self.structural_change();
                    } else {
                        let r = merged.split_off(merged.len() / 2);
                        self.adopt(right, &r);
                        self.adopt(left, &merged);
                        self.edit(left).entries = merged;
                        self.edit(right).entries = r;
                        self.edit(p).entries[a + 1] = self.child(right);
                    }
                    self.edit(p).entries[a] = self.child(left);
                } else {
                    self.edit(p).entries[i] = self.child(id);
                }
                id = p;
            } else {
                if let [Entry {
                    target: Target::Child(child),
                    ..
                }] = b.entries.as_slice()
                {
                    let child = *child;
                    self.blocks.remove(id);
                    self.root = child;
                    self.edit(child).parent = None;
                }
                self.counts = self.block(self.root).counts();
                return;
            }
        }
    }
    fn structural_change(&self) {
        #[cfg(debug_assertions)]
        {
            let mut work = self.work.get();
            work.nodes_split_or_merged += 1;
            self.work.set(work);
        }
    }
    /// Static siblings, conditionals and repeated sites all contribute through
    /// the same counted parent. A hidden occurrence emits no child operation.
    pub fn insert_contribution(
        &mut self,
        logical: u32,
        handle: SlotId,
        children: Vec<SlotId>,
    ) -> Result<Option<crate::splices::SpliceEdit>, CoreFault> {
        let width = u32::try_from(children.len()).map_err(|_| CoreFault::IntegerOverflow)?;
        let index = self.insert_at(logical, handle, width)?;
        Ok((width != 0).then_some(crate::splices::SpliceEdit::Replace {
            index,
            remove: 0,
            insert: children,
        }))
    }
    pub fn remove_contribution(
        &mut self,
        handle: SlotId,
    ) -> Result<Option<crate::splices::SpliceEdit>, CoreFault> {
        let (index, remove) = self.remove(handle)?;
        Ok(
            (remove != 0).then_some(crate::splices::SpliceEdit::Replace {
                index,
                remove,
                insert: Vec::new(),
            }),
        )
    }
    pub fn move_contribution(
        &mut self,
        handle: SlotId,
        dest: u32,
    ) -> Result<Option<crate::splices::SpliceEdit>, CoreFault> {
        let (index, dest_after_removal, count) = self.move_to_post_removal(handle, dest)?;
        Ok((count != 0 && index != dest_after_removal).then_some(
            crate::splices::SpliceEdit::Move {
                index,
                count,
                dest_after_removal,
            },
        ))
    }

    /// Returns the rendered insertion index in the pre-insert sequence.
    pub fn insert_at(
        &mut self,
        index: u32,
        handle: SlotId,
        rendered_width: u32,
    ) -> Result<u32, CoreFault> {
        if self.locations.get(handle.slot.into()).is_some() {
            return Err(CoreFault::StaleBase);
        }
        self.len()
            .checked_add(1)
            .ok_or(CoreFault::IntegerOverflow)?;
        self.rendered_len()
            .checked_add(rendered_width)
            .ok_or(CoreFault::IntegerOverflow)?;
        let (leaf, pos) = if index == self.len() {
            if index == 0 {
                (self.root, 0)
            } else {
                let (leaf, pos, _) = self.seek(index - 1, false).unwrap();
                (leaf, pos + 1)
            }
        } else {
            let (leaf, pos, _) = self.seek(index, false).ok_or(CoreFault::OutOfBounds)?;
            (leaf, pos)
        };
        self.edit(leaf).entries.insert(
            pos,
            Entry {
                target: Target::Row(handle),
                counts: Counts {
                    logical_count: 1,
                    rendered_count: rendered_width,
                },
            },
        );
        self.locations.put(handle.slot.into(), leaf);
        self.rebalance(leaf);
        self.rank_rendered(handle)
    }
    /// Returns the rendered start and width before removal.
    pub fn remove(&mut self, h: SlotId) -> Result<(u32, u32), CoreFault> {
        let rank = self.rank_rendered(h)?;
        let (leaf, i) = self.locate(h)?;
        let e = self.edit(leaf).entries.remove(i);
        self.locations.remove(h.slot.into());
        self.rebalance(leaf);
        Ok((rank, e.counts.rendered_count))
    }
    pub fn move_to_post_removal(
        &mut self,
        h: SlotId,
        dest: u32,
    ) -> Result<(u32, u32, u32), CoreFault> {
        if dest >= self.len() {
            return Err(CoreFault::OutOfBounds);
        }
        let (from, width) = self.remove(h)?;
        let to = self.insert_at(dest, h, width)?;
        Ok((from, to, width))
    }
    pub fn iter(&self) -> OrderCursor<'_> {
        OrderCursor {
            tree: self,
            stack: vec![self.block(self.root).entries.iter()],
        }
    }
}
pub struct OrderCursor<'a> {
    tree: &'a CountedOrderTree,
    stack: Vec<slice::Iter<'a, Entry>>,
}
impl Iterator for OrderCursor<'_> {
    type Item = SlotId;
    fn next(&mut self) -> Option<SlotId> {
        loop {
            match self.stack.last_mut()?.next().map(|e| e.target) {
                None => {
                    self.stack.pop();
                }
                Some(Target::Row(h)) => return Some(h),
                Some(Target::Child(id)) => self.stack.push(self.tree.block(id).entries.iter()),
            }
        }
    }
}

//! Sparse tables for the arena's increasing fragment ids and the tree's node keys.
//! A growing page moves at most 256 slots. Contiguous pages index directly; sparse
//! page numbers live in a B-tree so insertion and removal never shift a flat directory.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::{FragmentId, NodeKey};
use alloc::collections::{BTreeMap, VecDeque};

pub trait PageKey {
    fn slot(&self) -> u128;
}
impl PageKey for FragmentId {
    fn slot(&self) -> u128 {
        u128::from(self.0)
    }
}
impl PageKey for NodeKey {
    fn slot(&self) -> u128 {
        (u128::from(self.generation) << 32) | u128::from(self.index)
    }
}

impl PageKey for crate::SceneKey {
    fn slot(&self) -> u128 {
        (u128::from(self.1) << 64) | self.0.slot()
    }
}

struct Page<V> {
    slots: Vec<Option<V>>,
    live: usize,
}

impl<V> Page<V> {
    fn empty() -> Self {
        Self {
            slots: Vec::new(),
            live: 0,
        }
    }
}

/// A paged table for increasing ids and sparse generations. Contiguous page numbers
/// starting at `base` index `dense` directly; non-contiguous pages sit in `sparse`.
pub struct Pages<V> {
    base: u128,
    dense: VecDeque<Page<V>>,
    sparse: Option<Box<BTreeMap<u128, Page<V>>>>,
    live: usize,
}

impl<V> Default for Pages<V> {
    fn default() -> Self {
        Self {
            base: 0,
            dense: VecDeque::new(),
            sparse: None,
            live: 0,
        }
    }
}

impl<V> Pages<V> {
    #[inline]
    fn dense_offset(&self, number: u128) -> Option<usize> {
        let off = number.checked_sub(self.base)?;
        let off = usize::try_from(off).ok()?;
        (off < self.dense.len()).then_some(off)
    }

    #[inline]
    pub fn get(&self, key: &impl PageKey) -> Option<&V> {
        let slot = key.slot();
        let number = slot >> 8;
        let at = (slot & 255) as usize;
        let page = if let Some(off) = self.dense_offset(number) {
            &self.dense[off]
        } else {
            self.sparse.as_ref()?.get(&number)?
        };
        page.slots.get(at)?.as_ref()
    }

    #[inline]
    pub fn get_mut(&mut self, key: &impl PageKey) -> Option<&mut V> {
        let slot = key.slot();
        let number = slot >> 8;
        let at = (slot & 255) as usize;
        let page = if let Some(off) = self.dense_offset(number) {
            &mut self.dense[off]
        } else {
            self.sparse.as_mut()?.get_mut(&number)?
        };
        page.slots.get_mut(at)?.as_mut()
    }

    /// `get` as one body for each table and key: for a caller off a solver's path, which
    /// then holds a call and not the lookup.
    #[inline(never)]
    pub fn find(&self, key: &impl PageKey) -> Option<&V> {
        self.get(key)
    }

    /// `get_mut` as one body for each table and key.
    #[inline(never)]
    pub fn find_mut(&mut self, key: &impl PageKey) -> Option<&mut V> {
        self.get_mut(key)
    }

    fn entry(&mut self, slot: u128) -> &mut Option<V> {
        let number = slot >> 8;
        let at = (slot & 255) as usize;
        let page = if self.dense.is_empty()
            && self
                .sparse
                .as_ref()
                .is_none_or(|s| !s.contains_key(&number))
        {
            self.base = number;
            self.dense.push_back(Page::empty());
            &mut self.dense[0]
        } else if let Some(off) = self.dense_offset(number) {
            &mut self.dense[off]
        } else if self.base.checked_add(self.dense.len() as u128) == Some(number)
            && self
                .sparse
                .as_ref()
                .is_none_or(|s| !s.contains_key(&number))
        {
            self.dense.push_back(Page::empty());
            self.dense.back_mut().unwrap()
        } else {
            self.sparse
                .get_or_insert_with(Default::default)
                .entry(number)
                .or_insert_with(Page::empty)
        };
        if at >= page.slots.len() {
            page.slots.resize_with(at + 1, || None);
        }
        if page.slots[at].is_none() {
            page.live += 1;
            self.live += 1;
        }
        &mut page.slots[at]
    }

    pub fn get_or_insert_with(&mut self, key: impl PageKey, make: impl FnOnce() -> V) -> &mut V {
        let slot = key.slot();
        let number = slot >> 8;
        let at = (slot & 255) as usize;
        let present = if let Some(off) = self.dense_offset(number) {
            self.dense[off].slots.get(at).is_some_and(Option::is_some)
        } else {
            self.sparse
                .as_ref()
                .and_then(|s| s.get(&number))
                .and_then(|p| p.slots.get(at))
                .is_some_and(Option::is_some)
        };
        if present {
            let page = if let Some(off) = self.dense_offset(number) {
                &mut self.dense[off]
            } else {
                self.sparse.as_mut().unwrap().get_mut(&number).unwrap()
            };
            return page.slots[at].as_mut().unwrap();
        }
        let value = make();
        self.entry(slot).insert(value)
    }

    pub fn contains_key(&self, key: &impl PageKey) -> bool {
        self.get(key).is_some()
    }

    pub fn insert(&mut self, key: impl PageKey, value: V) -> Option<V> {
        self.entry(key.slot()).replace(value)
    }

    fn trim_dense(&mut self) {
        while self.dense.front().is_some_and(|p| p.live == 0) {
            self.dense.pop_front();
            self.base += 1;
        }
        while self.dense.back().is_some_and(|p| p.live == 0) {
            self.dense.pop_back();
        }
    }

    pub fn remove(&mut self, key: &impl PageKey) -> Option<V> {
        let slot = key.slot();
        let number = slot >> 8;
        let at = (slot & 255) as usize;
        if let Some(off) = self.dense_offset(number) {
            let page = &mut self.dense[off];
            let value = page.slots.get_mut(at)?.take()?;
            self.live -= 1;
            page.live -= 1;
            if page.live == 0 {
                page.slots = Vec::new();
                self.trim_dense();
            }
            return Some(value);
        }
        let sparse = self.sparse.as_mut()?;
        let page = sparse.get_mut(&number)?;
        let value = page.slots.get_mut(at)?.take()?;
        self.live -= 1;
        page.live -= 1;
        if page.live == 0 {
            sparse.remove(&number);
        }
        Some(value)
    }

    pub fn pop(&mut self) -> Option<V> {
        if let Some(sparse) = self.sparse.as_mut() {
            if let Some(mut last) = sparse.last_entry() {
                let page = last.get_mut();
                let value = loop {
                    if let Some(value) = page.slots.pop().unwrap() {
                        break value;
                    }
                };
                self.live -= 1;
                page.live -= 1;
                if page.live == 0 {
                    last.remove();
                }
                return Some(value);
            }
        }
        self.trim_dense();
        let page = self.dense.back_mut()?;
        let value = loop {
            if let Some(value) = page.slots.pop().unwrap() {
                break value;
            }
        };
        self.live -= 1;
        page.live -= 1;
        if page.live == 0 {
            page.slots = Vec::new();
            self.trim_dense();
        }
        Some(value)
    }

    pub fn iter(&self) -> impl Iterator<Item = (u128, &V)> {
        let base = self.base;
        let dense = self.dense.iter().enumerate().flat_map(move |(off, page)| {
            let n = base + off as u128;
            page.slots
                .iter()
                .enumerate()
                .filter_map(move |(i, slot)| Some((n * 256 + i as u128, slot.as_ref()?)))
        });
        let sparse = self
            .sparse
            .iter()
            .flat_map(|s| s.iter())
            .flat_map(|(&n, page)| {
                page.slots
                    .iter()
                    .enumerate()
                    .filter_map(move |(i, slot)| Some((n * 256 + i as u128, slot.as_ref()?)))
            });
        dense.chain(sparse)
    }

    pub(crate) fn nodes(&self) -> impl Iterator<Item = (NodeKey, &V)> {
        self.iter().map(|(bits, v)| {
            (
                NodeKey {
                    index: bits as u32,
                    generation: (bits >> 32) as u32,
                },
                v,
            )
        })
    }
    pub fn len(&self) -> usize {
        self.live
    }
    pub fn is_empty(&self) -> bool {
        self.live == 0
    }
}

/// Bounded insert-only map from `u64` to a plain copy value. Small tables stay
/// inline with zero heap allocation; larger ones live in a chunked-slab B-tree
/// whose inserts never double or rehash, and whose drop frees one block per chunk.
pub struct SlabMap<V: Copy + Default> {
    inline: [(u64, V); INLINE],
    inline_len: u8,
    tree: Option<Box<SlabTree<V>>>,
}

const INLINE: usize = 4;
const ORDER: usize = 15;
const MID: usize = ORDER / 2;
const CHUNK_SHIFT: u32 = 7;
const CHUNK_LEN: usize = 1 << CHUNK_SHIFT;
const CHUNK_MASK: usize = CHUNK_LEN - 1;
const NONE: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct SlabNode<V: Copy + Default> {
    keys: [u64; ORDER],
    vals: [V; ORDER],
    children: [u32; ORDER + 1],
    len: u8,
    leaf: bool,
}

impl<V: Copy + Default> SlabNode<V> {
    fn empty(leaf: bool) -> Self {
        Self {
            keys: [0; ORDER],
            vals: [V::default(); ORDER],
            children: [NONE; ORDER + 1],
            len: 0,
            leaf,
        }
    }
    #[inline]
    fn search(&self, key: u64) -> Result<usize, usize> {
        let len = self.len as usize;
        let mut lo = 0;
        let mut hi = len;
        while lo < hi {
            let mid = (lo + hi) >> 1;
            let k = self.keys[mid];
            if k < key {
                lo = mid + 1;
            } else if k > key {
                hi = mid;
            } else {
                return Ok(mid);
            }
        }
        Err(lo)
    }
}

struct SlabTree<V: Copy + Default> {
    chunks: Vec<Vec<SlabNode<V>>>,
    root: u32,
    last_node: u32,
    last_slot: u8,
}

impl<V: Copy + Default> SlabTree<V> {
    fn new() -> Self {
        let mut first = Vec::with_capacity(8);
        first.push(SlabNode::empty(true));
        Self {
            chunks: vec![first],
            root: 0,
            last_node: NONE,
            last_slot: 0,
        }
    }
    #[inline]
    fn node(&self, id: u32) -> &SlabNode<V> {
        &self.chunks[(id >> CHUNK_SHIFT) as usize][(id as usize) & CHUNK_MASK]
    }
    #[inline]
    fn node_mut(&mut self, id: u32) -> &mut SlabNode<V> {
        &mut self.chunks[(id >> CHUNK_SHIFT) as usize][(id as usize) & CHUNK_MASK]
    }
    fn alloc(&mut self, node: SlabNode<V>) -> u32 {
        let last = self.chunks.last_mut().unwrap();
        if last.len() == CHUNK_LEN {
            let mut next = Vec::with_capacity(CHUNK_LEN);
            next.push(node);
            self.chunks.push(next);
            ((self.chunks.len() - 1) << CHUNK_SHIFT) as u32
        } else {
            let slot = last.len();
            last.push(node);
            (((self.chunks.len() - 1) << CHUNK_SHIFT) | slot) as u32
        }
    }
    fn split_child(&mut self, parent_id: u32, idx: usize) {
        self.last_node = NONE;
        let child_id = self.node(parent_id).children[idx];
        let mut right = SlabNode::empty(self.node(child_id).leaf);
        let (mid_key, mid_val) = {
            let left = self.node_mut(child_id);
            let k = left.keys[MID];
            let v = left.vals[MID];
            right.keys[..MID].copy_from_slice(&left.keys[MID + 1..ORDER]);
            right.vals[..MID].copy_from_slice(&left.vals[MID + 1..ORDER]);
            if !left.leaf {
                right.children[..=MID].copy_from_slice(&left.children[MID + 1..=ORDER]);
            }
            right.len = MID as u8;
            left.len = MID as u8;
            (k, v)
        };
        let right_id = self.alloc(right);
        let parent = self.node_mut(parent_id);
        let len = parent.len as usize;
        parent.keys.copy_within(idx..len, idx + 1);
        parent.vals.copy_within(idx..len, idx + 1);
        parent.children.copy_within(idx + 1..=len, idx + 2);
        parent.keys[idx] = mid_key;
        parent.vals[idx] = mid_val;
        parent.children[idx + 1] = right_id;
        parent.len = (len + 1) as u8;
    }
    #[inline]
    fn get(&self, key: u64) -> Option<&V> {
        if self.last_node != NONE {
            let n = self.node(self.last_node);
            let s = self.last_slot as usize;
            if s < n.len as usize && n.keys[s] == key {
                return Some(&n.vals[s]);
            }
        }
        let mut cur = self.root;
        loop {
            let n = self.node(cur);
            match n.search(key) {
                Ok(pos) => return Some(&n.vals[pos]),
                Err(pos) => {
                    if n.leaf {
                        return None;
                    }
                    cur = n.children[pos];
                }
            }
        }
    }
    fn entry_or_default(&mut self, key: u64) -> &mut V {
        if self.last_node != NONE {
            let id = self.last_node;
            let s = self.last_slot as usize;
            let n = self.node(id);
            if s < n.len as usize && n.keys[s] == key {
                return &mut self.node_mut(id).vals[s];
            }
        }
        if self.node(self.root).len as usize == ORDER {
            let old_root = self.root;
            let mut new_root = SlabNode::empty(false);
            new_root.children[0] = old_root;
            let new_root_id = self.alloc(new_root);
            self.root = new_root_id;
            self.split_child(new_root_id, 0);
        }
        let mut cur = self.root;
        loop {
            let (leaf, found) = {
                let n = self.node(cur);
                (n.leaf, n.search(key))
            };
            match found {
                Ok(pos) => {
                    self.last_node = cur;
                    self.last_slot = pos as u8;
                    return &mut self.node_mut(cur).vals[pos];
                }
                Err(mut pos) => {
                    if leaf {
                        let n = self.node_mut(cur);
                        let len = n.len as usize;
                        n.keys.copy_within(pos..len, pos + 1);
                        n.vals.copy_within(pos..len, pos + 1);
                        n.keys[pos] = key;
                        n.vals[pos] = V::default();
                        n.len = (len + 1) as u8;
                        self.last_node = cur;
                        self.last_slot = pos as u8;
                        return &mut self.node_mut(cur).vals[pos];
                    }
                    let child_id = self.node(cur).children[pos];
                    if self.node(child_id).len as usize == ORDER {
                        self.split_child(cur, pos);
                        let k = self.node(cur).keys[pos];
                        if key == k {
                            self.last_node = cur;
                            self.last_slot = pos as u8;
                            return &mut self.node_mut(cur).vals[pos];
                        }
                        if key > k {
                            pos += 1;
                        }
                    }
                    cur = self.node(cur).children[pos];
                }
            }
        }
    }
    fn reset(&mut self) {
        self.chunks[0].clear();
        self.chunks[0].push(SlabNode::empty(true));
        self.root = 0;
        self.last_node = NONE;
        self.last_slot = 0;
    }
}

impl<V: Copy + Default> Default for SlabMap<V> {
    fn default() -> Self {
        Self {
            inline: [(0, V::default()); INLINE],
            inline_len: 0,
            tree: None,
        }
    }
}

impl<V: Copy + Default> SlabMap<V> {
    #[inline]
    pub fn get(&self, key: u64) -> Option<&V> {
        if let Some(tree) = &self.tree {
            return tree.get(key);
        }
        for i in 0..self.inline_len as usize {
            if self.inline[i].0 == key {
                return Some(&self.inline[i].1);
            }
        }
        None
    }
    #[inline]
    pub fn contains_key(&self, key: u64) -> bool {
        self.get(key).is_some()
    }
    #[inline]
    pub fn entry_or_default(&mut self, key: u64) -> &mut V {
        if self.tree.is_some() {
            return self.tree.as_mut().unwrap().entry_or_default(key);
        }
        let len = self.inline_len as usize;
        for i in 0..len {
            if self.inline[i].0 == key {
                return &mut self.inline[i].1;
            }
        }
        if len < INLINE {
            self.inline[len] = (key, V::default());
            self.inline_len = (len + 1) as u8;
            return &mut self.inline[len].1;
        }
        let mut tree = Box::new(SlabTree::new());
        for i in 0..INLINE {
            let (k, v) = self.inline[i];
            *tree.entry_or_default(k) = v;
        }
        self.inline_len = 0;
        self.tree = Some(tree);
        self.tree.as_mut().unwrap().entry_or_default(key)
    }
    #[inline]
    pub fn insert(&mut self, key: u64, value: V) {
        *self.entry_or_default(key) = value;
    }
    pub fn clear(&mut self) {
        self.inline_len = 0;
        if let Some(tree) = &mut self.tree {
            if tree.chunks.len() > 1 {
                self.tree = None;
            } else {
                tree.reset();
            }
        }
    }
}

/// Membership marks for a turn. Dense neighbouring keys share a word, and
/// clearing a turn gives back its directory after a bulk edit.
#[derive(Default)]
pub struct NodeMarks {
    words: SlabMap<u64>,
    count: usize,
}

impl NodeMarks {
    pub fn insert(&mut self, key: NodeKey) -> bool {
        let slot = key.slot() as u64;
        let bit = 1 << (slot % 64);
        let word = self.words.entry_or_default(slot / 64);
        if *word & bit != 0 {
            return false;
        }
        *word |= bit;
        self.count += 1;
        true
    }

    pub fn contains(&self, key: &NodeKey) -> bool {
        let slot = key.slot() as u64;
        self.words
            .get(slot / 64)
            .is_some_and(|w| w & (1 << (slot % 64)) != 0)
    }

    pub fn len(&self) -> usize {
        self.count
    }
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn clear(&mut self) {
        self.count = 0;
        self.words.clear();
    }
}

/// A table's dense pages, freed from the last: a step drops one slot.
struct Slots<V>(VecDeque<Page<V>>);
impl<V> Iterator for Slots<V> {
    type Item = ();
    fn next(&mut self) -> Option<()> {
        loop {
            if self.0.back_mut()?.slots.pop().is_some() {
                return Some(());
            }
            self.0.pop_back();
        }
    }
}

/// A table's sparse pages, freed one slot per step.
struct SparseSlots<V> {
    pages: alloc::collections::btree_map::IntoValues<u128, Page<V>>,
    current: Option<Page<V>>,
}
impl<V> Iterator for SparseSlots<V> {
    type Item = ();
    fn next(&mut self) -> Option<()> {
        loop {
            if let Some(page) = self.current.as_mut() {
                if page.slots.pop().is_some() {
                    return Some(());
                }
                self.current = None;
            }
            self.current = Some(self.pages.next()?);
        }
    }
}

impl<V: 'static> Pages<V> {
    /// Each release advances one owned slot, or frees a whole page of plain values.
    pub fn retire(self, arena: &crate::FragmentArena) {
        if !core::mem::needs_drop::<V>() {
            if !self.dense.is_empty() {
                arena.retire_values(self.dense);
            }
            if let Some(sparse) = self.sparse {
                if !sparse.is_empty() {
                    arena.retire_values(sparse.into_values());
                }
            }
        } else {
            if !self.dense.is_empty() {
                arena.retire_steps(Slots(self.dense));
            }
            if let Some(sparse) = self.sparse {
                if !sparse.is_empty() {
                    arena.retire_steps(SparseSlots {
                        pages: sparse.into_values(),
                        current: None,
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn slab_map_matches_hashmap_across_inline_and_multi_level_splits() {
        let mut slab = SlabMap::<u32>::default();
        let mut model = HashMap::<u64, u32>::new();
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for i in 0..4_000u32 {
            let k = if i % 3 == 0 {
                (next() % 1_000_000) * 64 + (i as u64 % 7)
            } else {
                i as u64
            };
            slab.insert(k, i);
            model.insert(k, i);
            assert_eq!(slab.get(k), model.get(&k));
        }
        for (&k, &v) in &model {
            assert_eq!(slab.get(k), Some(&v));
            *slab.entry_or_default(k) += 1;
            assert_eq!(slab.get(k), Some(&(v + 1)));
        }
        slab.clear();
        assert_eq!(slab.get(0), None);
    }

    #[test]
    fn pages_handles_dense_and_sparse_generations_with_retire() {
        let mut pages = Pages::<String>::default();
        let mut model = HashMap::<NodeKey, String>::new();
        for i in 0..600u32 {
            let gen = if i % 5 == 0 { i * 17 } else { 0 };
            let key = NodeKey {
                index: i,
                generation: gen,
            };
            let val = format!("v-{i}-{gen}");
            pages.insert(key, val.clone());
            model.insert(key, val);
        }
        assert_eq!(pages.len(), model.len());
        for (&k, v) in &model {
            assert_eq!(pages.get(&k), Some(v));
        }
        for (idx, (&k, _)) in model.iter().enumerate() {
            if idx % 3 == 0 {
                assert_eq!(pages.remove(&k).as_deref(), Some(model[&k].as_str()));
            }
        }
        let owner = crate::LayoutReleases::default();
        let job = owner.job(
            0,
            0,
            crate::SimpleTree::default(),
            crate::SolverRegistry::new(|_, _| unreachable!()),
        );
        pages.retire(job.arena());
        drop(job);
        while !owner.step(&mut crate::Budget::new(1)) {}
    }
}

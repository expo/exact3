//! A child's index in its direct parent's source order, and the first child
//! carrying an unsupported subtree. Small parents (at most 64 children) store
//! the ordinal directly on each child; wider parents keep a chunked 32-ary
//! order-statistic B-tree so removals, reparents, rollbacks and refusal lookups
//! never scan or renumber all following siblings.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

const ORDER_THRESHOLD: usize = 64;
const LEAF_CAP: usize = 64;
const LEAF_HALF: usize = LEAF_CAP / 2;
const INNER_CAP: usize = 32;
const INNER_HALF: usize = INNER_CAP / 2;
const CHUNK_SHIFT: u32 = 6;
const CHUNK_LEN: usize = 1 << CHUNK_SHIFT;
const CHUNK_MASK: usize = CHUNK_LEN - 1;
const NONE: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct Leaf {
    items: [NodeKey; LEAF_CAP],
    len: u8,
    parent: u32,
    parent_slot: u8,
    unsupported: u32,
}

const ZERO_KEY: NodeKey = NodeKey {
    index: 0,
    generation: 0,
};

impl Leaf {
    fn empty() -> Self {
        Self {
            items: [ZERO_KEY; LEAF_CAP],
            len: 0,
            parent: NONE,
            parent_slot: 0,
            unsupported: 0,
        }
    }
}

#[derive(Clone, Copy)]
struct Inner {
    children: [u32; INNER_CAP],
    counts: [u32; INNER_CAP],
    unsupported: [u32; INNER_CAP],
    len: u8,
    /// 1 means children are leaves; >1 means children are inners.
    height: u8,
    parent: u32,
    parent_slot: u8,
}

impl Inner {
    fn empty(height: u8) -> Self {
        Self {
            children: [NONE; INNER_CAP],
            counts: [0; INNER_CAP],
            unsupported: [0; INNER_CAP],
            len: 0,
            height,
            parent: NONE,
            parent_slot: 0,
        }
    }
}

struct Pool<T: Copy> {
    chunks: Vec<Vec<T>>,
    free: Vec<u32>,
}

impl<T: Copy> Default for Pool<T> {
    fn default() -> Self {
        Self {
            chunks: Vec::new(),
            free: Vec::new(),
        }
    }
}

impl<T: Copy> Pool<T> {
    #[inline]
    fn get(&self, id: u32) -> &T {
        &self.chunks[(id >> CHUNK_SHIFT) as usize][(id as usize) & CHUNK_MASK]
    }
    #[inline]
    fn get_mut(&mut self, id: u32) -> &mut T {
        &mut self.chunks[(id >> CHUNK_SHIFT) as usize][(id as usize) & CHUNK_MASK]
    }
    fn alloc(&mut self, value: T) -> u32 {
        if let Some(id) = self.free.pop() {
            *self.get_mut(id) = value;
            return id;
        }
        if self.chunks.is_empty() {
            let mut first = Vec::with_capacity(4);
            first.push(value);
            self.chunks.push(first);
            return 0;
        }
        let last = self.chunks.last_mut().unwrap();
        if last.len() == CHUNK_LEN {
            let mut next = Vec::with_capacity(CHUNK_LEN);
            next.push(value);
            self.chunks.push(next);
            ((self.chunks.len() - 1) << CHUNK_SHIFT) as u32
        } else {
            let slot = last.len();
            last.push(value);
            (((self.chunks.len() - 1) << CHUNK_SHIFT) | slot) as u32
        }
    }
    fn free(&mut self, id: u32) {
        self.free.push(id);
    }
}

pub(super) struct ChildOrder {
    leaves: Pool<Leaf>,
    inners: Pool<Inner>,
    root: u32,
    /// 0 means `root` is a leaf; >0 means `root` is an inner at that height.
    height: u8,
}

impl ChildOrder {
    fn from_slice(
        children: &[NodeKey],
        is_unsup: impl Fn(NodeKey) -> bool,
    ) -> (Self, Vec<(NodeKey, u32)>) {
        let mut order = Self {
            leaves: Pool::default(),
            inners: Pool::default(),
            root: 0,
            height: 0,
        };
        let root_leaf = order.leaves.alloc(Leaf::empty());
        order.root = root_leaf;
        let mut updates = Vec::with_capacity(children.len());
        let mut renumbered = Vec::new();
        for (idx, &key) in children.iter().enumerate() {
            let leaf_id = order.insert_at(idx, key, is_unsup(key), &is_unsup, &mut renumbered);
            updates.push((key, leaf_id));
            for (moved, new_leaf) in renumbered.drain(..) {
                updates.push((moved, new_leaf));
            }
        }
        (order, updates)
    }

    fn set_child_parent(&mut self, child_is_leaf: bool, child_id: u32, parent: u32, slot: u8) {
        if child_is_leaf {
            let leaf = self.leaves.get_mut(child_id);
            leaf.parent = parent;
            leaf.parent_slot = slot;
        } else {
            let inner = self.inners.get_mut(child_id);
            inner.parent = parent;
            inner.parent_slot = slot;
        }
    }

    fn index_of(&self, leaf_id: u32, key: NodeKey) -> usize {
        let leaf = self.leaves.get(leaf_id);
        let pos = leaf.items[..leaf.len as usize]
            .iter()
            .position(|&k| k == key)
            .expect("child present in its order leaf");
        let mut index = pos;
        let mut parent = leaf.parent;
        let mut slot = leaf.parent_slot as usize;
        while parent != NONE {
            let inner = self.inners.get(parent);
            for &c in &inner.counts[..slot] {
                index += c as usize;
            }
            slot = inner.parent_slot as usize;
            parent = inner.parent;
        }
        index
    }

    fn first_unsupported_leaf(&self) -> Option<&[NodeKey]> {
        let mut cur = self.root;
        let mut h = self.height;
        while h > 0 {
            let inner = self.inners.get(cur);
            let slot = (0..inner.len as usize).find(|&i| inner.unsupported[i] != 0)?;
            cur = inner.children[slot];
            h -= 1;
        }
        let leaf = self.leaves.get(cur);
        (leaf.unsupported != 0).then_some(&leaf.items[..leaf.len as usize])
    }

    pub(super) fn adjust_unsupported(&mut self, leaf_id: u32, now_unsup: bool) {
        let leaf = self.leaves.get_mut(leaf_id);
        if now_unsup {
            leaf.unsupported += 1;
        } else {
            leaf.unsupported -= 1;
        }
        let mut parent = leaf.parent;
        let mut slot = leaf.parent_slot as usize;
        while parent != NONE {
            let inner = self.inners.get_mut(parent);
            if now_unsup {
                inner.unsupported[slot] += 1;
            } else {
                inner.unsupported[slot] -= 1;
            }
            slot = inner.parent_slot as usize;
            parent = inner.parent;
        }
    }

    fn adjust_ancestors(
        &mut self,
        mut parent: u32,
        mut slot: usize,
        count_delta: i32,
        unsup_delta: i32,
    ) {
        while parent != NONE {
            let inner = self.inners.get_mut(parent);
            inner.counts[slot] = (inner.counts[slot] as i32 + count_delta) as u32;
            inner.unsupported[slot] = (inner.unsupported[slot] as i32 + unsup_delta) as u32;
            slot = inner.parent_slot as usize;
            parent = inner.parent;
        }
    }

    fn insert_child_into_inner(
        &mut self,
        inner_id: u32,
        slot: usize,
        child_id: u32,
        count: u32,
        unsup: u32,
    ) {
        let (height, len) = {
            let inner = self.inners.get(inner_id);
            (inner.height, inner.len as usize)
        };
        let child_is_leaf = height == 1;
        if len < INNER_CAP {
            let moved: Vec<(u32, u8)> = {
                let inner = self.inners.get_mut(inner_id);
                inner.children.copy_within(slot..len, slot + 1);
                inner.counts.copy_within(slot..len, slot + 1);
                inner.unsupported.copy_within(slot..len, slot + 1);
                inner.children[slot] = child_id;
                inner.counts[slot] = count;
                inner.unsupported[slot] = unsup;
                inner.len = (len + 1) as u8;
                (slot..=len).map(|s| (inner.children[s], s as u8)).collect()
            };
            for (cid, s) in moved {
                self.set_child_parent(child_is_leaf, cid, inner_id, s);
            }
            return;
        }
        // Split `inner_id` into left (INNER_HALF) and right (INNER_CAP - INNER_HALF),
        // then insert the new child into the appropriate half.
        let mut right = Inner::empty(height);
        let right_count_old = INNER_CAP - INNER_HALF;
        {
            let left = self.inners.get_mut(inner_id);
            right.children[..right_count_old]
                .copy_from_slice(&left.children[INNER_HALF..INNER_CAP]);
            right.counts[..right_count_old].copy_from_slice(&left.counts[INNER_HALF..INNER_CAP]);
            right.unsupported[..right_count_old]
                .copy_from_slice(&left.unsupported[INNER_HALF..INNER_CAP]);
            right.len = right_count_old as u8;
            left.len = INNER_HALF as u8;
        }
        let right_id = self.inners.alloc(right);
        if slot <= INNER_HALF {
            let left = self.inners.get_mut(inner_id);
            let l = left.len as usize;
            left.children.copy_within(slot..l, slot + 1);
            left.counts.copy_within(slot..l, slot + 1);
            left.unsupported.copy_within(slot..l, slot + 1);
            left.children[slot] = child_id;
            left.counts[slot] = count;
            left.unsupported[slot] = unsup;
            left.len = (l + 1) as u8;
        } else {
            let rslot = slot - INNER_HALF;
            let r = self.inners.get_mut(right_id);
            let rl = r.len as usize;
            r.children.copy_within(rslot..rl, rslot + 1);
            r.counts.copy_within(rslot..rl, rslot + 1);
            r.unsupported.copy_within(rslot..rl, rslot + 1);
            r.children[rslot] = child_id;
            r.counts[rslot] = count;
            r.unsupported[rslot] = unsup;
            r.len = (rl + 1) as u8;
        }
        // Fix parent pointers of all children in both left and right, and sum their totals.
        let (left_sum, left_unsup, left_children): (u32, u32, Vec<(u32, u8)>) = {
            let l = self.inners.get(inner_id);
            let n = l.len as usize;
            (
                l.counts[..n].iter().sum(),
                l.unsupported[..n].iter().sum(),
                (0..n).map(|s| (l.children[s], s as u8)).collect(),
            )
        };
        for (cid, s) in left_children {
            self.set_child_parent(child_is_leaf, cid, inner_id, s);
        }
        let (right_sum, right_unsup, right_children): (u32, u32, Vec<(u32, u8)>) = {
            let r = self.inners.get(right_id);
            let n = r.len as usize;
            (
                r.counts[..n].iter().sum(),
                r.unsupported[..n].iter().sum(),
                (0..n).map(|s| (r.children[s], s as u8)).collect(),
            )
        };
        for (cid, s) in right_children {
            self.set_child_parent(child_is_leaf, cid, right_id, s);
        }
        let (parent, pslot) = {
            let l = self.inners.get(inner_id);
            (l.parent, l.parent_slot as usize)
        };
        if parent == NONE {
            let mut new_root = Inner::empty(height + 1);
            new_root.children[0] = inner_id;
            new_root.counts[0] = left_sum;
            new_root.unsupported[0] = left_unsup;
            new_root.children[1] = right_id;
            new_root.counts[1] = right_sum;
            new_root.unsupported[1] = right_unsup;
            new_root.len = 2;
            let new_root_id = self.inners.alloc(new_root);
            self.set_child_parent(false, inner_id, new_root_id, 0);
            self.set_child_parent(false, right_id, new_root_id, 1);
            self.root = new_root_id;
            self.height = height + 1;
        } else {
            let p = self.inners.get_mut(parent);
            p.counts[pslot] = left_sum;
            p.unsupported[pslot] = left_unsup;
            self.insert_child_into_inner(parent, pslot + 1, right_id, right_sum, right_unsup);
        }
    }

    /// Insert `key` at logical position `idx`. Returns the leaf id assigned to `key`,
    /// and appends any existing keys whose leaf changed due to a split to `renumbered`.
    fn insert_at(
        &mut self,
        idx: usize,
        key: NodeKey,
        unsup: bool,
        is_unsup: impl Fn(NodeKey) -> bool,
        renumbered: &mut Vec<(NodeKey, u32)>,
    ) -> u32 {
        let mut cur = self.root;
        let mut h = self.height;
        let mut rem = idx;
        while h > 0 {
            let inner = self.inners.get(cur);
            let len = inner.len as usize;
            let mut chosen = len - 1;
            for s in 0..len {
                let c = inner.counts[s] as usize;
                if rem <= c && (rem < c || s + 1 == len) {
                    chosen = s;
                    break;
                }
                rem -= c;
            }
            cur = inner.children[chosen];
            h -= 1;
        }
        let leaf_id = cur;
        let offset = rem;
        let leaf_len = self.leaves.get(leaf_id).len as usize;
        let unsup_u32 = u32::from(unsup);
        if leaf_len < LEAF_CAP {
            let (parent, pslot) = {
                let leaf = self.leaves.get_mut(leaf_id);
                leaf.items.copy_within(offset..leaf_len, offset + 1);
                leaf.items[offset] = key;
                leaf.len = (leaf_len + 1) as u8;
                leaf.unsupported += unsup_u32;
                (leaf.parent, leaf.parent_slot as usize)
            };
            self.adjust_ancestors(parent, pslot, 1, unsup_u32 as i32);
            return leaf_id;
        }
        // Split full leaf into left (LEAF_HALF) and right (LEAF_CAP - LEAF_HALF).
        let mut right = Leaf::empty();
        let right_old = LEAF_CAP - LEAF_HALF;
        let right_unsup_old = {
            let left = self.leaves.get_mut(leaf_id);
            right.items[..right_old].copy_from_slice(&left.items[LEAF_HALF..LEAF_CAP]);
            right.len = right_old as u8;
            left.len = LEAF_HALF as u8;
            if left.unsupported != 0 {
                let ru: u32 = right.items[..right_old]
                    .iter()
                    .map(|&k| u32::from(is_unsup(k)))
                    .sum();
                left.unsupported -= ru;
                right.unsupported = ru;
                ru
            } else {
                0
            }
        };
        let right_id = self.leaves.alloc(right);
        for i in 0..right_old {
            renumbered.push((self.leaves.get(right_id).items[i], right_id));
        }
        let target = if offset <= LEAF_HALF {
            let left = self.leaves.get_mut(leaf_id);
            let l = left.len as usize;
            left.items.copy_within(offset..l, offset + 1);
            left.items[offset] = key;
            left.len = (l + 1) as u8;
            left.unsupported += unsup_u32;
            leaf_id
        } else {
            let roff = offset - LEAF_HALF;
            let r = self.leaves.get_mut(right_id);
            let rl = r.len as usize;
            r.items.copy_within(roff..rl, roff + 1);
            r.items[roff] = key;
            r.len = (rl + 1) as u8;
            r.unsupported += unsup_u32;
            right_id
        };
        let (left_len, left_unsup, parent, pslot) = {
            let l = self.leaves.get(leaf_id);
            (
                l.len as u32,
                l.unsupported,
                l.parent,
                l.parent_slot as usize,
            )
        };
        let (right_len, right_unsup) = {
            let r = self.leaves.get(right_id);
            (r.len as u32, r.unsupported)
        };
        let _ = right_unsup_old;
        if parent == NONE {
            let mut new_root = Inner::empty(1);
            new_root.children[0] = leaf_id;
            new_root.counts[0] = left_len;
            new_root.unsupported[0] = left_unsup;
            new_root.children[1] = right_id;
            new_root.counts[1] = right_len;
            new_root.unsupported[1] = right_unsup;
            new_root.len = 2;
            let new_root_id = self.inners.alloc(new_root);
            self.set_child_parent(true, leaf_id, new_root_id, 0);
            self.set_child_parent(true, right_id, new_root_id, 1);
            self.root = new_root_id;
            self.height = 1;
        } else {
            // Update ancestor totals for the +1 inserted element BEFORE inserting the
            // split sibling (since total under `parent` grew by 1 and `unsup_u32`).
            let p = self.inners.get_mut(parent);
            p.counts[pslot] = left_len;
            p.unsupported[pslot] = left_unsup;
            let (gp, gslot) = (p.parent, p.parent_slot as usize);
            self.adjust_ancestors(gp, gslot, 1, unsup_u32 as i32);
            self.insert_child_into_inner(parent, pslot + 1, right_id, right_len, right_unsup);
        }
        target
    }

    fn remove_child_from_inner(&mut self, inner_id: u32, slot: usize) {
        let (height, len, parent, pslot) = {
            let inner = self.inners.get(inner_id);
            (
                inner.height,
                inner.len as usize,
                inner.parent,
                inner.parent_slot as usize,
            )
        };
        let child_is_leaf = height == 1;
        let new_len = len - 1;
        let shifted: Vec<(u32, u8)> = {
            let inner = self.inners.get_mut(inner_id);
            inner.children.copy_within(slot + 1..len, slot);
            inner.counts.copy_within(slot + 1..len, slot);
            inner.unsupported.copy_within(slot + 1..len, slot);
            inner.len = new_len as u8;
            (slot..new_len)
                .map(|s| (inner.children[s], s as u8))
                .collect()
        };
        for (cid, s) in shifted {
            self.set_child_parent(child_is_leaf, cid, inner_id, s);
        }
        if parent == NONE {
            if new_len == 1 {
                let only = self.inners.get(inner_id).children[0];
                self.set_child_parent(child_is_leaf, only, NONE, 0);
                self.inners.free(inner_id);
                self.root = only;
                self.height = height - 1;
            }
        } else if new_len == 0 {
            self.inners.free(inner_id);
            self.remove_child_from_inner(parent, pslot);
        }
    }

    fn remove(&mut self, leaf_id: u32, key: NodeKey, unsup: bool) -> usize {
        let index = self.index_of(leaf_id, key);
        let unsup_u32 = u32::from(unsup);
        let (new_len, parent, pslot) = {
            let leaf = self.leaves.get_mut(leaf_id);
            let len = leaf.len as usize;
            let pos = leaf.items[..len]
                .iter()
                .position(|&k| k == key)
                .expect("child present in its order leaf");
            leaf.items.copy_within(pos + 1..len, pos);
            leaf.len = (len - 1) as u8;
            leaf.unsupported -= unsup_u32;
            (leaf.len, leaf.parent, leaf.parent_slot as usize)
        };
        self.adjust_ancestors(parent, pslot, -1, -(unsup_u32 as i32));
        if new_len == 0 && parent != NONE {
            self.leaves.free(leaf_id);
            self.remove_child_from_inner(parent, pslot);
        }
        index
    }
}

impl SimpleTree {
    pub fn child_index(&self, child: NodeKey) -> Option<usize> {
        let row = self.node(child);
        let parent = row.parent?;
        match &self.node(parent).order {
            Some(order) => Some(order.index_of(row.ordinal, child)),
            None => Some(row.ordinal as usize),
        }
    }
    fn number_children(&mut self, parent: NodeKey, from: usize, end: usize) {
        for i in from..end {
            let child = self.children(parent)[i];
            self.node_mut(child).ordinal = i as u32;
        }
    }
    fn ensure_order(&mut self, parent: NodeKey) {
        if self.node(parent).order.is_some() || self.children(parent).len() <= ORDER_THRESHOLD {
            return;
        }
        let (order, updates) = {
            let children = self.children(parent);
            ChildOrder::from_slice(children, |k| self.unsupported_boxes(k) != 0)
        };
        for (key, leaf_id) in updates {
            self.node_mut(key).ordinal = leaf_id;
        }
        self.node_mut(parent).order = Some(Box::new(order));
    }
    pub(super) fn push_child(&mut self, parent: NodeKey, child: NodeKey) {
        let idx = self.children(parent).len();
        self.node_mut(parent).children.push(child);
        if self.node(parent).order.is_some() {
            let unsup = self.unsupported_boxes(child) != 0;
            let mut order = self.node_mut(parent).order.take().unwrap();
            let mut renumbered = Vec::new();
            let leaf_id = order.insert_at(
                idx,
                child,
                unsup,
                |k| self.unsupported_boxes(k) != 0,
                &mut renumbered,
            );
            self.node_mut(parent).order = Some(order);
            self.node_mut(child).ordinal = leaf_id;
            for (moved, new_leaf) in renumbered {
                self.node_mut(moved).ordinal = new_leaf;
            }
        } else {
            self.node_mut(child).ordinal = idx as u32;
            self.ensure_order(parent);
        }
    }
    pub(super) fn first_unsupported_child(&self, parent: NodeKey) -> NodeKey {
        let slice = match &self.node(parent).order {
            Some(order) => order
                .first_unsupported_leaf()
                .expect("a counted refusal belongs to a participating box"),
            None => self.children(parent),
        };
        *slice
            .iter()
            .find(|&&child| self.unsupported_boxes(child) != 0)
            .expect("a counted refusal belongs to a participating box")
    }
    pub(super) fn detach_at(&mut self, parent: NodeKey, child: NodeKey) {
        if self.node(parent).order.is_some() {
            let leaf_id = self.node(child).ordinal;
            let unsup = self.unsupported_boxes(child) != 0;
            let i = self
                .node_mut(parent)
                .order
                .as_mut()
                .unwrap()
                .remove(leaf_id, child, unsup);
            let removed = self.node_mut(parent).children.remove(i);
            debug_assert_eq!(removed, child);
            return;
        }
        let i = self.node(child).ordinal as usize;
        let removed = self.node_mut(parent).children.remove(i);
        debug_assert_eq!(removed, child);
        self.number_children(parent, i, self.children(parent).len());
    }
    pub(super) fn insert_at(&mut self, parent: NodeKey, i: usize, child: NodeKey) {
        self.node_mut(parent).children.insert(i, child);
        if self.node(parent).order.is_some() {
            let unsup = self.unsupported_boxes(child) != 0;
            let mut order = self.node_mut(parent).order.take().unwrap();
            let mut renumbered = Vec::new();
            let leaf_id = order.insert_at(
                i,
                child,
                unsup,
                |k| self.unsupported_boxes(k) != 0,
                &mut renumbered,
            );
            self.node_mut(parent).order = Some(order);
            self.node_mut(child).ordinal = leaf_id;
            for (moved, new_leaf) in renumbered {
                self.node_mut(moved).ordinal = new_leaf;
            }
            return;
        }
        self.number_children(parent, i, self.children(parent).len());
        self.ensure_order(parent);
    }
    pub(super) fn move_at(&mut self, parent: NodeKey, child: NodeKey, to: usize) {
        if self.node(parent).order.is_some() {
            let leaf_id = self.node(child).ordinal;
            let from = self
                .node(parent)
                .order
                .as_ref()
                .unwrap()
                .index_of(leaf_id, child);
            if from == to {
                return;
            }
            let (start, end) = (from.min(to), from.max(to) + 1);
            let items = &mut self.node_mut(parent).children[start..end];
            if from < to {
                items.rotate_left(1);
            } else {
                items.rotate_right(1);
            }
            let unsup = self.unsupported_boxes(child) != 0;
            let mut order = self.node_mut(parent).order.take().unwrap();
            let removed_at = order.remove(leaf_id, child, unsup);
            debug_assert_eq!(removed_at, from);
            let mut renumbered = Vec::new();
            let new_leaf = order.insert_at(
                to,
                child,
                unsup,
                |k| self.unsupported_boxes(k) != 0,
                &mut renumbered,
            );
            self.node_mut(parent).order = Some(order);
            self.node_mut(child).ordinal = new_leaf;
            for (moved, moved_leaf) in renumbered {
                self.node_mut(moved).ordinal = moved_leaf;
            }
            return;
        }
        let from = self.node(child).ordinal as usize;
        if from == to {
            return;
        }
        let (start, end) = (from.min(to), from.max(to) + 1);
        let items = &mut self.node_mut(parent).children[start..end];
        if from < to {
            items.rotate_left(1);
        } else {
            items.rotate_right(1);
        }
        self.number_children(parent, start, end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_order_matches_linear_model_under_mixed_edits_and_refusals() {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, BoxStyle::default());
        let mut model = Vec::<NodeKey>::new();
        let mut refused = std::collections::HashSet::<NodeKey>::new();
        let mut unsup_style = BoxStyle::default();
        unsup_style.size[0] = LengthValue::Keyword(SizeKeyword::MinContent);

        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize
        };

        for step in 0..450 {
            let op = if model.len() < 120 { 0 } else { next() % 5 };
            match op {
                0 | 1 => {
                    let at = next() % (model.len() + 1);
                    let child = tree.insert(Some(root), BoxStyle::default());
                    tree.reparent(child, root, at);
                    model.insert(at, child);
                }
                2 if !model.is_empty() => {
                    let at = next() % model.len();
                    let child = model.remove(at);
                    refused.remove(&child);
                    tree.remove(child);
                }
                3 if model.len() > 1 => {
                    let from = next() % model.len();
                    let to = next() % model.len();
                    let child = model.remove(from);
                    model.insert(to, child);
                    tree.reparent(child, root, to);
                }
                4 if !model.is_empty() => {
                    let at = next() % model.len();
                    let child = model[at];
                    if refused.remove(&child) {
                        tree.set_style(child, BoxStyle::default());
                    } else {
                        refused.insert(child);
                        tree.set_style(child, unsup_style.clone());
                    }
                }
                _ => {}
            }
            if step % 25 == 0 {
                assert_eq!(tree.children(root), model.as_slice());
                for (i, &k) in model.iter().enumerate() {
                    assert_eq!(tree.child_index(k), Some(i));
                }
                let expected = model.iter().find(|k| refused.contains(k)).copied();
                assert_eq!(tree.subtree_refusal(root).is_some(), expected.is_some());
                if let Some(first) = expected {
                    assert_eq!(tree.first_unsupported_child(root), first);
                }
            }
        }
    }
}

//! A node's fields and a removed node, captured for a turn's undo records.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

impl SimpleTree {
    /// O(1) snapshot of one node's own mutable fields for transactional rollback.
    pub(crate) fn snapshot_fields(&mut self, k: NodeKey) -> NodeFieldsSnapshot {
        let has_leaf = self.leaves.as_mut().is_some_and(|table| table.save(k));
        let n = self.node(k);
        NodeFieldsSnapshot {
            style: n.style.clone(),
            text_style: n.text_style.clone(),
            text: n.text.clone(),
            paragraph_limit: n.paragraph_limit,
            epoch: n.epoch,
            has_leaf,
        }
    }
    /// Restore a node's own fields captured by `snapshot_fields`, repairing ancestor
    /// `SubtreeDeps` and `unsupported_boxes` in O(depth).
    pub(crate) fn restore_fields(&mut self, k: NodeKey, snap: NodeFieldsSnapshot) {
        let old_vert = self.unsupported_boxes(k);
        let parent = self.parent(k);
        // What the node counts for now, read before its leaf is put back: a removed
        // leaf no longer counts, and the restored one must be counted again.
        let cur_own_deps = self.own_deps(k);
        let keywords = self.node(k).keyword_uses();
        if let Some(table) = &mut self.leaves {
            table.restore(k, snap.has_leaf);
        }
        let node = self.node_mut(k);
        let child_vert =
            node.unsupported_boxes - unsupported_box(&node.style, &node.text, &node.text_style);
        node.style = snap.style;
        node.anonymous = core::cell::OnceCell::new();
        node.text_style = snap.text_style;
        node.text = snap.text;
        node.paragraph_limit = snap.paragraph_limit;
        node.epoch = snap.epoch;
        node.unsupported_boxes =
            child_vert + unsupported_box(&node.style, &node.text, &node.text_style);
        self.adjust_keywords(parent, keywords, self.node(k).keyword_uses());
        let new_own_deps = self.own_deps(k);
        self.adjust(Some(k), cur_own_deps, new_own_deps);
        let new_vert = self.unsupported_boxes(k);
        self.note_child_unsupported(k, old_vert, new_vert);
        self.adjust_unsupported(parent, old_vert, new_vert);
    }
    /// Undo a reparent of a box that had no parent: take it out of the parent the
    /// turn gave it, with what it counted there, and leave it a root again.
    pub(crate) fn undo_adoption(&mut self, k: NodeKey) {
        let Some(p) = self.parent(k) else { return };
        self.detach_at(p, k);
        self.adjust_unsupported(Some(p), self.unsupported_boxes(k), 0);
        self.adjust_keywords(Some(p), self.node(k).keyword_uses(), KeywordUses::default());
        self.adjust(Some(p), *self.deps(k), SubtreeDeps::default());
        self.node_mut(k).parent = None;
    }
    fn own_deps(&self, k: NodeKey) -> SubtreeDeps {
        let n = self.node(k);
        let mut d = n.style.dependencies(&self.calc);
        d.replace(
            SubtreeDeps::default(),
            n.text_style.dependencies(&self.calc),
        );
        if self.has_measured_leaf(k) {
            d.available_block += 1;
        }
        d
    }
    /// Undo `insert_local` in O(depth + siblings), restoring exact slot/free-list state
    /// without advancing generation.
    pub(crate) fn undo_insert(&mut self, k: NodeKey, grew_slots: bool) {
        if let Some(p) = self.parent(k) {
            self.detach_at(p, k);
            self.adjust_unsupported(Some(p), self.unsupported_boxes(k), 0);
            self.adjust_keywords(Some(p), self.node(k).keyword_uses(), KeywordUses::default());
            self.adjust(Some(p), *self.deps(k), SubtreeDeps::default());
        }
        if let Some(table) = &mut self.leaves {
            table.set(k, None);
        }
        self.slots[k.index as usize].1 = None;
        if grew_slots {
            debug_assert_eq!(k.index as usize + 1, self.slots.len());
            self.slots.pop();
        } else {
            self.free.push(k.index);
        }
    }
    pub(crate) fn slot_count(&self) -> usize {
        self.slots.len()
    }
    pub(crate) fn will_grow_slots(&self) -> bool {
        self.free.is_empty()
    }
    /// Remove a single node while capturing everything needed for exact O(1) rollback.
    /// Its children are orphaned after, by `orphan_children`.
    pub(crate) fn remove_one_capturing(
        &mut self,
        k: NodeKey,
        crossed: &mut Vec<NodeKey>,
        save_leaf: bool,
    ) -> RemovedNode {
        let parent = self.parent(k);
        let index = self.child_index(k);
        let parent_epoch = parent.map(|p| self.epoch(p));
        if let Some(p) = parent {
            self.detach_at(p, k);
            self.adjust_unsupported(Some(p), self.unsupported_boxes(k), 0);
            self.adjust_keywords(Some(p), self.node(k).keyword_uses(), KeywordUses::default());
            self.adjust_crossed(Some(p), *self.deps(k), SubtreeDeps::default(), crossed);
            self.touch_local(p);
            self.node_mut(k).parent = None;
        }
        let has_leaf = save_leaf && self.leaves.as_mut().is_some_and(|table| table.save(k));
        if let Some(table) = &mut self.leaves {
            table.set(k, None);
        }
        let slot = &mut self.slots[k.index as usize];
        let mut node = slot.1.take().unwrap();
        slot.0 += 1;
        assert!(
            slot.0 < NodeKey::ANONYMOUS_TEXT,
            "node generation exhausted"
        );
        // Its children keep it for a parent until `orphan_children` has taken each.
        let child_epochs = Vec::with_capacity(node.children.len());
        node.parent = parent;
        self.free.push(k.index);
        if let Some(removed) = &mut self.removed {
            removed.push(k);
        }
        RemovedNode {
            key: k,
            parent,
            parent_epoch,
            index,
            node,
            child_epochs,
            has_leaf,
        }
    }
    /// Leaves up to 64 more children of a removed box without a parent, each at the
    /// turn's epoch, and returns them.
    pub(crate) fn orphan_children<'a>(&mut self, removed: &'a mut RemovedNode) -> &'a [NodeKey] {
        let from = removed.child_epochs.len();
        let children = &removed.node.children[from..];
        let children = &children[..children.len().min(64)];
        for &c in children {
            let ordinal = self.node(c).ordinal;
            removed.child_epochs.push((c, self.epoch(c), ordinal));
            self.node_mut(c).parent = None;
            self.touch_local(c);
        }
        children
    }
    /// Gives up to 64 children of a removed box their parent, place and epoch back,
    /// before the box itself is restored; whether more remain.
    pub(crate) fn restore_children(&mut self, removed: &mut RemovedNode) -> bool {
        for _ in 0..64 {
            let Some((c, epoch, ordinal)) = removed.child_epochs.pop() else {
                return false;
            };
            let child = self.node_mut(c);
            child.ordinal = ordinal;
            child.parent = Some(removed.key);
            child.epoch = epoch;
        }
        !removed.child_epochs.is_empty()
    }
    /// Exact inverse of `remove_one_capturing`, once `restore_children` has restored
    /// every child.
    pub(crate) fn restore_removed(&mut self, mut removed: RemovedNode) {
        while self.restore_children(&mut removed) {}
        let popped = self.free.pop();
        debug_assert_eq!(popped, Some(removed.key.index));
        let slot = &mut self.slots[removed.key.index as usize];
        slot.0 -= 1;
        debug_assert_eq!(slot.0, removed.key.generation);
        let deps = removed.node.deps;
        let keywords = removed.node.keyword_uses();
        let vert = if removed.node.style.display == Display::None {
            0
        } else {
            removed.node.unsupported_boxes
        };
        slot.1 = Some(removed.node);
        if let Some(table) = &mut self.leaves {
            table.restore(removed.key, removed.has_leaf);
        }
        if let (Some(p), Some(idx)) = (removed.parent, removed.index) {
            self.insert_at(p, idx, removed.key);
            self.adjust_unsupported(Some(p), 0, vert);
            self.adjust_keywords(Some(p), KeywordUses::default(), keywords);
            self.adjust(Some(p), SubtreeDeps::default(), deps);
            if let Some(ep) = removed.parent_epoch {
                self.node_mut(p).epoch = ep;
            }
        }
    }
}

pub(crate) struct NodeFieldsSnapshot {
    style: alloc::rc::Rc<BoxStyle>,
    text_style: alloc::rc::Rc<TextStyle>,
    text: String,
    paragraph_limit: Option<core::num::NonZeroU32>,
    epoch: Epoch,
    has_leaf: bool,
}

impl RemovedNode {
    /// Whether `orphan_children` has taken every child.
    pub(crate) fn orphaned(&self) -> bool {
        self.child_epochs.len() == self.node.children.len()
    }
}

pub(crate) struct RemovedNode {
    pub(crate) key: NodeKey,
    parent: Option<NodeKey>,
    parent_epoch: Option<Epoch>,
    pub(crate) index: Option<usize>,
    node: Box<TreeNode>,
    pub(crate) child_epochs: Vec<(NodeKey, Epoch, u32)>,
    has_leaf: bool,
}

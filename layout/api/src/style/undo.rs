//! A node's fields and a removed node, captured for a turn's undo records.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use admission::BitmapEdit;

#[derive(Default)]
pub(crate) struct AncestorUndo {
    pub(super) bitmap: Option<(NodeKey, BitmapEdit)>,
    refusal: RefusalWalk,
    deps: DependencyWalk,
    keywords: KeywordWalk,
}

impl AncestorUndo {
    #[inline(never)]
    pub(crate) fn advance(&mut self, tree: &mut SimpleTree, left: &mut usize) -> bool {
        if let Some((parent, edit)) = &mut self.bitmap {
            if !tree.advance_bitmap(*parent, edit, left) {
                return false;
            }
            self.bitmap = None;
        }
        tree.advance_refusal(&mut self.refusal, left)
            && tree.advance_deps(&mut self.deps, left)
            && tree.advance_keywords(&mut self.keywords, left)
    }

    pub(crate) fn pending(&self) -> bool {
        self.bitmap.is_some()
            || self.refusal.next.is_some()
            || self.deps.next.is_some()
            || self.keywords.next.is_some()
    }

    #[inline(never)]
    fn record_child(&mut self, node: &TreeNode, parent: NodeKey, attaching: bool) {
        let refusal = if node.style.display == Display::None {
            0
        } else {
            node.unsupported_boxes
        };
        let keywords = node.keyword_uses();
        let next = Some(parent);
        self.deps.next = next.filter(|_| node.deps != SubtreeDeps::default());
        let (empty, counted) = if attaching {
            (&mut self.deps.old, &mut self.deps.new)
        } else {
            (&mut self.deps.new, &mut self.deps.old)
        };
        *empty = SubtreeDeps::default();
        *counted = node.deps;
        if attaching {
            self.refusal = RefusalWalk::new(next, 0, refusal);
            self.keywords = KeywordWalk::new(next, KeywordUses::default(), keywords);
        } else {
            self.refusal = RefusalWalk::new(next, refusal, 0);
            self.keywords = KeywordWalk::new(next, keywords, KeywordUses::default());
        }
    }
}

impl SimpleTree {
    /// O(1) snapshot of one node's own mutable fields for transactional rollback.
    pub(crate) fn snapshot_fields(&mut self, k: NodeKey) -> NodeFieldsSnapshot {
        let has_leaf = self.leaves.as_mut().is_some_and(|table| table.save(k));
        let n = self.node(k);
        NodeFieldsSnapshot {
            style: n.style.clone(),
            text_style: n.text_style.clone(),
            text: n.text.clone(),
            refusal: n.refusal.as_deref().copied(),
            paragraph_limit: n.paragraph_limit,
            epoch: n.epoch,
            has_leaf,
        }
    }
    /// Restore a node's fields and prepare the repair of its ancestor summaries.
    pub(crate) fn restore_fields(
        &mut self,
        k: NodeKey,
        snap: NodeFieldsSnapshot,
        walk: &mut AncestorUndo,
    ) {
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
        let (before, after) = node.replace_refusal(snap.refusal);
        node.unsupported_boxes = node.unsupported_boxes - before + after;
        node.style = snap.style;
        node.anonymous = core::cell::OnceCell::new();
        node.text_style = snap.text_style;
        node.text = snap.text;
        node.paragraph_limit = snap.paragraph_limit;
        node.epoch = snap.epoch;
        node.has_leaf = snap.has_leaf;
        let new_own_deps = self.own_deps(k);
        let new_vert = self.unsupported_boxes(k);
        walk.refusal = RefusalWalk::new(parent, old_vert, new_vert).with_child(k);
        walk.deps = DependencyWalk::new(Some(k), cur_own_deps, new_own_deps);
        walk.keywords = KeywordWalk::new(parent, keywords, self.node(k).keyword_uses());
        self.bump_natural_gen();
    }
    fn undo_detach(&mut self, k: NodeKey, walk: &mut AncestorUndo) {
        if let Some(p) = self.parent(k) {
            self.detach_at(p, k, Some(walk));
            self.node_mut(k).parent = None;
            walk.record_child(self.node(k), p, false);
        }
    }

    /// One step of putting a reparented node back; whether it is back. A node given
    /// another parent is detached by one step and attached to its former parent by
    /// the next: the detach's ancestor repairs read child indices in the former
    /// parent, so its children move only once those repairs have finished.
    pub(crate) fn undo_reparent(
        &mut self,
        key: NodeKey,
        former: Option<(NodeKey, usize)>,
        walk: &mut AncestorUndo,
    ) -> bool {
        let parent = self.parent(key);
        match former {
            Some((old, index)) if parent == Some(old) => self.move_at(old, key, index, Some(walk)),
            Some(place) if parent.is_none() => {
                self.node_mut(key).parent = Some(place.0);
                self.undo_attach(key, place, walk);
            }
            _ => {
                self.undo_detach(key, walk);
                self.bump_natural_gen();
                return former.is_none();
            }
        }
        self.bump_natural_gen();
        true
    }

    fn undo_attach(&mut self, key: NodeKey, place: (NodeKey, usize), walk: &mut AncestorUndo) {
        let (parent, index) = place;
        self.insert_at(parent, index, key, Some(walk));
        walk.record_child(self.node(key), parent, true);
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
    pub(crate) fn undo_insert(&mut self, k: NodeKey, grew_slots: bool, walk: &mut AncestorUndo) {
        self.undo_detach(k, walk);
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
        self.bump_natural_gen();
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
            self.detach_at(p, k, None);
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
        self.bump_natural_gen();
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
            let child = self.node(c);
            removed.child_epochs.push((c, child.epoch, child.ordinal));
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
    pub(crate) fn restore_removed(&mut self, removed: RemovedNode, walk: &mut AncestorUndo) {
        debug_assert!(removed.child_epochs.is_empty());
        let popped = self.free.pop();
        debug_assert_eq!(popped, Some(removed.key.index));
        let slot = &mut self.slots[removed.key.index as usize];
        slot.0 -= 1;
        debug_assert_eq!(slot.0, removed.key.generation);
        slot.1 = Some(removed.node);
        if let Some(table) = &mut self.leaves {
            table.restore(removed.key, removed.has_leaf);
        }
        slot.1.as_mut().unwrap().has_leaf = removed.has_leaf;
        if let (Some(p), Some(idx)) = (removed.parent, removed.index) {
            self.undo_attach(removed.key, (p, idx), walk);
            if let Some(ep) = removed.parent_epoch {
                self.node_mut(p).epoch = ep;
            }
        }
        self.bump_natural_gen();
    }
}

pub(crate) struct NodeFieldsSnapshot {
    style: alloc::rc::Rc<BoxStyle>,
    text_style: alloc::rc::Rc<TextStyle>,
    text: Option<alloc::rc::Rc<StoredText>>,
    refusal: Option<LayoutRefusal>,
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
    pub(crate) parent: Option<NodeKey>,
    parent_epoch: Option<Epoch>,
    pub(crate) index: Option<usize>,
    node: Box<TreeNode>,
    child_epochs: Vec<(NodeKey, Epoch, order::Ordinal)>,
    has_leaf: bool,
}

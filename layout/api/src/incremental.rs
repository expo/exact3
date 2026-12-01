//! Incremental subtree boundary revalidation and O(touched) transactional rollback
//! over `LayoutJob` (LLP 1190 / LLP 1186).
use crate::*;
use std::collections::{BinaryHeap, HashSet};

mod children;
pub(crate) use children::Bookmarks;
pub use children::{ChildAnswers, ChildResume, CompletedChildren, SavedChildren};
mod rollback;
mod state;

/// One question a parent solver asked a child during the parent's most recent run,
/// together with the answer the parent observed. An intrinsic question is held apart:
/// most boxes are asked none, and in place it would make every entry 64 bytes, not 24.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ObservedAnswer {
    Layout {
        space: SpaceId,
        fragment: FragmentId,
    },
    Measure {
        space: SpaceId,
        fragment: FragmentId,
    },
    Intrinsic(Box<IntrinsicAnswer>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IntrinsicAnswer {
    input: IntrinsicInput,
    sizes: MinMaxSizes,
}

// A ceiling, read on a 64-bit target: a 32-bit one holds the pair in 16 bytes.
const _: () = assert!(std::mem::size_of::<(Solver, ObservedAnswer)>() <= 24);

impl ObservedAnswer {
    fn retain(&self, arena: &FragmentArena) {
        match *self {
            Self::Layout { space, fragment } | Self::Measure { space, fragment } => {
                arena.retain_space(space);
                arena.retain(fragment);
            }
            Self::Intrinsic(_) => {}
        }
    }
    fn release(&self, arena: &FragmentArena) {
        match *self {
            Self::Layout { space, fragment } | Self::Measure { space, fragment } => {
                arena.release_space(space);
                arena.release(fragment);
            }
            Self::Intrinsic(_) => {}
        }
    }
}

#[derive(Default)]
pub(crate) struct ObservedNode {
    pub(crate) parent: Option<NodeKey>,
    pub(crate) parent_epoch: Epoch,
    pub(crate) parent_run: u64,
    pub(crate) run_serial: u64,
    pub(crate) ineligible: bool,
    pub(crate) has_patched_descendant: bool,
    /// What the parent asked at its epoch: first the `standing` questions of its
    /// measuring frames, whose answers it holds across layout runs, then those of
    /// its last layout run.
    pub(crate) questions: Vec<(Solver, ObservedAnswer)>,
    pub(crate) standing: usize,
    /// A standing question went unrecorded, so the list never becomes complete.
    pub(crate) lost: bool,
    pub(crate) accepted: Option<FragmentId>,
}

impl ObservedNode {
    fn clone_retaining(&self, arena: &FragmentArena) -> Self {
        for (_, ans) in &self.questions {
            ans.retain(arena);
        }
        if let Some(id) = self.accepted {
            arena.retain(id);
        }
        Self {
            parent: self.parent,
            parent_epoch: self.parent_epoch,
            parent_run: self.parent_run,
            run_serial: self.run_serial,
            ineligible: self.ineligible,
            has_patched_descendant: self.has_patched_descendant,
            questions: self.questions.clone(),
            standing: self.standing,
            lost: self.lost,
            accepted: self.accepted,
        }
    }
    pub(crate) fn clear_questions(&mut self, arena: &FragmentArena) {
        self.end_run(arena);
        for (_, ans) in self.questions.drain(..) {
            ans.release(arena);
        }
        self.standing = 0;
    }
    /// Drop the questions of the parent's last layout run and keep the standing ones.
    fn end_run(&mut self, arena: &FragmentArena) {
        for (_, ans) in self.questions.drain(self.standing..) {
            ans.release(arena);
        }
    }
    pub(crate) fn release_all(&mut self, arena: &FragmentArena) {
        self.clear_questions(arena);
        if let Some(id) = self.accepted.take() {
            arena.release(id);
        }
    }
}

/// Every fragment field a parent solver can observe from a child's layout or measure answer.
pub(crate) fn parent_summary_eq(style: &BoxStyle, a: &Fragment, b: &Fragment) -> bool {
    a.index == b.index
        && a.size == b.size
        && a.overflow_for_parent(style) == b.overflow_for_parent(style)
        && a.baselines == b.baselines
        && a.padding == b.padding
        && a.border == b.border
        && a.bfc_block_offset == b.bfc_block_offset
        && a.self_collapsing == b.self_collapsing
        && a.end_margin_strut == b.end_margin_strut
        && a.exclusions_out == b.exclusions_out
        && a.break_token == b.break_token
        && a.out_of_flow == b.out_of_flow
        && a.proof == b.proof
        && a.provisional == b.provisional
}

/// Summary of one incremental revalidation pass.
#[derive(Debug, Default)]
pub struct RevalidationResult {
    /// Diff receipts for every re-laid-out root or short-circuited subtree.
    /// Each `(root, is_layout_root, receipt)` names the root node of that diff;
    /// when `is_layout_root` is `false`, `root`'s own placement in its parent did not change.
    pub receipts: Vec<(NodeKey, bool, LayoutReceipt)>,
    /// The boxes of a layout whose root the turn removed or gave a parent. No
    /// receipt names them: a scene retires each before it applies the receipts.
    pub retired: Vec<SceneKey>,
    pub full_roots: u32,
    pub short_circuits: u32,
    pub nodes_revalidated: u32,
    pub spent: u32,
    pub child_questions: u32,
    #[cfg(debug_assertions)]
    pub measured_leaf_questions: u32,
}

pub(crate) enum TxnUndo {
    Insert {
        key: NodeKey,
        grew_slots: bool,
        parent_epoch: Option<(NodeKey, Epoch)>,
    },
    Fields {
        key: NodeKey,
        snapshot: Box<crate::style::NodeFieldsSnapshot>,
        parent_epoch: Option<(NodeKey, Epoch)>,
    },
    Epoch {
        key: NodeKey,
        old_epoch: Epoch,
    },
    Reparent {
        key: NodeKey,
        old_parent: Option<NodeKey>,
        old_index: Option<usize>,
        old_parent_epoch: Option<Epoch>,
        new_parent: NodeKey,
        new_parent_epoch: Epoch,
    },
    Remove {
        removed: Box<crate::style::RemovedNode>,
        observed: Option<Box<ObservedNode>>,
        accepted_root: Option<(SpaceId, Solver, FragmentId)>,
    },
    Observed {
        key: NodeKey,
        old: Option<Box<ObservedNode>>,
    },
    AcceptedRoot {
        key: NodeKey,
        old: Option<(SpaceId, Solver, FragmentId)>,
    },
    PatchedLive {
        key: NodeKey,
        old: Option<(FragmentId, Vec<NodeKey>)>,
    },
    AcceptedLegacy(Option<FragmentId>),
}

#[derive(Default)]
pub(crate) struct TxnState {
    pub(crate) active: bool,
    pub(crate) turn_begun: bool,
    pub(crate) flushed_since_turn: bool,
    pub(crate) dirty: Vec<NodeKey>,
    pub(crate) dirty_set: HashSet<NodeKey>,
    pub(crate) undo: Vec<TxnUndo>,
    pub(crate) observed_saved: HashSet<NodeKey>,
    pub(crate) roots_saved: HashSet<NodeKey>,
    pub(crate) patched_saved: HashSet<NodeKey>,
    pub(crate) legacy_saved: bool,
    pub(crate) removed_on_commit: Vec<NodeKey>,
    /// The calculation table's length when the turn began: what a rollback cuts it to.
    pub(crate) calculations: usize,
    /// An insertion undoes all observations and leaf fields of a newly appended slot.
    initial_slots: usize,
    /// Boxes of layouts that lost their root, until a revalidation reports them.
    pub(crate) retired: Vec<SceneKey>,
    /// A boundary's newly solved layout that changed its parent summary. The
    /// parent can take it from cache in this flush with the very same child observations.
    pub(crate) isolated: std::collections::HashMap<NodeKey, (FragmentId, u64)>,
    scratch_heap: BinaryHeap<(usize, NodeKey)>,
    scratch_queued: HashSet<NodeKey>,
    scratch_solved: HashSet<NodeKey>,
}

impl TxnState {
    fn mark_dirty(&mut self, node: NodeKey) {
        if self.dirty_set.insert(node) {
            self.dirty.push(node);
        }
    }
    pub(crate) fn clear(&mut self, arena: &FragmentArena) {
        for item in self.undo.drain(..) {
            match item {
                TxnUndo::Observed {
                    old: Some(mut obs), ..
                } => obs.release_all(arena),
                TxnUndo::Remove {
                    observed,
                    accepted_root,
                    ..
                } => {
                    if let Some(mut obs) = observed {
                        obs.release_all(arena);
                    }
                    if let Some((s, _, f)) = accepted_root {
                        arena.release_space(s);
                        arena.release(f);
                    }
                }
                TxnUndo::AcceptedRoot {
                    old: Some((s, _, f)),
                    ..
                } => {
                    arena.release_space(s);
                    arena.release(f);
                }
                TxnUndo::PatchedLive {
                    old: Some((f, _)), ..
                } => arena.release(f),
                TxnUndo::AcceptedLegacy(Some(f)) => arena.release(f),
                _ => {}
            }
        }
        // A bulk turn's lists give back what it grew them to; a small turn's are kept.
        const KEPT: usize = 64;
        if self.undo.capacity() > KEPT {
            self.undo = Vec::new();
        }
        if self.dirty.capacity() > KEPT {
            self.dirty = Vec::new();
        }
        if self.removed_on_commit.capacity() > KEPT {
            self.removed_on_commit = Vec::new();
        }
        let sets = [
            &mut self.dirty_set,
            &mut self.observed_saved,
            &mut self.roots_saved,
            &mut self.patched_saved,
            &mut self.scratch_queued,
            &mut self.scratch_solved,
        ];
        for set in sets {
            if set.capacity() > KEPT {
                *set = HashSet::new();
            }
        }
        if self.scratch_heap.capacity() > KEPT {
            self.scratch_heap = BinaryHeap::new();
        }
        self.dirty.clear();
        self.dirty_set.clear();
        self.observed_saved.clear();
        self.roots_saved.clear();
        self.patched_saved.clear();
        self.legacy_saved = false;
        self.removed_on_commit.clear();
        self.active = false;
        self.turn_begun = false;
        if self.isolated.capacity() > KEPT {
            self.isolated = Default::default();
        }
        self.isolated.clear();
        self.flushed_since_turn = false;
    }
}

impl LayoutJob {
    fn clear_txn(&mut self) {
        self.state.txn.clear(&self.state.arena);
        if let Some(table) = &mut self.tree.leaves {
            table.clear_saved(64);
        }
    }
    pub fn intern_calc(&mut self, expr: CalcExpression) -> CalcId {
        for (i, existing) in self.tree.calc.expressions.iter().enumerate() {
            if existing.px.to_bits() == expr.px.to_bits()
                && existing.fraction.to_bits() == expr.fraction.to_bits()
                && existing.percent == expr.percent
            {
                return CalcId(i as u32);
            }
        }
        self.tree.calc.insert(expr)
    }
}

impl<T: LayoutTree> LayoutJob<T> {
    pub(crate) fn save_observed_for_txn(&mut self, key: NodeKey) {
        if !self.state.txn.active
            || key.index as usize >= self.state.txn.initial_slots
            || !self.state.txn.observed_saved.insert(key)
        {
            return;
        }
        let old = self
            .state
            .observed
            .get(&key)
            .map(|obs| Box::new(obs.clone_retaining(&self.state.arena)));
        self.state.txn.undo.push(TxnUndo::Observed { key, old });
    }
}

impl LayoutJob {
    fn save_accepted_root_for_txn(&mut self, key: NodeKey) {
        if !self.state.txn.active || !self.state.txn.roots_saved.insert(key) {
            return;
        }
        let old = self
            .state
            .accepted_roots
            .get(&key)
            .copied()
            .map(|(s, sol, f)| {
                self.state.arena.retain_space(s);
                self.state.arena.retain(f);
                (s, sol, f)
            });
        self.state.txn.undo.push(TxnUndo::AcceptedRoot { key, old });
    }

    fn save_patched_for_txn(&mut self, key: NodeKey) {
        if !self.state.txn.active || !self.state.txn.patched_saved.insert(key) {
            return;
        }
        let old = self.state.patched_live.get(&key).map(|(f, chain)| {
            self.state.arena.retain(*f);
            (*f, chain.clone())
        });
        self.state.txn.undo.push(TxnUndo::PatchedLive { key, old });
    }

    fn record_patched_live(
        &mut self,
        node: NodeKey,
        frag: FragmentId,
        mut parent: Option<NodeKey>,
    ) {
        self.save_patched_for_txn(node);
        self.state.arena.retain(frag);
        if let Some((old_f, _)) = self.state.patched_live.get_mut(&node) {
            let prev = std::mem::replace(old_f, frag);
            self.state.arena.release(prev);
            return;
        }
        let mut chain = Vec::new();
        while let Some(p) = parent {
            chain.push(p);
            parent = self.state.observed.get(&p).and_then(|o| o.parent);
        }
        self.set_patched(node, Some((frag, chain)));
    }

    /// Set or clear a patched boundary, keeping the count of patched boundaries below
    /// each node above it, and release the fragment it held.
    fn set_patched(&mut self, key: NodeKey, entry: Option<(FragmentId, Vec<NodeKey>)>) {
        let old = match entry {
            Some(entry) => {
                for &above in &entry.1 {
                    *self.state.patched_above.entry(above).or_default() += 1;
                }
                self.state.patched_live.insert(key, entry)
            }
            None => self.state.patched_live.remove(&key),
        };
        let Some((fragment, chain)) = old else { return };
        for above in chain {
            if let Some(count) = self.state.patched_above.get_mut(&above) {
                *count -= 1;
                if *count == 0 {
                    self.state.patched_above.remove(&above);
                }
            }
        }
        self.state.arena.release(fragment);
    }

    fn consume_patched_live(&mut self, consumed: Vec<NodeKey>) {
        for key in consumed {
            if self.state.patched_live.contains_key(&key) {
                self.save_patched_for_txn(key);
                self.set_patched(key, None);
            }
        }
    }

    fn save_legacy_accepted_for_txn(&mut self) {
        if !self.state.txn.active || self.state.txn.legacy_saved {
            return;
        }
        self.state.txn.legacy_saved = true;
        if let Some(id) = self.state.accepted {
            self.state.arena.retain(id);
        }
        self.state
            .txn
            .undo
            .push(TxnUndo::AcceptedLegacy(self.state.accepted));
    }

    fn ensure_txn_turn(&mut self) {
        if !self.state.txn.turn_begun || self.state.txn.flushed_since_turn {
            self.tree.begin_turn();
            self.state.txn.turn_begun = true;
            self.state.txn.flushed_since_turn = false;
        }
    }

    /// Begin a transactional turn. All `txn_*` mutations and `txn_revalidate_roots`
    /// calls until `commit_txn` or `rollback_txn` can be undone in O(touched).
    pub fn begin_txn(&mut self) {
        debug_assert!(!self.state.txn.active, "nested layout transaction");
        self.cancel();
        self.state.txn.active = true;
        self.state.txn.turn_begun = false;
        self.state.txn.flushed_since_turn = false;
        self.state.txn.calculations = self.tree.calc.expressions.len();
        self.state.txn.initial_slots = self.tree.slot_count();
    }

    /// Commit the current transaction, discarding undo state and retiring removed caches.
    pub fn commit_txn(&mut self) {
        if !self.state.txn.active {
            return;
        }
        let removed = std::mem::take(&mut self.state.txn.removed_on_commit);
        for key in removed {
            self.state.caches.remove(&key);
            if let Some(mut obs) = self.state.observed.remove(&key) {
                obs.release_all(&self.state.arena);
            }
            if let Some((s, _, f)) = self.state.accepted_roots.remove(&key) {
                self.state.arena.release_space(s);
                self.state.arena.release(f);
            }
            self.set_patched(key, None);
        }
        if let Some(tree_removed) = &mut self.tree.removed {
            tree_removed.clear();
        }
        self.clear_txn();
        while self.drain_releases(RELEASE_PER_CHARGE) > 0 {}
    }

    /// Report every box of an accepted layout whose root is one no longer, reading
    /// each held boundary's live fragment. No root's receipt would name them.
    fn retire_layout(&mut self, root: FragmentId) {
        let mut pending = vec![root];
        while let Some(id) = pending.pop() {
            let fragment = self.state.arena.get(id);
            self.state.txn.retired.push((fragment.node, fragment.index));
            for child in fragment.children.iter() {
                let node = self.state.arena.get(child.fragment).node;
                let live = self.state.patched_live.get(&node).map(|&(live, _)| live);
                pending.push(live.unwrap_or(child.fragment));
            }
        }
    }

    pub fn txn_insert(&mut self, parent: Option<NodeKey>, style: BoxStyle) -> NodeKey {
        self.txn_insert_shared(parent, std::rc::Rc::new(style))
    }

    /// As [`Self::txn_insert`], the box sharing a style other boxes may hold: the rows
    /// of a list are handed one.
    pub fn txn_insert_shared(
        &mut self,
        parent: Option<NodeKey>,
        style: std::rc::Rc<BoxStyle>,
    ) -> NodeKey {
        self.ensure_txn_turn();
        let grew_slots = self.tree.will_grow_slots();
        let parent_epoch = parent.map(|p| (p, self.tree.epoch(p)));
        let mut crossed = Vec::new();
        if let Some((p, _)) = parent_epoch {
            if let Some(mark) = self.state.bookmarks.get_mut(&p) {
                mark.changed(self.tree.children(p).len(), usize::MAX);
            }
        }
        let key = self.tree.insert_shared(parent, style, &mut crossed);
        if self.state.txn.active {
            if !grew_slots && (key.index as usize) < self.state.txn.initial_slots {
                self.state.txn.observed_saved.insert(key);
            }
            self.state.txn.undo.push(TxnUndo::Insert {
                key,
                grew_slots,
                parent_epoch,
            });
        }
        self.state.txn.mark_dirty(key);
        if let Some(p) = parent {
            self.state.txn.mark_dirty(p);
        }
        for anc in crossed {
            self.state.txn.mark_dirty(anc);
        }
        key
    }

    pub fn txn_set_style(&mut self, key: NodeKey, style: BoxStyle) {
        self.txn_set_shared_style(key, std::rc::Rc::new(style));
    }

    /// As [`Self::txn_set_style`], the box sharing a style other boxes may hold.
    pub fn txn_set_shared_style(&mut self, key: NodeKey, style: std::rc::Rc<BoxStyle>) {
        if *self.tree.style(key) == *style {
            return;
        }
        self.state.bookmarks.remove(&key);
        self.child_changed(key);
        self.ensure_txn_turn();
        if self.state.txn.active {
            let snapshot = Box::new(self.tree.snapshot_fields(key));
            let parent_epoch = self.tree.parent(key).map(|p| (p, self.tree.epoch(p)));
            self.state.txn.undo.push(TxnUndo::Fields {
                key,
                snapshot,
                parent_epoch,
            });
        }
        let mut crossed = Vec::new();
        self.tree.set_shared_style(key, style, &mut crossed);
        self.state.txn.mark_dirty(key);
        if let Some(p) = self.tree.parent(key) {
            self.state.txn.mark_dirty(p);
        }
        for anc in crossed {
            self.state.txn.mark_dirty(anc);
        }
    }

    pub fn txn_set_leaf(&mut self, key: NodeKey, source: Option<std::rc::Rc<dyn MeasureLeaf>>) {
        self.state.bookmarks.remove(&key);
        self.ensure_txn_turn();
        if self.state.txn.active && (key.index as usize) < self.state.txn.initial_slots {
            let snapshot = Box::new(self.tree.snapshot_fields(key));
            let parent_epoch = self.tree.parent(key).map(|p| (p, self.tree.epoch(p)));
            self.state.txn.undo.push(TxnUndo::Fields {
                key,
                snapshot,
                parent_epoch,
            });
        }
        // Replacing a source can withdraw the guarantee under which flex reused
        // its natural answer as final. Its parent must establish a new contract.
        let contract_changed = self
            .tree
            .measured_leaf(key)
            .zip(source.as_ref())
            .is_some_and(|(a, b)| a.natural_block_is_final() != b.natural_block_is_final());
        let added = source.is_some();
        let local_only = self.tree.replace_measured_leaf_local(key, source);
        self.state.txn.mark_dirty(key);
        if !local_only {
            self.changed_leaf_membership(key, added);
        } else if contract_changed {
            if let Some(p) = self.tree.parent(key) {
                self.state.bookmarks.remove(&p);
                self.touch_local_with_undo(p);
                self.state.txn.mark_dirty(p);
            }
        }
    }

    pub fn txn_set_text(&mut self, key: NodeKey, text: String) {
        if self.tree.text(key) == text {
            return;
        }
        self.state.bookmarks.remove(&key);
        self.ensure_txn_turn();
        if self.state.txn.active {
            let snapshot = Box::new(self.tree.snapshot_fields(key));
            self.state.txn.undo.push(TxnUndo::Fields {
                key,
                snapshot,
                parent_epoch: None,
            });
        }
        let mut crossed = Vec::new();
        self.tree.set_text_local(key, text, &mut crossed);
        self.state.txn.mark_dirty(key);
        for anc in crossed {
            self.state.txn.mark_dirty(anc);
        }
    }

    pub fn txn_reparent(&mut self, key: NodeKey, parent: NodeKey, index: usize) {
        self.ensure_txn_turn();
        let old_parent = self.tree.parent(key);
        let old_index = self.tree.child_index(key);
        if let (Some(old), Some(i)) = (old_parent, old_index) {
            if let Some(mark) = self.state.bookmarks.get_mut(&old) {
                mark.changed(
                    i.min(if old == parent { index } else { i }),
                    if old == parent {
                        i.max(index) + 1
                    } else {
                        usize::MAX
                    },
                );
            }
        }
        if old_parent != Some(parent) {
            self.forget_parent_run(key);
            if let Some(mark) = self.state.bookmarks.get_mut(&parent) {
                mark.changed(index, usize::MAX);
            }
        }
        let old_parent_epoch = old_parent.map(|p| self.tree.epoch(p));
        let new_parent_epoch = self.tree.epoch(parent);
        if self.state.txn.active {
            self.state.txn.undo.push(TxnUndo::Reparent {
                key,
                old_parent,
                old_index,
                old_parent_epoch,
                new_parent: parent,
                new_parent_epoch,
            });
        }
        if old_parent.is_none() && self.state.accepted_roots.contains_key(&key) {
            // A root given a parent: its layout as a root is retired, so that being a
            // root again later is a first layout and not a change from this one.
            self.save_accepted_root_for_txn(key);
            if let Some((space, _, fragment)) = self.state.accepted_roots.remove(&key) {
                self.retire_layout(fragment);
                self.state.arena.release_space(space);
                self.state.arena.release(fragment);
            }
        }
        let mut crossed = Vec::new();
        self.tree.reparent_local(key, parent, index, &mut crossed);
        self.state.txn.mark_dirty(parent);
        if let Some(op) = old_parent {
            if op != parent {
                self.state.txn.mark_dirty(op);
            }
        }
        for anc in crossed {
            self.state.txn.mark_dirty(anc);
        }
    }

    pub fn txn_remove_one(&mut self, key: NodeKey) -> Vec<NodeKey> {
        self.ensure_txn_turn();
        let parent = self.tree.parent(key);
        let mut crossed = Vec::new();
        let removed = self
            .tree
            .remove_one_capturing(key, &mut crossed, self.state.txn.active);
        let children: Vec<NodeKey> = removed.child_epochs.iter().map(|&(c, _)| c).collect();
        self.state.bookmarks.remove(&key);
        if let (Some(p), Some(i)) = (parent, removed.index) {
            if let Some(mark) = self.state.bookmarks.get_mut(&p) {
                mark.changed(i, usize::MAX);
            }
        }
        let observed = self.state.observed.remove(&key);
        let accepted_root = self.state.accepted_roots.remove(&key);
        if let Some((_, _, fragment)) = accepted_root {
            self.retire_layout(fragment);
        }
        if self.state.txn.active {
            self.state.txn.undo.push(TxnUndo::Remove {
                removed: Box::new(removed),
                observed,
                accepted_root,
            });
            self.state.txn.removed_on_commit.push(key);
        } else {
            self.state.caches.remove(&key);
            if let Some(mut obs) = observed {
                obs.release_all(&self.state.arena);
            }
            if let Some((s, _, f)) = accepted_root {
                self.state.arena.release_space(s);
                self.state.arena.release(f);
            }
        }
        if let Some(p) = parent {
            self.state.txn.mark_dirty(p);
        }
        for &c in &children {
            self.state.txn.mark_dirty(c);
        }
        for anc in crossed {
            self.state.txn.mark_dirty(anc);
        }
        children
    }

    pub fn mark_dirty(&mut self, key: NodeKey) {
        self.state.bookmarks.remove(&key);
        self.child_changed(key);
        self.state.txn.mark_dirty(key);
    }

    fn touch_local_with_undo(&mut self, key: NodeKey) {
        let old_epoch = self.tree.epoch(key);
        let turn = self.tree.turn();
        if old_epoch != turn {
            if self.state.txn.active {
                self.state.txn.undo.push(TxnUndo::Epoch { key, old_epoch });
            }
            self.tree.touch_local(key);
        }
    }
}

impl<T: LayoutTree> LayoutJob<T> {
    /// Record an answer observed by `caller` (or layout root when `None`) for `node`.
    pub(crate) fn record_observation(
        &mut self,
        caller: Option<(NodeKey, Solver, Epoch, u64)>,
        node: NodeKey,
        solver: Solver,
        kind: CacheInput,
        answer: FrameAnswer,
        node_run: Option<u64>,
    ) {
        if node.is_anonymous_text() {
            return;
        }
        if let Some((parent, _, _, _)) = caller {
            if parent == node {
                return;
            }
        }
        self.save_observed_for_txn(node);
        let switched_serial = if node_run.is_none() {
            if let FrameAnswer::Layout(frag) = answer {
                let prev = self.state.observed.get(&node).and_then(|o| o.accepted);
                if let Some(mark) = self
                    .state
                    .bookmarks
                    .get(&node)
                    .filter(|m| m.fragment == frag)
                {
                    Some(mark.serial)
                } else if let Some(&(_, serial)) = self
                    .state
                    .txn
                    .isolated
                    .get(&node)
                    .filter(|(id, _)| *id == frag)
                {
                    Some(serial)
                } else if prev != Some(frag) {
                    self.state.pass_serial = self.state.pass_serial.wrapping_add(1).max(1);
                    Some(self.state.pass_serial)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            node_run
        };
        let arena = &self.state.arena;
        let tree = &self.tree;
        let obs = self.state.observed.entry(node).or_default();
        if let Some(serial) = switched_serial {
            if matches!(kind, CacheInput::Box(CacheKind::Layout, _, _)) {
                obs.run_serial = serial;
            }
        }
        match caller {
            None => {
                obs.parent = None;
                obs.parent_epoch = Epoch(0);
                obs.parent_run = 0;
                obs.clear_questions(arena);
                obs.ineligible = false;
                if let FrameAnswer::Layout(frag) = answer {
                    arena.retain(frag);
                    if let Some(old) = obs.accepted.replace(frag) {
                        arena.release(old);
                    }
                }
            }
            Some((parent, parent_solver, parent_epoch, parent_run)) => {
                if obs.parent != Some(parent) || obs.parent_epoch != parent_epoch {
                    obs.clear_questions(arena);
                    obs.parent = Some(parent);
                    obs.parent_epoch = parent_epoch;
                    obs.parent_run = parent_run;
                    obs.ineligible = false;
                    obs.lost = false;
                } else if parent_run != 0 && obs.parent_run != parent_run {
                    // Another layout run of the same parent at the same epoch. What its
                    // measuring frames asked still stands: the answers they gave the
                    // boxes above are held there, and a changed one moves them.
                    obs.end_run(arena);
                    obs.parent_run = parent_run;
                    obs.ineligible = obs.lost;
                }
                let style = tree.style(node);
                if parent_solver == Solver::Columns
                    || matches!(style.display, Display::Inline | Display::Contents)
                    || obs.questions.len() >= 6
                {
                    obs.ineligible = true;
                }
                let entry = match (kind, answer) {
                    (CacheInput::Box(CacheKind::Layout, space, _), FrameAnswer::Layout(frag)) => {
                        arena.retain(frag);
                        if let Some(old) = obs.accepted.replace(frag) {
                            arena.release(old);
                        }
                        ObservedAnswer::Layout {
                            space,
                            fragment: frag,
                        }
                    }
                    (CacheInput::Box(CacheKind::Measure, space, _), FrameAnswer::Layout(frag)) => {
                        ObservedAnswer::Measure {
                            space,
                            fragment: frag,
                        }
                    }
                    (CacheInput::Intrinsic(input), FrameAnswer::Intrinsic(sizes)) => {
                        ObservedAnswer::Intrinsic(Box::new(IntrinsicAnswer { input, sizes }))
                    }
                    _ => return,
                };
                let stands = parent_run == 0;
                if obs.ineligible {
                    obs.lost |= stands;
                } else {
                    let already = obs.questions.iter().position(|(s, a)| {
                        *s == solver
                            && match (a, &entry) {
                                (
                                    ObservedAnswer::Layout { space: a, .. },
                                    ObservedAnswer::Layout { space: b, .. },
                                ) => a == b,
                                (
                                    ObservedAnswer::Measure { space: a, .. },
                                    ObservedAnswer::Measure { space: b, .. },
                                ) => a == b,
                                (ObservedAnswer::Intrinsic(a), ObservedAnswer::Intrinsic(b)) => {
                                    a.input == b.input
                                }
                                _ => false,
                            }
                    });
                    entry.retain(arena);
                    let at = already.unwrap_or(obs.questions.len());
                    if let Some(idx) = already {
                        let old = std::mem::replace(&mut obs.questions[idx].1, entry);
                        old.release(arena);
                    } else {
                        // A box is asked one question or two: the list holds no more
                        // than it has.
                        obs.questions.reserve_exact(1);
                        obs.questions.push((solver, entry));
                    }
                    if stands && at >= obs.standing {
                        let asked = obs.questions.remove(at);
                        obs.questions.insert(obs.standing, asked);
                        obs.standing += 1;
                    }
                }
            }
        }
    }
}

impl LayoutJob {
    /// Run a single isolated question on `node` (preserving `space.layout_root`) without
    /// updating `self.state.accepted` or running `ReceiptDiffJob`.
    fn run_isolated(
        &mut self,
        node: NodeKey,
        solver: Solver,
        kind: QuestionKind,
        budget_limit: u32,
        counts: &mut RevalidationResult,
    ) -> Result<FrameAnswer, LayoutRefusal> {
        self.state.last_root_run_serial = 0;
        let mut work = Work {
            preserve_layout_root: true,
            record_observations: true,
            ..Work::default()
        };
        self.ask(&mut work, Question { solver, node, kind })?;
        self.state.current = Some(work);
        loop {
            let mut budget = Budget::new(budget_limit.max(64));
            let answer = self.step_until_answer(&mut budget, counts)?;
            counts.spent = counts.spent.saturating_add(budget.spent);
            if let Some(ans) = answer {
                return Ok(ans);
            }
        }
    }

    /// Step an isolated `Work` until its root stack finishes and yields `FrameAnswer`.
    fn step_until_answer(
        &mut self,
        budget: &mut Budget,
        counts: &mut RevalidationResult,
    ) -> Result<Option<FrameAnswer>, LayoutRefusal> {
        while budget.remaining > 0 {
            let Some(mut w) = self.state.current.take() else {
                return Err(LayoutRefusal::UnsupportedSpace);
            };
            if w.stack.is_empty() {
                let ans = w.answer.take().expect("isolated question answered")?;
                return Ok(Some(ans));
            }
            let frame = w.stack.last_mut().unwrap();
            let key = match frame.input {
                CacheInput::Box(_, s, e) => Some((s, e)),
                _ => None,
            };
            let proof = match w.answer {
                Some(Ok(FrameAnswer::Layout(id))) => Some(self.state.arena.get(id).proof),
                _ => None,
            };
            let mut ctx = StepContext {
                prior: Some(ChildAnswers {
                    serial: frame.run_serial,
                    observed: &self.state.observed,
                }),
                tree: &self.tree,
                arena: &self.state.arena,
                node: frame.node,
                key,
                child: w.answer,
                child_proof: proof,
                provisional: frame.provisional,
                shaping: &frame.shaping,
            };
            let remaining = budget.remaining;
            let next = frame.solver.step(&mut ctx, budget);
            if remaining == budget.remaining {
                budget.charge(1);
            }
            match next {
                FrameStep::Continue => {}
                FrameStep::Ask(q) => {
                    counts.child_questions = counts.child_questions.saturating_add(1);
                    #[cfg(debug_assertions)]
                    {
                        budget.layout_work.child_questions += 1;
                        counts.measured_leaf_questions +=
                            u32::from(self.tree.has_measured_leaf(q.node));
                    }
                    w.clear_answer(&self.state.arena);
                    if let Err(e) = self.ask(&mut w, q) {
                        self.state.retired.push_back(w);
                        return Err(e);
                    }
                }
                FrameStep::Refuse(error) => {
                    self.state.retired.push_back(w);
                    return Err(error);
                }
                FrameStep::Shape(_) => {
                    self.state.retired.push_back(w);
                    return Err(LayoutRefusal::UnlinkedSolver("shaping"));
                }
                FrameStep::Finish(mut answer) => {
                    w.clear_answer(&self.state.arena);
                    let frame = w.stack.pop().unwrap();
                    let cache = self.state.caches.get_mut(&frame.node).unwrap();
                    let mut provisional = frame.provisional;
                    match (answer, frame.input) {
                        (FrameAnswer::Layout(id), CacheInput::Box(kind, space, epoch)) => {
                            let f = self.state.arena.get(id);
                            assert_eq!(f.key, (space, epoch));
                            provisional = f.provisional.or(provisional);
                            let id = if provisional != f.provisional {
                                let stamped = self.state.arena.insert(Fragment {
                                    provisional,
                                    ..(*f).clone()
                                });
                                self.state.arena.release(id);
                                answer = FrameAnswer::Layout(stamped);
                                stamped
                            } else {
                                id
                            };
                            cache.store(frame.solver_id, kind, id);
                            frame.finished_children(&mut self.state.bookmarks, id);
                            if w.stack.is_empty() {
                                self.state.last_root_run_serial = frame.run_serial;
                            } else {
                                self.record_observation(
                                    frame.caller,
                                    frame.node,
                                    frame.solver_id,
                                    frame.input,
                                    answer,
                                    Some(frame.run_serial),
                                );
                            }
                            self.state.arena.release_space(space);
                        }
                        (FrameAnswer::Intrinsic(s), CacheInput::Intrinsic(k)) => {
                            if provisional.is_none() {
                                cache.store_intrinsic(frame.solver_id, k, s);
                            }
                            if !w.stack.is_empty() {
                                self.record_observation(
                                    frame.caller,
                                    frame.node,
                                    frame.solver_id,
                                    frame.input,
                                    answer,
                                    Some(frame.run_serial),
                                );
                            }
                        }
                        _ => panic!("solver answered a different question"),
                    }
                    if let Some(parent) = w.stack.last_mut() {
                        parent.provisional = parent.provisional.max(provisional);
                    }
                    w.answer = Some(Ok(answer));
                }
            }
            self.state.current = Some(w);
        }
        Ok(None)
    }

    fn depth_of(&self, mut node: NodeKey) -> usize {
        let mut depth = 0usize;
        while let Some(p) = self.tree.parent(node) {
            depth += 1;
            node = p;
        }
        depth
    }

    /// Mark every box above a boundary that held. The walk does not stop at a marked
    /// box: a box asked since its mark is unmarked while boxes above it still are.
    fn mark_patched_ancestors(&mut self, child: NodeKey, mut node: Option<NodeKey>) {
        if let Some(parent) = node {
            if self.state.bookmarks.get(&parent).is_some() {
                if let Some(i) = self.tree.child_index(child) {
                    self.state.bookmarks.overlay(&parent, i);
                }
            }
        }
        while let Some(id) = node {
            self.child_changed(id);
            let Some(obs) = self.state.observed.get(&id) else {
                break;
            };
            node = obs.parent;
            if !obs.has_patched_descendant {
                self.save_observed_for_txn(id);
                self.state
                    .observed
                    .get_mut(&id)
                    .unwrap()
                    .has_patched_descendant = true;
            }
        }
    }

    /// Incrementally revalidate all dirty nodes against `roots`.
    /// Stops at the lowest relayout boundary whose parent-observable outputs did not change,
    /// and only walks the changed subtrees to build diff receipts.
    pub fn txn_revalidate_roots(
        &mut self,
        roots: &[(NodeKey, ConstraintSpace, Solver)],
        budget_limit: u32,
    ) -> Result<RevalidationResult, LayoutRefusal> {
        let mut out = RevalidationResult {
            retired: std::mem::take(&mut self.state.txn.retired),
            ..Default::default()
        };
        // Check if any root is newly added or changed its ConstraintSpace/Solver.
        for &(r, ref space, solver) in roots {
            if !self.tree.contains(r) {
                continue;
            }
            let deps = self.tree.deps(r);
            let mut root_space = space.clone();
            root_space.layout_root = true;
            let space_id = self.state.arena.intern_space(&root_space, deps);
            let changed = match self.state.accepted_roots.get(&r) {
                None => true,
                Some(&(old_space, old_solver, _)) => old_space != space_id || old_solver != solver,
            };
            self.state.arena.release_space(space_id);
            if changed {
                self.state.txn.mark_dirty(r);
            }
        }
        if self.state.txn.dirty.is_empty() {
            return Ok(out);
        }
        self.ensure_txn_turn();
        let mut heap = std::mem::take(&mut self.state.txn.scratch_heap);
        let mut queued = std::mem::take(&mut self.state.txn.scratch_queued);
        let mut solved_roots = std::mem::take(&mut self.state.txn.scratch_solved);
        heap.clear();
        queued.clear();
        solved_roots.clear();
        let dirty = std::mem::take(&mut self.state.txn.dirty);
        for node in dirty {
            if !self.tree.contains(node) {
                continue;
            }
            // A newly mounted child has no accepted question to revalidate.
            // Its dirty parent will ask for the first answer in source order.
            if node.index as usize >= self.state.txn.initial_slots
                && self.tree.epoch(node) == self.tree.turn()
                && !self.state.observed.contains_key(&node)
                && self.tree.parent(node).is_some_and(|p| {
                    self.state.txn.dirty_set.contains(&p) && self.tree.epoch(p) == self.tree.turn()
                })
                && !roots.iter().any(|(r, ..)| *r == node)
            {
                continue;
            }
            if queued.insert(node) {
                heap.push((self.depth_of(node), node));
            }
        }
        self.state.txn.dirty_set.clear();
        let result = (|| -> Result<(), LayoutRefusal> {
            while let Some((_, node)) = heap.pop() {
                if !self.tree.contains(node) {
                    continue;
                }
                // If this node is a root:
                if let Some((_, space, solver)) = roots.iter().find(|(k, ..)| *k == node) {
                    if !solved_roots.insert(node) {
                        continue;
                    }
                    self.touch_local_with_undo(node);
                    let old_root = self.state.accepted_roots.get(&node).map(|&(_, _, f)| f);
                    let mut root_space = space.clone();
                    root_space.layout_root = true;
                    let solver = *solver;
                    let new_frag = match self.run_isolated(
                        node,
                        solver,
                        QuestionKind::Layout(root_space.clone()),
                        budget_limit,
                        &mut out,
                    )? {
                        FrameAnswer::Layout(id) => id,
                        FrameAnswer::Intrinsic(_) => unreachable!(),
                    };
                    out.nodes_revalidated += 1;
                    out.full_roots += 1;
                    let (receipt, mut consumed) = ReceiptDiffJob::diff_with_patches(
                        &self.state.arena,
                        old_root,
                        new_frag,
                        &mut self.state.patched_live,
                        &mut self.state.patched_above,
                    );
                    consumed.push(node);
                    self.consume_patched_live(consumed);
                    let space_id = self
                        .state
                        .arena
                        .intern_space(&root_space, self.tree.deps(node));
                    self.save_accepted_root_for_txn(node);
                    self.state.arena.retain(new_frag);
                    if let Some((old_s, _, old_f)) = self
                        .state
                        .accepted_roots
                        .insert(node, (space_id, solver, new_frag))
                    {
                        self.state.arena.release_space(old_s);
                        self.state.arena.release(old_f);
                    }
                    if roots.len() == 1 {
                        self.save_legacy_accepted_for_txn();
                        self.state.arena.retain(new_frag);
                        if let Some(old) = self.state.accepted.replace(new_frag) {
                            self.state.arena.release(old);
                        }
                    }
                    self.record_observation(
                        None,
                        node,
                        solver,
                        CacheInput::Box(CacheKind::Layout, space_id, self.tree.epoch(node)),
                        FrameAnswer::Layout(new_frag),
                        (self.state.last_root_run_serial != 0)
                            .then_some(self.state.last_root_run_serial),
                    );
                    // Release the ownership returned by run_isolated.
                    self.state.arena.release(new_frag);
                    out.receipts.push((node, true, receipt));
                    continue;
                }

                // Non-root node: check if we can revalidate in isolation at this boundary.
                let parent_and_questions = self.state.observed.get(&node).and_then(|obs| {
                    let parent = obs.parent?;
                    if obs.ineligible
                        || obs.questions.is_empty()
                        || !self.tree.contains(parent)
                        || self.tree.style(node).display == Display::None
                    {
                        return None;
                    }
                    if queued.contains(&parent) || !self.asked_by_accepted_layout(node, obs, true) {
                        return None;
                    }
                    Some((parent, obs.questions.clone()))
                });

                let Some((parent, questions)) = parent_and_questions else {
                    let parent = self
                        .state
                        .observed
                        .get(&node)
                        .and_then(|o| o.parent)
                        .or_else(|| self.tree.parent(node));
                    self.touch_local_with_undo(node);
                    if let Some(p) = parent.filter(|&p| self.tree.contains(p)) {
                        self.child_changed(node);
                        self.touch_local_with_undo(p);
                        if queued.insert(p) {
                            heap.push((self.depth_of(p), p));
                        }
                    }
                    continue;
                };

                // Try isolated revalidation of every question `parent` observed from `node`.
                self.touch_local_with_undo(node);
                out.nodes_revalidated += 1;
                let node_epoch = self.tree.epoch(node);
                let style = self.tree.style(node).clone();
                let mut all_equal = true;
                let mut updated: Vec<(Solver, ObservedAnswer)> =
                    Vec::with_capacity(questions.len());
                let mut layout_diff: Option<(FragmentId, FragmentId)> = None;
                let mut layout_run_serial: u64 = 0;
                for &(solver, ref ans) in &questions {
                    let qkind = match *ans {
                        ObservedAnswer::Layout { space, .. } => {
                            QuestionKind::Layout(self.state.arena.space(space))
                        }
                        ObservedAnswer::Measure { space, .. } => {
                            QuestionKind::Measure(self.state.arena.space(space))
                        }
                        ObservedAnswer::Intrinsic(ref old) => {
                            let mut input = old.input;
                            input.epoch = node_epoch;
                            QuestionKind::Intrinsic(input)
                        }
                    };
                    let new_ans = self.run_isolated(node, solver, qkind, budget_limit, &mut out);
                    // A refusal part-way gives back the answers already taken.
                    let new_ans = match new_ans {
                        Ok(answer) => answer,
                        Err(refusal) => {
                            updated
                                .iter()
                                .for_each(|(_, a)| a.release(&self.state.arena));
                            return Err(refusal);
                        }
                    };
                    match (ans, new_ans) {
                        (
                            ObservedAnswer::Layout {
                                space,
                                fragment: old_frag,
                            },
                            FrameAnswer::Layout(new_frag),
                        ) => {
                            let equal = parent_summary_eq(
                                &style,
                                &self.state.arena.get(*old_frag),
                                &self.state.arena.get(new_frag),
                            );
                            if !equal {
                                let serial = self.state.last_root_run_serial;
                                if serial != 0 && !self.tree.children(node).is_empty() {
                                    self.state.txn.isolated.insert(node, (new_frag, serial));
                                }
                                self.state.arena.release(new_frag);
                                all_equal = false;
                                break;
                            }
                            self.state.arena.retain_space(*space);
                            updated.push((
                                solver,
                                ObservedAnswer::Layout {
                                    space: *space,
                                    fragment: new_frag,
                                },
                            ));
                            layout_diff = Some((*old_frag, new_frag));
                            layout_run_serial = self.state.last_root_run_serial;
                        }
                        (
                            ObservedAnswer::Measure {
                                space,
                                fragment: old_frag,
                            },
                            FrameAnswer::Layout(new_frag),
                        ) => {
                            let equal = parent_summary_eq(
                                &style,
                                &self.state.arena.get(*old_frag),
                                &self.state.arena.get(new_frag),
                            );
                            if !equal {
                                self.state.arena.release(new_frag);
                                all_equal = false;
                                break;
                            }
                            self.state.arena.retain_space(*space);
                            updated.push((
                                solver,
                                ObservedAnswer::Measure {
                                    space: *space,
                                    fragment: new_frag,
                                },
                            ));
                        }
                        (ObservedAnswer::Intrinsic(old), FrameAnswer::Intrinsic(new_sizes)) => {
                            if new_sizes != old.sizes {
                                all_equal = false;
                                break;
                            }
                            let mut input = old.input;
                            input.epoch = node_epoch;
                            updated.push((
                                solver,
                                ObservedAnswer::Intrinsic(Box::new(IntrinsicAnswer {
                                    input,
                                    sizes: new_sizes,
                                })),
                            ));
                        }
                        (_, FrameAnswer::Layout(id)) => {
                            self.state.arena.release(id);
                            all_equal = false;
                            break;
                        }
                        _ => {
                            all_equal = false;
                            break;
                        }
                    }
                }

                if all_equal {
                    // Boundary holds! Nothing outside `node` can move or resize.
                    out.short_circuits += 1;
                    let has_patched_inside = self.state.patched_above.contains_key(&node);
                    if let Some((old_frag, new_frag)) = layout_diff {
                        if old_frag != new_frag || has_patched_inside {
                            let (receipt, consumed) = ReceiptDiffJob::diff_with_patches(
                                &self.state.arena,
                                Some(old_frag),
                                new_frag,
                                &mut self.state.patched_live,
                                &mut self.state.patched_above,
                            );
                            let emitted = !receipt.ops.is_empty();
                            // An equal leaf still owns its current answer. Only a
                            // difference from the published subtree needs a substitute
                            // in the next receipt comparison.
                            let keep = emitted
                                || !consumed.is_empty()
                                || self.state.patched_live.contains_key(&node)
                                || !self.tree.has_measured_leaf(node);
                            if emitted {
                                out.receipts.push((node, false, receipt));
                            }
                            self.consume_patched_live(consumed);
                            if keep {
                                self.record_patched_live(node, new_frag, Some(parent));
                            }
                        }
                    }
                    self.save_observed_for_txn(node);
                    let obs = self.state.observed.get_mut(&node).unwrap();
                    let standing = obs.standing;
                    obs.clear_questions(&self.state.arena);
                    obs.questions = updated;
                    obs.standing = standing;
                    if layout_run_serial != 0 {
                        obs.run_serial = layout_run_serial;
                    }
                    if let Some((_, new_frag)) = layout_diff {
                        self.state.arena.retain(new_frag);
                        if let Some(old) = obs.accepted.replace(new_frag) {
                            self.state.arena.release(old);
                        }
                    }
                    self.mark_patched_ancestors(node, Some(parent));
                } else {
                    for (_, a) in updated {
                        a.release(&self.state.arena);
                    }
                    self.child_changed(node);
                    self.touch_local_with_undo(parent);
                    if queued.insert(parent) {
                        heap.push((self.depth_of(parent), parent));
                    }
                }
            }
            Ok(())
        })();
        heap.clear();
        queued.clear();
        solved_roots.clear();
        self.state.txn.scratch_heap = heap;
        self.state.txn.scratch_queued = queued;
        self.state.txn.scratch_solved = solved_roots;
        self.state.txn.flushed_since_turn = true;
        self.state.txn.isolated.clear();
        result?;
        Ok(out)
    }

    /// Read the currently accepted fragment for `node` (works for both layout roots and
    /// short-circuited subtrees).
    pub fn accepted_fragment(&self, node: NodeKey) -> Option<FragmentId> {
        self.state.observed.get(&node).and_then(|o| o.accepted)
    }
}

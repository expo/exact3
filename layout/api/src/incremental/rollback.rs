//! Replaying a turn's undo records, newest first (LLP 1190 C5).
use super::TxnUndo;
use crate::*;

impl LayoutJob {
    /// Roll back all mutations and layout updates since `begin_txn` in O(touched), and
    /// return the number of undo records replayed.
    /// Monotonic turn epochs are never rewound, preventing stale speculative cache hits.
    pub fn rollback_txn(&mut self) -> usize {
        if !self.state.txn.active {
            return 0;
        }
        self.cancel();
        self.state.txn.retired.clear();
        let undo = std::mem::take(&mut self.state.txn.undo);
        let replayed = undo.len();
        for item in undo.into_iter().rev() {
            match item {
                TxnUndo::Insert {
                    key,
                    grew_slots,
                    parent_epoch,
                } => {
                    self.tree.undo_insert(key, grew_slots);
                    self.state.bookmarks.remove(&key);
                    if let Some((p, ep)) = parent_epoch {
                        if self.tree.contains(p) {
                            self.tree.set_epoch(p, ep);
                        }
                    }
                    self.state.caches.remove(&key);
                    if let Some(mut obs) = self.state.observed.remove(&key) {
                        obs.release_all(&self.state.arena);
                    }
                    if let Some((s, _, f)) = self.state.accepted_roots.remove(&key) {
                        self.state.arena.release_space(s);
                        self.state.arena.release(f);
                    }
                }
                TxnUndo::Fields {
                    key,
                    snapshot,
                    parent_epoch,
                } => {
                    self.tree.restore_fields(key, *snapshot);
                    if let Some((p, ep)) = parent_epoch {
                        if self.tree.contains(p) {
                            self.tree.set_epoch(p, ep);
                        }
                    }
                }
                TxnUndo::Epoch { key, old_epoch } => {
                    if self.tree.contains(key) {
                        self.tree.set_epoch(key, old_epoch);
                    }
                }
                TxnUndo::Reparent {
                    key,
                    old_parent,
                    old_index,
                    old_parent_epoch,
                    new_parent,
                    new_parent_epoch,
                } => {
                    let mut ignored = Vec::new();
                    if let (Some(op), Some(idx)) = (old_parent, old_index) {
                        self.tree.reparent_local(key, op, idx, &mut ignored);
                        if let Some(ep) = old_parent_epoch {
                            self.tree.set_epoch(op, ep);
                        }
                    } else {
                        // A root before the turn: the box the turn put it under may
                        // be one whose insertion is undone next.
                        self.tree.undo_adoption(key);
                    }
                    if self.tree.contains(new_parent) {
                        self.tree.set_epoch(new_parent, new_parent_epoch);
                    }
                }
                TxnUndo::Remove {
                    removed,
                    observed,
                    accepted_root,
                } => {
                    let key = removed.key;
                    self.tree.restore_removed(*removed);
                    if let Some(obs) = observed {
                        if let Some(mut cur) = self.state.observed.insert(key, obs) {
                            cur.release_all(&self.state.arena);
                        }
                    }
                    if let Some(root) = accepted_root {
                        if let Some((s, _, f)) = self.state.accepted_roots.insert(key, root) {
                            self.state.arena.release_space(s);
                            self.state.arena.release(f);
                        }
                    }
                }
                TxnUndo::Observed { key, old } => match old {
                    Some(obs) => {
                        if let Some(mut cur) = self.state.observed.insert(key, obs) {
                            cur.release_all(&self.state.arena);
                        }
                    }
                    None => {
                        if let Some(mut cur) = self.state.observed.remove(&key) {
                            cur.release_all(&self.state.arena);
                        }
                    }
                },
                TxnUndo::AcceptedRoot { key, old } => match old {
                    Some(entry) => {
                        if let Some((s, _, f)) = self.state.accepted_roots.insert(key, entry) {
                            self.state.arena.release_space(s);
                            self.state.arena.release(f);
                        }
                    }
                    None => {
                        if let Some((s, _, f)) = self.state.accepted_roots.remove(&key) {
                            self.state.arena.release_space(s);
                            self.state.arena.release(f);
                        }
                    }
                },
                TxnUndo::PatchedLive { key, old } => self.set_patched(key, old),
                TxnUndo::AcceptedLegacy(old) => {
                    if let Some(cur) = self.state.accepted.take() {
                        self.state.arena.release(cur);
                    }
                    self.state.accepted = old;
                }
            }
        }
        if let Some(tree_removed) = &mut self.tree.removed {
            tree_removed.clear();
        }
        // An expression the turn interned is named by no style that survives it.
        self.tree
            .calc
            .expressions
            .truncate(self.state.txn.calculations);
        self.clear_txn();
        while self.drain_releases(RELEASE_PER_CHARGE) > 0 {}
        replayed
    }
}

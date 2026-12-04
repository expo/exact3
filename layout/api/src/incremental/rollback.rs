//! Completing a turn a bounded group of undo records or release edges at a time.
use super::{finished, TxnEnd, TxnUndo};
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::*;

impl LayoutJob {
    /// Each unit discards up to 32 records. Poll until the committed turn is closed.
    #[must_use]
    pub fn commit_txn(&mut self, budget: &mut Budget) -> bool {
        finished!(self, "commit_txn", "turn", "commit");
        if !self.state.txn.active {
            return true;
        }
        self.state.txn.ending = Some(TxnEnd::Commit);
        while budget.charge(1) {
            for _ in 0..32 {
                // A turn that asked for no layout after an edit retired one.
                if self.retire_one(true) {
                    continue;
                }
                if let Some(&key) = self.state.txn.removed_on_commit.last() {
                    // A removed boundary is taken off the boxes above it first, 64 a
                    // record.
                    if !self.uncount_chain(key) {
                        continue;
                    }
                    self.state.txn.removed_on_commit.pop();
                    self.state.caches.remove(&key);
                    if let Some((s, _, f)) = self.state.accepted_roots.remove(&key) {
                        self.state.arena.release_space(s);
                        self.state.arena.release(f);
                    }
                    self.forget_patched(key);
                } else if let Some(item) = self.state.txn.undo.pop() {
                    item.release(&self.state.arena);
                } else if self.state.txn.dirty.pop().is_some() {
                    // A box of an edit no layout was asked for.
                } else if !self
                    .tree
                    .leaves
                    .as_mut()
                    .is_some_and(|table| table.retire_saved())
                {
                    if self.drain_releases(RELEASE_PER_CHARGE) == 0 {
                        self.finish_end();
                        return true;
                    }
                    break;
                }
            }
        }
        false
    }

    fn finish_end(&mut self) {
        if let Some(removed) = &mut self.tree.removed {
            removed.clear();
        }
        self.clear_txn();
    }

    /// A suspended rollback resumes at its next undo record. Epochs remain monotone.
    #[must_use]
    pub fn rollback_txn(&mut self, budget: &mut Budget) -> Option<usize> {
        finished!(self, "rollback_txn", "turn", "revalidation", "rollback");
        if !self.state.txn.active {
            return Some(0);
        }
        let replayed = match self.state.txn.ending {
            Some(TxnEnd::Rollback(count)) => count,
            _ => {
                self.cancel();
                self.state.txn.retired.clear();
                // What an abandoned revalidation kept goes with the turn's releases.
                self.retire_isolated();
                let count = self.state.txn.undo.len();
                self.state.txn.ending = Some(TxnEnd::Rollback(count));
                count
            }
        };
        while budget.charge(1) {
            for _ in 0..32 {
                // A removed box's children are restored 64 a record, before it is.
                if let Some(TxnUndo::Remove { removed, .. }) = self.state.txn.undo.last_mut() {
                    if self.tree.restore_children(removed) {
                        continue;
                    }
                }
                // A held boundary is put back on the boxes above it 64 a record.
                if !self.restore_patched() {
                    continue;
                }
                if let Some(item) = self.state.txn.undo.pop() {
                    self.undo_record(item);
                } else if self.state.txn.dirty.pop().is_some() {
                    // A box the turn edited and no layout read.
                } else if self.retire_one(false) {
                    // The walks of the layouts the turn retired, dropped unread.
                } else if self.tree.calc.expressions.len() > self.state.txn.calculations {
                    self.tree.calc.expressions.pop();
                } else {
                    if self.drain_releases(RELEASE_PER_CHARGE) == 0 {
                        self.finish_end();
                        return Some(replayed);
                    }
                    break;
                }
            }
        }
        None
    }

    /// One part of putting back the held boundary the record at the top of the log
    /// saved, 64 boxes of a chain at most; whether the record is spent, as every
    /// record of another kind is. The boundary is first taken off the boxes it is
    /// counted on now, then given the fragment it held, and then counted on the boxes
    /// it was counted on, in their order: at every return its entry's chain is the
    /// boxes it is counted on, as a revalidation's walk leaves it, so a rollback
    /// polled a unit at a time puts back what one polled whole does.
    fn restore_patched(&mut self) -> bool {
        let key = match self.state.txn.undo.last_mut() {
            Some(TxnUndo::PatchedLive { key, .. }) => *key,
            Some(TxnUndo::PatchedChain { key, chain }) => {
                let live = self.state.patched_live.get_mut(key);
                let live = &mut live.expect("the entry its fragment was given to").1;
                for &above in chain[live.len()..].iter().take(super::LEVELS) {
                    *self.state.patched_above.get_or_insert_with(above, || 0) += 1;
                    live.push(above);
                }
                return live.len() == chain.len();
            }
            _ => return true,
        };
        if !self.uncount_chain(key) {
            return false;
        }
        self.forget_patched(key);
        let Some(TxnUndo::PatchedLive { old, .. }) = self.state.txn.undo.last_mut() else {
            unreachable!("read above")
        };
        let Some((fragment, chain)) = old.take() else {
            return true;
        };
        let live = (fragment, Vec::with_capacity(chain.len()));
        self.state.patched_live.insert(key, live);
        *self.state.txn.undo.last_mut().unwrap() = TxnUndo::PatchedChain { key, chain };
        false
    }

    fn undo_record(&mut self, item: TxnUndo) {
        match item {
            TxnUndo::Insert {
                key,
                grew_slots,
                parent_epoch,
            } => {
                self.tree.undo_insert(key, grew_slots);
                self.state.bookmarks.remove(&self.state.arena, &key);
                if let Some((p, ep)) = parent_epoch {
                    if self.tree.contains(p) {
                        self.tree.set_epoch(p, ep);
                    }
                }
                self.state.caches.remove(&key);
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
                    if let Some(mut cur) = self
                        .state
                        .caches
                        .cache_for(&self.state.arena, key)
                        .observed
                        .replace(obs)
                    {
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
                    if let Some(mut cur) = self
                        .state
                        .caches
                        .cache_for(&self.state.arena, key)
                        .observed
                        .replace(obs)
                    {
                        cur.release_all(&self.state.arena);
                    }
                }
                None => {
                    if let Some(mut cur) = self.state.caches.take_observation(&key) {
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
            // Put back a part at a time before it is taken off the log.
            TxnUndo::PatchedLive { .. } | TxnUndo::PatchedChain { .. } => {}
            TxnUndo::AcceptedLegacy(old) => {
                if let Some(cur) = self.state.accepted.take() {
                    self.state.arena.release(cur);
                }
                self.state.accepted = old;
            }
        }
    }
}

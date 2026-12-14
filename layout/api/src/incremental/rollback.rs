//! Completing a turn a bounded group of undo records or release edges at a time.
use super::{finished, TxnEnd, TxnUndo};
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::{style::AncestorUndo, *};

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
                    self.state.leaf_memos.remove(&key);
                    self.state.arena.clear_natural(&key);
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
                    if self.drain_turn_releases() {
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

    fn drain_turn_releases(&mut self) -> bool {
        self.state.txn.reclaim_marks(&self.state.arena);
        self.drain_releases(RELEASE_PER_CHARGE) == 0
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
        let mut suspended = self.state.txn.ancestor_undo.take();
        let mut local = AncestorUndo::default();
        let walk = suspended.as_deref_mut().unwrap_or(&mut local);
        while budget.charge(1) {
            let mut ancestors = super::LEVELS;
            for record in 0..32 {
                if !walk.advance(&mut self.tree, &mut ancestors) {
                    break;
                }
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
                if let Some(item) = self.state.txn.undo.last_mut() {
                    let wide = Self::wide_order_undo(&self.tree, item);
                    if wide && (record != 0 || ancestors < super::LEVELS) {
                        break;
                    }
                    let item = self.state.txn.undo.pop().unwrap();
                    self.undo_record(item, walk);
                    if wide {
                        break;
                    }
                } else if self.state.txn.dirty.pop().is_some() {
                    // A box the turn edited and no layout read.
                } else if self.retire_one(false) {
                    // The walks of the layouts the turn retired, dropped unread.
                } else if self.tree.calc.expressions.len() > self.state.txn.calculations {
                    self.tree.calc.expressions.pop();
                } else {
                    if self.drain_turn_releases() {
                        self.finish_end();
                        return Some(replayed);
                    }
                    break;
                }
            }
        }
        self.state.txn.ancestor_undo =
            suspended.or_else(|| local.pending().then(|| Box::new(local)));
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

    /// Reordering a wide sibling list takes a charge of its own.
    #[inline(never)]
    fn wide_order_undo(tree: &SimpleTree, item: &TxnUndo) -> bool {
        let wide = |parent, added| tree.children(parent).len() + added >= 128;
        match item {
            TxnUndo::Insert { key, .. } => tree.parent(*key).is_some_and(|p| wide(p, 0)),
            // Moved in or detached from the parent it was given, or else attached to
            // the parent it had.
            TxnUndo::Reparent {
                key,
                old_parent,
                new_parent,
                ..
            } => match tree.parent(*key) {
                Some(_) => wide(*new_parent, 0),
                None => old_parent.is_some_and(|p| wide(p, 1)),
            },
            TxnUndo::Remove { removed, .. } => removed.parent.is_some_and(|p| wide(p, 1)),
            _ => false,
        }
    }

    #[inline(never)]
    fn restore_observation(&mut self, key: NodeKey, old: Option<Box<super::ObservedNode>>) {
        let current = match old {
            Some(obs) => self
                .state
                .caches
                .cache_for(&self.state.arena, key)
                .observed
                .replace(obs),
            None => self.state.caches.take_observation(&key),
        };
        if let Some(mut obs) = current {
            obs.release_all(&self.state.arena);
        }
    }

    #[inline(never)]
    fn restore_root(&mut self, key: NodeKey, old: Option<(SpaceId, Solver, FragmentId)>) {
        let current = match old {
            Some(root) => self.state.accepted_roots.insert(key, root),
            None => self.state.accepted_roots.remove(&key),
        };
        if let Some((space, _, fragment)) = current {
            self.state.arena.release_space(space);
            self.state.arena.release(fragment);
        }
    }

    #[inline(never)]
    fn restore_epoch_if_live(&mut self, key: NodeKey, epoch: Epoch) {
        if self.tree.contains(key) {
            self.tree.set_epoch(key, epoch);
        }
    }

    // The cursor has reached the end of its paths and can hold the next repair.
    #[inline(never)]
    fn undo_record(&mut self, item: TxnUndo, walk: &mut AncestorUndo) {
        match item {
            TxnUndo::Insert {
                key,
                grew_slots,
                parent_epoch,
            } => {
                self.tree.undo_insert(key, grew_slots, walk);
                self.state.bookmarks.remove(&self.state.arena, &key);
                if let Some((p, ep)) = parent_epoch {
                    self.restore_epoch_if_live(p, ep);
                }
                self.state.caches.remove(&key);
                self.state.leaf_memos.remove(&key);
                self.state.arena.clear_natural(&key);
                self.restore_root(key, None);
            }
            TxnUndo::Fields {
                key,
                snapshot,
                parent_epoch,
            } => {
                self.state.leaf_memos.remove(&key);
                self.tree.restore_fields(key, *snapshot, walk);
                if let Some((p, ep)) = parent_epoch {
                    self.restore_epoch_if_live(p, ep);
                }
            }
            TxnUndo::LeafSource { key, old_epoch } => {
                self.state.leaf_memos.remove(&key);
                self.tree.leaves.as_mut().unwrap().restore(key, true);
                self.tree.set_epoch(key, old_epoch);
                self.tree.bump_natural_gen();
            }
            TxnUndo::LeafAnswer {
                key,
                old,
                run_serial,
            } => {
                let obs = self.state.caches.observation_mut(&key).unwrap();
                let [(_, super::ObservedAnswer::Layout { fragment, .. })] =
                    obs.questions.as_mut_slice()
                else {
                    unreachable!("later changes to this observation were undone first")
                };
                self.state.arena.release(core::mem::replace(fragment, old));
                self.state.arena.retain(old);
                self.state.arena.release(obs.accepted.replace(old).unwrap());
                obs.run_serial = run_serial;
                obs.pending_matched = 0;
            }
            TxnUndo::Epoch { key, old_epoch } => self.restore_epoch_if_live(key, old_epoch),
            TxnUndo::Reparent {
                key,
                old_parent,
                old_index,
                old_parent_epoch,
                new_parent,
                new_parent_epoch,
            } => {
                if !self
                    .tree
                    .undo_reparent(key, old_parent.zip(old_index), walk)
                {
                    // Attached to its former parent by the record's next step.
                    self.state.txn.undo.push(item);
                    return;
                }
                if let Some((parent, epoch)) = old_parent.zip(old_parent_epoch) {
                    self.tree.set_epoch(parent, epoch);
                }
                self.restore_epoch_if_live(new_parent, new_parent_epoch);
            }
            TxnUndo::Remove {
                removed,
                observed,
                accepted_root,
            } => {
                let key = removed.key;
                self.tree.restore_removed(*removed, walk);
                if observed.is_some() {
                    self.restore_observation(key, observed);
                }
                if accepted_root.is_some() {
                    self.restore_root(key, accepted_root);
                }
            }
            TxnUndo::Observed { key, old } => self.restore_observation(key, old),
            TxnUndo::ObservedHeader {
                key,
                parent_epoch,
                parent_run,
            } => {
                if let Some(obs) = self.state.caches.observation_mut(&key) {
                    obs.parent_epoch = parent_epoch;
                    obs.parent_run = parent_run;
                    obs.pending_matched = 0;
                }
            }
            TxnUndo::AcceptedRoot { key, old } => self.restore_root(key, old),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insertion_owns_the_fields_of_both_recycled_and_appended_boxes() {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, BoxStyle::default());
        let old = tree.insert(Some(root), BoxStyle::default());
        let mut job = LayoutReleases::default().into_job(
            1,
            1,
            tree,
            SolverRegistry::new(|_, _| unreachable!("rollback needs no solver")),
        );
        let original = job.state_text();
        job.begin_txn();
        job.txn_remove_begin(old);
        while !job.txn_remove_step() {}
        let reused = job.txn_insert(Some(root), BoxStyle::default());
        let fresh = job.txn_insert(Some(root), BoxStyle::default());
        assert_eq!(reused.index, old.index);
        assert_ne!(reused, old);
        let before = job.state.txn.undo.len();
        for key in [reused, fresh] {
            let mut style = BoxStyle::default();
            style.size[0] = LengthValue::Percent(0.5);
            job.txn_set_style(key, style);
            let mut ts = job.tree().text_style(key).clone();
            ts.font.size = 24.;
            job.txn_set_text_style(key, ts);
            job.txn_set_paragraph_limit(key, core::num::NonZeroU32::new(2));
            job.txn_set_text(key, "new".into());
            job.txn_set_leaf(
                key,
                Some(alloc::rc::Rc::new(LeafMetrics::fixed(
                    [Default::default(); 2],
                ))),
            );
        }
        let extra = job.state.txn.undo.len() - before;
        job.txn_set_text(root, "changed".into());
        assert_eq!(job.state.txn.undo.len(), before + extra + 1);
        // Undo must detach the replacement with its final dependencies, then
        // restore the original generation, even after another reuse in this turn.
        job.txn_remove_begin(reused);
        while !job.txn_remove_step() {}
        let replacement = job.txn_insert(Some(root), BoxStyle::default());
        assert_eq!(replacement.index, old.index);
        assert_ne!(replacement, reused);
        job.txn_set_text(replacement, "last".into());
        while job.rollback_txn(&mut Budget::new(1)).is_none() {}
        assert_eq!(job.state_text(), original);
        assert_eq!(extra, 0, "field records for the two insertions");
    }

    #[test]
    fn rollback_restoring_wide_parents_renumbers_only_one_per_charge() {
        for size in [128, 1_024] {
            let mut tree = SimpleTree::default();
            let parents = [(); 2].map(|()| tree.insert(None, BoxStyle::default()));
            let children = parents.map(|parent| {
                (0..size)
                    .map(|_| tree.insert(Some(parent), BoxStyle::default()))
                    .collect::<Vec<_>>()
            });
            let mut job = LayoutReleases::default().into_job(
                1,
                1,
                tree,
                SolverRegistry::new(|_, _| unreachable!("rollback needs no solver")),
            );
            job.begin_txn();
            for group in &children {
                job.txn_remove_begin(group[0]);
                assert!(job.txn_remove_step());
            }
            let start = std::time::Instant::now();
            let mut restored = 0;
            let mut most = 0;
            loop {
                let before = job.tree.ordinal_writes;
                let result = job.rollback_txn(&mut Budget::new(1));
                let complete = parents
                    .iter()
                    .filter(|&&parent| job.tree.children(parent).len() == size)
                    .count();
                let writes = job.tree.ordinal_writes - before;
                most = most.max(writes);
                assert!(
                    complete - restored <= 1,
                    "restored {complete} groups in one charge"
                );
                assert!(
                    writes <= 128 + size / 64,
                    "{writes} ordinal writes in one charge"
                );
                restored = complete;
                if result.is_some() {
                    break;
                }
            }
            assert_eq!(restored, parents.len());
            for (parent, group) in parents.into_iter().zip(children) {
                assert_eq!(job.tree.children(parent), group);
                for (i, child) in group.into_iter().enumerate() {
                    assert_eq!(job.tree.child_index(child), Some(i));
                }
            }
            println!(
                "{size} children: at most {most} ordinal writes in one charge in {:?}",
                start.elapsed()
            );
        }
    }

    #[test]
    fn wide_undo_waits_after_finishing_an_ancestor_walk() {
        let mut tree = SimpleTree::default();
        let parent = tree.insert(None, BoxStyle::default());
        let child = tree.insert(Some(parent), BoxStyle::default());
        for _ in 1..65_536 {
            tree.insert(Some(parent), BoxStyle::default());
        }
        let mut tip = tree.insert(None, BoxStyle::default());
        for _ in 1..=64 {
            tip = tree.insert(Some(tip), BoxStyle::default());
        }
        let leaf = tree.insert(Some(tip), BoxStyle::default());
        let mut job = LayoutReleases::default().into_job(
            1,
            1,
            tree,
            SolverRegistry::new(|_, _| unreachable!("rollback needs no solver")),
        );
        job.begin_txn();
        job.txn_reparent(child, parent, 65_535);
        job.txn_set_style(
            leaf,
            BoxStyle {
                writing: Writing {
                    mode: WritingMode::SidewaysRl,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        let mut separated = false;
        while {
            let before = job.tree.vertical_visits;
            let result = job.rollback_txn(&mut Budget::new(1));
            if job.tree.vertical_visits != before {
                assert_eq!(job.tree.children(parent)[65_535], child);
                separated = true;
            }
            result.is_none()
        } {}
        assert!(separated, "the refusal repair did not visit its ancestor");
        assert_eq!(job.tree.children(parent)[0], child);
    }

    #[test]
    fn narrow_rollback_budgets_refusal_dependency_and_keyword_ancestors() {
        for depth in [125, 1_000] {
            let mut tree = SimpleTree::default();
            let mut roots = [NodeKey::default(); 2];
            let tips = roots.each_mut().map(|root| {
                *root = tree.insert(
                    None,
                    BoxStyle {
                        display: Display::Flex,
                        ..Default::default()
                    },
                );
                let mut tip = *root;
                for _ in 0..depth {
                    tip = tree.insert(
                        Some(tip),
                        BoxStyle {
                            display: Display::Contents,
                            ..Default::default()
                        },
                    );
                }
                tip
            });
            let mut style = BoxStyle::default();
            style.writing.mode = WritingMode::SidewaysRl;
            style.size[0] = LengthValue::Percent(0.5);
            style
                .flex_item_keywords
                .set_basis(Some(IntrinsicSizeKeyword::MinContent));
            let leaf = tree.insert(Some(tips[0]), style);
            let mut job = LayoutReleases::default().into_job(
                1,
                1,
                tree,
                SolverRegistry::new(|_, _| unreachable!("rollback needs no solver")),
            );
            let original = job.state_text();
            assert!(job.state.txn.ancestor_undo.is_none());
            job.begin_txn();
            for i in 0..32 {
                job.txn_reparent(leaf, tips[1 - i % 2], 0);
            }
            let start = std::time::Instant::now();
            let visits = |job: &LayoutJob| {
                job.tree.vertical_visits + job.tree.dependency_visits + job.tree.keyword_visits
            };
            let refusal_before = job.tree.vertical_visits;
            let deps_before = job.tree.dependency_visits;
            let keywords_before = job.tree.keyword_visits;
            let mut polls = 0;
            loop {
                let before = visits(&job);
                let result = job.rollback_txn(&mut Budget::new(1));
                let visits = visits(&job) - before;
                assert!(
                    visits <= 64,
                    "one rollback charge updates {visits} ancestor summaries"
                );
                polls += 1;
                if polls == 1 {
                    assert!(job.state.txn.ancestor_undo.is_some());
                }
                if result.is_some() {
                    break;
                }
                assert!(polls <= 32 * (4 * depth + 1), "rollback did not advance");
            }
            let per_summary: usize = 32 * 2 * (depth + 1);
            assert!(job.state.txn.ancestor_undo.is_none());
            assert!(
                polls >= (3 * per_summary).div_ceil(64),
                "the rollback did not charge for all three summaries"
            );
            assert_eq!(job.tree.vertical_visits - refusal_before, per_summary);
            assert_eq!(job.tree.dependency_visits - deps_before, per_summary);
            assert_eq!(job.tree.keyword_visits - keywords_before, per_summary);
            assert_eq!(job.state_text(), original);
            assert_eq!(job.tree.deps(roots[0]).percentage[0], 1);
            assert_eq!(job.tree.deps(roots[1]).percentage[0], 0);
            assert_eq!(job.tree.parent(leaf), Some(tips[0]));
            assert_eq!(
                job.tree.subtree_refusal(roots[0]),
                Some(LayoutRefusal::UnsupportedWritingMode)
            );
            assert_eq!(job.tree.subtree_refusal(roots[1]), None);
            println!(
                "{depth} levels, {per_summary} visits per summary, {polls} rollback polls, {:?}",
                start.elapsed()
            );
        }
    }

    #[test]
    fn txn_text_style_and_paragraph_limit_preserve_ancestor_epochs_and_rollback_cleanly() {
        let mut tree = SimpleTree::default();
        let root = tree.insert(None, BoxStyle::default());
        let parent = tree.insert(Some(root), BoxStyle::default());
        let child = tree.insert(Some(parent), BoxStyle::default());
        let mut job = LayoutReleases::default().into_job(
            1,
            1,
            tree,
            SolverRegistry::new(|_, _| unreachable!("rollback needs no solver")),
        );
        let original = job.state_text();
        let root_ep = job.tree().epoch(root);
        let parent_ep = job.tree().epoch(parent);

        // 1. txn_set_text_style mutates only child's epoch and rolls back bit-for-bit.
        job.begin_txn();
        let mut ts = job.tree().text_style(child).clone();
        ts.font.size = 24.;
        let mut props = TextProperties::default();
        props.indent.amount = LengthValue::Percent(0.25);
        ts.properties = Some(SharedTextProperties::from(props));
        job.txn_set_text_style(child, ts);
        assert_eq!(job.tree().epoch(root), root_ep);
        assert_eq!(job.tree().epoch(parent), parent_ep);
        assert_eq!(job.tree().deps(root).percentage[0], 1);
        while job.rollback_txn(&mut Budget::new(64)).is_none() {}
        assert_eq!(job.state_text(), original);
        assert_eq!(job.tree().epoch(root), root_ep);
        assert_eq!(job.tree().epoch(parent), parent_ep);
        assert_eq!(job.tree().deps(root).percentage[0], 0);

        // 2. txn_set_paragraph_limit mutates only child's epoch and rolls back bit-for-bit.
        job.begin_txn();
        job.txn_set_paragraph_limit(child, core::num::NonZeroU32::new(2));
        assert_eq!(job.tree().epoch(root), root_ep);
        assert_eq!(job.tree().epoch(parent), parent_ep);
        while job.rollback_txn(&mut Budget::new(64)).is_none() {}
        assert_eq!(job.state_text(), original);
        assert_eq!(job.tree().epoch(root), root_ep);
        assert_eq!(job.tree().epoch(parent), parent_ep);
    }
}

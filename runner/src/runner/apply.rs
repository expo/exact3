use super::*;

impl<D: DataSource> Runner<D> {
    pub(super) fn apply(
        &mut self,
        ops: Vec<exact_kernel::Op>,
    ) -> Result<CommitReceipt, RunnerError> {
        let local_turn = self.turn.is_none();
        if local_turn {
            self.turn = Some(self.open_turn());
        }
        let prior_batch = self.batch;
        let result = self.apply_in(ops);
        if local_turn {
            let turn = self.turn.take().expect("opened");
            self.end_turn(turn, result.is_ok() || self.batch != prior_batch);
        }
        result
    }

    /// Commit `ops` through the runner's own commit, its tree check included, as a turn's
    /// batch: a test's batch, which no plan writes. A development build has it, and a test
    /// build of either profile through the development link unit.
    #[cfg(any(debug_assertions, feature = "dev-authority"))]
    #[doc(hidden)]
    pub fn commit_ops(&mut self, ops: Vec<exact_kernel::Op>) -> Result<CommitReceipt, RunnerError> {
        self.apply(ops)
    }

    /// A plan with a list commits through its lists entry, which carries a reorder's queued
    /// patches and may stage the commit. Any other plan commits in one phase: the kernel
    /// validates the whole batch before its first write, so nothing is ever undone, and
    /// the product links neither a staged commit nor what undoes one (LLP 1172 P9). A host
    /// that checks each commit's tree is asked of the tree the batch proposes, before that
    /// write, so a refusal there has nothing to put back.
    fn apply_in(&mut self, ops: Vec<exact_kernel::Op>) -> Result<CommitReceipt, RunnerError> {
        match self.list_feedback {
            Some(entry) => (entry.apply)(self, ops),
            None => self.apply_once(ops),
        }
    }

    fn apply_once(&mut self, mut ops: Vec<exact_kernel::Op>) -> Result<CommitReceipt, RunnerError> {
        let _roles = self.bind_roles(); // Its own (LLP 1121 stage 5).
        let change = self.router_change()?;
        #[cfg(exact_native)]
        self.check_dialog_commands(&ops, false)?;
        let saved_notes = self.notes.clone();
        let saved_renewed = self.renewed.clone();
        let live_undo = self.prepare_live_times(&mut ops);
        let axes = self.prepare_text_axes(&ops);
        let next_batch = self.batch + 1;
        let (language, direction) = self.document_facts();
        let shown = std::mem::take(&mut self.shown);
        #[cfg(test)]
        let checked = self.refusal_checkpoint("apply");
        #[cfg(not(test))]
        let checked = Ok(());
        // A host that checks trees is asked of the tree the batch proposes, before it writes.
        let committed = checked
            .and_then(|()| self.check_tree(self.tree_check_for(&ops), &ops, &ops))
            .and_then(|()| {
                self.kernel
                    .apply_document(0, next_batch, &ops, Some((&language, direction)))
                    .map_err(RunnerError::from)
            });
        match committed {
            Ok(receipt) => self.applied(ops, receipt, shown, axes, change, next_batch),
            Err(error) => {
                live_undo.restore(&mut self.live_times);
                self.notes = saved_notes;
                self.renewed = saved_renewed;
                self.shown = shown;
                Err(error)
            }
        }
    }

    /// The lists entry's commit ([`super::collection::ListEntries`]).
    pub(super) fn apply_listed(
        &mut self,
        mut ops: Vec<exact_kernel::Op>,
    ) -> Result<CommitReceipt, RunnerError> {
        let _roles = self.bind_roles(); // Its own (LLP 1121 stage 5).
                                        // The queued patches' colours stay kept until this commit marks them.
        let mut pairs = Vec::new();
        self.take_pairs(&mut pairs);
        let saved_reorder = self.reorder_ops.clone();
        let (mut prefix, _queued) = self.take_reorder_ops();
        if !prefix.is_empty() {
            prefix.append(&mut ops);
            ops = prefix;
        }
        let change = match self.router_change() {
            Ok(change) => change,
            Err(error) => {
                self.restore_reorder_ops(saved_reorder);
                return Err(error);
            }
        };
        #[cfg(exact_native)]
        if let Err(error) = self.check_dialog_commands(&ops, false) {
            self.restore_reorder_ops(saved_reorder);
            return Err(error);
        }
        let saved_reorder_owner = self.reorder_owner;
        let saved_reorder_session = self.reorder_session.clone();
        let saved_notes = self.notes.clone();
        let saved_renewed = self.renewed.clone();
        let mut live_undos = vec![self.prepare_live_times(&mut ops)];
        let mut axes = self.prepare_text_axes(&ops);
        let next_batch = self.batch + 1;
        let (language, direction) = self.document_facts();
        let shown = std::mem::take(&mut self.shown);
        let restore_pre_commit =
            |runner: &mut Self, undos: Vec<super::live_time::LiveUndo>, shown| {
                runner.abort_staged();
                for undo in undos.into_iter().rev() {
                    undo.restore(&mut runner.live_times);
                }
                runner.notes = saved_notes.clone();
                runner.renewed = saved_renewed.clone();
                runner.restore_reorder_ops(saved_reorder.clone());
                runner.reorder_owner = saved_reorder_owner;
                runner.reorder_session = saved_reorder_session.clone();
                runner.shown = shown;
            };
        #[cfg(test)]
        if let Err(error) = self.refusal_checkpoint("apply") {
            restore_pre_commit(self, live_undos, shown);
            return Err(error);
        }
        // A batch the host's check asks of is a document commit too, refused before it is kept.
        let reconcile = self.reorder_needs_reconcile(&ops);
        let check = self.tree_check_for(&ops);
        let receipt = if reconcile || check.is_some() {
            if let Err(e) =
                self.kernel
                    .begin_document_commit(0, next_batch, &ops, Some((&language, direction)))
            {
                restore_pre_commit(self, live_undos, shown);
                return Err(e.into());
            }
            let stage = self.cleanup_stage();
            let reconciled = match reconcile {
                true => self.reconcile_reorder(),
                false => Ok(Vec::new()),
            };
            let mut cleanup = match reconciled {
                Ok(cleanup) => cleanup,
                Err(error) => {
                    restore_pre_commit(self, live_undos, shown);
                    return Err(error);
                }
            };
            #[cfg(test)]
            if let Err(error) = self.refusal_checkpoint("reconcile_reorder") {
                restore_pre_commit(self, live_undos, shown);
                return Err(error);
            }
            if !cleanup.is_empty() {
                live_undos.push(self.prepare_live_times(&mut cleanup));
                let created = ops
                    .iter()
                    .filter_map(|op| match op {
                        exact_kernel::Op::CreateView { id, .. } => Some(*id),
                        _ => None,
                    })
                    .collect();
                axes = super::text_axes::AxesBefore::join(
                    axes,
                    self.prepare_text_axes(&cleanup),
                    &created,
                );
                if let Err(error) = self.stage_cleanup(stage, &cleanup) {
                    restore_pre_commit(self, live_undos, shown);
                    return Err(error.into());
                }
                ops.extend(cleanup);
            }
            if let Err(error) = self.check_tree(check, &[], &ops) {
                restore_pre_commit(self, live_undos, shown);
                return Err(error);
            }
            match self.kernel.finish_document_commit() {
                Ok(receipt) => receipt,
                Err(e) => {
                    restore_pre_commit(self, live_undos, shown);
                    return Err(e.into());
                }
            }
        } else {
            match self
                .kernel
                .apply_document(0, next_batch, &ops, Some((&language, direction)))
            {
                Ok(receipt) => receipt,
                Err(e) => {
                    restore_pre_commit(self, live_undos, shown);
                    return Err(e.into());
                }
            }
        };
        self.record_pairs(pairs);
        self.applied(ops, receipt, shown, axes, change, next_batch)
    }

    /// Put the tree back as it was before a refused staged commit.
    pub(super) fn abort_staged(&mut self) {
        #[cfg(test)]
        if self.keeps_refused_tree() {
            return;
        }
        self.kernel.abort_document_commit();
    }

    /// What follows a commit the kernel accepted as batch `batch`.
    fn applied(
        &mut self,
        ops: Vec<exact_kernel::Op>,
        mut receipt: CommitReceipt,
        mut shown: crate::instance::collection::shown::RowsShown,
        axes: Option<super::text_axes::AxesBefore>,
        change: Option<super::router::RouterChange>,
        batch: u64,
    ) -> Result<CommitReceipt, RunnerError> {
        self.batch = batch;
        shown.extend(std::mem::take(&mut self.shown));
        let renewed = self.settle_shown(shown, &mut receipt);
        self.tally(&ops, &receipt.touched);
        for note in std::mem::take(&mut self.notes) {
            self.log(note);
        }
        let arena = self.kernel.arena();
        receipt.renewed = renewed
            .into_iter()
            .filter_map(|view| arena.key_of(view))
            .collect();
        // Forget destroyed views once they outnumber the live ones (a
        // detached kernel holds none, and its runner asks for none).
        if !self.kernel.is_detached() && self.ids.remembered() > 2 * self.kernel.live_count() + 256
        {
            let kernel = &self.kernel;
            self.ids.retain(|view| kernel.node(view).is_some());
        }
        self.commit_router(change);
        self.retire_holds();
        self.settle_axes_tail(axes, receipt)
    }

    /// The font rows' presented values (LLP 1019 §13 D10), once the document's commit has
    /// stood. Nothing puts that commit back, so an error here says the turn is committed.
    pub(super) fn settle_axes_tail(
        &mut self,
        axes: Option<super::text_axes::AxesBefore>,
        mut receipt: CommitReceipt,
    ) -> Result<CommitReceipt, RunnerError> {
        if !receipt.renewed.is_empty() {
            self.kernel.record_renewed(receipt.epoch, &receipt.renewed);
        }
        match self.settle_text_axes(axes, &receipt) {
            Ok(Some(tail)) => take_tail(&mut receipt, tail),
            Ok(None) => {}
            Err(error) => {
                let error = Box::new(error);
                return Err(RunnerError::Committed { error });
            }
        }
        Ok(receipt)
    }
}

/// One receipt for a commit and the one that followed it in the same apply.
fn take_tail(receipt: &mut CommitReceipt, tail: CommitReceipt) {
    receipt.batch = tail.batch;
    receipt.epoch = tail.epoch;
    for key in tail.touched {
        if !receipt.created.contains(&key) && !receipt.touched.contains(&key) {
            receipt.touched.push(key);
        }
    }
    receipt.layout_invalidated |= tail.layout_invalidated;
}

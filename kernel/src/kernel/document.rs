//! Document inheritance and atomic application of a producer batch.
use super::*;
use crate::id::IdSet;

/// Pre-commit kernel state captured when a multi-phase document commit begins,
/// allowing `Kernel::abort_document_commit` to restore the tree atomically if
/// a later phase or post-phase step refuses.
pub(crate) struct DocumentRollback {
    pub(crate) arena: NodeArena,
    pub(crate) selectors: SelectorIndex,
}

impl std::fmt::Debug for DocumentRollback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DocumentRollback")
    }
}

/// What a staged commit is undone from: `awaiting` as it stood when the commit began, and
/// the arena and selector index as they stood before the first phase that wrote.
#[derive(Debug, Default)]
pub(crate) struct RollbackSlot {
    awaiting: Option<IdSet<NodeKey>>,
    captured: Option<Box<DocumentRollback>>,
}

impl RollbackSlot {
    fn begin(&mut self, awaiting: &IdSet<NodeKey>) {
        if self.awaiting.is_none() {
            self.awaiting = Some(awaiting.clone());
        }
    }

    /// Copy the tree once, before the first phase that writes.
    fn capture(&mut self, arena: &NodeArena, selectors: &SelectorIndex) {
        if self.captured.is_none() {
            self.captured = Some(Box::new(DocumentRollback {
                arena: arena.snapshot_for_rollback(),
                selectors: selectors.clone(),
            }));
        }
    }

    fn take_all(&mut self) -> (Option<IdSet<NodeKey>>, Option<Box<DocumentRollback>>) {
        (self.awaiting.take(), self.captured.take())
    }
}

/// A commit staged over several phases, with what undoes it.
#[derive(Debug)]
pub(crate) struct StagedCommit {
    pub(crate) commit: txn::DocumentCommit,
    rollback: RollbackSlot,
    /// The heights the host presented before the commit, which an abort gives back to the
    /// layout it rebuilds, as a one-phase refusal leaves them.
    presented: Vec<crate::PresentedHeight>,
}

impl StagedCommit {
    pub(crate) fn new(batch: u64, root_id: u32, epoch: u64) -> Self {
        Self {
            commit: txn::DocumentCommit::new(batch, root_id, epoch),
            rollback: RollbackSlot::default(),
            presented: Vec::new(),
        }
    }
}

/// How a kernel holds its staged commit: behind this table, which only
/// [`Kernel::begin_document_commit`] names. A product whose runner stages no commit links
/// that entry nowhere, and so links neither the copy a refusal is undone from nor its
/// release, and its kernel holds no rollback state (LLP 1172 P9).
pub(crate) trait Stage: std::fmt::Debug {
    fn staged(&mut self) -> &mut StagedCommit;
    fn into_staged(self: Box<Self>) -> StagedCommit;
    /// The tree as it stood before the commit's first phase that wrote, where one has.
    #[cfg(exact_native)]
    fn before(&self) -> Option<&NodeArena>;
}

impl Stage for StagedCommit {
    fn staged(&mut self) -> &mut StagedCommit {
        self
    }

    fn into_staged(self: Box<Self>) -> StagedCommit {
        *self
    }

    #[cfg(exact_native)]
    fn before(&self) -> Option<&NodeArena> {
        self.rollback.captured.as_deref().map(|c| &c.arena)
    }
}

impl Kernel {
    /// A kernel that keeps nothing: each batch is counted and answered with
    /// an empty receipt, and no node is created, checked or stored. For a
    /// render that writes its document from the runner's instance tree
    /// instead of from a kernel's nodes (LLP 1048.004), which checks what the
    /// kernel would have refused as it writes, and falls back to a kernel
    /// render when it finds one. Its runner reads no nodes back.
    pub fn detached() -> Self {
        let mut kernel = Self::with_monospace_on_demand();
        kernel.detached = true;
        kernel
    }

    /// Whether this kernel keeps nothing ([`Kernel::detached`]).
    pub fn is_detached(&self) -> bool {
        self.detached
    }

    /// Decode one EXWF frame and apply it.
    pub fn apply_frame(&mut self, bytes: &[u8]) -> Result<CommitReceipt, KernelError> {
        let frame = wire::decode(bytes)?;
        self.apply(frame.root_id, frame.batch, &frame.ops)
    }

    /// Apply ops in-process. Validation covers the whole batch before any write;
    /// a rejection leaves everything untouched.
    pub fn apply(
        &mut self,
        root_id: u32,
        batch: u64,
        ops: &[Op],
    ) -> Result<CommitReceipt, KernelError> {
        self.apply_document(root_id, batch, ops, None)
    }

    /// Apply a batch with its document language and direction. Authored CSS
    /// direction still wins; otherwise nodes inherit the document's direction.
    pub fn apply_document(
        &mut self,
        root_id: u32,
        batch: u64,
        ops: &[Op],
        language: Option<(&str, crate::Direction)>,
    ) -> Result<CommitReceipt, KernelError> {
        if self.document_commit.is_some() {
            return Err(KernelError::DocumentCommit(
                "a document commit is already active",
            ));
        }
        if self.detached {
            return Ok(CommitReceipt {
                batch,
                root_id,
                epoch: self.epoch,
                ..CommitReceipt::default()
            });
        }
        let new_language = language.filter(|(lang, _)| *lang != self.arena.document_language);
        let next_epoch = self.epoch + 1;
        let mut unmirrored = Unmirrored;
        let target = Target {
            arena: &mut self.arena,
            layout: match self.layout.as_deref_mut() {
                Some(layout) => layout,
                None => &mut unmirrored,
            },
            selectors: &mut self.selectors,
        };
        let receipt = match language {
            Some(language) => {
                txn::apply_document(target, ops, batch, root_id, next_epoch, Some(language))
            }
            None => txn::apply(target, ops, batch, root_id, next_epoch),
        }?;
        if let Some((lang, _)) = new_language {
            self.publish_language(lang.into());
        }
        Ok(self.publish_document_commit(receipt))
    }

    /// Begin one logical commit, resolving computed styles without publishing
    /// a receipt, epoch, region observation or timeline bindings. Callers may
    /// read computed nodes between phases, but must finish before presenting or
    /// laying out the tree. A rejected initial validation changes nothing.
    /// Only one commit may be active; ordinary apply calls are refused meanwhile.
    pub fn begin_document_commit(
        &mut self,
        root_id: u32,
        batch: u64,
        ops: &[Op],
        language: Option<(&str, crate::Direction)>,
    ) -> Result<(), KernelError> {
        if self.document_commit.is_some() {
            return Err(KernelError::DocumentCommit(
                "a document commit is already active",
            ));
        }
        let mut staged = Box::new(StagedCommit::new(batch, root_id, self.epoch + 1));
        if !self.detached {
            staged.rollback.begin(&self.awaiting);
        }
        staged.presented = (self.layout.as_deref())
            .and_then(LayoutMirror::tree_ref)
            .map_or_else(Vec::new, |tree| tree.height_samples(self.epoch));
        if let Err(err) = self.apply_document_phase(ops, language, &mut staged) {
            self.restore_document(&mut staged.rollback, &staged.presented);
            return Err(err);
        }
        self.document_commit = Some(staged);
        Ok(())
    }

    /// Put back what `rollback` holds: the awaiting set, and the tree if a phase wrote, its
    /// layout rebuilt with the heights the host had `presented`.
    fn restore_document(&mut self, rollback: &mut RollbackSlot, presented: &[PresentedHeight]) {
        let (awaiting, rollback) = rollback.take_all();
        if let Some(awaiting) = awaiting {
            self.awaiting = awaiting;
        }
        if let Some(rollback) = rollback {
            self.arena = rollback.arena;
            self.selectors = rollback.selectors;
            if self.layout.is_some() {
                self.layout = Some(Box::new(LayoutTree::rebuild(&mut self.arena)));
                if !presented.is_empty() {
                    engine(&mut self.layout).present_heights(&self.arena, presented);
                }
            }
            self.wide_changed();
        }
    }

    /// Abort an active multi-phase document commit, restoring the arena,
    /// selector index, awaiting set, and layout mirror to their pre-commit
    /// state. Returns `true` when an active commit was aborted.
    pub fn abort_document_commit(&mut self) -> bool {
        let Some(staged) = self.document_commit.take() else {
            return false;
        };
        let mut staged = staged.into_staged();
        self.restore_document(&mut staged.rollback, &staged.presented);
        true
    }

    /// Apply another phase and resolve its computed styles, preserving lifecycle
    /// identity from earlier phases. Each phase validates before its own writes.
    /// Any phase failure makes this commit unfinishable; the caller must call
    /// [`Kernel::abort_document_commit`] to restore the pre-commit arena,
    /// selectors, awaiting set, and layout mirror (or reset/re-snapshot if the
    /// commit is not aborted).
    pub fn continue_document_commit(&mut self, ops: &[Op]) -> Result<(), KernelError> {
        let mut held = self
            .document_commit
            .take()
            .ok_or(KernelError::DocumentCommit("no document commit is active"))?;
        let staged = held.staged();
        let result = if staged.commit.failed {
            Err(KernelError::DocumentCommit(
                "the active document commit failed; reset required",
            ))
        } else {
            self.apply_document_phase(ops, None, staged)
        };
        staged.commit.failed |= result.is_err();
        self.document_commit = Some(held);
        result
    }

    /// Finalize lifecycle facts once and publish one logical receipt and epoch.
    /// No intermediate phase enters receipt history, region observation or
    /// timeline resolution. Detached kernels retain their ordinary empty-receipt
    /// behavior, including unchanged epoch and no retained receipt history.
    pub fn finish_document_commit(&mut self) -> Result<CommitReceipt, KernelError> {
        let held = self
            .document_commit
            .as_mut()
            .ok_or(KernelError::DocumentCommit("no document commit is active"))?;
        if held.staged().commit.failed {
            return Err(KernelError::DocumentCommit(
                "the active document commit failed; reset required",
            ));
        }
        let held = self
            .document_commit
            .take()
            .expect("active commit checked above");
        let mut commit = held.into_staged().commit;
        if let Some(language) = commit.language.take() {
            self.publish_language(language.into());
        }
        let mut receipt = txn::finish_document(&mut self.arena, commit);
        if self.detached {
            receipt.epoch = self.epoch;
            return Ok(receipt);
        }
        if !self.awaiting.is_empty() {
            let arena = &self.arena;
            self.awaiting.retain(|key| arena.resolve(*key).is_some());
        }
        Ok(self.publish_document_commit(receipt))
    }

    fn apply_document_phase(
        &mut self,
        ops: &[Op],
        language: Option<(&str, crate::Direction)>,
        staged: &mut StagedCommit,
    ) -> Result<(), KernelError> {
        if self.detached {
            return Ok(());
        }
        let mutates = !ops.is_empty()
            || self.arena.root_font_size_next.is_some()
            || self.arena.display_scale_next.is_some()
            || self.arena.bold_text_next.is_some()
            || language.is_some();
        if !mutates {
            return Ok(());
        }
        // A phase that fails its validation wrote nothing and copies nothing.
        txn::staged::validated(&self.arena, ops)?;
        staged.rollback.capture(&self.arena, &self.selectors);
        let commit = &mut staged.commit;
        let mut unmirrored = Unmirrored;
        txn::continue_document(
            Target {
                arena: &mut self.arena,
                layout: match self.layout.as_deref_mut() {
                    Some(layout) => layout,
                    None => &mut unmirrored,
                },
                selectors: &mut self.selectors,
            },
            ops,
            language,
            commit,
        )?;
        if let Some((lang, _)) = language.filter(|(lang, _)| *lang != self.arena.document_language)
        {
            commit.language = Some(lang.into());
        }
        Ok(())
    }

    fn publish_language(&mut self, language: String) {
        self.arena.document_language = language;
        self.measurer.set_language(&self.arena.document_language);
    }

    fn publish_document_commit(&mut self, mut receipt: CommitReceipt) -> CommitReceipt {
        let changed = !receipt.created.is_empty()
            || !receipt.destroyed.is_empty()
            || !receipt.touched.is_empty();
        if changed {
            self.epoch = receipt.epoch;
        }
        // A row destroyed before it showed stops waiting; live generations
        // awaited during a multi-phase commit remain held.
        if !receipt.destroyed.is_empty() && !self.awaiting.is_empty() {
            let arena = &self.arena;
            self.awaiting.retain(|key| arena.resolve(*key).is_some());
        }
        receipt.epoch = self.epoch;
        // @ref LLP 1057.003 D4 — timeline names resolve against the tree
        // this commit left.
        receipt.timelines = crate::timeline::refresh(&mut self.arena, &receipt);
        if self.receipts.len() == RECEIPT_RING {
            if let Some(old) = self.receipts.pop_front() {
                self.publication.commit_floor = self.publication.commit_floor.max(old.epoch());
            }
        }
        if self
            .region
            .as_mut()
            .is_some_and(|r| !r.observe(&self.arena, &receipt))
        {
            self.region = None;
        }
        self.receipts.push_back(RetainedReceipt::new(&receipt));
        if changed {
            self.wide_changed();
        }
        receipt
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    struct Measurer(Rc<RefCell<Vec<String>>>);
    impl TextMeasurer for Measurer {
        fn measure(&mut self, request: &crate::TextMeasureRequest<'_>) -> crate::TextMetrics {
            MonospaceMeasurer::default().measure(request)
        }

        fn set_language(&mut self, language: &str) {
            self.0.borrow_mut().push(language.into());
        }
    }

    fn refuse_continuation(kernel: &mut Kernel) {
        let invalid = [Op::DestroyView { id: 9 }];
        assert!(matches!(
            kernel.continue_document_commit(&invalid),
            Err(KernelError::Apply(crate::ApplyError::UnknownView { .. }))
        ));
    }

    #[test]
    fn document_measurer_language_waits_for_finish() {
        for refused in [false, true] {
            let calls = Rc::new(RefCell::new(Vec::new()));
            let mut kernel = Kernel::new(Box::new(Measurer(calls.clone())));
            let language = Some(("ar", crate::Direction::Rtl));
            let untouched = || calls.borrow().is_empty();
            kernel.begin_document_commit(0, 1, &[], language).unwrap();
            assert!(untouched(), "language published during preparation");
            if refused {
                refuse_continuation(&mut kernel);
                assert!(untouched(), "a refused phase published language");
            } else {
                kernel.finish_document_commit().unwrap();
                assert_eq!(*calls.borrow(), ["ar"]);
            }
        }
    }

    #[test]
    fn document_measurer_language_survives_reset_after_refusal() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut kernel = Kernel::new(Box::new(Measurer(calls.clone())));
        let arabic = Some(("ar", crate::Direction::Rtl));
        kernel
            .apply_document(0, 1, &[], Some(("en", crate::Direction::Ltr)))
            .unwrap();
        kernel.begin_document_commit(0, 2, &[], arabic).unwrap();
        refuse_continuation(&mut kernel);
        assert_eq!(*calls.borrow(), ["en"]);
        kernel.reset();
        kernel.apply_document(0, 3, &[], arabic).unwrap();
        assert_eq!(*calls.borrow(), ["en", "ar"]);
    }

    #[test]
    fn multi_phase_document_abort_preserves_pre_phase_one_snapshot() {
        let mut kernel = Kernel::with_monospace();
        let seed = [
            Op::CreateView {
                id: 1,
                node_type: NodeType::View,
            },
            Op::AttachRoot { id: 1 },
        ];
        kernel.apply_document(0, 1, &seed, None).unwrap();
        let before = kernel.export(None).unwrap();

        // Phase 1 mutates the arena (creates node 2), Phase 2 mutates again (creates node 3),
        // then Phase 3 fails validation and the commit aborts: both Phase 1 and Phase 2 MUST
        // roll back completely to the pre-Phase-1 state.
        let p1 = [Op::CreateView {
            id: 2,
            node_type: NodeType::Text,
        }];
        let p2 = [Op::CreateView {
            id: 3,
            node_type: NodeType::Text,
        }];
        kernel.begin_document_commit(0, 2, &p1, None).unwrap();
        kernel.continue_document_commit(&p2).unwrap();
        refuse_continuation(&mut kernel);
        assert!(kernel.abort_document_commit());
        assert_eq!(kernel.export(None).unwrap(), before);
        assert!(kernel.node(2).is_none());
        assert!(kernel.node(3).is_none());

        // Empty initial phase followed by awaiting mutation and abort must also restore awaiting.
        let before_awaiting = kernel.awaiting.clone();
        kernel.begin_document_commit(0, 3, &[], None).unwrap();
        let waited = kernel.arena().key_of(1).unwrap();
        kernel.awaiting.insert(waited);
        assert!(kernel.abort_document_commit());
        assert_eq!(kernel.awaiting, before_awaiting);
    }
}

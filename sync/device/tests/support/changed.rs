use std::{cell::Cell, rc::Rc};

use exact_collection_api::{
    Ack, ApplyReply, Batch, Delta, DeltaEdit, Demand, Durability, Receipt, RecordEdit, Refusal,
    Resume, SourceState, Value,
};
use exact_store_api::Store;
use exact_sync_api::{Batch as SyncBatch, Commit, Edit, Head, Port, RowChanges, Stored};
use exact_sync_device::{CollectionPort, DevicePort, Error};

use crate::support::{CollectionOn, BINDING, LIMITS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    WriteHeadEveryBatch,
    NeverWriteHead,
    DropLastRepeatedDraftEdit,
    ReverseDraftEdits,
    OversizeAsApplied,
    StoreFaultAsRefused,
    KeepConfirmedAfterFailure,
    SkipPendingAtLoad,
    LoadRowsAtZero,
    CommitWithoutLoad,
    ApplyTwice,
    RelaxedAsStrict,
    SequenceNotAdvanced,
    AdvanceWithoutExpectedPosition,
    MergeWholeReply,
    OmitLoadedMark,
    OmitEmptyLoadedMark,
    DropDismissEdits,
    StrictAsRelaxed,
    KeptUnderPending,
    RefusalAsUnknown,
    LostAnswerAsFailed,
    HideOneRecordOverLimit,
}

pub struct Candidate<S> {
    device: DevicePort<Grant<S>>,
    change: Option<Change>,
    observed: Rc<GrantState>,
    head: Option<Head>,
}

#[derive(Default)]
struct GrantState {
    refusal: Cell<Option<Refusal>>,
    assume_empty: Cell<bool>,
    at_zero: Cell<bool>,
}

impl<S> Candidate<S> {
    pub fn new(collection: CollectionOn<S>, change: Option<Change>) -> Self {
        let observed = Rc::default();
        Self {
            device: DevicePort::new(
                Grant {
                    collection,
                    change,
                    observed: Rc::clone(&observed),
                },
                BINDING,
                LIMITS,
            ),
            change,
            observed,
            head: None,
        }
    }

    pub fn into_inner(self) -> CollectionOn<S> {
        self.device.into_inner().collection
    }
}

impl<S: Store> Port for Candidate<S> {
    type Error = Error;

    fn load(&mut self) -> Result<(Stored, bool), Error> {
        let loaded = self.device.load();
        let at_zero = self.observed.at_zero.take();
        let (mut stored, durable) = loaded?;
        if self.change == Some(Change::WriteHeadEveryBatch) {
            self.head.clone_from(&stored.head);
        }
        if at_zero {
            stored.position = 0;
        }
        Ok((stored, durable))
    }

    fn commit(&mut self, batch: &SyncBatch) -> Commit<Error> {
        let mut edited;
        let batch = match (self.change, &batch.confirmed) {
            (Some(Change::WriteHeadEveryBatch), _)
                if batch.head.is_none() && self.head.is_some() =>
            {
                edited = batch.clone();
                edited.head.clone_from(&self.head);
                &edited
            }
            (Some(Change::MergeWholeReply), RowChanges::Replace(rows)) => {
                edited = batch.clone();
                edited.confirmed = RowChanges::Edit(
                    rows.iter()
                        .map(|(key, row)| Edit {
                            key: key.clone(),
                            value: Some(row.clone()),
                        })
                        .collect(),
                );
                &edited
            }
            (Some(Change::DropDismissEdits), _) if batch.kept.values().any(Option::is_none) => {
                edited = batch.clone();
                edited.device_only.clear();
                &edited
            }
            _ => batch,
        };

        let result = self.device.commit(batch);
        let result = if self.change == Some(Change::CommitWithoutLoad)
            && result == Commit::Failed(Error::LoadRequired)
        {
            // Assume a new source without asking the store for its current state.
            self.observed.assume_empty.set(true);
            self.device.load().unwrap();
            self.observed.assume_empty.set(false);
            self.device.commit(batch)
        } else {
            result
        };
        if self.change == Some(Change::WriteHeadEveryBatch)
            && result == Commit::Applied
            && batch.head.is_some()
        {
            self.head.clone_from(&batch.head);
        }
        match (self.change, self.observed.refusal.take()) {
            (Some(Change::OversizeAsApplied), Some(Refusal::OversizeBatch(_))) => Commit::Applied,
            (Some(Change::StoreFaultAsRefused), Some(Refusal::Full)) => Commit::Refused,
            (Some(Change::KeepConfirmedAfterFailure), Some(Refusal::Full)) => {
                Commit::Failed(Error::Collection(Refusal::Full))
            }
            (
                Some(Change::RefusalAsUnknown),
                Some(Refusal::OversizeBatch(_) | Refusal::WrongKey),
            ) => Commit::Unknown,
            (
                Some(Change::LostAnswerAsFailed),
                Some(reason @ (Refusal::LostReply | Refusal::HostFailure)),
            ) => Commit::Failed(Error::Collection(reason)),
            _ => result,
        }
    }
}

struct Grant<S> {
    collection: CollectionOn<S>,
    change: Option<Change>,
    observed: Rc<GrantState>,
}

impl<S: Store> CollectionPort for Grant<S> {
    fn resume(&mut self) -> Result<Resume, Refusal> {
        if self.observed.assume_empty.get() {
            return Ok(Resume {
                head: 0,
                tokens: vec![],
                durable: false,
            });
        }
        let mut resume = self.collection.resume()?;
        if self.change == Some(Change::LoadRowsAtZero) && resume.tokens.is_empty() {
            // Route the zero-position load through the real window reader.
            self.observed.at_zero.set(true);
            resume.tokens = 1_u64.to_be_bytes().to_vec();
        }
        Ok(resume)
    }

    fn record(&self, name: &[u8]) -> Result<Option<Vec<u8>>, Refusal> {
        if self.observed.assume_empty.get() {
            return Ok(None);
        }
        self.collection.record(name)
    }

    fn records(
        &self,
        prefix: &[u8],
        limit: usize,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        if self.observed.assume_empty.get() {
            return Ok(());
        }
        let limit = match self.change {
            Some(Change::SkipPendingAtLoad) if prefix == [1] => return Ok(()),
            Some(Change::HideOneRecordOverLimit) => limit - 1,
            _ => limit,
        };
        self.collection.records(prefix, limit, visit)
    }

    fn open_window(&mut self, demand: Demand) -> Result<Receipt, Refusal> {
        self.collection.open_window(demand)
    }

    fn close_window(&mut self, lease: u64) -> Result<(), Refusal> {
        self.collection.close_window(lease)
    }

    fn apply_with_local(
        &mut self,
        batch: &Batch,
        records: &[RecordEdit<'_>],
        local: &[Delta],
    ) -> ApplyReply {
        let mut changed_batch;
        let changed_records: Vec<_>;
        let mut changed_local;
        let names;
        let mut batch = batch;
        let mut records = records;
        let mut local = local;
        match self.change {
            Some(Change::NeverWriteHead) => {
                changed_records = records
                    .iter()
                    .copied()
                    .filter(|record| record_name(record) != [0])
                    .collect();
                records = &changed_records;
            }
            Some(Change::KeptUnderPending) => {
                names = records
                    .iter()
                    .map(|record| {
                        let mut name = record_name(record).to_vec();
                        if name[0] == 2 {
                            name[0] = 1;
                        }
                        name
                    })
                    .collect::<Vec<_>>();
                changed_records = records
                    .iter()
                    .zip(&names)
                    .map(|(record, name)| match record {
                        RecordEdit::Put { value, .. } => RecordEdit::Put { name, value },
                        RecordEdit::Delete { .. } => RecordEdit::Delete { name },
                    })
                    .collect();
                records = &changed_records;
            }
            Some(Change::DropLastRepeatedDraftEdit) => {
                changed_local = local.to_vec();
                if let Some(index) = (1..local.len()).rev().find(|&index| {
                    local[..index]
                        .iter()
                        .any(|prior| draft_key(prior) == draft_key(&local[index]))
                }) {
                    changed_local.remove(index);
                }
                local = &changed_local;
            }
            Some(Change::ReverseDraftEdits) => {
                changed_local = local.to_vec();
                changed_local.reverse();
                local = &changed_local;
            }
            Some(Change::RelaxedAsStrict) => {
                changed_batch = batch.clone();
                changed_batch.durability = Durability::Strict;
                batch = &changed_batch;
            }
            Some(Change::StrictAsRelaxed) if local.is_empty() => {
                changed_batch = batch.clone();
                changed_batch.durability = Durability::Relaxed;
                batch = &changed_batch;
            }
            Some(Change::SequenceNotAdvanced) => {
                changed_batch = batch.clone();
                changed_batch.seq -= 1;
                batch = &changed_batch;
            }
            Some(Change::AdvanceWithoutExpectedPosition) => {
                changed_batch = batch.clone();
                if let SourceState::Advance(advance) = &mut changed_batch.state {
                    advance.expected = self.collection.resume().unwrap().tokens;
                }
                batch = &changed_batch;
            }
            Some(Change::OmitLoadedMark | Change::OmitEmptyLoadedMark) => {
                if self.change == Some(Change::OmitLoadedMark)
                    || !batch
                        .deltas
                        .iter()
                        .any(|delta| matches!(delta.edit, DeltaEdit::Put(_)))
                {
                    changed_batch = batch.clone();
                    changed_batch
                        .deltas
                        .retain(|delta| !matches!(delta.edit, DeltaEdit::Mark(_)));
                    batch = &changed_batch;
                }
            }
            _ => {}
        }
        let reply = self.collection.apply_with_local(batch, records, local);
        if self.change == Some(Change::ApplyTwice) {
            self.collection.apply_with_local(batch, records, local);
        }
        if let ApplyReply::Refused(reason) = &reply {
            self.observed.refusal.set(Some(reason.clone()));
            if self.change == Some(Change::KeepConfirmedAfterFailure) && *reason == Refusal::Full {
                // Keep the pre-fault sequence and keys usable while returning the actual fault
                // to the caller. The witnessed failing batch has no confirmed edits.
                assert!(batch.deltas.is_empty());
                return ApplyReply::Accepted(Ack {
                    seq: batch.seq - 1,
                    durability: batch.durability.clone(),
                    counts: Default::default(),
                });
            }
        }
        reply
    }
}

fn record_name<'a>(record: &RecordEdit<'a>) -> &'a [u8] {
    match record {
        RecordEdit::Put { name, .. } | RecordEdit::Delete { name } => name,
    }
}

fn draft_key(delta: &Delta) -> &Value {
    match &delta.edit {
        DeltaEdit::Put(row) => &row.fields[0],
        DeltaEdit::Remove(key) => &key[0],
        _ => unreachable!("draft edit must put or remove a row"),
    }
}

mod tests {
    use super::Change;
    use crate::{
        assert_boundary, check_commit_fates, check_empty_positive_position,
        check_generated_batches, check_pending_record_limit, check_preconditions,
        history::check_owner_histories,
    };
    use exact_store_api::MAX_BATCH_BYTES;

    #[test]
    #[should_panic(expected = "generated unexpected head write at seed 0 step 3")]
    fn seeded_head_on_every_batch() {
        check_generated_batches(Some(Change::WriteHeadEveryBatch));
    }

    #[test]
    #[should_panic(expected = "generated reopened form at seed 0 step 2")]
    fn seeded_head_never_written() {
        check_generated_batches(Some(Change::NeverWriteHead));
    }

    #[test]
    #[should_panic(expected = "owner draft rows at seed 0, step 5, Dismiss")]
    fn seeded_last_repeated_draft_edit_dropped() {
        check_owner_histories(Some(Change::DropLastRepeatedDraftEdit));
    }

    #[test]
    #[should_panic(expected = "generated draft rows at seed 0 step 6")]
    fn seeded_draft_edits_reversed() {
        check_generated_batches(Some(Change::ReverseDraftEdits));
    }

    #[test]
    #[should_panic(expected = "owner size/key refusal")]
    fn seeded_oversize_answered_applied() {
        assert_boundary(
            b"d".to_vec(),
            MAX_BATCH_BYTES - 142,
            false,
            Some(Change::OversizeAsApplied),
        );
    }

    #[test]
    #[should_panic(expected = "commit fate Failed")]
    fn seeded_store_fault_answered_refused() {
        check_commit_fates(Some(Change::StoreFaultAsRefused));
    }

    #[test]
    #[should_panic(expected = "whole replacement after Failed without reload")]
    fn seeded_confirmed_keys_usable_after_failed_commit() {
        check_commit_fates(Some(Change::KeepConfirmedAfterFailure));
    }

    #[test]
    #[should_panic(expected = "generated reopened form at seed 0 step 2")]
    fn seeded_pending_records_skipped_at_load() {
        check_generated_batches(Some(Change::SkipPendingAtLoad));
    }

    #[test]
    #[should_panic(expected = "collection calls loading position zero")]
    fn seeded_load_reads_rows_at_position_zero() {
        check_preconditions(Some(Change::LoadRowsAtZero));
    }

    #[test]
    #[should_panic(expected = "commit before a successful load")]
    fn seeded_commit_without_load() {
        check_preconditions(Some(Change::CommitWithoutLoad));
    }

    #[test]
    #[should_panic(expected = "generated collection calls at seed 0 step 0")]
    fn seeded_two_collection_calls() {
        check_generated_batches(Some(Change::ApplyTwice));
    }

    #[test]
    #[should_panic(expected = "generated collection durability at seed 0 step 0")]
    fn seeded_relaxed_batch_passed_as_strict() {
        check_generated_batches(Some(Change::RelaxedAsStrict));
    }

    #[test]
    #[should_panic(expected = "generated commit answer at seed 0 step 0")]
    fn seeded_sequence_not_advanced() {
        check_generated_batches(Some(Change::SequenceNotAdvanced));
    }

    #[test]
    #[should_panic(expected = "collection precondition StatePrecondition")]
    fn seeded_advance_ignores_expected_position() {
        check_preconditions(Some(Change::AdvanceWithoutExpectedPosition));
    }

    #[test]
    #[should_panic(expected = "generated reopened form at seed 0 step 4")]
    fn seeded_whole_reply_merged() {
        check_generated_batches(Some(Change::MergeWholeReply));
    }

    #[test]
    #[should_panic(expected = "generated reopened form at seed 0 step 3")]
    fn seeded_loaded_mark_omitted() {
        check_generated_batches(Some(Change::OmitLoadedMark));
    }

    #[test]
    #[should_panic(expected = "reopen after an empty first advance")]
    fn seeded_empty_loaded_mark_omitted() {
        check_empty_positive_position(Some(Change::OmitEmptyLoadedMark));
    }

    #[test]
    #[should_panic(expected = "owner draft rows at seed 0, step 5, Dismiss")]
    fn seeded_dismiss_drops_draft_edits() {
        check_owner_histories(Some(Change::DropDismissEdits));
    }

    #[test]
    #[should_panic(expected = "generated reopened form at seed 0 step 14")]
    fn seeded_kept_entry_under_pending_name() {
        check_generated_batches(Some(Change::KeptUnderPending));
    }

    #[test]
    #[should_panic(expected = "owner size/key refusal")]
    fn seeded_size_refusal_answered_unknown() {
        assert_boundary(
            b"d".to_vec(),
            MAX_BATCH_BYTES - 142,
            false,
            Some(Change::RefusalAsUnknown),
        );
    }

    #[test]
    #[should_panic(expected = "commit fate NotAppliedLost")]
    fn seeded_lost_answer_reported_failed() {
        check_commit_fates(Some(Change::LostAnswerAsFailed));
    }

    #[test]
    #[should_panic(expected = "pending record beyond the load limit")]
    fn seeded_one_pending_record_over_limit_ignored() {
        check_pending_record_limit(Some(Change::HideOneRecordOverLimit));
    }
}

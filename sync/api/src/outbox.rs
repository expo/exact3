use std::collections::{BTreeMap, VecDeque};

/// Stable logical operation identifier used for duplicate suppression and `Unknown` reconciliation
/// (LLP 1209.000 D1, LLP 1192 D1).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct LogicalOpId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutboxState {
    Pending,
    InFlight,
    /// Interrupted send or undecided commit: must be reconciled by `LogicalOpId`, never blindly retried.
    Unknown,
    Refused(u8),
    Settled,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutboxEntry {
    pub id: LogicalOpId,
    pub group: String,
    pub account_epoch: u64,
    pub payload: Vec<u8>,
    pub state: OutboxState,
}

/// Summary shown to the user before sign-out (LLP 1209.000 D1).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SignOutSummary {
    pub account_epoch: u64,
    pub pending_count: usize,
    pub unknown_count: usize,
    pub retained_groups: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutboxError {
    StaleAccountEpoch { active: u64, got: u64 },
    UnknownEntry(LogicalOpId),
    InvalidTransition(OutboxState),
    DuplicateLogicalId(LogicalOpId),
}

/// Per-group independent FIFO outbox queues with account-epoch fencing and logical-ID
/// `Unknown` reconciliation (LLP 1209.000 D1, LLP 1203.001 D4).
#[derive(Clone, Debug, Default)]
pub struct OutboxGroups {
    active_epoch: u64,
    /// Partitions keyed by `account_epoch`, each holding per-group FIFO queues.
    partitions: BTreeMap<u64, BTreeMap<String, VecDeque<OutboxEntry>>>,
}

impl OutboxGroups {
    pub fn new(account_epoch: u64) -> Self {
        Self {
            active_epoch: account_epoch,
            partitions: BTreeMap::new(),
        }
    }

    pub fn active_epoch(&self) -> u64 {
        self.active_epoch
    }

    pub fn enqueue(
        &mut self,
        account_epoch: u64,
        group: impl Into<String>,
        id: LogicalOpId,
        payload: Vec<u8>,
    ) -> Result<(), OutboxError> {
        self.check_epoch(account_epoch)?;
        let partition = self.partitions.entry(account_epoch).or_default();
        if partition
            .values()
            .any(|q| q.iter().any(|entry| entry.id == id))
        {
            return Err(OutboxError::DuplicateLogicalId(id));
        }
        let group = group.into();
        partition
            .entry(group.clone())
            .or_default()
            .push_back(OutboxEntry {
                id,
                group,
                account_epoch,
                payload,
                state: OutboxState::Pending,
            });
        Ok(())
    }

    /// Returns the head-of-line `Pending` entry for every independent group whose head is ready.
    /// A stalled (`InFlight` or `Unknown`) entry in one group never blocks another group.
    pub fn dispatchable(&self, account_epoch: u64) -> Result<Vec<LogicalOpId>, OutboxError> {
        self.check_epoch(account_epoch)?;
        let Some(partition) = self.partitions.get(&account_epoch) else {
            return Ok(Vec::new());
        };
        let mut ready = Vec::new();
        for queue in partition.values() {
            if let Some(head) = queue.front() {
                if head.state == OutboxState::Pending {
                    ready.push(head.id);
                }
            }
        }
        Ok(ready)
    }

    pub fn mark_in_flight(
        &mut self,
        account_epoch: u64,
        id: LogicalOpId,
    ) -> Result<(), OutboxError> {
        self.check_epoch(account_epoch)?;
        let entry = self.entry_mut(account_epoch, id)?;
        if entry.state != OutboxState::Pending {
            return Err(OutboxError::InvalidTransition(entry.state));
        }
        entry.state = OutboxState::InFlight;
        Ok(())
    }

    /// Orderly suspension or interrupted transport marks in-flight operations `Unknown`.
    pub fn mark_unknown(&mut self, account_epoch: u64, id: LogicalOpId) -> Result<(), OutboxError> {
        self.check_epoch(account_epoch)?;
        let entry = self.entry_mut(account_epoch, id)?;
        if entry.state != OutboxState::InFlight {
            return Err(OutboxError::InvalidTransition(entry.state));
        }
        entry.state = OutboxState::Unknown;
        Ok(())
    }

    /// Reconciles an `Unknown` or `InFlight` operation by logical ID (LLP 1192 D1).
    pub fn reconcile_by_logical_id(
        &mut self,
        account_epoch: u64,
        id: LogicalOpId,
        server_applied: bool,
    ) -> Result<OutboxState, OutboxError> {
        self.check_epoch(account_epoch)?;
        let entry = self.entry_mut(account_epoch, id)?;
        if !matches!(entry.state, OutboxState::Unknown | OutboxState::InFlight) {
            return Err(OutboxError::InvalidTransition(entry.state));
        }
        entry.state = if server_applied {
            OutboxState::Settled
        } else {
            OutboxState::Pending
        };
        let state = entry.state;
        if state == OutboxState::Settled {
            self.prune_settled(account_epoch);
        }
        Ok(state)
    }

    pub fn sign_out_summary(&self, account_epoch: u64) -> SignOutSummary {
        let mut pending_count = 0;
        let mut unknown_count = 0;
        let mut retained_groups = Vec::new();
        if let Some(partition) = self.partitions.get(&account_epoch) {
            for (group, queue) in partition {
                let mut group_has_unsent = false;
                for entry in queue {
                    match entry.state {
                        OutboxState::Pending | OutboxState::InFlight => {
                            pending_count += 1;
                            group_has_unsent = true;
                        }
                        OutboxState::Unknown => {
                            unknown_count += 1;
                            group_has_unsent = true;
                        }
                        OutboxState::Refused(_) | OutboxState::Settled => {}
                    }
                }
                if group_has_unsent {
                    retained_groups.push(group.clone());
                }
            }
        }
        SignOutSummary {
            account_epoch,
            pending_count,
            unknown_count,
            retained_groups,
        }
    }

    /// Advances `active_epoch` on sign-out. Retains the retired account's isolated partition on
    /// disk unless `discard_pending` is explicitly confirmed by the user (LLP 1209.000 D1).
    pub fn sign_out(&mut self, next_epoch: u64, discard_pending: bool) -> SignOutSummary {
        let old_epoch = self.active_epoch;
        let summary = self.sign_out_summary(old_epoch);
        if discard_pending {
            self.partitions.remove(&old_epoch);
        } else if let Some(partition) = self.partitions.get_mut(&old_epoch) {
            for queue in partition.values_mut() {
                for entry in queue.iter_mut() {
                    if entry.state == OutboxState::InFlight {
                        entry.state = OutboxState::Unknown;
                    }
                }
            }
        }
        self.active_epoch = next_epoch;
        summary
    }

    fn check_epoch(&self, epoch: u64) -> Result<(), OutboxError> {
        if epoch != self.active_epoch {
            return Err(OutboxError::StaleAccountEpoch {
                active: self.active_epoch,
                got: epoch,
            });
        }
        Ok(())
    }

    fn entry_mut(
        &mut self,
        account_epoch: u64,
        id: LogicalOpId,
    ) -> Result<&mut OutboxEntry, OutboxError> {
        let partition = self
            .partitions
            .get_mut(&account_epoch)
            .ok_or(OutboxError::UnknownEntry(id))?;
        for queue in partition.values_mut() {
            if let Some(entry) = queue.iter_mut().find(|e| e.id == id) {
                return Ok(entry);
            }
        }
        Err(OutboxError::UnknownEntry(id))
    }

    fn prune_settled(&mut self, account_epoch: u64) {
        if let Some(partition) = self.partitions.get_mut(&account_epoch) {
            for queue in partition.values_mut() {
                while queue
                    .front()
                    .is_some_and(|e| e.state == OutboxState::Settled)
                {
                    queue.pop_front();
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "outbox_tests.rs"]
mod tests;

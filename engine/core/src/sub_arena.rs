//! Opt-in quota- and capability-isolated sub-arenas inside a host `CoreSession`
//! (`LLP 1210.000` D1–D2, `LLP 1222.000` D1). Adds zero bytes to `CoreSession` when unused (`P9`).

use crate::{CoreFault, CoreSession, CoreVerdict, SlotId, Turn};
use alloc::{collections::BTreeMap, vec::Vec};

/// Stable identity of an isolated sub-arena anchored inside a host `CoreSession`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SubArenaId(pub u32);

impl SubArenaId {
    /// The host application's own root arena.
    pub const HOST: Self = Self(0);
}

/// Disjoint trust profile separating first-party server UI (`X3RS`) from
/// untrusted streamed widgets (`X3WD`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubArenaProfile {
    FirstParty,
    Sandboxed,
}

/// Per-sub-arena slot and live string-byte ceilings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubArenaQuota {
    pub max_slots: u32,
    pub max_bytes: usize,
}

impl SubArenaQuota {
    pub const SANDBOXED_DEFAULT: Self = Self {
        max_slots: 512,
        max_bytes: 262_144,
    };
    pub const FIRST_PARTY_DEFAULT: Self = Self {
        max_slots: 4_096,
        max_bytes: 2_097_152,
    };
}

/// Aggregate live + ack-quarantined slot ceiling across all `Sandboxed` widgets
/// in one host `CoreSession` (`LLP 1210.000` D2.1).
pub const SANDBOXED_AGGREGATE_MAX_SLOTS: u32 = 8_192;

/// Number of consecutive unblessed boot/mount attempts before quarantining a widget.
pub const POISON_PILL_MAX_UNBLESSED: u8 = 2;

/// Number of tracked string byte slots per `SlotId`: index `0` is primary text,
/// indices `1..=13` correspond to `StringProperty as u8` (`0..13`).
const LIVE_BYTE_FIELDS: usize = 14;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PoisonState {
    pub unblessed_attempts: u8,
    pub quarantined: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SlotUsage {
    owner: SubArenaId,
    lengths: [u32; LIVE_BYTE_FIELDS],
}

impl SlotUsage {
    fn total_bytes(&self) -> usize {
        self.lengths.iter().map(|&n| n as usize).sum()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ArenaEntry {
    incarnation: u64,
    profile: SubArenaProfile,
    quota: SubArenaQuota,
    live_slots: u32,
    quarantined_slots: u32,
    bytes_used: usize,
    slots: Vec<SlotId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct QuarantinedBatch {
    removed_epoch: u64,
    arena: SubArenaId,
    incarnation: u64,
    profile: SubArenaProfile,
    count: u32,
}

enum SubArenaUndo {
    SlotAllocated {
        arena: SubArenaId,
        slot: SlotId,
        bytes: usize,
    },
    BytesChanged {
        arena: SubArenaId,
        slot: SlotId,
        field_idx: usize,
        prev_len: u32,
        new_len: u32,
    },
    SlotRemoved {
        arena: SubArenaId,
        incarnation: u64,
        slot: SlotId,
        usage: SlotUsage,
        quarantined_epoch: Option<u64>,
    },
    QuotaChanged {
        arena: SubArenaId,
        prev_quota: SubArenaQuota,
    },
}

/// Maximum retained poison-pill entries per session before pruning blessed records (`LLP 1222.000`).
pub const MAX_POISON_ENTRIES: usize = 1_024;

/// Session-side table enforcing `SubArenaId` isolation, live-byte quotas, transactional
/// rollback, ack-quarantine reclamation, and write-ahead poison-pill quarantine.
#[derive(Default)]
pub struct SubArenaTable {
    next_incarnation: u64,
    arenas: BTreeMap<SubArenaId, ArenaEntry>,
    slot_usage: BTreeMap<(u32, u32), SlotUsage>,
    quarantined: Vec<QuarantinedBatch>,
    aggregate_sandboxed_slots: u32,
    poison: BTreeMap<(u64, u64), PoisonState>,
}

impl SubArenaTable {
    pub fn register(
        &mut self,
        id: SubArenaId,
        profile: SubArenaProfile,
        quota: SubArenaQuota,
    ) -> Result<(), CoreFault> {
        if id == SubArenaId::HOST || self.arenas.contains_key(&id) {
            return Err(CoreFault::StaleScope);
        }
        self.next_incarnation = self.next_incarnation.saturating_add(1);
        self.arenas.insert(
            id,
            ArenaEntry {
                incarnation: self.next_incarnation,
                profile,
                quota,
                live_slots: 0,
                quarantined_slots: 0,
                bytes_used: 0,
                slots: Vec::new(),
            },
        );
        Ok(())
    }

    /// Update the quota for an already-registered sub-arena on remount (`LLP 1222.000`).
    /// Refuses cross-profile updates and refuses tightening below current live usage.
    pub fn update_quota(
        &mut self,
        id: SubArenaId,
        expected_profile: SubArenaProfile,
        quota: SubArenaQuota,
    ) -> Result<(), CoreFault> {
        let Some(entry) = self.arenas.get_mut(&id) else {
            return Err(CoreFault::StaleScope);
        };
        if entry.profile != expected_profile {
            return Err(CoreFault::StaleScope);
        }
        if entry.live_slots > quota.max_slots || entry.bytes_used > quota.max_bytes {
            return Err(CoreFault::BudgetExceeded);
        }
        entry.quota = quota;
        Ok(())
    }

    /// Remove an empty arena entry while preserving any unacknowledged quarantine
    /// tuples for accurate `aggregate_sandboxed_slots` debit on `advance_ack`.
    pub fn unregister(&mut self, id: SubArenaId) -> Result<(), CoreFault> {
        let Some(entry) = self.arenas.get(&id) else {
            return Ok(());
        };
        if entry.live_slots != 0 {
            return Err(CoreFault::StaleScope);
        }
        self.arenas.remove(&id);
        Ok(())
    }

    pub fn profile(&self, id: SubArenaId) -> Option<SubArenaProfile> {
        self.arenas.get(&id).map(|e| e.profile)
    }

    pub fn owner_of(&self, id: SlotId) -> Option<SubArenaId> {
        self.slot_usage
            .get(&(id.slot, id.generation))
            .map(|u| u.owner)
    }

    pub fn live_slots(&self, id: SubArenaId) -> u32 {
        self.arenas.get(&id).map_or(0, |e| e.live_slots)
    }

    pub fn bytes_used(&self, id: SubArenaId) -> usize {
        self.arenas.get(&id).map_or(0, |e| e.bytes_used)
    }

    pub fn aggregate_sandboxed_slots(&self) -> u32 {
        self.aggregate_sandboxed_slots
    }

    fn ensure_poison_capacity(&mut self, key: (u64, u64)) {
        if self.poison.contains_key(&key) || self.poison.len() < MAX_POISON_ENTRIES {
            return;
        }
        self.poison
            .retain(|_, st| st.quarantined || st.unblessed_attempts > 0);
        if self.poison.len() < MAX_POISON_ENTRIES {
            return;
        }
        if let Some(evict_key) = self
            .poison
            .iter()
            .find_map(|(&k, st)| (!st.quarantined).then_some(k))
            .or_else(|| self.poison.keys().next().copied())
        {
            self.poison.remove(&evict_key);
        }
    }

    /// Write-ahead attempt mark persisted before decode/mount (`LLP 1210.000` D2.3).
    /// Returns `Err(CoreFault::StaleScope)` if already quarantined.
    pub fn begin_widget_attempt(
        &mut self,
        message_id: u64,
        widget_hash: u64,
    ) -> Result<PoisonState, CoreFault> {
        self.ensure_poison_capacity((message_id, widget_hash));
        let entry = self.poison.entry((message_id, widget_hash)).or_default();
        if entry.quarantined {
            return Err(CoreFault::StaleScope);
        }
        entry.unblessed_attempts = entry.unblessed_attempts.saturating_add(1);
        if entry.unblessed_attempts > POISON_PILL_MAX_UNBLESSED {
            entry.quarantined = true;
            return Err(CoreFault::StaleScope);
        }
        Ok(*entry)
    }

    /// Bless a widget after post-frame `acknowledge`, resetting its failure streak.
    pub fn bless_widget(&mut self, message_id: u64, widget_hash: u64) {
        if let Some(entry) = self.poison.get_mut(&(message_id, widget_hash)) {
            if !entry.quarantined {
                entry.unblessed_attempts = 0;
            }
        }
    }

    /// Immediately quarantine a widget after a caught decode/quota/layout refusal.
    pub fn quarantine_widget(&mut self, message_id: u64, widget_hash: u64) {
        self.ensure_poison_capacity((message_id, widget_hash));
        let entry = self.poison.entry((message_id, widget_hash)).or_default();
        entry.quarantined = true;
    }

    pub fn is_quarantined(&self, message_id: u64, widget_hash: u64) -> bool {
        self.poison
            .get(&(message_id, widget_hash))
            .is_some_and(|s| s.quarantined || s.unblessed_attempts >= POISON_PILL_MAX_UNBLESSED)
    }

    /// Execute one atomic `CoreSession::turn()` scoped to `arena` and `expected_profile`.
    /// Any turn or quota fault rolls back both `CoreSession` and `SubArenaTable`.
    pub fn run_turn<T>(
        &mut self,
        session: &mut CoreSession,
        arena: SubArenaId,
        expected_profile: SubArenaProfile,
        action: impl FnOnce(&mut SubArenaTurn<'_, '_>) -> Result<T, CoreFault>,
    ) -> Result<T, CoreVerdict> {
        let Some(entry) = self.arenas.get(&arena) else {
            return Err(CoreVerdict::Refused(crate::RefusalCause::Fault(
                CoreFault::StaleScope,
            )));
        };
        if entry.profile != expected_profile {
            return Err(CoreVerdict::Refused(crate::RefusalCause::Fault(
                CoreFault::StaleScope,
            )));
        }
        let next_epoch = session.reader().epoch().saturating_add(1);
        let mut undo = Vec::new();
        let result = session.turn(|turn| {
            let mut scoped = SubArenaTurn {
                table: self,
                turn,
                arena,
                next_epoch,
                undo: &mut undo,
            };
            action(&mut scoped)
        });
        if result.is_err() {
            self.rollback(undo);
        }
        self.debug_assert_ledger_consistent();
        result
    }

    /// Release ack-quarantined slot counts once the host acknowledges `epoch`.
    pub fn advance_ack(&mut self, epoch: u64) {
        let mut remaining = Vec::new();
        for batch in core::mem::take(&mut self.quarantined) {
            if batch.removed_epoch <= epoch {
                if let Some(entry) = self.arenas.get_mut(&batch.arena) {
                    if entry.incarnation == batch.incarnation {
                        entry.quarantined_slots =
                            entry.quarantined_slots.saturating_sub(batch.count);
                    }
                }
                if batch.profile == SubArenaProfile::Sandboxed {
                    self.aggregate_sandboxed_slots =
                        self.aggregate_sandboxed_slots.saturating_sub(batch.count);
                }
            } else {
                remaining.push(batch);
            }
        }
        self.quarantined = remaining;
    }

    /// Unmount every live slot owned by `arena` inside one atomic turn (for list eviction).
    pub fn evict(
        &mut self,
        session: &mut CoreSession,
        arena: SubArenaId,
    ) -> Result<(), CoreVerdict> {
        let Some(profile) = self.arenas.get(&arena).map(|e| e.profile) else {
            return Ok(());
        };
        self.evict_checked(session, arena, profile)
    }

    /// Profile-checked eviction: refuses with `CoreFault::StaleScope` if `arena` is owned
    /// by a different profile (`LLP 1222.000` D1).
    pub fn evict_checked(
        &mut self,
        session: &mut CoreSession,
        arena: SubArenaId,
        expected_profile: SubArenaProfile,
    ) -> Result<(), CoreVerdict> {
        let Some(entry) = self.arenas.get(&arena) else {
            return Ok(());
        };
        if entry.profile != expected_profile {
            return Err(CoreVerdict::Refused(crate::RefusalCause::Fault(
                CoreFault::StaleScope,
            )));
        }
        let ids = entry.slots.clone();
        if ids.is_empty() {
            return Ok(());
        }
        self.run_turn(session, arena, expected_profile, |t| {
            for id in ids {
                t.remove(id)?;
            }
            Ok(())
        })?;
        debug_assert_eq!(self.bytes_used(arena), 0);
        Ok(())
    }

    fn rollback(&mut self, mut undo: Vec<SubArenaUndo>) {
        while let Some(step) = undo.pop() {
            match step {
                SubArenaUndo::SlotAllocated { arena, slot, bytes } => {
                    self.slot_usage.remove(&(slot.slot, slot.generation));
                    if let Some(entry) = self.arenas.get_mut(&arena) {
                        entry.live_slots = entry.live_slots.saturating_sub(1);
                        entry.bytes_used = entry.bytes_used.saturating_sub(bytes);
                        if let Some(pos) = entry.slots.iter().rposition(|&s| s == slot) {
                            entry.slots.swap_remove(pos);
                        }
                        if entry.profile == SubArenaProfile::Sandboxed {
                            self.aggregate_sandboxed_slots =
                                self.aggregate_sandboxed_slots.saturating_sub(1);
                        }
                    }
                }
                SubArenaUndo::BytesChanged {
                    arena,
                    slot,
                    field_idx,
                    prev_len,
                    new_len,
                } => {
                    if let Some(usage) = self.slot_usage.get_mut(&(slot.slot, slot.generation)) {
                        usage.lengths[field_idx] = prev_len;
                    }
                    if let Some(entry) = self.arenas.get_mut(&arena) {
                        entry.bytes_used = entry
                            .bytes_used
                            .saturating_sub(new_len as usize)
                            .saturating_add(prev_len as usize);
                    }
                }
                SubArenaUndo::SlotRemoved {
                    arena,
                    incarnation,
                    slot,
                    usage,
                    quarantined_epoch,
                } => {
                    let restored_bytes = usage.total_bytes();
                    self.slot_usage.insert((slot.slot, slot.generation), usage);
                    if let Some(entry) = self.arenas.get_mut(&arena) {
                        entry.live_slots = entry.live_slots.saturating_add(1);
                        entry.bytes_used = entry.bytes_used.saturating_add(restored_bytes);
                        entry.slots.push(slot);
                        if let Some(epoch) = quarantined_epoch {
                            entry.quarantined_slots = entry.quarantined_slots.saturating_sub(1);
                            if let Some(pos) = self.quarantined.iter().rposition(|b| {
                                b.removed_epoch == epoch
                                    && b.arena == arena
                                    && b.incarnation == incarnation
                            }) {
                                self.quarantined.remove(pos);
                            }
                        } else if entry.profile == SubArenaProfile::Sandboxed {
                            self.aggregate_sandboxed_slots =
                                self.aggregate_sandboxed_slots.saturating_add(1);
                        }
                    }
                }
                SubArenaUndo::QuotaChanged { arena, prev_quota } => {
                    if let Some(entry) = self.arenas.get_mut(&arena) {
                        entry.quota = prev_quota;
                    }
                }
            }
        }
    }

    fn debug_assert_ledger_consistent(&self) {
        #[cfg(debug_assertions)]
        {
            for (&arena, entry) in &self.arenas {
                let sum: usize = self
                    .slot_usage
                    .values()
                    .filter(|u| u.owner == arena)
                    .map(SlotUsage::total_bytes)
                    .sum();
                debug_assert_eq!(entry.bytes_used, sum);
                debug_assert_eq!(entry.live_slots as usize, entry.slots.len());
            }
        }
    }
}

/// Scoped turn handle enforcing `SubArenaId` ownership and live-byte quotas on every operation.
pub struct SubArenaTurn<'a, 'b> {
    table: &'a mut SubArenaTable,
    turn: &'a mut Turn<'b>,
    arena: SubArenaId,
    next_epoch: u64,
    undo: &'a mut Vec<SubArenaUndo>,
}

impl<'a, 'b> SubArenaTurn<'a, 'b> {
    pub fn arena(&self) -> SubArenaId {
        self.arena
    }

    fn check_replace_bytes(
        &mut self,
        id: SlotId,
        field_idx: usize,
        new_len: usize,
    ) -> Result<(u32, u32, usize), CoreFault> {
        let usage = self
            .table
            .slot_usage
            .get(&(id.slot, id.generation))
            .ok_or(CoreFault::StaleScope)?;
        if usage.owner != self.arena {
            return Err(CoreFault::StaleScope);
        }
        let new_u32 = u32::try_from(new_len).map_err(|_| CoreFault::BudgetExceeded)?;
        let prev_u32 = usage.lengths[field_idx];
        let entry = self
            .table
            .arenas
            .get(&self.arena)
            .ok_or(CoreFault::StaleScope)?;
        let next = entry
            .bytes_used
            .checked_sub(prev_u32 as usize)
            .and_then(|v| v.checked_add(new_len))
            .ok_or(CoreFault::BudgetExceeded)?;
        if next > entry.quota.max_bytes {
            return Err(CoreFault::BudgetExceeded);
        }
        self.undo.try_reserve(1)?;
        Ok((prev_u32, new_u32, next))
    }

    fn record_replace_bytes(
        &mut self,
        id: SlotId,
        field_idx: usize,
        prev_len: u32,
        new_len: u32,
        next_total: usize,
    ) {
        if let Some(usage) = self.table.slot_usage.get_mut(&(id.slot, id.generation)) {
            usage.lengths[field_idx] = new_len;
        }
        if let Some(entry) = self.table.arenas.get_mut(&self.arena) {
            entry.bytes_used = next_total;
        }
        self.undo.push(SubArenaUndo::BytesChanged {
            arena: self.arena,
            slot: id,
            field_idx,
            prev_len,
            new_len,
        });
    }

    pub fn set_quota(&mut self, quota: SubArenaQuota) -> Result<(), CoreFault> {
        let entry = self
            .table
            .arenas
            .get(&self.arena)
            .ok_or(CoreFault::StaleScope)?;
        if entry.quota == quota {
            return Ok(());
        }
        if entry.live_slots > quota.max_slots || entry.bytes_used > quota.max_bytes {
            return Err(CoreFault::BudgetExceeded);
        }
        let prev_quota = entry.quota;
        self.undo.try_reserve(1)?;
        if let Some(entry) = self.table.arenas.get_mut(&self.arena) {
            entry.quota = quota;
        }
        self.undo.push(SubArenaUndo::QuotaChanged {
            arena: self.arena,
            prev_quota,
        });
        Ok(())
    }

    pub fn create_text(&mut self, text: &str) -> Result<SlotId, CoreFault> {
        let bytes = text.len();
        let bytes_u32 = u32::try_from(bytes).map_err(|_| CoreFault::BudgetExceeded)?;
        let entry = self
            .table
            .arenas
            .get(&self.arena)
            .ok_or(CoreFault::StaleScope)?;
        if entry.live_slots >= entry.quota.max_slots {
            return Err(CoreFault::BudgetExceeded);
        }
        if entry.bytes_used.saturating_add(bytes) > entry.quota.max_bytes {
            return Err(CoreFault::BudgetExceeded);
        }
        if entry.profile == SubArenaProfile::Sandboxed
            && self.table.aggregate_sandboxed_slots >= SANDBOXED_AGGREGATE_MAX_SLOTS
        {
            return Err(CoreFault::BudgetExceeded);
        }
        self.undo.try_reserve(1)?;
        let id = self.turn.create_text(text)?;
        let entry = self
            .table
            .arenas
            .get_mut(&self.arena)
            .ok_or(CoreFault::StaleScope)?;
        entry.live_slots += 1;
        entry.bytes_used += bytes;
        entry.slots.push(id);
        if entry.profile == SubArenaProfile::Sandboxed {
            self.table.aggregate_sandboxed_slots += 1;
        }
        let mut lengths = [0u32; LIVE_BYTE_FIELDS];
        lengths[0] = bytes_u32;
        self.table.slot_usage.insert(
            (id.slot, id.generation),
            SlotUsage {
                owner: self.arena,
                lengths,
            },
        );
        self.undo.push(SubArenaUndo::SlotAllocated {
            arena: self.arena,
            slot: id,
            bytes,
        });
        Ok(id)
    }

    pub fn set_text(&mut self, id: SlotId, text: &str) -> Result<(), CoreFault> {
        let (prev_len, new_len, next) = self.check_replace_bytes(id, 0, text.len())?;
        self.turn.set_text(id, text)?;
        self.record_replace_bytes(id, 0, prev_len, new_len, next);
        Ok(())
    }

    pub fn set_string_property(
        &mut self,
        id: SlotId,
        kind: crate::scene_delta::StringProperty,
        value: &str,
    ) -> Result<(), CoreFault> {
        let field_idx = 1 + (kind as usize);
        let (prev_len, new_len, next) = self.check_replace_bytes(id, field_idx, value.len())?;
        self.turn.set_string_property(id, kind, value)?;
        self.record_replace_bytes(id, field_idx, prev_len, new_len, next);
        Ok(())
    }

    pub fn clear_string_property(
        &mut self,
        id: SlotId,
        kind: crate::scene_delta::StringProperty,
    ) -> Result<(), CoreFault> {
        let field_idx = 1 + (kind as usize);
        let (prev_len, new_len, next) = self.check_replace_bytes(id, field_idx, 0)?;
        self.turn.clear_string_property(id, kind)?;
        self.record_replace_bytes(id, field_idx, prev_len, new_len, next);
        Ok(())
    }

    pub fn set_role(&mut self, id: SlotId, role: Option<u32>) -> Result<(), CoreFault> {
        if self.table.owner_of(id) != Some(self.arena) {
            return Err(CoreFault::StaleScope);
        }
        self.turn.set_role(id, role)
    }

    pub fn remove(&mut self, id: SlotId) -> Result<(), CoreFault> {
        if self.table.owner_of(id) != Some(self.arena) {
            return Err(CoreFault::StaleScope);
        }
        self.undo.try_reserve(1)?;
        let was_visible = self.turn.is_slot_published(id);
        self.turn.remove(id)?;
        let usage = self
            .table
            .slot_usage
            .remove(&(id.slot, id.generation))
            .ok_or(CoreFault::StaleScope)?;
        let refunded_bytes = usage.total_bytes();
        let quarantined_epoch = if was_visible {
            Some(self.next_epoch)
        } else {
            None
        };
        let mut incarnation = 0u64;
        if let Some(entry) = self.table.arenas.get_mut(&self.arena) {
            incarnation = entry.incarnation;
            entry.live_slots = entry.live_slots.saturating_sub(1);
            entry.bytes_used = entry.bytes_used.saturating_sub(refunded_bytes);
            if let Some(pos) = entry.slots.iter().rposition(|&s| s == id) {
                entry.slots.swap_remove(pos);
            }
            if let Some(epoch) = quarantined_epoch {
                entry.quarantined_slots += 1;
                self.table.quarantined.push(QuarantinedBatch {
                    removed_epoch: epoch,
                    arena: self.arena,
                    incarnation,
                    profile: entry.profile,
                    count: 1,
                });
            } else if entry.profile == SubArenaProfile::Sandboxed {
                self.table.aggregate_sandboxed_slots =
                    self.table.aggregate_sandboxed_slots.saturating_sub(1);
            }
        }
        self.undo.push(SubArenaUndo::SlotRemoved {
            arena: self.arena,
            incarnation,
            slot: id,
            usage,
            quarantined_epoch,
        });
        Ok(())
    }
}

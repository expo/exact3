//! Opt-in quota- and capability-isolated sub-arenas inside a host `CoreSession`
//! (`LLP 1210.000` D1–D2). Adds zero bytes to `CoreSession` when unused (`P9`).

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

/// Per-sub-arena slot and string/decoded-byte ceilings.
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PoisonState {
    pub unblessed_attempts: u8,
    pub quarantined: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ArenaEntry {
    profile: SubArenaProfile,
    quota: SubArenaQuota,
    live_slots: u32,
    quarantined_slots: u32,
    bytes_used: usize,
    slots: Vec<SlotId>,
}

enum SubArenaUndo {
    SlotAllocated {
        arena: SubArenaId,
        slot: SlotId,
        bytes: usize,
    },
    BytesCharged {
        arena: SubArenaId,
        bytes: usize,
    },
    SlotRemoved {
        arena: SubArenaId,
        slot: SlotId,
        quarantined_epoch: Option<u64>,
    },
}

/// Session-side table enforcing `SubArenaId` isolation, quotas, transactional
/// rollback, ack-quarantine reclamation, and write-ahead poison-pill quarantine.
#[derive(Default)]
pub struct SubArenaTable {
    arenas: BTreeMap<SubArenaId, ArenaEntry>,
    slot_owner: BTreeMap<u32, SubArenaId>,
    quarantined: Vec<(u64, SubArenaId, u32)>,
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
        self.arenas.insert(
            id,
            ArenaEntry {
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

    pub fn profile(&self, id: SubArenaId) -> Option<SubArenaProfile> {
        self.arenas.get(&id).map(|e| e.profile)
    }

    pub fn owner_of(&self, slot: u32) -> Option<SubArenaId> {
        self.slot_owner.get(&slot).copied()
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

    /// Write-ahead attempt mark persisted before decode/mount (`LLP 1210.000` D2.3).
    /// Returns `Err(CoreFault::StaleScope)` if already quarantined.
    pub fn begin_widget_attempt(
        &mut self,
        message_id: u64,
        widget_hash: u64,
    ) -> Result<PoisonState, CoreFault> {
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
        result
    }

    /// Release ack-quarantined slot counts once the host acknowledges `epoch`.
    pub fn advance_ack(&mut self, epoch: u64) {
        let mut remaining = Vec::new();
        for (removed_epoch, arena, count) in core::mem::take(&mut self.quarantined) {
            if removed_epoch <= epoch {
                if let Some(entry) = self.arenas.get_mut(&arena) {
                    entry.quarantined_slots = entry.quarantined_slots.saturating_sub(count);
                    if entry.profile == SubArenaProfile::Sandboxed {
                        self.aggregate_sandboxed_slots =
                            self.aggregate_sandboxed_slots.saturating_sub(count);
                    }
                }
            } else {
                remaining.push((removed_epoch, arena, count));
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
        let Some(entry) = self.arenas.get(&arena) else {
            return Ok(());
        };
        let profile = entry.profile;
        let ids = entry.slots.clone();
        self.run_turn(session, arena, profile, |t| {
            for id in ids {
                t.remove(id)?;
            }
            Ok(())
        })?;
        if let Some(entry) = self.arenas.get_mut(&arena) {
            entry.bytes_used = 0;
        }
        Ok(())
    }

    fn rollback(&mut self, mut undo: Vec<SubArenaUndo>) {
        while let Some(step) = undo.pop() {
            match step {
                SubArenaUndo::SlotAllocated { arena, slot, bytes } => {
                    self.slot_owner.remove(&slot.slot);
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
                SubArenaUndo::BytesCharged { arena, bytes } => {
                    if let Some(entry) = self.arenas.get_mut(&arena) {
                        entry.bytes_used = entry.bytes_used.saturating_sub(bytes);
                    }
                }
                SubArenaUndo::SlotRemoved {
                    arena,
                    slot,
                    quarantined_epoch,
                } => {
                    self.slot_owner.insert(slot.slot, arena);
                    if let Some(entry) = self.arenas.get_mut(&arena) {
                        entry.live_slots = entry.live_slots.saturating_add(1);
                        entry.slots.push(slot);
                        if let Some(epoch) = quarantined_epoch {
                            entry.quarantined_slots = entry.quarantined_slots.saturating_sub(1);
                            if let Some(pos) = self
                                .quarantined
                                .iter()
                                .rposition(|&(e, a, _)| e == epoch && a == arena)
                            {
                                self.quarantined.remove(pos);
                            }
                        } else if entry.profile == SubArenaProfile::Sandboxed {
                            self.aggregate_sandboxed_slots =
                                self.aggregate_sandboxed_slots.saturating_add(1);
                        }
                    }
                }
            }
        }
    }
}

/// Scoped turn handle enforcing `SubArenaId` ownership and quotas on every operation.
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

    pub fn charge_bytes(&mut self, bytes: usize) -> Result<(), CoreFault> {
        let entry = self
            .table
            .arenas
            .get_mut(&self.arena)
            .ok_or(CoreFault::StaleScope)?;
        let next = entry.bytes_used.saturating_add(bytes);
        if next > entry.quota.max_bytes {
            return Err(CoreFault::BudgetExceeded);
        }
        entry.bytes_used = next;
        self.undo.try_reserve(1)?;
        self.undo.push(SubArenaUndo::BytesCharged {
            arena: self.arena,
            bytes,
        });
        Ok(())
    }

    pub fn create_text(&mut self, text: &str) -> Result<SlotId, CoreFault> {
        let bytes = text.len();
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
        self.table.slot_owner.insert(id.slot, self.arena);
        self.undo.push(SubArenaUndo::SlotAllocated {
            arena: self.arena,
            slot: id,
            bytes,
        });
        Ok(id)
    }

    pub fn set_text(&mut self, id: SlotId, text: &str) -> Result<(), CoreFault> {
        if self.table.owner_of(id.slot) != Some(self.arena) {
            return Err(CoreFault::StaleScope);
        }
        self.charge_bytes(text.len())?;
        self.turn.set_text(id, text)
    }

    pub fn set_string_property(
        &mut self,
        id: SlotId,
        kind: crate::scene_delta::StringProperty,
        value: &str,
    ) -> Result<(), CoreFault> {
        if self.table.owner_of(id.slot) != Some(self.arena) {
            return Err(CoreFault::StaleScope);
        }
        self.charge_bytes(value.len())?;
        self.turn.set_string_property(id, kind, value)
    }

    pub fn clear_string_property(
        &mut self,
        id: SlotId,
        kind: crate::scene_delta::StringProperty,
    ) -> Result<(), CoreFault> {
        if self.table.owner_of(id.slot) != Some(self.arena) {
            return Err(CoreFault::StaleScope);
        }
        self.turn.clear_string_property(id, kind)
    }

    pub fn set_role(&mut self, id: SlotId, role: Option<u32>) -> Result<(), CoreFault> {
        if self.table.owner_of(id.slot) != Some(self.arena) {
            return Err(CoreFault::StaleScope);
        }
        self.turn.set_role(id, role)
    }

    pub fn remove(&mut self, id: SlotId) -> Result<(), CoreFault> {
        if self.table.owner_of(id.slot) != Some(self.arena) {
            return Err(CoreFault::StaleScope);
        }
        let was_visible = self.turn.read(id).is_some();
        self.turn.remove(id)?;
        self.table.slot_owner.remove(&id.slot);
        let quarantined_epoch = if was_visible {
            Some(self.next_epoch)
        } else {
            None
        };
        if let Some(entry) = self.table.arenas.get_mut(&self.arena) {
            entry.live_slots = entry.live_slots.saturating_sub(1);
            if let Some(pos) = entry.slots.iter().rposition(|&s| s == id) {
                entry.slots.swap_remove(pos);
            }
            if let Some(epoch) = quarantined_epoch {
                entry.quarantined_slots += 1;
                self.table.quarantined.push((epoch, self.arena, 1));
            } else if entry.profile == SubArenaProfile::Sandboxed {
                self.table.aggregate_sandboxed_slots =
                    self.table.aggregate_sandboxed_slots.saturating_sub(1);
            }
        }
        self.undo.push(SubArenaUndo::SlotRemoved {
            arena: self.arena,
            slot: id,
            quarantined_epoch,
        });
        Ok(())
    }

    /// Borrow the underlying turn only after validating `id` belongs to this sub-arena.
    pub fn raw_checked(&mut self, id: SlotId) -> Result<&mut Turn<'b>, CoreFault> {
        if self.table.owner_of(id.slot) != Some(self.arena) {
            return Err(CoreFault::StaleScope);
        }
        Ok(self.turn)
    }
}

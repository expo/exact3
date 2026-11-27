//! The session is the issuing authority. Its host assigns a fresh session id at restart.
use crate::{
    shared::{Handle, Pool},
    slot::Pages,
    CoreFault, RefusalCause,
};
use alloc::vec::Vec;
use core::cell::Cell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeId {
    UiGeneration(u64),
    Durable { session_lineage: u64, op_id: u64 },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerKind {
    Ui,
    Durable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapabilityClass {
    Timer,
    Resource,
    Subscription,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapabilityRecord {
    pub session_id: u64,
    pub ticket_slot: u32,
    pub ticket_gen: u32,
    pub owner_kind: OwnerKind,
    pub scope_id: ScopeId,
    pub class: CapabilityClass,
    pub expected_seq: Option<u64>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Completion {
    pub class: CapabilityClass,
    pub seq: Option<u64>,
}
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionLifecycle {
    #[default]
    Active,
    Suspended,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoorVerdict {
    Busy,
    Suspended,
    InvalidIdentity,
    WrongClass,
    WrongSequence,
}

/// A binding retains its issuing status cell across ticket recycling.
#[derive(Clone)]
pub struct CompletionStatus(Handle<Cell<Option<RefusalCause>>>);
impl CompletionStatus {
    pub fn refusal(&self) -> Option<RefusalCause> {
        self.0.read(Cell::get)
    }
}
#[derive(Clone, Default)]
struct Ticket {
    generation: u32,
    live: Option<CapabilityRecord>,
    free_next: Option<u32>,
    status: Option<CompletionStatus>,
}
pub(crate) struct TicketPreimage {
    slot: u32,
    old: Option<Ticket>,
    free: Option<u32>,
    next: u32,
    timers: u32,
}

pub struct CompletionDoor {
    session_id: u64,
    ui_generation: u64,
    lifecycle: SessionLifecycle,
    statuses: Pool<Cell<Option<RefusalCause>>>,
    retired_ops: Vec<u64>,
    tickets: Pages<Ticket>,
    next: u32,
    free: Option<u32>,
    live_timers: u32,
    #[cfg(debug_assertions)]
    admission_reads: u64,
    #[cfg(debug_assertions)]
    issuing_reads: Cell<u64>,
    pub(crate) writer: bool,
}
impl CompletionDoor {
    pub(crate) fn new(session_id: u64) -> Self {
        Self {
            session_id,
            ui_generation: 0,
            lifecycle: SessionLifecycle::Active,
            statuses: Pool::default(),
            retired_ops: Vec::new(),
            tickets: Pages::default(),
            next: 0,
            free: None,
            live_timers: 0,
            #[cfg(debug_assertions)]
            admission_reads: 0,
            #[cfg(debug_assertions)]
            issuing_reads: Cell::new(0),
            writer: false,
        }
    }
    pub fn lifecycle(&self) -> SessionLifecycle {
        self.lifecycle
    }
    pub fn set_lifecycle(&mut self, state: SessionLifecycle) {
        self.lifecycle = state;
    }
    pub fn ui_scope(&self) -> ScopeId {
        ScopeId::UiGeneration(self.ui_generation)
    }
    pub fn durable_scope(&self, op_id: u64) -> ScopeId {
        ScopeId::Durable {
            session_lineage: self.session_id,
            op_id,
        }
    }
    fn owner(&self, scope: ScopeId) -> Result<OwnerKind, DoorVerdict> {
        match scope {
            ScopeId::UiGeneration(g) if g == self.ui_generation => Ok(OwnerKind::Ui),
            ScopeId::Durable {
                session_lineage, ..
            } if session_lineage == self.session_id => Ok(OwnerKind::Durable),
            _ => Err(DoorVerdict::InvalidIdentity),
        }
    }
    pub fn issue(
        &mut self,
        scope_id: ScopeId,
        class: CapabilityClass,
    ) -> Result<CapabilityRecord, CoreFault> {
        let owner_kind = self.owner(scope_id).map_err(|_| CoreFault::StaleScope)?;
        if let ScopeId::Durable { op_id, .. } = scope_id {
            if self.retired_ops.binary_search(&op_id).is_ok() {
                return Err(CoreFault::StaleScope);
            }
        }
        let slot = self.free.unwrap_or(self.next);
        self.tickets.ensure(slot)?;
        let ticket = self.tickets.get_mut(slot).ok_or(CoreFault::OutOfBounds)?;
        let status = CompletionStatus(self.statuses.put(Cell::new(None))?);
        if self.free.is_some() {
            self.free = ticket.free_next.take();
        } else {
            self.next += 1;
        }
        let record = CapabilityRecord {
            session_id: self.session_id,
            ticket_slot: slot,
            ticket_gen: ticket.generation,
            owner_kind,
            scope_id,
            class,
            expected_seq: (class == CapabilityClass::Subscription).then_some(0),
        };
        if class == CapabilityClass::Timer {
            self.live_timers += 1;
        }
        ticket.live = Some(record);
        ticket.status = Some(status);
        Ok(record)
    }
    pub fn live_timers(&self) -> u32 {
        self.live_timers
    }
    pub fn admission_record_reads(&self) -> u64 {
        #[cfg(debug_assertions)]
        {
            self.admission_reads
        }
        #[cfg(not(debug_assertions))]
        {
            0
        }
    }

    pub(crate) fn issue_timer(
        &mut self,
        journal: &mut crate::journal::TxnJournal,
    ) -> Result<CapabilityRecord, CoreFault> {
        journal.reserve_one()?;
        let slot = self.free.unwrap_or(self.next);
        let old = self.tickets.get(slot).cloned();
        let image = TicketPreimage {
            slot,
            old,
            free: self.free,
            next: self.next,
            timers: self.live_timers,
        };
        let had_page = image.old.is_some();
        let result = self.issue(self.ui_scope(), CapabilityClass::Timer);
        if result.is_ok() || (!had_page && self.tickets.get(slot).is_some()) {
            journal.record(crate::journal::Undo::Ticket(image));
        }
        result
    }
    pub(crate) fn restore(&mut self, image: TicketPreimage) -> Result<(), CoreFault> {
        if let Some(old) = image.old {
            *self
                .tickets
                .get_mut(image.slot)
                .ok_or(CoreFault::OutOfBounds)? = old;
        } else {
            self.tickets.discard_page(image.slot)?;
        }
        self.next = image.next;
        self.free = image.free;
        self.live_timers = image.timers;
        Ok(())
    }
    fn close(&mut self, cap: CapabilityRecord) {
        let slot = cap.ticket_slot;
        let Some(ticket) = self.tickets.get_mut(slot) else {
            return;
        };
        if ticket.live.is_none() || ticket.generation != cap.ticket_gen {
            return;
        }
        if cap.class == CapabilityClass::Timer {
            self.live_timers -= 1;
        }
        ticket.status = None;
        ticket.live = None;
        if let Some(next) = ticket.generation.checked_add(1) {
            ticket.generation = next;
            ticket.free_next = self.free;
            self.free = Some(slot);
        }
    }
    /// Cancel the issuing identity even if an ordered element advanced since issue.
    pub fn cancel(&mut self, cap: CapabilityRecord) -> Result<(), DoorVerdict> {
        let current = self.current(cap)?;
        self.close(current);
        Ok(())
    }
    pub fn retire_scope(&mut self, scope: ScopeId) -> Result<(), CoreFault> {
        self.owner(scope).map_err(|_| CoreFault::StaleScope)?;
        match scope {
            ScopeId::UiGeneration(g) => {
                self.install_ui_generation(g.checked_add(1).ok_or(CoreFault::AllocationRefused)?);
                return Ok(());
            }
            ScopeId::Durable { op_id, .. } => {
                if let Err(index) = self.retired_ops.binary_search(&op_id) {
                    self.retired_ops.try_reserve(1)?;
                    self.retired_ops.insert(index, op_id);
                }
            }
        }
        self.close_scope(scope);
        Ok(())
    }
    pub(crate) fn next_ui_generation(&self) -> Option<u64> {
        self.ui_generation.checked_add(1)
    }
    pub(crate) fn install_ui_generation(&mut self, generation: u64) {
        self.close_scope(self.ui_scope());
        self.ui_generation = generation;
    }
    fn close_scope(&mut self, scope: ScopeId) {
        for slot in 0..self.next {
            if let Some(cap) = self
                .tickets
                .get(slot)
                .and_then(|t| t.live)
                .filter(|c| c.scope_id == scope)
            {
                self.close(cap);
            }
        }
    }
    pub fn status_cell(&self, cap: CapabilityRecord) -> Result<CompletionStatus, DoorVerdict> {
        self.current(cap)?;
        self.tickets
            .get(cap.ticket_slot)
            .and_then(|t| t.status.clone())
            .ok_or(DoorVerdict::InvalidIdentity)
    }
    fn current(&self, cap: CapabilityRecord) -> Result<CapabilityRecord, DoorVerdict> {
        #[cfg(debug_assertions)]
        self.issuing_reads
            .set(self.issuing_reads.get().wrapping_add(1));
        let live = self
            .tickets
            .get(cap.ticket_slot)
            .filter(|t| t.generation == cap.ticket_gen)
            .and_then(|t| t.live)
            .ok_or(DoorVerdict::InvalidIdentity)?;
        if live
            != (CapabilityRecord {
                expected_seq: live.expected_seq,
                ..cap
            })
            || self.owner(cap.scope_id)? != cap.owner_kind
        {
            return Err(DoorVerdict::InvalidIdentity);
        }
        Ok(live)
    }
    pub(crate) fn validate(
        &mut self,
        cap: CapabilityRecord,
        reply: Completion,
    ) -> Result<(), DoorVerdict> {
        if self.writer {
            return Err(DoorVerdict::Busy);
        }
        #[cfg(debug_assertions)]
        let start = self.issuing_reads.get();
        let result = self.validate_completion(cap, reply);
        #[cfg(debug_assertions)]
        {
            self.admission_reads = self
                .admission_reads
                .saturating_add(self.issuing_reads.get().wrapping_sub(start));
        }
        result
    }
    fn validate_completion(
        &self,
        cap: CapabilityRecord,
        reply: Completion,
    ) -> Result<(), DoorVerdict> {
        if self.lifecycle == SessionLifecycle::Suspended {
            return Err(DoorVerdict::Suspended);
        }
        let live = self.current(cap)?;
        if reply.class != live.class {
            return Err(DoorVerdict::WrongClass);
        }
        if live.expected_seq != cap.expected_seq || live.expected_seq != reply.seq {
            return Err(DoorVerdict::WrongSequence);
        }
        Ok(())
    }
    pub(crate) fn finish(
        &mut self,
        cap: CapabilityRecord,
        cause: Option<RefusalCause>,
    ) -> Result<(), DoorVerdict> {
        self.validate_completion(
            cap,
            Completion {
                class: cap.class,
                seq: cap.expected_seq,
            },
        )?;
        let ticket = self
            .tickets
            .get_mut(cap.ticket_slot)
            .ok_or(DoorVerdict::InvalidIdentity)?;
        ticket
            .status
            .as_ref()
            .ok_or(DoorVerdict::InvalidIdentity)?
            .0
            .read(|cell| cell.set(cause));
        if cause.is_none() {
            if let Some(next) = cap.expected_seq.and_then(|seq| seq.checked_add(1)) {
                ticket.live = Some(CapabilityRecord {
                    expected_seq: Some(next),
                    ..cap
                });
                return Ok(());
            }
        }
        self.close(cap);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_finish_cannot_recycle_a_live_slot() {
        let mut d = CompletionDoor::new(7);
        let a = d.issue(d.ui_scope(), CapabilityClass::Timer).unwrap();
        d.finish(a, None).unwrap();
        assert_eq!(d.finish(a, None), Err(DoorVerdict::InvalidIdentity));
        let b = d.issue(d.ui_scope(), a.class).unwrap();
        assert_eq!(d.finish(a, None), Err(DoorVerdict::InvalidIdentity));
        let c = d.issue(d.ui_scope(), a.class).unwrap();
        assert_ne!(b.ticket_slot, c.ticket_slot);
        assert!(d.status_cell(b).is_ok());
    }

    #[test]
    fn finish_checks_suspension_identity_and_sequence_before_writing_status() {
        let mut door = CompletionDoor::new(11);
        let cap = door
            .issue(door.ui_scope(), CapabilityClass::Subscription)
            .unwrap();
        let status = door.status_cell(cap).unwrap();
        door.set_lifecycle(SessionLifecycle::Suspended);
        let cause = Some(RefusalCause::Fault(CoreFault::DivByZero));
        assert_eq!(door.finish(cap, cause), Err(DoorVerdict::Suspended));
        door.set_lifecycle(SessionLifecycle::Active);
        let wrong = CapabilityRecord {
            expected_seq: Some(1),
            ..cap
        };
        assert_eq!(door.finish(wrong, cause), Err(DoorVerdict::WrongSequence));
        let forged = CapabilityRecord {
            class: CapabilityClass::Timer,
            ..cap
        };
        assert_eq!(
            door.finish(forged, cause),
            Err(DoorVerdict::InvalidIdentity)
        );
        assert_eq!(status.refusal(), None);
        assert_eq!(door.current(cap), Ok(cap));
        door.finish(cap, cause).unwrap();
        assert_eq!(status.refusal(), cause);
    }

    #[test]
    fn issue_checks_ticket_storage_before_allocating_a_status() {
        let mut door = CompletionDoor::new(10);
        door.next = crate::slot::SLOT_LIMIT;
        assert_eq!(
            door.issue(door.ui_scope(), CapabilityClass::Timer),
            Err(CoreFault::AllocationRefused)
        );
        assert_eq!(door.statuses.allocated_slots(), 0);
        assert_eq!(door.live_timers(), 0);
    }

    #[test]
    fn maximum_ticket_generation_retires() {
        let mut door = CompletionDoor::new(5);
        let cap = door.issue(door.ui_scope(), CapabilityClass::Timer).unwrap();
        let last = CapabilityRecord {
            ticket_gen: u32::MAX,
            ..cap
        };
        let row = door.tickets.get_mut(cap.ticket_slot).unwrap();
        row.live = Some(last);
        row.generation = u32::MAX;
        door.cancel(last).unwrap();
        assert_ne!(
            door.issue(door.ui_scope(), cap.class).unwrap().ticket_slot,
            last.ticket_slot
        );
    }
}

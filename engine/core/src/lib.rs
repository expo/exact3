//! Hostless engine. One session owns its issuing authority, writer and scene.
#![no_std]
#![forbid(unsafe_code)]
extern crate alloc;

pub mod codec;
pub mod demand;
mod directory;
pub mod document;
pub mod door;
pub mod journal;
pub mod keyed;
pub mod layout_seam;
pub mod order_tree;
pub mod scene_delta;
mod scene_delta_host;
pub use scene_delta_host::HostPublication;
pub mod scene_names;
mod shared;
pub mod slot;
pub mod splices;
pub mod style_ir;
pub mod vm;
pub mod window;

use alloc::{collections::TryReserveError, string::String, vec::Vec};
use door::{CapabilityRecord, Completion, CompletionDoor, DoorVerdict};
use journal::{
    DedupStamp, Limits, PreAdmissionReserve, Revision, TurnRecord, TurnScratch, Watermark, Write,
};
use scene_delta::{
    owned_text, CoreCounters, Pending, PublishedRevision, ReaderProjection, Scene, Text, TextNode,
};
use shared::Pool;
pub use slot::SlotId;
use slot::{PagedColumn, SlotAllocator};
use vm::{MiniPlan, OpcodeTable, PlanLoader, VmBudget};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoreFault {
    DivByZero,
    CycleDetected,
    InvalidPhase,
    StepBudgetExceeded,
    DepthBudgetExceeded,
    InvalidOpcode,
    UnsupportedOpcode,
    TypeMismatch,
    StackUnderflow,
    OutOfBounds,
    AllocationRefused,
    ResourceExhausted,
    InvalidPlan,
    MalformedRecord,
    MalformedStyle,
    IntegerOverflow,
    StaleSlot,
    StaleBase,
    BudgetExceeded,
    StaleScope,
}
impl From<TryReserveError> for CoreFault {
    fn from(_: TryReserveError) -> Self {
        Self::AllocationRefused
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalCause {
    Fault(CoreFault),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoreVerdict {
    Door(DoorVerdict),
    ResourceExhausted,
    Refused(RefusalCause),
    InvalidPlan(CoreFault),
}

pub struct CoreSession {
    keyed: keyed::Collections,
    layout: layout_seam::LayoutSeam,
    measurer: Option<alloc::boxed::Box<dyn layout_seam::TextMeasurer>>,
    demand: demand::DemandGraph,
    evaluation: demand::DemandTurn,
    door: CompletionDoor,
    arena: SlotAllocator,
    nodes: PagedColumn<(Text, scene_delta::Properties)>,
    properties: scene_delta::PropertyStorage,
    texts: Pool<String>,
    scene: Scene,
    scratch: TurnScratch,
    protocol: PreAdmissionReserve,
    last_refusal: Option<usize>,
    settled_records: usize,
    effects: Vec<u64>,
    timers: Vec<CapabilityRecord>,
    limits: Limits,
    #[cfg(debug_assertions)]
    counters: CoreCounters,
}
impl CoreSession {
    /// The host supplies a distinct issuing id for each new session, including after restart.
    pub fn new(session_id: u64) -> Self {
        Self {
            keyed: keyed::Collections::new(session_id),
            layout: layout_seam::LayoutSeam::default(),
            measurer: None,
            demand: demand::DemandGraph::default(),
            evaluation: demand::DemandTurn::default(),
            door: CompletionDoor::new(session_id),
            arena: SlotAllocator::default(),
            nodes: PagedColumn::default(),
            properties: Default::default(),
            texts: Pool::default(),
            scene: Scene::default(),
            scratch: TurnScratch::default(),
            protocol: PreAdmissionReserve::default(),
            last_refusal: None,
            settled_records: 0,
            effects: Vec::new(),
            timers: Vec::new(),
            limits: Limits::default(),
            #[cfg(debug_assertions)]
            counters: CoreCounters::default(),
        }
    }
    pub fn door(&mut self) -> &mut CompletionDoor {
        &mut self.door
    }
    pub fn limits(&mut self) -> &mut Limits {
        &mut self.limits
    }
    pub fn clocks(&self) -> (Revision, DedupStamp) {
        self.protocol.clocks()
    }
    pub fn outcomes(&self) -> &[TurnRecord] {
        self.protocol.records()
    }
    pub fn status(&self) -> Option<TurnRecord> {
        self.outcomes().get(self.last_refusal?).copied()
    }
    pub fn pending_status_marker(&self) -> bool {
        self.outcomes().len() != self.settled_records
    }
    pub fn take_scheduled_timers(&mut self) -> Vec<CapabilityRecord> {
        core::mem::take(&mut self.timers)
    }
    pub fn effects(&self) -> &[u64] {
        &self.effects
    }
    pub fn drain_effects(&mut self) -> Vec<u64> {
        core::mem::take(&mut self.effects)
    }
    pub fn reader(&self) -> ReaderProjection {
        self.scene.reader.clone()
    }
    pub fn counters(&self) -> CoreCounters {
        #[cfg(debug_assertions)]
        {
            self.scene.counters(self.counters)
        }
        #[cfg(not(debug_assertions))]
        {
            Default::default()
        }
    }
    pub fn take_revision(&mut self) -> Option<PublishedRevision> {
        self.scene.take(
            #[cfg(debug_assertions)]
            &mut self.counters,
        )
    }
    pub fn acknowledge(&mut self, epoch: u64) -> Result<(), CoreFault> {
        self.scene.ack(epoch)?;
        self.arena.advance_ack(epoch);
        Ok(())
    }
    pub fn boot_plan(&mut self, bytes: &[u8]) -> Result<(), CoreVerdict> {
        let table = vm::text_opcode_table();
        let plan = PlanLoader::load(bytes, &table).map_err(CoreVerdict::InvalidPlan)?;
        self.turn(|turn| turn.execute(&plan, &table, VmBudget::default()))
    }
    /// Publish the mounted text-presence index in the same order as the layout sites.
    pub fn boot_named(
        &mut self,
        bytes: &[u8],
        mut shows: impl FnMut(usize) -> bool,
    ) -> Result<scene_names::Names, CoreVerdict> {
        let table = vm::text_opcode_table();
        let plan = PlanLoader::load(bytes, &table).map_err(CoreVerdict::InvalidPlan)?;
        let mut names = scene_names::Names::default();
        self.turn(|t| {
            t.execute_mounted(&plan, &table, VmBudget::default(), |_, i, id| {
                names.show(id, shows(i))
            })
        })?;
        Ok(names)
    }
    /// Replace the mounted plan atomically. Only a successful replacement retires UI continuations.
    pub fn reload_plan(&mut self, bytes: &[u8]) -> Result<(), CoreVerdict> {
        let table = vm::text_opcode_table();
        let plan = PlanLoader::load(bytes, &table).map_err(CoreVerdict::InvalidPlan)?;
        let generation = self
            .door
            .next_ui_generation()
            .ok_or(CoreVerdict::ResourceExhausted)?;
        let previous = self.reader();
        self.turn(|t| {
            for index in 0..previous.len() {
                let node = previous.node_at(index).ok_or(CoreFault::StaleSlot)?;
                let id = node.id;
                // Removing a window also stages removal of every mounted member.
                if t.session.keyed.window_owners.get(id.bits()).is_none()
                    && (node.layout.is_none() || t.session.layout.output(id).is_some())
                {
                    t.remove(id)?;
                }
            }
            t.execute(&plan, &table, VmBudget::default())
        })?;
        self.door.install_ui_generation(generation);
        Ok(())
    }
    pub fn deliver<T>(
        &mut self,
        cap: CapabilityRecord,
        reply: Completion,
        action: impl FnOnce(&mut Turn<'_>) -> Result<T, CoreFault>,
    ) -> Result<T, CoreVerdict> {
        self.door.validate(cap, reply).map_err(CoreVerdict::Door)?;
        self.run(Some(cap), action)
    }
    pub fn turn<T>(
        &mut self,
        action: impl FnOnce(&mut Turn<'_>) -> Result<T, CoreFault>,
    ) -> Result<T, CoreVerdict> {
        self.run(None, action)
    }
    fn run<T>(
        &mut self,
        cap: Option<CapabilityRecord>,
        action: impl FnOnce(&mut Turn<'_>) -> Result<T, CoreFault>,
    ) -> Result<T, CoreVerdict> {
        if self.door.writer {
            return Err(CoreVerdict::Door(DoorVerdict::Busy));
        }
        if self.scratch.document.is_some() {
            return Err(CoreVerdict::Refused(RefusalCause::Fault(
                CoreFault::InvalidPhase,
            )));
        }
        let epoch = self
            .scene
            .reader
            .epoch()
            .checked_add(1)
            .ok_or(CoreVerdict::ResourceExhausted)?;
        let previous = self.clocks().0;
        let stamp = self.protocol.reserve(self.limits)?;
        self.evaluation = demand::DemandTurn::new(Revision(previous.0 + 1), stamp);
        self.door.writer = true;
        let result = self.run_open(cap, action, stamp, epoch);
        self.door.writer = false;
        result
    }
    fn run_open<T>(
        &mut self,
        cap: Option<CapabilityRecord>,
        action: impl FnOnce(&mut Turn<'_>) -> Result<T, CoreFault>,
        stamp: DedupStamp,
        epoch: u64,
    ) -> Result<T, CoreVerdict> {
        self.scratch.journal.begin(stamp);
        let mark = self.scratch.mark();
        self.layout.begin();
        let mut turn = Turn {
            session: self,
            fault: None,
        };
        let result = action(&mut turn);
        let result = turn.fault.map_or(result, Err);
        let mut reader = self.scene.reader.clone();
        let mut pending = self.scene.pending.clone();
        let prepared = result.and_then(|value| {
            self.settle_demand()?;
            self.flush_layout()?;
            self.prepare(mark, epoch, &mut reader, &mut pending)?;
            self.finish(cap, None).map_err(|error| match error {
                CoreVerdict::Door(_) => CoreFault::StaleScope,
                _ => CoreFault::ResourceExhausted,
            })?;
            Ok(value)
        });
        match prepared {
            Ok(value) => {
                self.layout.commit();
                self.commit_demand();
                reader.epoch = epoch;
                self.scene.reader = reader;
                self.scene.pending = pending;
                self.effects
                    .extend_from_slice(&self.scratch.effects[mark.effects..]);
                self.timers.append(&mut self.scratch.timers);
                self.evaluation = demand::DemandTurn::default();
                self.scratch.reset(mark);
                self.settled_records = self.outcomes().len();
                Ok(value)
            }
            Err(fault) => {
                let mut journal = core::mem::take(&mut self.scratch.journal);
                let replayed = journal.replay(mark.records, self);
                self.scratch.journal = journal;
                self.layout.commit();
                let fault = match replayed {
                    Ok(_n) => {
                        #[cfg(debug_assertions)]
                        {
                            self.counters.journal_replays += _n;
                        }
                        fault
                    }
                    Err(invalid) => invalid,
                };
                drop((reader, pending));
                self.evaluation = demand::DemandTurn::default();
                self.scratch.reset(mark);
                let cause = RefusalCause::Fault(fault);
                self.finish(cap, Some(cause))?;
                Err(CoreVerdict::Refused(cause))
            }
        }
    }
    /// Step 2 writes the already reserved log entry and fixed-size cells.
    fn finish(
        &mut self,
        cap: Option<CapabilityRecord>,
        cause: Option<RefusalCause>,
    ) -> Result<(), CoreVerdict> {
        self.protocol.finish(cap, cause, || {
            if let Some(cap) = cap {
                self.door.finish(cap, cause).map_err(CoreVerdict::Door)?;
            }
            Ok(())
        })?;
        if cause.is_some() {
            self.last_refusal = Some(self.outcomes().len() - 1);
        }
        Ok(())
    }
    fn prepare(
        &mut self,
        mark: Watermark,
        epoch: u64,
        reader: &mut ReaderProjection,
        pending: &mut Pending,
    ) -> Result<(), CoreFault> {
        for batch in &self.scratch.splices {
            if batch.base != self.scene.splice_base() {
                return Err(CoreFault::StaleBase);
            }
            pending.splice(
                batch,
                reader,
                epoch,
                #[cfg(debug_assertions)]
                &mut self.counters,
            )?;
        }
        for write in &self.scratch.writes[mark.writes..] {
            let id = match write {
                Write::Create(id, _)
                | Write::Set(id, _)
                | Write::Property(id, _)
                | Write::Remove(id) => *id,
            };
            #[cfg(debug_assertions)]
            {
                self.counters.arena_row_visits += 1;
            }
            if !self.arena.contains(id) {
                return Err(CoreFault::StaleSlot);
            }
            if self.scratch.journal.before_node(id.slot, &mut self.nodes)? {
                self.scratch.touched.try_reserve(1)?;
                self.scratch.touched.push(id);
            }
            match write {
                Write::Create(_, text) => {
                    self.nodes.insert(id, (text.clone(), Default::default()))?
                }
                Write::Set(_, text) => {
                    let (_, fields) = self.nodes.get(id).ok_or(CoreFault::StaleSlot)?;
                    self.nodes.insert(id, (text.clone(), fields.clone()))?;
                }
                Write::Property(_, write) => {
                    let (text, fields) = self.nodes.get(id).ok_or(CoreFault::StaleSlot)?;
                    let next = self.properties.update(fields, write)?;
                    self.nodes.insert(id, (text.clone(), next))?;
                }
                Write::Remove(_) => {
                    self.nodes.remove(id).ok_or(CoreFault::StaleSlot)?;
                    if self.scene.visible(id) {
                        self.arena
                            .quarantine_slot(id, epoch, &mut self.scratch.journal)?;
                    } else {
                        self.arena.recycle(id, &mut self.scratch.journal)?;
                    }
                }
            }
        }
        let geometry = self
            .scratch
            .journal
            .layout_touched(mark)
            .filter(|id| !self.scratch.journal.node_touched(id.slot));
        for &id in self.scratch.touched[mark.touched..].iter().chain(geometry) {
            #[cfg(debug_assertions)]
            {
                self.counters.settlement_row_visits += 1;
            }
            let new = self.nodes.get(id).map(|(text, properties)| TextNode {
                properties: properties.clone(),
                id,
                text: text.clone(),
                layout: self.layout.output(id),
            });
            if new == self.scene.reader.get(id) {
                continue;
            }
            let directed = new.as_ref().and_then(|n| n.layout?.parent).is_some();
            reader.set_directed(
                id,
                directed,
                #[cfg(debug_assertions)]
                &mut self.counters,
            )?;
            reader.set(
                id.slot,
                new.clone(),
                #[cfg(debug_assertions)]
                &mut self.counters,
            )?;
            pending.compose(
                self.scene.base(),
                id,
                new,
                directed,
                #[cfg(debug_assertions)]
                &mut self.counters,
            )?;
        }
        self.timers.try_reserve(self.scratch.timers.len())?;
        let additional = self.scratch.effects.len() - mark.effects;
        if self
            .effects
            .len()
            .checked_add(additional)
            .is_none_or(|n| n > self.limits.committed_effects)
        {
            return Err(CoreFault::AllocationRefused);
        }
        self.effects.try_reserve(additional)?;
        Ok(())
    }
}

/// Action reads observe the committed reader for the entire callback.
pub struct Turn<'a> {
    session: &'a mut CoreSession,
    fault: Option<CoreFault>,
}
impl Turn<'_> {
    pub fn read(&self, id: SlotId) -> Option<TextNode> {
        self.session.scene.reader.get(id)
    }
    pub fn pending_status(&self) -> Option<TurnRecord> {
        self.pending_statuses().last().copied()
    }
    /// All status changes since the last successful settlement, in admission order.
    pub fn pending_statuses(&self) -> &[TurnRecord] {
        &self.session.outcomes()[self.session.settled_records..]
    }
    fn stage<T>(
        &mut self,
        f: impl FnOnce(&mut CoreSession) -> Result<T, CoreFault>,
    ) -> Result<T, CoreFault> {
        self.guarded(|s| {
            if s.evaluation.phase != demand::TurnPhase::ActionSnapshot
                && s.scratch.document.is_none()
            {
                return Err(CoreFault::InvalidPhase);
            }
            f(s)
        })
    }
    fn guarded<T>(
        &mut self,
        f: impl FnOnce(&mut CoreSession) -> Result<T, CoreFault>,
    ) -> Result<T, CoreFault> {
        if let Some(fault) = self.fault {
            return Err(fault);
        }
        let result = f(self.session);
        if let Err(fault) = result {
            self.fault = Some(fault);
        }
        result
    }
    pub fn create_text(&mut self, text: &str) -> Result<SlotId, CoreFault> {
        self.stage(|s| {
            let text = s.text(text)?;
            s.scratch.writes.try_reserve(1)?;
            let id = s.arena.allocate(&mut s.scratch.journal)?;
            s.scratch.writes.push(Write::Create(id, text));
            Ok(id)
        })
    }
    pub fn set_text(&mut self, id: SlotId, text: &str) -> Result<(), CoreFault> {
        self.stage(|s| {
            let text = s.text(text)?;
            s.stage(Write::Set(id, text))
        })
    }
    pub fn set_string_property(
        &mut self,
        id: SlotId,
        kind: scene_delta::StringProperty,
        value: &str,
    ) -> Result<(), CoreFault> {
        if kind == scene_delta::StringProperty::SemanticTag {
            self.field_multiline(id, value == "textarea")?;
        }
        self.stage(|s| {
            let text = s.text(value)?;
            s.stage(Write::Property(
                id,
                scene_delta::PropertyWrite::String(kind, Some(text)),
            ))
        })
    }
    pub fn clear_string_property(
        &mut self,
        id: SlotId,
        kind: scene_delta::StringProperty,
    ) -> Result<(), CoreFault> {
        if kind == scene_delta::StringProperty::SemanticTag {
            self.field_multiline(id, false)?;
        }
        self.stage(|s| {
            s.stage(Write::Property(
                id,
                scene_delta::PropertyWrite::String(kind, None),
            ))
        })
    }
    pub fn set_role(&mut self, id: SlotId, role: Option<u32>) -> Result<(), CoreFault> {
        self.stage(|s| s.stage(Write::Property(id, scene_delta::PropertyWrite::Role(role))))
    }
    pub fn clear_heading_level(&mut self, id: SlotId) -> Result<(), CoreFault> {
        self.stage(|s| {
            s.stage(Write::Property(
                id,
                scene_delta::PropertyWrite::Heading(None),
            ))
        })
    }
    pub fn set_heading_level(&mut self, id: SlotId, level: u32) -> Result<(), CoreFault> {
        self.stage(|s| {
            s.stage(Write::Property(
                id,
                scene_delta::PropertyWrite::Heading(Some(level)),
            ))
        })
    }
    pub fn remove(&mut self, id: SlotId) -> Result<(), CoreFault> {
        if self.session.keyed.window_owners.get(id.bits()).is_some() {
            return self.guarded(|_| Err(CoreFault::InvalidPhase));
        }
        if self.session.window(id).is_some() {
            return self.remove_window(id);
        }
        if let Some(c) = self
            .session
            .layout
            .output(id)
            .and_then(|r| r.parent)
            .and_then(|p| self.collection(p))
            .filter(|c| c.row(id).is_some())
        {
            return self.apply_keyed(keyed::KeyedReceipt {
                base: c.base(),
                edits: alloc::vec![keyed::KeyedEdit::Delete(id)],
            });
        }
        self.stage(|s| s.stage(Write::Remove(id)))
    }
    /// The carrier can take the issuing record only after the epoch swap.
    pub fn schedule_timer(&mut self) -> Result<(), CoreFault> {
        self.stage(|s| {
            s.scratch.timers.try_reserve(1)?;
            let timer = s.door.issue_timer(&mut s.scratch.journal)?;
            s.scratch.timers.push(timer);
            Ok(())
        })
    }
    pub fn propose_effect(&mut self, effect: u64) -> Result<(), CoreFault> {
        self.stage(|s| {
            s.scratch.effects.try_reserve(1)?;
            s.scratch.effects.push(effect);
            Ok(())
        })
    }
    pub fn execute(
        &mut self,
        plan: &MiniPlan<'_>,
        table: &OpcodeTable,
        budget: VmBudget,
    ) -> Result<(), CoreFault> {
        self.execute_mounted(plan, table, budget, |_, _, _| Ok(()))
    }
    /// Apply authored fields to a layout node in its creating turn.
    pub fn execute_mounted(
        &mut self,
        plan: &MiniPlan<'_>,
        table: &OpcodeTable,
        budget: VmBudget,
        mount: impl FnMut(&mut Self, usize, SlotId) -> Result<(), CoreFault>,
    ) -> Result<(), CoreFault> {
        self.stage(|_| Ok(()))?;
        let result = self.execute_nodes(plan, table, budget, mount);
        if let Err(fault) = result {
            self.fault = Some(fault);
        }
        result
    }
    fn execute_nodes(
        &mut self,
        plan: &MiniPlan<'_>,
        table: &OpcodeTable,
        budget: VmBudget,
        mut mount: impl FnMut(&mut Self, usize, SlotId) -> Result<(), CoreFault>,
    ) -> Result<(), CoreFault> {
        if plan.layout.is_empty() {
            return plan
                .execute(table, budget, &mut |text| self.create_text(text))
                .map(|_| ());
        }
        let mut mounted = Vec::new();
        mounted.try_reserve_exact(plan.layout.len())?;
        mounted.resize(plan.layout.len(), None);
        plan.execute_nodes(table, budget, &mut |index, text| {
            let node = &plan.layout[index as usize];
            let parent = node
                .parent
                .map(|p| mounted[p as usize].ok_or(CoreFault::InvalidPlan))
                .transpose()?;
            let id = self.layout_node(text, parent, node.kind, node.space, node.site.clone())?;
            mount(self, index as usize, id)?;
            mounted[index as usize] = Some(id);
            Ok(id)
        })
        .map(|_| ())
    }
    /// A carrier arriving synchronously at an open turn uses the same door.
    pub fn deliver<T>(
        &mut self,
        cap: CapabilityRecord,
        reply: Completion,
        action: impl FnOnce(&mut Turn<'_>) -> Result<T, CoreFault>,
    ) -> Result<T, CoreVerdict> {
        self.session.deliver(cap, reply, action)
    }
}
impl CoreSession {
    fn text(&mut self, s: &str) -> Result<Text, CoreFault> {
        u32::try_from(s.len()).map_err(|_| CoreFault::OutOfBounds)?;
        if let Some(text) = self.scratch.text_memos.last().filter(|text| **text == s) {
            return Ok(text.clone());
        }
        self.scratch.text_memos.try_reserve(1)?;
        let text = Text(self.texts.put(owned_text(s)?)?);
        self.scratch.text_memos.push(text.clone());
        Ok(text)
    }
    fn stage(&mut self, write: Write) -> Result<(), CoreFault> {
        match &write {
            Write::Set(id, text) => self.layout.set_text(*id, text, &mut self.scratch.journal)?,
            Write::Remove(id) => {
                self.detach_order(*id)?;
                self.layout.unmount(*id, &mut self.scratch.journal)?
            }
            Write::Create(..) | Write::Property(..) => {}
        }
        self.scratch.writes.try_reserve(1)?;
        self.scratch.writes.push(write);
        Ok(())
    }
}

#[cfg(all(test, not(debug_assertions), target_pointer_width = "64"))]
#[path = "../tests/release_observation/check.rs"]
mod release_observation;

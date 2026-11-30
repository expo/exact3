//! Persistent inverses, scratch watermarks and the independently reserved protocol log.
use crate::{
    demand::{CellId, CellState},
    door::CapabilityRecord,
    layout_seam::LayoutRow,
    scene_delta::Text,
    slot::{Heads, Meta, PagedColumn, Pages, SlotId},
    CoreFault, CoreVerdict, RefusalCause,
};
use alloc::vec::Vec;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Revision(pub u64);
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DedupStamp(pub u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TouchStamp {
    turn: DedupStamp,
    watermark: usize,
}

pub(crate) enum Undo {
    Ticket(crate::door::TicketPreimage),
    Keyed(crate::keyed::Collections, TouchStamp),
    /// A node's entry in the index of text bindings, which a removal took out.
    Binding(u64, Vec<CellId>),
    Demand(CellId, TouchStamp),
    Layout(u32, TouchStamp),
    LayoutPage(u32),
    Body(crate::style_ir::BodyFont),
    Named(u32),
    Heads(Heads, TouchStamp),
    MetaPage(u32),
    Meta(u32, Meta, TouchStamp),
    NodePage(u32),
    Node(
        u32,
        Option<(u32, (Text, crate::scene_delta::Properties))>,
        TouchStamp,
    ),
}
#[derive(Default)]
pub struct TxnJournal {
    records: Vec<Undo>,
    cells: Vec<CellState>,
    layout_rows: Vec<(SlotId, Option<(u32, LayoutRow)>)>,
    layout_marks: Pages<TouchStamp>,
    // A mark covers a preimage only while its record survives in this turn.
    stamp: TouchStamp,
    head_mark: TouchStamp,
    keyed_mark: TouchStamp,
    meta_marks: Pages<TouchStamp>,
    node_marks: Pages<TouchStamp>,
}
impl TxnJournal {
    pub(crate) fn begin(&mut self, turn: DedupStamp) {
        self.stamp = TouchStamp { turn, watermark: 0 };
    }
    pub(crate) fn stamp(&self) -> TouchStamp {
        self.stamp
    }
    pub(crate) fn before_cell(
        &mut self,
        id: CellId,
        old: CellState,
        previous: TouchStamp,
    ) -> Result<(), CoreFault> {
        self.reserve_one()?;
        self.cells.try_reserve(1)?;
        self.cells.push(old);
        self.record(Undo::Demand(id, previous));
        Ok(())
    }
    pub(crate) fn reserve_one(&mut self) -> Result<(), CoreFault> {
        Ok(self.records.try_reserve(1)?)
    }
    pub(crate) fn record(&mut self, undo: Undo) {
        self.records.push(undo);
    }
    pub(crate) fn before_heads(&mut self, old: Heads) -> Result<(), CoreFault> {
        if self.head_mark != self.stamp {
            self.reserve_one()?;
            self.record(Undo::Heads(old, self.head_mark));
            self.head_mark = self.stamp;
        }
        Ok(())
    }
    // A caller can inspect a refused turn before replay. Its partially edited
    // order is no longer readable; the retained collection is.
    pub(crate) fn original_keyed(&self) -> Option<&crate::keyed::Collections> {
        self.records.iter().find_map(|undo| match undo {
            Undo::Keyed(original, _) => Some(original),
            _ => None,
        })
    }
    pub(crate) fn before_keyed(
        &mut self,
        old: &crate::keyed::Collections,
    ) -> Result<(), CoreFault> {
        if self.keyed_mark != self.stamp {
            self.reserve_one()?;
            self.record(Undo::Keyed(old.clone(), self.keyed_mark));
            self.keyed_mark = self.stamp;
        }
        Ok(())
    }
    /// The entry a removal takes out of the index of text bindings.
    pub(crate) fn binding_removed(
        &mut self,
        key: u64,
        entry: Vec<CellId>,
    ) -> Result<(), CoreFault> {
        self.reserve_one()?;
        self.record(Undo::Binding(key, entry));
        Ok(())
    }
    fn first(
        marks: &mut Pages<TouchStamp>,
        slot: u32,
        stamp: TouchStamp,
    ) -> Result<Option<&mut TouchStamp>, CoreFault> {
        marks.ensure(slot)?;
        let mark = marks.get_mut(slot).ok_or(CoreFault::OutOfBounds)?;
        Ok((*mark != stamp).then_some(mark))
    }
    pub(crate) fn before_meta(&mut self, slot: u32, old: Meta) -> Result<(), CoreFault> {
        if let Some(mark) = Self::first(&mut self.meta_marks, slot, self.stamp)? {
            self.records.try_reserve(1)?;
            self.records.push(Undo::Meta(slot, old, *mark));
            *mark = self.stamp;
        }
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn drop_layout_records(&mut self) {
        self.records
            .retain(|r| !matches!(r, Undo::Layout(..) | Undo::LayoutPage(_)));
    }
    pub(crate) fn before_body(&mut self, old: crate::style_ir::BodyFont) -> Result<(), CoreFault> {
        self.records.try_reserve(1)?;
        self.records.push(Undo::Body(old));
        Ok(())
    }
    pub(crate) fn before_named(&mut self, old: u32) -> Result<(), CoreFault> {
        self.records.try_reserve(1)?;
        self.records.push(Undo::Named(old));
        Ok(())
    }
    pub(crate) fn node_touched(&self, slot: u32) -> bool {
        self.node_marks
            .get(slot)
            .is_some_and(|m| m.turn == self.stamp.turn)
    }
    pub(crate) fn before_layout(
        &mut self,
        id: SlotId,
        rows: &mut PagedColumn<LayoutRow>,
    ) -> Result<(), CoreFault> {
        let slot = id.slot;
        let Some(mark) = Self::first(&mut self.layout_marks, slot, self.stamp)? else {
            return Ok(());
        };
        self.records.try_reserve(2)?;
        self.layout_rows.try_reserve(1)?;
        if rows.rows.get(slot).is_none() {
            rows.rows.ensure(slot)?;
            self.records.push(Undo::LayoutPage(slot));
        }
        let old = match rows.rows.get(slot).and_then(Option::as_ref) {
            Some((generation, row)) => Some((*generation, row.try_copy()?)),
            None => None,
        };
        self.layout_rows.push((id, old));
        self.records.push(Undo::Layout(slot, *mark));
        *mark = self.stamp;
        Ok(())
    }
    pub(crate) fn layout_touched(&self, mark: Watermark) -> impl Iterator<Item = &SlotId> {
        self.layout_rows[mark.layout_rows..]
            .iter()
            .map(|(id, _)| id)
    }
    pub(crate) fn before_node(
        &mut self,
        slot: u32,
        nodes: &mut PagedColumn<(Text, crate::scene_delta::Properties)>,
    ) -> Result<bool, CoreFault> {
        let Some(mark) = Self::first(&mut self.node_marks, slot, self.stamp)? else {
            return Ok(false);
        };
        let needs_page = nodes.rows.get(slot).is_none();
        self.records.try_reserve(1 + usize::from(needs_page))?;
        if needs_page {
            nodes.rows.ensure(slot)?;
            self.records.push(Undo::NodePage(slot));
        }
        self.records.push(Undo::Node(
            slot,
            nodes.rows.get(slot).cloned().flatten(),
            *mark,
        ));
        *mark = self.stamp;
        Ok(true)
    }
    pub(crate) fn replay(
        &mut self,
        start: usize,
        session: &mut crate::CoreSession,
    ) -> Result<u64, CoreFault> {
        let len = self.records.len();
        if start > len {
            return Err(CoreFault::OutOfBounds);
        }
        #[cfg(debug_assertions)]
        let count = (len - start) as u64;
        #[cfg(not(debug_assertions))]
        let count = 0;
        while self.records.len() > start {
            let undo = self.records.pop().ok_or(CoreFault::InvalidPlan)?;
            match undo {
                Undo::Ticket(old) => session.door.restore(old)?,
                Undo::Layout(slot, previous) => {
                    session.layout.rollback_row(
                        slot,
                        self.layout_rows.pop().ok_or(CoreFault::InvalidPlan)?.1,
                    )?;
                    *self
                        .layout_marks
                        .get_mut(slot)
                        .ok_or(CoreFault::OutOfBounds)? = previous;
                }
                Undo::LayoutPage(slot) => session.layout.rollback_page(slot)?,
                Undo::Body(old) => session.layout.body = old,
                Undo::Named(old) => session.layout.named = old,
                Undo::Demand(id, previous) => session.demand.restore(
                    id,
                    self.cells.pop().ok_or(CoreFault::InvalidPlan)?,
                    previous,
                )?,
                Undo::Keyed(old, previous) => {
                    session.keyed = old;
                    self.keyed_mark = previous;
                }
                Undo::Binding(key, entry) => session.text_bindings.put(key, entry),
                Undo::Heads(h, previous) => {
                    session.arena.heads = h;
                    self.head_mark = previous;
                }
                Undo::MetaPage(slot) => session.arena.rows.discard_page(slot)?,
                Undo::Meta(slot, old, previous) => {
                    *session
                        .arena
                        .rows
                        .get_mut(slot)
                        .ok_or(CoreFault::OutOfBounds)? = old;
                    *self
                        .meta_marks
                        .get_mut(slot)
                        .ok_or(CoreFault::OutOfBounds)? = previous;
                }
                Undo::NodePage(slot) => session.nodes.rows.discard_page(slot)?,
                Undo::Node(slot, old, previous) => {
                    *session
                        .nodes
                        .rows
                        .get_mut(slot)
                        .ok_or(CoreFault::OutOfBounds)? = old;
                    *self
                        .node_marks
                        .get_mut(slot)
                        .ok_or(CoreFault::OutOfBounds)? = previous;
                }
            }
        }
        Ok(count)
    }
}
pub(crate) enum Write {
    Create(SlotId, Text),
    Set(SlotId, Text),
    Property(SlotId, crate::scene_delta::PropertyWrite),
    Remove(SlotId),
}
#[derive(Default)]
pub(crate) struct TurnScratch {
    pub document: Option<SlotId>,
    pub timers: Vec<CapabilityRecord>,
    pub splices: Vec<crate::scene_delta::SpliceBatch>,
    pub writes: Vec<Write>,
    pub text_memos: Vec<Text>,
    pub effects: Vec<u64>,
    pub touched: Vec<SlotId>,
    pub journal: TxnJournal,
}
#[derive(Copy, Clone)]
pub(crate) struct Watermark {
    previous_scope: usize,
    document: Option<SlotId>,
    timers: usize,
    splices: usize,
    splice_edits: usize,
    pub writes: usize,
    pub text_memos: usize,
    pub effects: usize,
    pub touched: usize,
    pub records: usize,
    cells: usize,
    layout_rows: usize,
}
impl TurnScratch {
    pub fn mark(&mut self) -> Watermark {
        let start = self.journal.records.len();
        let previous_scope = core::mem::replace(&mut self.journal.stamp.watermark, start);
        Watermark {
            previous_scope,
            document: self.document,
            timers: self.timers.len(),
            splices: self.splices.len(),
            splice_edits: self.splices.last().map_or(0, |b| b.edits.len()),
            writes: self.writes.len(),
            text_memos: self.text_memos.len(),
            effects: self.effects.len(),
            touched: self.touched.len(),
            records: self.journal.records.len(),
            cells: self.journal.cells.len(),
            layout_rows: self.journal.layout_rows.len(),
        }
    }
    pub fn reset(&mut self, w: Watermark) {
        self.journal.stamp.watermark = w.previous_scope;
        self.document = w.document;
        self.timers.truncate(w.timers);
        self.splices.truncate(w.splices);
        if let Some(last) = self.splices.last_mut() {
            last.edits.truncate(w.splice_edits);
        }
        self.writes.truncate(w.writes);
        self.text_memos.truncate(w.text_memos);
        self.touched.truncate(w.touched);
        self.effects.truncate(w.effects);
        self.journal.records.truncate(w.records);
        self.journal.cells.truncate(w.cells);
        self.journal.layout_rows.truncate(w.layout_rows);
        // An emptied scratch list keeps what an ordinary turn uses, so a recurring turn
        // reuses it. What a bulk turn grew it to beyond that (a layout preimage is 816
        // bytes, 26.7 MB for a 10,000-row reply) nothing reads again, so it is given back;
        // the next turn reserves fallibly.
        let j = &mut self.journal;
        trim(&mut j.records);
        trim(&mut j.cells);
        trim(&mut j.layout_rows);
        trim(&mut self.touched);
        trim(&mut self.writes);
        trim(&mut self.text_memos);
        trim(&mut self.effects);
        trim(&mut self.splices);
    }
}

/// The bytes of capacity an emptied scratch list keeps: 80 layout preimages.
const RETAINED: usize = 64 * 1024;
fn trim<T>(v: &mut Vec<T>) {
    let keep = RETAINED / core::mem::size_of::<T>().max(1);
    if v.is_empty() && v.capacity() > keep {
        v.shrink_to(keep);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TurnRecord {
    pub revision: Revision,
    pub completion: Option<CapabilityRecord>,
    pub refusal: Option<RefusalCause>,
}
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub clock_ceiling: u64,
    /// Additional revisions reserved before admission for writes between view queries.
    pub query_writes: u32,
    pub outcome_records: usize,
    pub committed_effects: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            clock_ceiling: u64::MAX,
            query_writes: 0,
            outcome_records: usize::MAX,
            committed_effects: usize::MAX,
        }
    }
}

#[derive(Default)]
pub struct PreAdmissionReserve {
    reserved_end: Revision,
    revision: Revision,
    stamp: DedupStamp,
    records: Vec<TurnRecord>,
    completed: usize,
}
impl PreAdmissionReserve {
    #[cfg(test)]
    pub(crate) fn rewind_revision(&mut self, old: Revision) {
        self.revision = old;
    }

    pub fn clocks(&self) -> (Revision, DedupStamp) {
        (self.revision, self.stamp)
    }
    pub fn records(&self) -> &[TurnRecord] {
        &self.records[..self.completed]
    }
    /// Forget the first `n` completed records but the one at `keep`, which takes the front,
    /// and give back the room they held; returns how many were forgotten.
    pub(crate) fn forget(&mut self, n: usize, keep: Option<usize>) -> usize {
        let n = n.min(self.completed);
        let forgotten = match keep.filter(|&k| k < n) {
            Some(k) => {
                self.records.swap(k, n - 1);
                n - 1
            }
            None => n,
        };
        self.records.drain(..forgotten);
        self.completed -= forgotten;
        const KEPT: usize = 4;
        if self.records.capacity() > KEPT.max(self.records.len()) * 4 {
            self.records.shrink_to(KEPT);
        }
        forgotten
    }
    pub(crate) fn reserve(&mut self, limits: Limits) -> Result<DedupStamp, CoreVerdict> {
        let exhausted = CoreVerdict::ResourceExhausted;
        let revision = self
            .revision
            .0
            .checked_add(3 + u64::from(limits.query_writes))
            .filter(|r| *r <= limits.clock_ceiling)
            .ok_or(exhausted)?;
        let stamp = self
            .stamp
            .0
            .checked_add(1)
            .filter(|s| *s <= limits.clock_ceiling)
            .ok_or(exhausted)?;
        if self.records.len() >= limits.outcome_records {
            return Err(exhausted);
        }
        self.records.try_reserve(1).map_err(|_| exhausted)?;
        self.reserved_end = Revision(revision);
        self.revision.0 += 3;
        self.stamp = DedupStamp(stamp);
        self.records.push(TurnRecord {
            revision: self.revision,
            completion: None,
            refusal: None,
        });
        Ok(self.stamp)
    }
    pub(crate) fn next_revision(&self, previous: Revision) -> Result<Revision, CoreFault> {
        previous
            .0
            .checked_add(1)
            .filter(|&r| r <= self.reserved_end.0)
            .map(Revision)
            .ok_or(CoreFault::ResourceExhausted)
    }
    pub(crate) fn issue_query_revision(&mut self) -> Result<(), CoreFault> {
        self.revision = self.next_revision(self.revision)?;
        Ok(())
    }
    pub(crate) fn finish(
        &mut self,
        completion: Option<CapabilityRecord>,
        refusal: Option<RefusalCause>,
        finalize_ticket: impl FnOnce() -> Result<(), CoreVerdict>,
    ) -> Result<(), CoreVerdict> {
        let record = self
            .records
            .get_mut(self.completed)
            .ok_or(CoreVerdict::ResourceExhausted)?;
        finalize_ticket()?;
        *record = TurnRecord {
            revision: self.revision,
            completion,
            refusal,
        };
        self.completed += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A turn that journals 65 layout preimages leaves the capacity for the next such
    /// turn, which then grows nothing; a bulk turn's capacity is given back to 64 KiB.
    #[test]
    fn an_emptied_scratch_list_keeps_a_recurring_turns_capacity() {
        let mut rows: Vec<[u8; 816]> = Vec::new();
        for _ in 0..2 {
            let before = rows.capacity();
            rows.extend((0..65).map(|_| [0; 816]));
            rows.clear();
            trim(&mut rows);
            assert!(rows.capacity() >= 65, "kept {}", rows.capacity());
            if before > 0 {
                assert_eq!(rows.capacity(), before, "the second turn grows nothing");
            }
        }
        rows.extend((0..10_000).map(|_| [0; 816]));
        rows.clear();
        trim(&mut rows);
        assert!(
            rows.capacity() * 816 <= RETAINED,
            "kept {}",
            rows.capacity()
        );
    }
    #[test]
    fn failed_first_touch_and_replay_can_record_again_in_the_same_turn() {
        let mut s = crate::CoreSession::new(1);
        let id = s.turn(|t| t.create_text("original")).unwrap();
        let intermediate = (s.text("intermediate").unwrap(), Default::default());
        let new = (s.text("new").unwrap(), Default::default());
        let mut j = core::mem::take(&mut s.scratch.journal);
        j.begin(DedupStamp(99));
        let other = SlotId {
            slot: 100,
            generation: 0,
        };
        s.nodes.rows.refuse_page = true;
        assert_eq!(
            j.before_node(other.slot, &mut s.nodes),
            Err(CoreFault::AllocationRefused)
        );
        j.before_heads(s.arena.heads).unwrap();
        assert!(j.before_node(id.slot, &mut s.nodes).unwrap());
        s.nodes.insert(id, intermediate.clone()).unwrap();
        s.scratch.journal = j;
        let watermark = s.scratch.mark();
        let start = watermark.records;
        let mut j = core::mem::take(&mut s.scratch.journal);
        for _ in 0..2 {
            assert!(j.before_node(other.slot, &mut s.nodes).unwrap());
            s.nodes.insert(other, new.clone()).unwrap();
            assert!(j.before_node(id.slot, &mut s.nodes).unwrap());
            s.nodes.insert(id, new.clone()).unwrap();
            j.replay(start, &mut s).unwrap();
            assert_eq!(s.nodes.get(id).unwrap(), &intermediate);
            assert!(s.nodes.rows.get(other.slot).is_none());
            assert_eq!(j.records.len(), start);
        }
        s.scratch.journal = j;
        s.scratch.reset(watermark);
        let mut j = core::mem::take(&mut s.scratch.journal);
        assert!(!j.before_node(id.slot, &mut s.nodes).unwrap());
        j.replay(0, &mut s).unwrap();
        assert_eq!(s.nodes.get(id).unwrap().0.try_string().unwrap(), "original");
    }

    #[test]
    fn missing_preimages_and_missing_reserved_record_return_faults() {
        let mut s = crate::CoreSession::new(1);
        let mut j = TxnJournal::default();
        assert_eq!(j.replay(1, &mut s), Err(CoreFault::OutOfBounds));
        j.record(Undo::Layout(0, TouchStamp::default()));
        assert_eq!(j.replay(0, &mut s), Err(CoreFault::InvalidPlan));
        j.record(Undo::MetaPage(0));
        assert_eq!(j.replay(0, &mut s), Err(CoreFault::OutOfBounds));
        assert_eq!(
            s.protocol.finish(None, None, || panic!("no reservation")),
            Err(CoreVerdict::ResourceExhausted)
        );
    }

    /// Forgetting settled records keeps the refusal it is told to keep, at the front, and
    /// gives back the room a backlog grew.
    #[test]
    fn forgetting_records_keeps_the_last_refusal() {
        let mut protocol = PreAdmissionReserve::default();
        let refusal = Some(RefusalCause::Fault(CoreFault::DivByZero));
        for n in 0..1_000 {
            protocol.reserve(Limits::default()).unwrap();
            let cause = if n == 500 { refusal } else { None };
            protocol.finish(None, cause, || Ok(())).unwrap();
        }
        assert_eq!(protocol.forget(1_000, Some(500)), 999);
        assert_eq!(protocol.records().len(), 1);
        assert_eq!(protocol.records()[0].refusal, refusal);
        assert!(protocol.records.capacity() <= 4);
        assert_eq!(protocol.forget(1, None), 1);
        assert!(protocol.records().is_empty());
    }

    #[test]
    fn phase_revisions_must_fit_both_the_clock_and_the_reservation() {
        let mut protocol = PreAdmissionReserve::default();
        protocol.reserve(Limits::default()).unwrap();
        assert_eq!(
            protocol.next_revision(Revision(3)),
            Err(CoreFault::ResourceExhausted)
        );
        protocol.reserved_end = Revision(u64::MAX);
        assert_eq!(
            protocol.next_revision(Revision(u64::MAX)),
            Err(CoreFault::ResourceExhausted)
        );
    }

    #[test]
    fn refusal_finishes_in_the_reserved_record_and_clocks_never_wrap() {
        let mut protocol = PreAdmissionReserve::default();
        protocol.reserve(Limits::default()).unwrap();
        let address = protocol.records.as_ptr();
        let capacity = protocol.records.capacity();
        assert_eq!(protocol.records.len(), 1);
        assert!(protocol.records().is_empty());
        protocol
            .finish(
                None,
                Some(RefusalCause::Fault(CoreFault::DivByZero)),
                || Ok(()),
            )
            .unwrap();
        assert_eq!(protocol.records().as_ptr(), address);
        assert_eq!(protocol.records.capacity(), capacity);
        assert_eq!(protocol.records().len(), 1);
        for (revision, stamp) in [(u64::MAX - 2, 0), (0, u64::MAX)] {
            protocol.revision = Revision(revision);
            protocol.stamp = DedupStamp(stamp);
            assert_eq!(
                protocol.reserve(Limits::default()),
                Err(CoreVerdict::ResourceExhausted)
            );
            assert_eq!(protocol.clocks(), (Revision(revision), DedupStamp(stamp)));
            assert_eq!(protocol.records.len(), 1);
        }
    }
}

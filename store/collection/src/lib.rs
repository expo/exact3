//! Durable collection edits and coverage over the byte store (LLP 1172.026.005).

#![forbid(unsafe_code)]

mod coverage;
pub mod layout;
mod origin;
pub use origin::{OriginLinks, ProjectedOrigin};
mod pages;
mod point;
mod reclaim;
mod served_page;
pub use served_page::{Checkpoint, PagedCollection, PreparedPages, ServedPages};
pub mod storage;
pub use window::View;
mod tickets;
mod window;

use exact_collection_api::ordered::Map;
pub(crate) use exact_collection_api::store_refusal;
use exact_collection_api::{
    Ack, Advance, ApplyReply, Batch, CollectionId, Coverage, Cut, Delta, Descriptor,
    DescriptorError, Durability, RecordEdit, Refusal, Resume, Row, SourceId, SourceState, Span,
    Ticket, Value,
};
use exact_store_api::{Batch as StoreBatch, Refusal as StoreRefusal, Store, StoreRead};
use std::{
    cell::{Cell, RefCell},
    ops::Deref,
};
use storage::{head_key, primary_key, read_head, read_primary, state_key};
use tickets::Tickets;

/// One serialized owner of a partition's store handle. Native callers use an exclusive handle.
pub struct Engine<'a, S> {
    schema: &'a Descriptor<'a>,
    store: S,
    jobs: reclaim::Jobs,
    tickets: RefCell<Tickets>,
    reclaim_steps: u8,
    maintenance_owed: bool,
    durable: bool,
    uncertain: Cell<bool>,
    window: window::Window,
    origin: Option<origin::Origin<'a>>,
}

/// The partition owner's plain batch port for the binary carrier.
pub struct PartitionGrant<'engine, 'schema, S> {
    engine: &'engine mut Engine<'schema, S>,
    grant: u64,
}

impl<S: Store> PartitionGrant<'_, '_, S> {
    pub fn begin_page(&mut self, collection: CollectionId, span: Span) -> Result<Ticket, Refusal> {
        self.begin_page_for(None, collection, span)
    }

    fn begin_page_for(
        &mut self,
        bound: Option<SourceId>,
        collection: CollectionId,
        span: Span,
    ) -> Result<Ticket, Refusal> {
        if self.engine.uncertain.get() {
            return Err(Refusal::LostAuthority);
        }
        let (descriptor, source) = self.engine.collection_source(collection)?;
        if bound.is_some_and(|bound| bound != source) {
            return Err(Refusal::WrongSource);
        }
        let keys = coverage::SpanKeys::new(descriptor, &span)?;
        let captured_seq = self.engine.head(source)?;
        let ticket = self.engine.tickets.get_mut().capture(
            Ticket {
                grant: self.grant,
                source,
                collection,
                span,
                captured_seq,
                nonce: 0,
            },
            keys,
        )?;
        self.engine.view_notice(ViewNotice::Tickets);
        Ok(ticket)
    }

    pub fn cancel_page(&mut self, ticket: &Ticket) -> Result<(), Refusal> {
        self.engine.tickets.get_mut().cancel(self.grant, ticket)?;
        self.engine.view_notice(ViewNotice::Tickets);
        Ok(())
    }

    pub fn apply(&mut self, input: &Batch) -> ApplyReply {
        let prepared = self
            .engine
            .prepare(self.grant, input, None, false, |_| Ok(()));
        self.engine.apply_prepared(input, prepared)
    }

    /// Reads the current head if this delivery was already committed.
    pub fn repeated_head(&self, source: SourceId, seq: u64) -> Result<Option<u64>, Refusal> {
        let head = self.engine.delivery_head(source)?;
        Ok((seq <= head).then_some(head))
    }

    /// Stops when the packet or the work used to classify it exceeds the light budget.
    pub fn fits_packet(&self, input: &Batch, limit: usize) -> Result<bool, Refusal> {
        let prepared = self
            .engine
            .prepare(self.grant, input, Some(limit), false, |_| Ok(()));
        self.engine.packet_fits(prepared, limit)
    }
}

/// The native port is bound to one source. A shared borrow allows record reads.
pub struct SourceGrant<E> {
    engine: E,
    grant: u64,
    source: SourceId,
}

impl<'schema, S: Store, E: Deref<Target = Engine<'schema, S>>> SourceGrant<E> {
    fn check_batch(&self, input: &Batch) -> Result<(), Refusal> {
        if self.engine.uncertain.get() {
            return Err(Refusal::LostAuthority);
        }
        (input.source == self.source)
            .then_some(())
            .ok_or(Refusal::WrongSource)
    }

    /// Reads this source's committed head and resume tokens under the partition fence.
    /// A successful strict commit by any source sets the handle's durability answer.
    /// An applied relaxed commit by any source clears it.
    pub fn resume(&self) -> Result<Resume, Refusal> {
        self.engine.resume(self.source)
    }

    /// Reads an opaque record by name at the committed head.
    pub fn record(&self, name: &[u8]) -> Result<Option<Vec<u8>>, Refusal> {
        self.check_read()?;
        let key = storage::named_record_key(self.source, name)?;
        self.engine
            .fence(self.engine.store.get(&key).map_err(store_refusal))
    }

    /// Visits at most `limit` records in ascending name order, strictly after `after`.
    /// Pass the last visited name to resume. Returning false stops after that record.
    pub fn records(
        &self,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.check_read()?;
        self.engine.fence(storage::visit_records(
            &self.engine.store,
            self.source,
            prefix,
            after,
            limit,
            visit,
        ))
    }

    fn check_read(&self) -> Result<(), Refusal> {
        if self.engine.uncertain.get() {
            return Err(Refusal::LostAuthority);
        }
        self.engine.check_source(self.source)
    }
}

impl<S: Store> SourceGrant<&mut Engine<'_, S>> {
    pub fn begin_page(&mut self, collection: CollectionId, span: Span) -> Result<Ticket, Refusal> {
        self.engine
            .source_grant(self.grant)
            .begin_page_for(Some(self.source), collection, span)
    }

    pub fn cancel_page(&mut self, ticket: &Ticket) -> Result<(), Refusal> {
        if ticket.source != self.source {
            return Err(Refusal::WrongSource);
        }
        self.engine.source_grant(self.grant).cancel_page(ticket)
    }

    pub fn apply(&mut self, input: &Batch) -> ApplyReply {
        if let Err(error) = self.check_batch(input) {
            return ApplyReply::Refused(error);
        }
        self.engine.source_grant(self.grant).apply(input)
    }

    /// Applies byte records owned by this source in the same commit as rows and tokens.
    ///
    /// A byte-store operation is not a named record edit.
    /// ```compile_fail,E0308
    /// use exact_collection::Engine;
    /// use exact_collection_api::Batch;
    /// use exact_store_api::{Operation, Store};
    /// fn apply<S: Store>(engine: &mut Engine<'_, S>, batch: &Batch, raw: &[Operation]) {
    ///     engine.source_grant_for(batch.source, 7).apply_with_records(batch, raw);
    /// }
    /// ```
    pub fn apply_with_records(&mut self, input: &Batch, records: &[RecordEdit<'_>]) -> ApplyReply {
        self.apply_with_local(input, records, &[])
    }

    /// Stages point edits to owner-local collections alongside a source batch.
    pub fn apply_with_local(
        &mut self,
        input: &Batch,
        records: &[RecordEdit<'_>],
        local: &[Delta],
    ) -> ApplyReply {
        let prepared = self.prepare_mixed(input, records, local, None);
        self.engine.apply_prepared(input, prepared)
    }

    pub fn fits_packet(&self, input: &Batch, limit: usize) -> Result<bool, Refusal> {
        self.check_batch(input)?;
        let prepared = self
            .engine
            .prepare(self.grant, input, Some(limit), false, |_| Ok(()));
        self.engine.packet_fits(prepared, limit)
    }

    pub fn fits_packet_with_local(
        &self,
        input: &Batch,
        records: &[RecordEdit<'_>],
        local: &[Delta],
        limit: usize,
    ) -> Result<bool, Refusal> {
        let prepared = self.prepare_mixed(input, records, local, Some(limit));
        self.engine.packet_fits(prepared, limit)
    }

    fn prepare_mixed(
        &self,
        input: &Batch,
        records: &[RecordEdit<'_>],
        local: &[Delta],
        limit: Option<usize>,
    ) -> Result<Prepared, Refusal> {
        self.check_batch(input)?;
        let engine = &self.engine;
        engine.prepare(self.grant, input, limit, !local.is_empty(), |writes| {
            writes.source_records(self.source, records)?;
            writes.local_points(engine.schema, &engine.store, &engine.jobs, local)
        })
    }
}

trait ViewObserver: std::any::Any + Send + Sync {
    fn notice(&mut self, schema: &Descriptor<'_>, tickets: &Tickets, input: ViewNotice<'_>);
}

enum ViewNotice<'a> {
    Commit(&'a Batch, &'a StoreBatch, u64),
    Mark(CollectionId, &'a Span),
    Tickets,
}

enum Prepared {
    Repeated(u64),
    Commit(StoreBatch, Ack, reclaim::Jobs, tickets::TicketEdits),
}

/// A checked collection open and its pending layout changes.
pub struct PreparedOpen<'a> {
    schema: &'a Descriptor<'a>,
    jobs: reclaim::Jobs,
    layout: Option<(CollectionId, StoreBatch)>,
}

impl<'a> PreparedOpen<'a> {
    pub fn flat(
        schema: &'a Descriptor<'a>,
        store: &dyn StoreRead,
    ) -> Result<Self, DescriptorError> {
        schema.validate()?;
        Self::read::<false>(schema, store)
    }

    fn read<const ALLOW_LOCAL: bool>(
        schema: &'a Descriptor<'a>,
        store: &dyn StoreRead,
    ) -> Result<Self, DescriptorError> {
        served_page::check_flat_sources(schema, store)?;
        let jobs = reclaim::load(schema, store)
            .map_err(|(id, error)| DescriptorError::OpenStore(id, error))?;
        let layout = layout::prepare::<ALLOW_LOCAL>(schema, store)?;
        Ok(Self {
            schema,
            jobs,
            layout,
        })
    }

    pub fn take_layout(&mut self) -> Option<StoreBatch> {
        self.layout.take().map(|(_, batch)| batch)
    }

    /// Install the prepared layout using the writable handle from the same lease.
    pub fn attach<S: Store>(self, mut store: S) -> Result<Engine<'a, S>, DescriptorError> {
        if let Some((id, batch)) = self.layout {
            store
                .commit(&batch, exact_store_api::Durability::Strict)
                .map_err(|e| DescriptorError::OpenStore(id, store_refusal(e)))?;
        }
        Ok(Engine::from_store(self.schema, store, self.jobs, None))
    }
}

impl<'a, S: Store> Engine<'a, S> {
    pub fn new(schema: &'a Descriptor<'a>, store: S) -> Result<Self, DescriptorError> {
        PreparedOpen::flat(schema, &store)?.attach(store)
    }

    /// Opens a native partition with resident collections owned by the caller.
    pub fn new_with_local_collections(
        schema: &'a Descriptor<'a>,
        store: S,
    ) -> Result<Self, DescriptorError> {
        schema.validate_with_local_collections()?;
        PreparedOpen::read::<true>(schema, &store)?.attach(store)
    }

    fn from_store(
        schema: &'a Descriptor<'a>,
        store: S,
        jobs: reclaim::Jobs,
        origin: Option<origin::Origin<'a>>,
    ) -> Self {
        let durable = store.opened_durable();
        Self {
            schema,
            store,
            jobs,
            tickets: RefCell::default(),
            reclaim_steps: 0,
            maintenance_owed: true,
            durable,
            uncertain: Cell::new(false),
            window: Default::default(),
            origin,
        }
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn into_store(self) -> S {
        self.store
    }

    /// Returns the unbound partition owner's grant for the binary carrier's plain operations.
    pub fn source_grant(&mut self, grant: u64) -> PartitionGrant<'_, 'a, S> {
        PartitionGrant {
            engine: self,
            grant,
        }
    }

    /// Returns the source-bound grant a native driver uses.
    /// Use the owner's grant identifier, fresh across reopened handles.
    pub fn source_grant_for(&mut self, source: SourceId, grant: u64) -> SourceGrant<&mut Self> {
        SourceGrant {
            engine: self,
            grant,
            source,
        }
    }

    pub fn source_read_grant(&self, source: SourceId, grant: u64) -> SourceGrant<&Self> {
        SourceGrant {
            engine: self,
            grant,
            source,
        }
    }

    /// The owner stops posting under the ended grant and calls this to retire its tickets.
    pub fn end_grant(&mut self, grant: u64) {
        self.tickets.get_mut().end(grant);
        self.window.end(Some(grant));
        self.view_notice(ViewNotice::Tickets);
    }

    /// Fence this handle after losing a posted commit reply.
    pub fn lose_reply(&mut self) {
        self.durable = false;
        self.retire_partition();
        self.window.end(None);
    }

    fn fence<T>(&self, result: Result<T, Refusal>) -> Result<T, Refusal> {
        if matches!(result, Err(Refusal::HostFailure)) {
            self.retire_partition();
        }
        result
    }

    fn retire_partition(&self) {
        self.uncertain.set(true);
        self.tickets.borrow_mut().clear();
    }

    /// Reads the committed head, tokens and whether the handle's image survives a power cut.
    /// A successful strict commit by any source sets the durability answer.
    /// An applied relaxed commit, a failed commit or a lost commit reply clears it.
    /// If fenced, reopen with a new engine before resuming.
    pub fn resume(&self, source: SourceId) -> Result<Resume, Refusal> {
        if self.uncertain.get() {
            return Err(Refusal::LostAuthority);
        }
        self.check_source(source)?;
        let records = self.fence(
            self.store
                .get_many(&[&head_key(source), &state_key(source)])
                .map_err(store_refusal),
        )?;
        let [head, state] = records.try_into().map_err(|_| Refusal::DamagedStore)?;
        if head.is_none() && state.is_some() {
            return Err(Refusal::DamagedStore);
        }
        Ok(Resume {
            head: read_head(head)?,
            tokens: state.unwrap_or_default(),
            durable: self.durable,
        })
    }

    pub fn lookup(&self, collection: CollectionId, key: &[Value]) -> Result<Option<Row>, Refusal> {
        if self.origin.is_some() {
            return Err(Refusal::WrongCollection);
        }
        if self.uncertain.get() {
            return Err(Refusal::LostAuthority);
        }
        let collection = self
            .schema
            .collection(collection)
            .map_err(|_| Refusal::WrongCollection)?;
        let key = primary_key(collection, key)?;
        Ok(self
            .fence(self.lookup_record(collection, &key))?
            .map(|record| record.body))
    }

    fn lookup_record(
        &self,
        collection: &exact_collection_api::Collection<'_>,
        key: &[u8],
    ) -> Result<Option<storage::PrimaryRecord>, Refusal> {
        let record = match storage::marker(collection) {
            None => read_primary(collection, key, self.store.get(key).map_err(store_refusal)?)?,
            Some(mark) => {
                let values = (mark.rows)(collection, &[key], &self.store)?;
                storage::read_row(collection, key, &mut values.into_iter())?
            }
        };
        let Some(record) = record else {
            return Ok(None);
        };
        let generation = coverage::at_row(&self.store, &self.jobs, collection, &record.position)?;
        Ok((generation == record.generation).then_some(record))
    }

    /// Reads coverage immediately before or from a cut in the committed partition.
    pub fn coverage(
        &self,
        collection: CollectionId,
        prefix: &[Value],
        cut: &Cut,
        before: bool,
    ) -> Result<Coverage, Refusal> {
        if self.origin.is_some() {
            return Err(Refusal::WrongCollection);
        }
        if self.uncertain.get() {
            return Err(Refusal::LostAuthority);
        }
        let collection = self
            .schema
            .collection(collection)
            .map_err(|_| Refusal::WrongCollection)?;
        self.fence(coverage::at_cut(
            &self.store,
            &self.jobs,
            collection,
            prefix,
            cut,
            before,
        ))
    }

    /// Commits local point edits strictly without advancing any source.
    pub fn apply_local(&mut self, local: &[Delta]) -> Result<(), Refusal> {
        if self.uncertain.get() {
            return Err(Refusal::LostAuthority);
        }
        if local.is_empty() {
            return Ok(());
        }
        if self.origin.is_some() {
            return Err(Refusal::WrongCollection);
        }
        let mut writes = point::Writes::new(None);
        self.fence(writes.local_points(self.schema, &self.store, &self.jobs, local))?;
        let batch = writes.finish(false)?;
        if batch.entries().next().is_none() {
            return Ok(());
        }
        self.commit(&batch, exact_store_api::Durability::Strict)
    }

    /// Evicts a span without advancing its source.
    pub fn mark_hole(&mut self, collection: CollectionId, span: &Span) -> Result<(), Refusal> {
        if self.uncertain.get() {
            return Err(Refusal::LostAuthority);
        }
        let (descriptor, _) = self.collection_source(collection)?;
        let mut marks = coverage::Marks::default();
        let keys = coverage::SpanKeys::new(descriptor, span)?;
        let mut writes = point::Writes::new(None);
        self.fence(marks.stage(
            &self.store,
            &self.jobs,
            descriptor,
            keys,
            Coverage::Hole,
            None,
            &mut writes,
        ))?;
        let mut tickets = tickets::TicketEdits::default();
        tickets.retire(collection, None);
        self.commit_marks(
            &writes.finish(true)?,
            exact_store_api::Durability::Strict,
            marks.into_jobs(),
            tickets,
        )?;
        self.view_notice(ViewNotice::Mark(collection, span));
        Ok(())
    }

    /// Runs at most one store slice between applies. True means more is owed.
    pub fn maintain(&mut self) -> Result<bool, Refusal> {
        if self.uncertain.get() {
            return Err(Refusal::LostAuthority);
        }
        if self.maintenance_owed {
            let result = self.store.maintain().map_err(store_refusal);
            self.maintenance_owed = self.fence(result)?;
        }
        Ok(self.maintenance_owed)
    }

    /// Whether the next `maintain` would ask the store for a slice. A commit that
    /// succeeds or is refused as busy leaves one owed.
    pub fn maintenance_owed(&self) -> bool {
        self.maintenance_owed
    }

    fn drain_store(&mut self) -> Result<(), Refusal> {
        loop {
            let result = self.store.maintain().map_err(store_refusal);
            if !self.fence(result)? {
                break;
            }
        }
        self.maintenance_owed = false;
        Ok(())
    }

    fn collection_source(
        &self,
        id: CollectionId,
    ) -> Result<(&exact_collection_api::Collection<'_>, SourceId), Refusal> {
        if self.origin.is_some() {
            return Err(Refusal::WrongCollection);
        }
        let source = self
            .schema
            .sources
            .iter()
            .find(|source| source.collections.contains(&id))
            .ok_or(Refusal::WrongCollection)?
            .id;
        self.schema
            .collection(id)
            .map(|collection| (collection, source))
            .map_err(|_| Refusal::WrongCollection)
    }

    fn check_source(&self, source: SourceId) -> Result<(), Refusal> {
        if self.origin.is_some() {
            return Err(Refusal::WrongSource);
        }
        self.schema
            .sources
            .iter()
            .any(|row| row.id == source)
            .then_some(())
            .ok_or(Refusal::WrongSource)
    }

    fn head(&self, source: SourceId) -> Result<u64, Refusal> {
        read_head(self.fence(self.store.get(&head_key(source)).map_err(store_refusal))?)
    }

    fn delivery_head(&self, source: SourceId) -> Result<u64, Refusal> {
        if self.uncertain.get() {
            return Err(Refusal::LostAuthority);
        }
        self.check_source(source)?;
        self.head(source)
    }

    fn packet_fits(
        &self,
        prepared: Result<Prepared, Refusal>,
        limit: usize,
    ) -> Result<bool, Refusal> {
        match self.fence(prepared) {
            Ok(_) => Ok(true),
            Err(Refusal::OversizeBatch(size)) if size.limit == limit as u64 => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn prepare(
        &self,
        grant: u64,
        input: &Batch,
        limit: Option<usize>,
        needs_strict: bool,
        stage_extra: impl FnOnce(&mut point::Writes) -> Result<(), Refusal>,
    ) -> Result<Prepared, Refusal> {
        let head = self.delivery_head(input.source)?;
        if input.seq <= head {
            return Ok(Prepared::Repeated(head));
        }
        let successor = head + 1;
        if input.seq != successor {
            return Err(Refusal::Gap(successor));
        }

        if needs_strict && input.durability != Durability::Strict {
            return Err(Refusal::StrictRequired);
        }
        let mut writes = point::Writes::new(limit);
        writes.put(head_key(input.source), successor.to_be_bytes().into())?;
        match &input.state {
            SourceState::Keep => {}
            SourceState::Advance(Advance { expected, next }) => {
                let key = state_key(input.source);
                let prior = self.store.get(&key).map_err(store_refusal)?;
                if prior.as_deref().unwrap_or_default() != expected {
                    return Err(Refusal::StatePrecondition);
                }
                writes.payload(next.len())?;
                writes.put(key, next.clone())?;
            }
        }
        let tickets = self.tickets.borrow();
        #[cfg(debug_assertions)]
        tickets.visits.set((0, 0));
        let staged = pages::Apply::stage(
            self.schema,
            &self.store,
            &self.jobs,
            &tickets,
            grant,
            input,
            &mut writes,
        )?;
        stage_extra(&mut writes)?;
        let batch = writes.finish(staged.has_hole)?;
        Ok(Prepared::Commit(
            batch,
            Ack {
                counts: staged.counts,
                seq: successor,
                durability: input.durability.clone(),
            },
            staged.marks.into_jobs(),
            staged.ticket_edits,
        ))
    }

    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn page_visits(&self) -> (usize, usize) {
        self.tickets.borrow().visits.get()
    }

    fn apply_prepared(&mut self, input: &Batch, prepared: Result<Prepared, Refusal>) -> ApplyReply {
        let (batch, ack, jobs, tickets) = match self.fence(prepared) {
            Ok(Prepared::Repeated(head)) => return ApplyReply::Repeated(head),
            Ok(Prepared::Commit(batch, ack, jobs, tickets)) => (batch, ack, jobs, tickets),
            Err(error) => return ApplyReply::Refused(error),
        };
        let durability = match input.durability {
            Durability::Strict => exact_store_api::Durability::Strict,
            Durability::Relaxed => exact_store_api::Durability::Relaxed,
        };
        if let Err(error) = self.commit_marks(&batch, durability, jobs, tickets) {
            return ApplyReply::Refused(error);
        }
        self.view_notice(ViewNotice::Commit(input, &batch, ack.seq));
        ApplyReply::Accepted(ack)
    }

    fn commit_marks(
        &mut self,
        batch: &StoreBatch,
        durability: exact_store_api::Durability,
        jobs: reclaim::Jobs,
        tickets: tickets::TicketEdits,
    ) -> Result<(), Refusal> {
        self.commit(batch, durability)?;
        tickets.publish(self.tickets.get_mut());
        for (id, new) in jobs {
            self.jobs.get_or_insert(id, Map::new).extend(new);
        }
        Ok(())
    }

    fn commit(
        &mut self,
        batch: &StoreBatch,
        durability: exact_store_api::Durability,
    ) -> Result<(), Refusal> {
        self.commit_store(batch, durability).map_err(store_refusal)
    }

    fn commit_store(
        &mut self,
        batch: &StoreBatch,
        durability: exact_store_api::Durability,
    ) -> Result<(), StoreRefusal> {
        match self.store.commit(batch, durability) {
            Ok(()) => {
                self.durable = durability == exact_store_api::Durability::Strict;
                self.maintenance_owed = true;
                Ok(())
            }
            Err(error @ StoreRefusal::HostFailure(_)) => {
                self.lose_reply();
                Err(error)
            }
            Err(error) => {
                self.durable = false;
                if matches!(error, StoreRefusal::Busy) {
                    self.maintenance_owed = true;
                }
                Err(error)
            }
        }
    }
}

#[cold]
fn invariant(message: &str) -> ! {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = message;
        core::arch::wasm32::unreachable()
    }
    #[cfg(not(target_arch = "wasm32"))]
    panic!("{message}");
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "../tests/model/abort.rs"]
mod abort;

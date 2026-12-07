//! A served collection's partition: the store's source port in place of the origin's. Its
//! rows are its source's, committed by one replace of the whole collection per reply, in
//! one strict batch; its head is the source's sequence, which names no operation; its
//! window is read forward from the start through one lease of the store's window.
//!
//! A read or a replace the store refuses busy, or whose handle fails, is never answered
//! with that refusal: the work stays posted and runs again at the writer's next step, so a
//! request is either still out, with a step scheduled that asks again, or settled with
//! what the store holds. A replace whose commit's answer was lost is settled only by the
//! head on a later handle.

use crate::{Engine, SlotKind};
use exact_collection_api::origin::{collection_id, StoreWhy};
use exact_collection_api::{
    Anchor, ApplyReply, Batch, Collection, CollectionId, Cut, Delta, DeltaEdit, Demand, Descriptor,
    Durability, Page, Refusal, Row, SourceId, SourceState, Span, Value,
};
use exact_collection_door::{
    CollectionOp, CollectionReply, OriginHead, OriginRefusal, OriginWindow, ReplaceRefusal,
};
use exact_store_api::Store;

/// The source that serves the partition's one collection, as its catalog names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Served {
    pub(crate) source: SourceId,
    pub(crate) collection: CollectionId,
    /// The place of the reply-position field of a collection in served order: its order is
    /// that one field, outside its key.
    pub(crate) ranked: Option<usize>,
}

/// A served partition: its source, the grant of the next replace attempt, and the
/// sequence of an attempt whose commit may have landed.
pub(crate) struct Part {
    pub(crate) served: Served,
    /// Each attempt takes one grant and ends it.
    grants: u64,
    /// The sequence of the last attempt's batch when its commit's answer was lost: the
    /// source's head on the next handle says whether it landed.
    pub(crate) unknown: Option<u64>,
    /// After the store refused a commit busy: the maintenance slices still allowed before
    /// the next attempt, as for an edit ([`crate::SLICES`]).
    pub(crate) tending: usize,
    /// Attempts in a row the store refused for now, up to [`PASSES`], one count a slot
    /// (open, read, replace): each unit's own, from its post or its slot's last answer.
    waits: [u32; SlotKind::Read as usize + 1],
    /// A reopen was refused as superseded: another writer owns the directory.
    pub(crate) superseded: bool,
    #[cfg(test)]
    pub(crate) seed: crate::tests::Seed,
    /// The last unit waited (for a seed).
    #[cfg(test)]
    pub(crate) waited: bool,
}

/// The collection ids a launch computed to find a source serving it: counted in tests,
/// nothing in a build.
#[derive(Default)]
pub(crate) struct Lookups(#[cfg(test)] pub(crate) usize);

impl Lookups {
    fn count(&mut self) {
        #[cfg(test)]
        {
            self.0 += 1;
        }
    }
}

/// The most units in a row the store may refuse for now (busy, or a failed handle) before
/// the unit is answered with that refusal: forty, each after the worker's rest of 50 ms, so
/// two seconds and more of a store that refused every attempt, where a passing fault takes
/// one or two; inside the session's ten-second close, so a close after it reports the
/// settled answer. The next launch asks the source again.
pub(crate) const PASSES: u32 = 40;

/// What one unit of a served read or replace did.
pub(crate) enum Unit<T> {
    /// Its answer.
    Done(T),
    /// It ran a maintenance slice the store owed before the work's next attempt.
    Tended,
    /// The store refused for now, busy or failed, and nothing was written that the
    /// partition does not hold as unknown: the work stays posted and runs again at the
    /// next step. `dropped`: the failure fenced the handle, so the next step reopens it.
    Later { dropped: bool },
}

impl Part {
    pub(crate) fn new(served: Served) -> Self {
        Self {
            served,
            grants: 1,
            unknown: None,
            tending: 0,
            waits: Default::default(),
            superseded: false,
            #[cfg(test)]
            seed: crate::tests::Seed::None,
            #[cfg(test)]
            waited: false,
        }
    }

    /// The refusal count for this operation's slot.
    fn slot(&self, op: &CollectionOp) -> usize {
        #[cfg(test)]
        if self.seed == crate::tests::Seed::SharedCount {
            return 0;
        }
        SlotKind::from(op.kind()) as usize
    }

    /// A new unit posted in `op`'s slot: its count starts again.
    pub(crate) fn posted(&mut self, op: &CollectionOp) {
        #[cfg(test)]
        if self.seed == crate::tests::Seed::SharedCount {
            return;
        }
        self.fresh(op);
    }

    /// `op` answered: its slot's count starts again.
    pub(crate) fn fresh(&mut self, op: &CollectionOp) {
        let at = self.slot(op);
        self.waits[at] = 0;
    }

    /// After a unit the store refused for now (`dropped`: a failed handle, not busy): its
    /// answer once the store refused [`PASSES`] of its attempts in a row, none before.
    pub(crate) fn gives_up(&mut self, op: &CollectionOp, dropped: bool) -> Option<CollectionReply> {
        let at = self.slot(op);
        self.waits[at] += 1;
        #[cfg(test)]
        let waits = match self.seed {
            crate::tests::Seed::Unbounded => 0,
            _ => self.waits[at],
        };
        #[cfg(not(test))]
        let waits = self.waits[at];
        if waits < PASSES {
            return None;
        }
        let why = match dropped {
            true => StoreWhy::ReopenStore,
            false => StoreWhy::RetryWhenAvailable,
        };
        Some(self.settled(op, OriginRefusal::Store(why)))
    }

    /// `op` answered with `why`, final. A replace whose commit may have landed is answered
    /// `RecoveryRequired` unless `why` names another writer: whether the store holds the
    /// reply is unknown, and the next launch reads what it holds.
    pub(crate) fn settled(&mut self, op: &CollectionOp, why: OriginRefusal) -> CollectionReply {
        self.fresh(op);
        match op {
            CollectionOp::Open { .. } => CollectionReply::Opened(Err(why)),
            CollectionOp::Read { .. } => CollectionReply::Read(Err(why)),
            CollectionOp::Replace { .. } => {
                let superseded = OriginRefusal::Store(StoreWhy::OpenAsCurrentWriter);
                let why = match self.unknown.take() {
                    Some(_) if why != superseded => OriginRefusal::RecoveryRequired,
                    _ => why,
                };
                CollectionReply::Replaced(Err(ReplaceRefusal::Port(why)))
            }
            CollectionOp::Edit(_) | CollectionOp::CommitPage(_) => {
                unreachable!("a served partition answers an edit at once and takes no page")
            }
        }
    }

    /// One unit of the replace of every row with `rows`, in one strict batch of the
    /// source at the head's successor, under a grant of its own. After an attempt whose
    /// commit's answer was lost, the head on this handle first says whether it landed: at
    /// or past that batch's sequence it did, and the replace answers that head; below it,
    /// it did not, and the replace is attempted again. A busy store or a failed handle
    /// leaves it posted ([`Unit::Later`]); a definite refusal, before anything could
    /// land, is its answer. `rows` are kept for the next attempt.
    pub(crate) fn replace<S: Store>(
        &mut self,
        engine: &mut Engine<'_, S>,
        rows: &mut Vec<Row>,
        admitted: bool,
    ) -> Unit<Result<OriginHead, ReplaceRefusal>> {
        if let Some(seq) = self.unknown {
            match self.served.head(engine) {
                Ok(head) if head.seq >= seq => {
                    self.unknown = None;
                    return Unit::Done(Ok(head));
                }
                Ok(_) => self.unknown = None,
                #[cfg(test)]
                Err(_) if self.seed == crate::tests::Seed::SettleUnknown => {
                    let why = OriginRefusal::Store(StoreWhy::ReopenStore);
                    return Unit::Done(Err(ReplaceRefusal::Port(why)));
                }
                // Whatever the store answers, the outcome is still unknown: ask again.
                Err(why) => return later(&why),
            }
        }
        // Not open: refused by name, once the head has said whether an earlier attempt
        // landed.
        if !admitted {
            return Unit::Done(Err(ReplaceRefusal::NotOpened));
        }
        #[cfg(test)]
        let unchecked = self.seed == crate::tests::Seed::TiedPositions;
        #[cfg(not(test))]
        let unchecked = false;
        // Refused before the head is read, as the store refuses a page that repeats a key.
        if !unchecked && !self.served.ranks(rows) {
            return Unit::Done(Err(ReplaceRefusal::Store(Refusal::WrongPage)));
        }
        let head = match self.served.head(engine) {
            Ok(head) => head.seq,
            #[cfg(test)]
            Err(why) if self.seed == crate::tests::Seed::UnattemptedAck && passing(&why) => {
                self.unknown = Some(0);
                return later(&why);
            }
            Err(why) if passing(&why) => return later(&why),
            Err(why) => return Unit::Done(Err(ReplaceRefusal::Store(why))),
        };
        let Some(seq) = head.checked_add(1) else {
            return Unit::Done(Err(ReplaceRefusal::Store(Refusal::Exhausted)));
        };
        let grant = self.grants;
        self.grants += 1;
        match self.served.commit(engine, grant, seq, rows) {
            #[cfg(test)]
            Ok(ack) if self.seed == crate::tests::Seed::CommitTwice => {
                let grant = self.grants;
                self.grants += 1;
                let again = self.served.commit(engine, grant, ack.seq + 1, rows);
                let seq = again.map_or(ack.seq, |again| again.seq);
                Unit::Done(Ok(OriginHead { seq, last_op: None }))
            }
            Ok(ack) => Unit::Done(Ok(OriginHead {
                seq: ack.seq,
                last_op: None,
            })),
            // The store's contract: a busy refusal leaves the batch absent. The engine owes
            // maintenance after it, which runs before the next attempt.
            Err(Refusal::Busy) => {
                self.tending = crate::SLICES;
                Unit::Later { dropped: false }
            }
            Err(why) if passing(&why) => {
                self.unknown = Some(seq);
                Unit::Later { dropped: true }
            }
            Err(why) => Unit::Done(Err(ReplaceRefusal::Store(why))),
        }
    }
}

/// Whether `why` passes: busy, or a failed or uncertain handle, which a reopen replaces.
pub(crate) fn passing(why: &Refusal) -> bool {
    matches!(
        why,
        Refusal::Busy | Refusal::HostFailure | Refusal::LostReply | Refusal::LostAuthority
    )
}

/// The unit waits; any refusal but busy leaves the handle failed or uncertain.
pub(crate) fn later<T>(why: &Refusal) -> Unit<T> {
    let dropped = !matches!(why, Refusal::Busy);
    Unit::Later { dropped }
}

impl Served {
    /// The source `schema` names for the collection `name` of `app_id`, if one serves it.
    pub(crate) fn of(
        schema: &Descriptor<'_>,
        app_id: &str,
        name: &str,
        lookups: &mut Lookups,
    ) -> Option<Self> {
        lookups.count();
        let collection = collection_id(app_id, name).ok()?;
        let source = schema
            .sources
            .iter()
            .find(|source| source.collections.contains(&collection))?;
        let ranked = schema.collection(collection).ok().and_then(ranked);
        Some(Self {
            source: source.id,
            collection,
            ranked,
        })
    }

    /// Whether `rows` may be the whole of a collection in served order: their positions
    /// strictly increase in the order given, as a reply's places do and as the stored
    /// window's check reads them back. A collection ordered by its key takes any rows the
    /// store takes.
    fn ranks(self, rows: &[Row]) -> bool {
        let Some(slot) = self.ranked else {
            return true;
        };
        let mut last = None;
        rows.iter().all(|row| match row.fields.get(slot) {
            Some(Value::Unsigned(position)) => last
                .replace(*position)
                .is_none_or(|prior| prior < *position),
            _ => false,
        })
    }

    /// The source's head: its committed sequence, which names no operation.
    pub(crate) fn head<S: Store>(self, engine: &Engine<'_, S>) -> Result<OriginHead, Refusal> {
        let resume = engine.resume(self.source)?;
        Ok(OriginHead {
            seq: resume.head,
            last_op: None,
        })
    }

    /// Up to `limit` rows forward from the start, at the source's head. The demand counts
    /// its anchor row among them: the anchor and `limit - 1` after it.
    pub(crate) fn read<S: Store>(
        self,
        engine: &mut Engine<'_, S>,
        limit: usize,
    ) -> Result<OriginWindow, Refusal> {
        let head = self.head(engine)?;
        let Some(after) = limit.checked_sub(1) else {
            let rows = Vec::new();
            return Ok(OriginWindow { head, rows });
        };
        let demand = Demand {
            collection: self.collection,
            prefix: Vec::new(),
            anchor: Anchor::Start,
            before: 0,
            after: u32::try_from(after).unwrap_or(u32::MAX),
            velocity_rows_per_second: 0.0,
        };
        let receipt = engine.open(demand)?;
        let rows = engine
            .current(receipt.lease)
            .map(|view| view.rows().take(limit).cloned().collect());
        let closed = engine.close(receipt.lease);
        let rows = rows?;
        closed?;
        Ok(OriginWindow { head, rows })
    }

    /// Commit `rows` as the whole collection at `seq`, under `grant`, which it ends; the
    /// rows are given back for another attempt. A refusal other than a host failure or a
    /// lost reply leaves the batch absent (`Store::commit`).
    fn commit<S: Store>(
        self,
        engine: &mut Engine<'_, S>,
        grant: u64,
        seq: u64,
        rows: &mut Vec<Row>,
    ) -> Result<exact_collection_api::Ack, Refusal> {
        let mut source = engine.source_grant_for(self.source, grant);
        let whole = Span {
            prefix: Vec::new(),
            lo: Cut::Low,
            hi: Cut::High,
        };
        let ticket = match source.begin_page(self.collection, whole) {
            Ok(ticket) => ticket,
            Err(why) => {
                engine.end_grant(grant);
                return Err(why);
            }
        };
        let page = Page {
            ticket,
            served_position: None,
            rows: std::mem::take(rows),
        };
        let batch = Batch {
            source: self.source,
            seq,
            state: SourceState::Keep,
            durability: Durability::Strict,
            deltas: vec![Delta {
                collection: self.collection,
                edit: DeltaEdit::Replace(page),
            }],
        };
        let reply = source.apply(&batch);
        engine.end_grant(grant);
        if let Some(Delta {
            edit: DeltaEdit::Replace(page),
            ..
        }) = batch.deltas.into_iter().next()
        {
            *rows = page.rows;
        }
        match reply {
            ApplyReply::Accepted(ack) => Ok(ack),
            ApplyReply::Repeated(_) => Err(Refusal::StatePrecondition),
            ApplyReply::Refused(why) => Err(why),
        }
    }
}

/// The place of the field a served collection is ordered by when that one field is outside
/// its key: the reply position of a collection in served order.
fn ranked(collection: &Collection<'_>) -> Option<usize> {
    match collection.order {
        [only] if !collection.primary.contains(&only.field) => {
            (collection.fields.iter()).position(|field| field.number == only.field)
        }
        _ => None,
    }
}

/// A store refusal as the origin port names its remedy.
pub(crate) fn port(why: Refusal) -> OriginRefusal {
    match why {
        Refusal::HostFailure => OriginRefusal::Store(StoreWhy::ReopenStore),
        Refusal::LostAuthority | Refusal::LostReply => OriginRefusal::RecoveryRequired,
        Refusal::Busy => OriginRefusal::Store(StoreWhy::RetryWhenAvailable),
        Refusal::Full => OriginRefusal::Store(StoreWhy::FreeSpaceAndRetry),
        Refusal::IncompatibleStore | Refusal::SchemaChanged => OriginRefusal::Descriptor,
        _ => OriginRefusal::Damaged,
    }
}

#[cold]
pub(crate) fn open_error(why: exact_collection_api::DescriptorError) -> crate::Refused {
    use exact_collection_api::DescriptorError::{
        OpenSource, OpenStore, PagedOwnershipChanged, PagedSourceOwnershipChanged,
    };
    match why {
        PagedOwnershipChanged(_) => crate::Refused::MigrationRequired,
        PagedSourceOwnershipChanged(id) => crate::Refused::SourceMigrationRequired(id),
        OpenStore(_, why) | OpenSource(_, why)
            if passing(&why) || matches!(why, Refusal::Full | Refusal::DamagedStore) =>
        {
            crate::Refused::Origin(port(why))
        }
        _ => crate::Refused::Partition(OriginRefusal::Descriptor),
    }
}

use crate::{
    coverage::{Marks, SpanKeys},
    layout::layout_key,
    point::{gather, position_error, Point, Rows, Writes},
    storage::{family_key, head_key, primary_key, state_key},
    store_refusal, Engine,
};
use exact_collection_api::{
    origin::collection_id, Collection, Counts, Coverage, Cut, Demand, Descriptor, DescriptorError,
    Layout, Presented, Refusal, Row, Scalar, SourceId, Span, Value, Wire,
};
use exact_store_api::{Bound, Durability, Range, Store, StoreRead, MAX_BATCH_BYTES};
use std::collections::BTreeSet;

mod checkpoint;
mod space;
pub use checkpoint::Checkpoint;
use checkpoint::Load;
use space::Spaces;

const PAGED_HEAD: u8 = 2;

#[inline(never)]
pub(crate) fn check_flat_sources(
    schema: &Descriptor<'_>,
    store: &dyn StoreRead,
) -> Result<(), DescriptorError> {
    for source in schema.sources {
        let refused = |why| match source.collections.first() {
            Some(&id) => DescriptorError::OpenStore(id, why),
            None => DescriptorError::OpenSource(source.id, why),
        };
        let head = store
            .read(&head_key(source.id))
            .map_err(|why| refused(store_refusal(why)))?;
        // An absent head is a source never written; a stored one is never empty.
        let Some(head) = head else {
            continue;
        };
        match paged_head(&head).map_err(refused)? {
            Some(_) => return Err(DescriptorError::PagedSourceOwnershipChanged(source.id)),
            // A flat writer's head is its sequence alone.
            None if head.len() != 8 => return Err(refused(Refusal::DamagedStore)),
            None => {}
        }
    }
    Ok(())
}

/// A source head with the paged marker: its sequence, the two names and the declaration
/// fingerprint, or damage when it is framed otherwise. Any other head is `None`.
fn paged_head(head: &[u8]) -> Result<Option<(u64, [&[u8]; 2], &[u8])>, Refusal> {
    let (Some(seq), Some((&PAGED_HEAD, mut input))) =
        (head.get(..8), head.get(8..).and_then(<[u8]>::split_first))
    else {
        return Ok(None);
    };
    let mut names = [&[][..]; 2];
    for name in &mut names {
        let len = u32::read(&mut input).map_err(|_| Refusal::DamagedStore)? as usize;
        let (stored, rest) = input.split_at_checked(len).ok_or(Refusal::DamagedStore)?;
        std::str::from_utf8(stored).map_err(|_| Refusal::DamagedStore)?;
        (*name, input) = (stored, rest);
    }
    let seq = u64::read(&mut &*seq).map_err(|_| Refusal::DamagedStore)?;
    if seq == 0 || input.len() != 32 {
        return Err(Refusal::DamagedStore);
    }
    Ok(Some((seq, names, input)))
}

/// A whole-collection page writer's validated declaration.
#[derive(Clone, Copy)]
pub struct PagedCollection<'a> {
    schema: &'a Descriptor<'a>,
    collection: &'a Collection<'a>,
    source: SourceId,
    names: (&'a str, &'a str),
    rank: Option<usize>,
    declaration: [u8; 32],
}

impl<'a> PagedCollection<'a> {
    pub fn admit(
        schema: &'a Descriptor<'a>,
        source: SourceId,
        app_id: &'a str,
        name: &'a str,
    ) -> Result<Self, DescriptorError> {
        schema.validate()?;
        let id = collection_id(app_id, name)
            .map_err(|_| DescriptorError::OpenStore(0, Refusal::WrongKey))?;
        let collection = schema
            .bound(source, id)
            .map_err(|_| DescriptorError::UnknownCollection(source, id))?;
        let invalid = || DescriptorError::OpenStore(id, Refusal::WrongShape);
        if collection.prefix_len != 0 {
            return Err(DescriptorError::InvalidPrefix(id));
        }
        let rank = match collection.order {
            [order] if !collection.primary.contains(&order.field) => {
                let slot = collection.fields.iter().position(|field| {
                    field.number == order.field && field.scalar == Scalar::Unsigned
                });
                Some(slot.filter(|_| !order.descending).ok_or_else(invalid)?)
            }
            _ => None,
        };
        Ok(Self {
            schema,
            collection,
            source,
            names: (app_id, name),
            rank,
            declaration: checkpoint::declaration(collection),
        })
    }

    pub fn attach<S: Store>(self, store: S) -> Result<ServedPages<'a, S>, DescriptorError> {
        Ok(self.prepare_open(&store)?.attach(store))
    }

    pub fn prepare_open(self, store: &dyn StoreRead) -> Result<PreparedPages<'a>, DescriptorError> {
        let id = self.collection.id;
        let opened = |why| DescriptorError::OpenStore(id, why);
        let migrate = DescriptorError::PagedOwnershipChanged(id);
        let (_, checkpoint) = self.resume(store, migrate, |why| match why {
            Refusal::WrongSource => migrate,
            _ => opened(why),
        })?;
        if store
            .read(&family_key(id, 8, false))
            .map_err(|why| opened(store_refusal(why)))?
            .is_some()
        {
            return Err(migrate);
        }
        if checkpoint.is_none() {
            let [lo, hi] = [1, 7].map(|family| family_key(id, family, false));
            let mut occupied = false;
            store
                .visit(
                    Range {
                        lo: Bound::Included(&lo),
                        hi: Bound::Excluded(&hi),
                        limit: 1,
                        reverse: false,
                    },
                    &mut |_, _| {
                        occupied = true;
                        false
                    },
                )
                .map_err(|why| opened(store_refusal(why)))?;
            if occupied {
                return Err(migrate);
            }
        }
        Ok(PreparedPages(
            self,
            checkpoint.is_some_and(Checkpoint::reloaded),
        ))
    }

    fn encode_head(self, seq: u64) -> Result<Vec<u8>, Refusal> {
        let mut bytes = seq.to_be_bytes().to_vec();
        bytes.push(PAGED_HEAD);
        for name in [self.names.0, self.names.1] {
            let len = u32::try_from(name.len()).map_err(|_| Refusal::WrongKey)?;
            bytes.extend_from_slice(&len.to_be_bytes());
            bytes.extend_from_slice(name.as_bytes());
        }
        bytes.extend(self.declaration);
        Ok(bytes)
    }

    fn read_head(self, head: Option<Vec<u8>>) -> Result<(u64, bool), Refusal> {
        let Some(head) = head else {
            return Ok((0, false));
        };
        // A flat writer's head is its sequence alone; zero is a source never loaded.
        if head.len() == 8 {
            return match u64::read(&mut head.as_slice()) {
                Ok(0) => Ok((0, false)),
                _ => Err(Refusal::WrongSource),
            };
        }
        let Some((seq, names, declaration)) = paged_head(&head)? else {
            return Err(Refusal::DamagedStore);
        };
        if names != [self.names.0, self.names.1].map(str::as_bytes) {
            return Err(Refusal::WrongSource);
        }
        if declaration != self.declaration {
            return Err(Refusal::SchemaChanged);
        }
        Ok((seq, true))
    }

    fn checkpoint(self, layout: &[u8], named: bool) -> Result<Option<Checkpoint>, Refusal> {
        if !named {
            return match layout.len() % 4 {
                0 if layout.is_empty()
                    || layout.iter().copied().eq(apart_fields(self.collection)) =>
                {
                    Ok(None)
                }
                0 => Err(Refusal::SchemaChanged),
                1 if layout.last() == Some(&0) => Err(Refusal::WrongSource),
                _ if Layout::is_paged(layout) => Err(Refusal::WrongSource),
                _ => Err(Refusal::DamagedStore),
            };
        }
        let fields_len = apart_fields(self.collection).count();
        let tail = layout.len().checked_sub(fields_len + 4);
        if !matches!(tail, Some(checkpoint::BYTES | checkpoint::SPACES_BYTES)) {
            return Err(Refusal::DamagedStore);
        }
        let (fields, tail) = layout.split_at(fields_len);
        let (source, checkpoint) = tail.split_at(4);
        let checkpoint = Checkpoint::read(checkpoint)?;
        if source != self.source.to_be_bytes() {
            return Err(Refusal::WrongSource);
        }
        if fields.iter().copied().ne(apart_fields(self.collection)) {
            return Err(Refusal::SchemaChanged);
        }
        Ok(Some(checkpoint))
    }
    fn resume<E>(
        &self,
        store: &(impl StoreRead + ?Sized),
        changed_head: E,
        refused: impl Fn(Refusal) -> E,
    ) -> Result<(u64, Option<Checkpoint>), E> {
        let keys = [
            head_key(self.source),
            state_key(self.source),
            layout_key(self.collection.id),
        ];
        let [head, state, layout] = store
            .read_many(&keys.each_ref().map(Vec::as_slice))
            .map_err(|why| refused(store_refusal(why)))?
            .try_into()
            .map_err(|_| refused(Refusal::DamagedStore))?;
        let (head, named) = self.read_head(head).map_err(|why| match why {
            Refusal::SchemaChanged => changed_head,
            _ => refused(why),
        })?;
        let layout = layout.as_deref().unwrap_or_default();
        let checkpoint = self.checkpoint(layout, named).map_err(&refused)?;
        if named != state.is_some() || checkpoint.is_some_and(|saved| u64::from(saved.page) > head)
        {
            return Err(refused(Refusal::DamagedStore));
        }
        Ok((head, checkpoint))
    }
}

/// A checked page port ready to take the leased handle. The flag says whether the
/// collection has reloaded, and so may owe reclaim.
pub struct PreparedPages<'a>(PagedCollection<'a>, bool);

impl<'a> PreparedPages<'a> {
    /// Use the writable handle from the lease that supplied the admission view.
    pub fn attach<S: Store>(self, store: S) -> ServedPages<'a, S> {
        let store = Spaces::new(store, self.0.collection.id);
        ServedPages {
            engine: Engine::from_store(self.0.schema, store, Default::default(), None),
            admitted: self.0,
            reclaim_owed: self.1,
            reclaim_full: false,
        }
    }
}

/// The page port owns the engine. Flat grants cannot write through it.
pub struct ServedPages<'a, S> {
    engine: Engine<'a, Spaces<S>>,
    admitted: PagedCollection<'a>,
    reclaim_owed: bool,
    /// A commit of the current reclaim job was refused as full: slice for a delete-only record.
    reclaim_full: bool,
}

impl<'a, S: Store> ServedPages<'a, S> {
    /// Recover the head and checkpoint; reads from now on see the checkpoint's active space.
    fn resume(&self) -> Result<(u64, Option<Checkpoint>), Refusal> {
        self.check_authority()?;
        let resumed = self.engine.fence(self.admitted.resume(
            self.store(),
            Refusal::SchemaChanged,
            |why| why,
        ))?;
        self.engine
            .store()
            .show(resumed.1.map_or(0, Checkpoint::active));
        Ok(resumed)
    }

    fn check_authority(&self) -> Result<(), Refusal> {
        if self.engine.uncertain.get() {
            return Err(Refusal::LostAuthority);
        }
        Ok(())
    }

    pub fn page(&mut self) -> Result<ServedPage<'_, 'a, S>, Refusal> {
        let (head, checkpoint) = self.resume()?;
        Ok(ServedPage {
            owner: self,
            head,
            checkpoint,
            staged: None,
        })
    }

    pub fn read(&self, demand: Demand, limit: usize) -> Result<(u64, Vec<Presented>), Refusal> {
        if demand.collection != self.admitted.collection.id {
            return Err(Refusal::WrongCollection);
        }
        let (head, _) = self.resume()?;
        let rows = if limit == 0 {
            Vec::new()
        } else {
            let view = self.engine.read_at_head(&demand, head)?;
            view.rows().take(limit).cloned().collect()
        };
        Ok((head, rows))
    }

    pub fn store(&self) -> &S {
        self.engine.store().inner()
    }

    pub fn into_store(self) -> S {
        self.engine.into_store().into_inner()
    }

    /// Runs one store slice and, while a retired load space remains, one reclaim slice.
    /// True means more is owed.
    pub fn maintain(&mut self) -> Result<bool, Refusal> {
        let owed = self.engine.maintain()?;
        if !self.reclaim_owed {
            return Ok(owed);
        }
        Ok(self.reclaim(MAX_BATCH_BYTES)? || owed)
    }

    /// Deletes the next keys of a retired load space in one strict commit charged at most
    /// `limit` bytes, and consumes no source number. True means call again.
    pub fn reclaim(&mut self, limit: usize) -> Result<bool, Refusal> {
        let (_, checkpoint) = self.resume()?;
        let live = checkpoint.map_or([0; 2], |saved| [saved.active(), saved.target()]);
        let id = self.admitted.collection.id;
        let slice = space::slice(self.store(), id, live, limit, self.reclaim_full);
        let Some((batch, part)) = self.engine.fence(slice)? else {
            (self.reclaim_owed, self.reclaim_full) = (false, false);
            return Ok(false);
        };
        // A full store keeps room for one delete-only record, not for the cursor put: once
        // refused as full, the job's later slices submit that record alone until the job ends.
        match part {
            Some(part) if self.reclaim_full => self.engine.commit(&part, Durability::Strict)?,
            part => match (self.engine.commit(&batch, Durability::Strict), part) {
                (Err(Refusal::Full), Some(part)) => {
                    self.engine.commit(&part, Durability::Strict)?;
                    self.reclaim_full = true;
                }
                (outcome, _) => {
                    outcome?;
                    self.reclaim_full = false;
                }
            },
        }
        Ok(true)
    }
}

/// One attempt owns the recovered checkpoint and the writes derived from its ranked rows.
pub struct ServedPage<'e, 'a, S> {
    owner: &'e mut ServedPages<'a, S>,
    head: u64,
    checkpoint: Option<Checkpoint>,
    staged: Option<Staged>,
}

/// An admitted page's checkpoint and writes; a retry of the saved page writes nothing.
struct Staged {
    next: Checkpoint,
    marks: Marks,
    writes: Option<Writes>,
    retires: bool,
}

impl<S: Store> ServedPage<'_, '_, S> {
    pub fn head(&self) -> u64 {
        self.head
    }

    pub fn checkpoint(&self) -> Option<Checkpoint> {
        self.checkpoint
    }

    /// Stage the submitted rows and derive their digest and served positions.
    pub fn rank_rows(&mut self, rows: Vec<Row>, next: Checkpoint) -> Result<(), Refusal> {
        self.owner.check_authority()?;
        self.staged = None;
        let engine = &self.owner.engine;
        self.staged = Some(engine.fence(self.stage(rows, next))?);
        Ok(())
    }

    fn stage(&self, rows: Vec<Row>, mut next: Checkpoint) -> Result<Staged, Refusal> {
        // Retries compare the submitted rows, before any served rank is assigned.
        next.rows = checkpoint::digest(&rows)?;
        let id = self.owner.admitted.collection.id;
        let acknowledged = match next.staged_earlier(self.checkpoint) {
            Some(space) => {
                let key = space::receipt_key(id, space, next.page);
                let receipt = self.owner.store().get(&key).map_err(store_refusal)?;
                receipt == Some(next.receipt())
            }
            None => false,
        };
        let load = next.start(self.checkpoint, acknowledged)?;
        let (fresh, retired) = match load {
            Load::Retry => {
                return Ok(Staged {
                    next,
                    marks: Marks::default(),
                    writes: None,
                    retires: false,
                })
            }
            Load::First => (self.head == 0, [None; 2]),
            // Each reload starts an empty space at its page one.
            Load::Reload { retired } => (next.page == 1, retired),
        };
        let seq = self.head.checked_add(1).ok_or(Refusal::Exhausted)?;
        let engine = &self.owner.engine;
        let admitted = self.owner.admitted;
        let collection = admitted.collection;
        let space = next.target();
        let (marks, mut writes) = engine.store().within(space, |store| {
            write_rows(store, &engine.jobs, admitted, fresh, rows, &mut next, seq)
        })?;
        if space != 0 {
            writes = writes.rekey(|key| space::physical(collection.id, space, key))?;
        }
        for space in retired.into_iter().flatten() {
            writes.put(space::job_key(collection.id, space), Vec::new())?;
        }
        // A staged page's receipt lets its late retry be told from a restart.
        if space != 0 && next.next {
            let key = space::receipt_key(collection.id, space, next.page);
            writes.put(key, next.receipt())?;
        }
        Ok(Staged {
            next,
            marks,
            writes: Some(writes),
            retires: retired.iter().any(Option::is_some),
        })
    }

    pub fn commit(self, token: Option<String>, limit: usize) -> Result<(), Refusal> {
        self.owner.check_authority()?;
        let staged = self.staged.ok_or(Refusal::WrongPage)?;
        let (next, marks) = (staged.next, staged.marks);
        if next.next != token.is_some() {
            return Err(Refusal::WrongPage);
        }
        let Some(mut writes) = staged.writes else {
            return Ok(());
        };
        let admitted = self.owner.admitted;
        let seq = self.head.checked_add(1).ok_or(Refusal::Exhausted)?;
        let mut layout: Vec<_> = apart_fields(admitted.collection).collect();
        layout.extend_from_slice(&admitted.source.to_be_bytes());
        layout.extend_from_slice(&next.write());
        writes.put(head_key(admitted.source), admitted.encode_head(seq)?)?;
        writes.put(
            state_key(admitted.source),
            token.unwrap_or_default().into_bytes(),
        )?;
        writes.put(layout_key(admitted.collection.id), layout)?;
        writes.limit_submitted(limit)?;
        self.owner.engine.commit_marks(
            &writes.finish(false)?,
            Durability::Strict,
            marks.into_jobs(),
            Default::default(),
        )?;
        self.owner.reclaim_owed |= staged.retires;
        Ok(())
    }
}

/// Rank and write one page's rows as the store shows them, with a loaded mark over the
/// whole collection when the page starts an empty space.
fn write_rows(
    store: &impl Store,
    jobs: &crate::reclaim::Jobs,
    admitted: PagedCollection<'_>,
    fresh: bool,
    rows: Vec<Row>,
    next: &mut Checkpoint,
    seq: u64,
) -> Result<(Marks, Writes), Refusal> {
    let collection = admitted.collection;
    let mut writes = Writes::new(None);
    let mut marks = Marks::default();
    if fresh {
        let span = Span {
            prefix: Vec::new(),
            lo: Cut::Low,
            hi: Cut::High,
        };
        marks.stage(
            store,
            jobs,
            collection,
            SpanKeys::new(collection, &span)?,
            Coverage::Loaded,
            None,
            &mut writes,
        )?;
    }
    let mut seen = BTreeSet::new();
    let mut counts = Counts::default();
    for mut row in rows {
        let position = collection.position(&row).map_err(position_error)?;
        let key = primary_key(collection, &position.key)?;
        if !seen.insert(key.clone()) {
            return Err(Refusal::WrongPage);
        }
        // The point's old and new records live only for this iteration.
        let mut prior = Rows::new();
        if let Some(slot) = admitted.rank {
            let old = gather(store, &mut prior, collection, &key)?;
            let rank = match old.as_ref().and_then(|row| row.position.order.last()) {
                Some(Value::Unsigned(rank)) => *rank,
                Some(_) => return Err(Refusal::DamagedStore),
                None => next.take_rank()?,
            };
            row.fields[slot] = Value::Unsigned(rank);
        }
        Point::put(collection, &row)?.apply(
            store,
            jobs,
            seq,
            &mut prior,
            &mut writes,
            &mut counts,
        )?;
    }
    Ok((marks, writes))
}

fn apart_fields<'a>(collection: &'a Collection<'a>) -> impl Iterator<Item = u8> + 'a {
    collection
        .fields
        .iter()
        .filter(|field| field.apart.is_some())
        .flat_map(|field| field.number.to_be_bytes())
}

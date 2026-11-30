//! One bounded reclamation slice over the oldest job.

mod job;

pub(crate) use job::{load, Job, Jobs};

use crate::{
    coverage::{cut_prefix, split_version, Cover},
    storage::{marker, order_prefix, primary_from_position},
    store_refusal, Engine,
};
use exact_collection_api::{
    Collection, CollectionId, Refusal, DELETE_RECORD_BYTES, LOG_RECORD_HEADER,
};
use exact_store_api::{Batch, Bound, Durability, Operation, Range, Store, ENTRY_HEADER_BYTES};
use job::{Change, Cursor, Search};

const SLICE_ENTRIES: usize = 1_000;

impl<S: Store> Engine<'_, S> {
    /// Runs one owed slice. True means another slice remains.
    pub fn reclaim(&mut self) -> Result<bool, Refusal> {
        if self.uncertain.get() {
            return Err(Refusal::LostAuthority);
        }
        if self.origin.is_some() {
            return Err(Refusal::WrongCollection);
        }
        let Some((generation, id, job)) = self
            .jobs
            .iter()
            .filter_map(|(&id, jobs)| jobs.first_key_value().map(|(&n, job)| (n, id, job)))
            .min_by_key(|&(n, id, _)| (n, id))
        else {
            return Ok(false);
        };
        let collection = self
            .schema
            .collection(id)
            .map_err(|_| Refusal::DamagedStore)?;
        let plan = self.fence(Slice::plan(&self.store, collection, generation, job))?;
        let mut next = job.clone();
        next.cursor = plan.cursor;
        let progress = (!plan.complete)
            .then(|| Ok::<_, Refusal>(Operation::Put(next.key(id, generation), next.encode()?)))
            .transpose()?;
        let batch = deletions(&plan.deletes, progress)?;
        let mut strict = plan.complete || self.reclaim_steps == 9;
        let mut complete = plan.complete;
        let mut drained = false;
        let mut outcome = self.commit(&batch, durability(strict));
        if outcome == Err(Refusal::Busy) && !next.pressured {
            drained = true;
            outcome = match self.drain_store() {
                Ok(()) => self.commit(&batch, durability(strict)),
                Err(error) => Err(error),
            };
        }
        match outcome {
            Ok(()) => next.pressured = false,
            Err(error) if error == Refusal::Full || (error == Refusal::Busy && next.pressured) => {
                let deletes = if let Some((count, cursor)) = plan.overflow {
                    next.cursor = cursor;
                    complete = false;
                    &plan.deletes[..count]
                } else {
                    plan.deletes.as_slice()
                };
                strict = complete || self.reclaim_steps == 9 || deletes.is_empty();
                let part = deletions(deletes, None)?;
                let mut outcome = self.commit(&part, durability(strict));
                if !drained && matches!(outcome, Err(Refusal::Busy | Refusal::Full)) {
                    self.drain_store()?;
                    outcome = self.commit(&part, durability(strict));
                }
                outcome?;
                next.pressured = true;
            }
            Err(error) => return Err(error),
        }
        self.accept_reclaim(id, generation, next, complete, strict);
        Ok(!self.jobs.is_empty())
    }

    fn accept_reclaim(
        &mut self,
        id: CollectionId,
        generation: u64,
        job: Job,
        complete: bool,
        strict: bool,
    ) {
        let jobs = self
            .jobs
            .get_mut(&id)
            .unwrap_or_else(|| crate::invariant("selected collection"));
        if complete {
            jobs.remove(&generation);
            if jobs.is_empty() {
                self.jobs.remove(&id);
            }
        } else {
            jobs.insert(generation, job);
        }
        self.reclaim_steps = if strict { 0 } else { self.reclaim_steps + 1 };
    }
}

fn durability(strict: bool) -> Durability {
    if strict {
        Durability::Strict
    } else {
        Durability::Relaxed
    }
}

struct Slice {
    cursor: Cursor,
    visits: usize,
    deletes: Vec<Vec<u8>>,
    complete: bool,
    pressured: bool,
    record_bytes: usize,
    overflow: Option<(usize, Cursor)>,
}

impl Slice {
    fn plan(
        store: &impl Store,
        collection: &Collection<'_>,
        generation: u64,
        job: &Job,
    ) -> Result<Self, Refusal> {
        let mut slice = Self {
            cursor: job.cursor.clone(),
            visits: 0,
            deletes: Vec::new(),
            complete: false,
            pressured: job.pressured,
            record_bytes: LOG_RECORD_HEADER,
            overflow: None,
        };
        let prefix = cut_prefix(collection.id, &job.span.prefix);
        let hi = [prefix.as_slice(), &job.span.hi].concat();
        while slice.visits < SLICE_ENTRIES {
            if matches!(slice.cursor.search, Search::Done) {
                slice.complete =
                    slice.push_deletes([job.key(collection.id, generation)], Vec::new());
                break;
            }
            if matches!(slice.cursor.search, Search::Right) {
                if slice.retire_right(store, &hi, generation)? {
                    slice.cursor.search = Search::Done;
                    continue;
                }
                break;
            }
            if matches!(slice.cursor.search, Search::Start | Search::After(_)) {
                slice.find_cut(store, &prefix, &hi, generation, job)?;
                continue;
            }
            let (lo, displaced) = match &slice.cursor.point {
                Some(point) => (point.cut(), point.generation),
                None => (job.span.lo.as_slice(), job.displaced),
            };
            let hi = match &slice.cursor.search {
                Search::Found(point) => point.cut(),
                Search::End => job.span.hi.as_slice(),
                _ => crate::invariant("located the segment end"),
            };
            if lo < hi
                && !slice.take_rows(
                    store,
                    collection,
                    job,
                    (lo.to_vec(), hi.to_vec()),
                    displaced,
                )?
            {
                break;
            }
            if let Some(point) = &slice.cursor.point {
                let key = [prefix.as_slice(), &point.key].concat();
                if !slice.push_deletes([key], Vec::new()) {
                    break;
                }
            }
            if let Search::Found(point) = std::mem::take(&mut slice.cursor.search) {
                slice.cursor.search = Search::After(point.key.clone());
                slice.cursor.point = Some(point);
                slice.cursor.position = None;
            } else {
                slice.cursor = Cursor {
                    search: Search::Right,
                    ..Cursor::default()
                };
            }
        }
        Ok(slice)
    }

    fn retire_right(
        &mut self,
        store: &impl Store,
        high_cut: &[u8],
        generation: u64,
    ) -> Result<bool, Refusal> {
        // The job's own right boundary restores the state. Older versions of
        // that same cut can no longer be needed by any remaining job.
        let high_version = [high_cut, &generation.to_be_bytes()].concat();
        let mut blocked = false;
        store
            .range(
                Range {
                    lo: Bound::Included(high_cut),
                    hi: Bound::Excluded(&high_version),
                    limit: SLICE_ENTRIES - self.visits,
                    reverse: false,
                },
                &mut |key, _| {
                    self.visits += 1;
                    blocked = !self.push_deletes([key.to_vec()], Vec::new());
                    !blocked
                },
            )
            .map_err(store_refusal)?;
        Ok(!blocked && self.visits < SLICE_ENTRIES)
    }

    /// One group of keys stays in one delete record: a row's order entry, record and fields.
    fn push_deletes<const N: usize>(&mut self, keys: [Vec<u8>; N], fields: Vec<Vec<u8>>) -> bool {
        let start = self.deletes.len();
        self.deletes.extend(keys);
        self.deletes.extend(fields);
        if self.overflow.is_none() {
            let next = self.record_bytes
                + self.deletes[start..]
                    .iter()
                    .map(|key| ENTRY_HEADER_BYTES + key.len())
                    .sum::<usize>();
            if next > DELETE_RECORD_BYTES {
                if self.pressured {
                    self.deletes.truncate(start);
                    return false;
                }
                self.overflow = Some((start, self.cursor.clone()));
            }
            self.record_bytes = next;
        }
        true
    }

    fn find_cut(
        &mut self,
        store: &impl Store,
        prefix: &[u8],
        hi: &[u8],
        generation: u64,
        job: &Job,
    ) -> Result<(), Refusal> {
        let lower = match &self.cursor.search {
            Search::After(key) => [prefix, key].concat(),
            _ => [prefix, &job.span.lo].concat(),
        };
        let lo = if matches!(self.cursor.search, Search::Start) {
            Bound::Included(lower.as_slice())
        } else {
            Bound::Excluded(lower.as_slice())
        };
        self.cursor.search = match first(store, lo, hi)? {
            None => Search::End,
            Some((key, value)) => {
                self.visits += 1;
                let key = key
                    .strip_prefix(prefix)
                    .ok_or(Refusal::DamagedStore)?
                    .to_vec();
                let (_, version) = split_version(&key)?;
                if version < generation {
                    let cover = Cover::decode(&value)?;
                    if cover.generation > version {
                        return Err(Refusal::DamagedStore);
                    }
                    Search::Found(Change {
                        key,
                        generation: cover.generation,
                    })
                } else {
                    Search::After(key)
                }
            }
        };
        Ok(())
    }

    fn take_rows(
        &mut self,
        store: &impl Store,
        collection: &Collection<'_>,
        job: &Job,
        (lo, hi): (Vec<u8>, Vec<u8>),
        generation: u64,
    ) -> Result<bool, Refusal> {
        let prefix = order_prefix(collection.id, &job.span.prefix, generation);
        let lower = [
            prefix.as_slice(),
            self.cursor.position.as_deref().unwrap_or(&lo),
        ]
        .concat();
        let upper = [prefix.as_slice(), &hi].concat();
        let lo = if self.cursor.position.is_some() {
            Bound::Excluded(lower.as_slice())
        } else {
            Bound::Included(lower.as_slice())
        };
        let mut error = None;
        let mut blocked = false;
        store
            .range(
                Range {
                    lo,
                    hi: Bound::Excluded(&upper),
                    limit: SLICE_ENTRIES - self.visits,
                    reverse: false,
                },
                &mut |order, value| {
                    self.visits += 1;
                    let result = (|| {
                        if !value.is_empty() {
                            return Err(Refusal::DamagedStore);
                        }
                        let position = order
                            .strip_prefix(prefix.as_slice())
                            .ok_or(Refusal::DamagedStore)?;
                        let primary = primary_from_position(collection, position)?;
                        let mut fields = Vec::new();
                        if let Some(mark) = marker(collection) {
                            (mark.keys)(collection, &primary, &mut fields);
                        }
                        blocked = !self.push_deletes([order.to_vec(), primary], fields);
                        if !blocked {
                            self.cursor.position = Some(position.to_vec());
                        }
                        Ok(())
                    })();
                    error = result.err();
                    error.is_none() && !blocked
                },
            )
            .map_err(store_refusal)?;
        if let Some(error) = error {
            return Err(error);
        }
        Ok(!blocked && self.visits < SLICE_ENTRIES)
    }
}

type Entry = (Vec<u8>, Vec<u8>);

fn first(store: &impl Store, lo: Bound<&[u8]>, hi: &[u8]) -> Result<Option<Entry>, Refusal> {
    let mut found = None;
    store
        .range(
            Range {
                lo,
                hi: Bound::Excluded(hi),
                limit: 1,
                reverse: false,
            },
            &mut |key, value| {
                found = Some((key.to_vec(), value.to_vec()));
                false
            },
        )
        .map_err(store_refusal)?;
    Ok(found)
}

fn deletions(keys: &[Vec<u8>], progress: Option<Operation>) -> Result<Batch, Refusal> {
    Batch::new(keys.iter().cloned().map(Operation::Delete).chain(progress)).map_err(store_refusal)
}

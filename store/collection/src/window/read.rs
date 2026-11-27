use super::{
    change::Body,
    run::{end, Held, Rows},
    Lease,
};
use crate::{
    coverage::{at_encoded, cut_prefix, split_version, SpanKeys},
    storage::{
        decode_cut, order_prefix, primary_from_position, primary_key, read_primary, visit_order,
        PrimaryRecord,
    },
    store_refusal, Engine,
};
use exact_collection_api::*;
use exact_store_api::{Bound, Range, Store};
use std::sync::Arc;

pub(super) struct Reader<'a, 'schema, S> {
    engine: &'a Engine<'schema, S>,
    pub collection: &'a Collection<'a>,
    pub prefix: &'a [Value],
    pub keys: SpanKeys,
    cut_family: Vec<u8>,
    pub source: SourceId,
}

pub(super) struct Side {
    pub positions: Vec<(Vec<u8>, u64)>,
    pub stop: Option<Edge>,
    pub target: Option<usize>,
}

type LocatedRow = (Vec<u8>, Arc<Held>);

impl<'a, 'schema, S: Store> Reader<'a, 'schema, S> {
    pub fn new(engine: &'a Engine<'schema, S>, demand: &'a Demand) -> Result<Self, Refusal> {
        if !demand.velocity_rows_per_second.is_finite() {
            return Err(Refusal::WrongNumber);
        }
        let (collection, source) = engine.collection_source(demand.collection)?;
        let keys = SpanKeys::from_cuts(collection, &demand.prefix, (&Cut::Low, &Cut::High))?;
        if let Anchor::At(at) = &demand.anchor {
            let matches =
                at.identity.collection == collection.id && at.identity.key == at.position.key;
            if !matches || !at.position.order.starts_with(&demand.prefix) {
                return Err(Refusal::WrongKey);
            }
            primary_key(collection, &at.identity.key)?;
            collection
                .position_key(&at.position)
                .map_err(|_| Refusal::WrongKey)?;
        }
        Ok(Self {
            engine,
            collection,
            prefix: &demand.prefix,
            cut_family: cut_prefix(collection.id, &keys.prefix),
            keys,
            source,
        })
    }

    pub fn locate(&self, at: &Located) -> Result<Option<LocatedRow>, Refusal> {
        let key = primary_key(self.collection, &at.identity.key)?;
        let Some(record) = self.engine.lookup_record(self.collection, &key)? else {
            return Ok(None);
        };
        if !record.position.order.starts_with(self.prefix) || record.identity != at.identity {
            return Ok(None);
        }
        let position = self.position(&record.position)?;
        Ok(Some((
            position,
            Arc::new(Held::new(key, record, &mut Vec::new())?),
        )))
    }

    pub fn position(&self, position: &Position) -> Result<Vec<u8>, Refusal> {
        self.collection
            .position_key(position)
            .map_err(|_| Refusal::WrongKey)
    }

    pub fn scan(&self, mut at: Vec<u8>, forward: bool, limit: usize) -> Result<Side, Refusal> {
        let mut positions = Vec::new();
        let boundary = if forward {
            &self.keys.hi
        } else {
            &self.keys.lo
        };
        let mut stop = Some(end(forward));
        while &at != boundary {
            let cover = at_encoded(
                &self.engine.store,
                &self.engine.jobs,
                self.collection.id,
                &self.keys.prefix,
                &at,
                !forward,
            )?;
            if cover.state() == Coverage::Hole {
                stop = Some(self.gap(&at, forward)?);
                break;
            }
            let next = self.next_cut(&at, boundary, forward)?;
            let (lo, hi) = if forward { (&at, &next) } else { (&next, &at) };
            let family = order_prefix(self.collection.id, &self.keys.prefix, cover.generation);
            let lo = [family.as_slice(), lo].concat();
            let hi = [family.as_slice(), hi].concat();
            visit_order(
                &self.engine.store,
                Range {
                    lo: Bound::Included(&lo),
                    hi: Bound::Excluded(&hi),
                    reverse: !forward,
                    limit: limit - positions.len(),
                },
                |key| {
                    positions.push((key[family.len()..].to_vec(), cover.generation));
                    Ok(())
                },
            )?;
            if positions.len() == limit {
                stop = None;
                break;
            }
            at = next;
        }
        Ok(Side {
            positions,
            stop,
            target: None,
        })
    }

    fn next_cut(&self, at: &[u8], boundary: &[u8], forward: bool) -> Result<Vec<u8>, Refusal> {
        let nearer = |cut: &[u8], other: &[u8]| {
            if forward {
                at < cut && cut < other
            } else {
                other < cut && cut < at
            }
        };
        let mut next = boundary.to_vec();
        if let Some(jobs) = self.engine.jobs.get(&self.collection.id) {
            for job in jobs
                .values()
                .filter(|job| job.span.prefix == self.keys.prefix)
            {
                for cut in [&job.span.lo, &job.span.hi] {
                    if nearer(cut, &next) {
                        next.clone_from(cut);
                    }
                }
            }
        }
        let (lo, hi) = if forward {
            (at, next.as_slice())
        } else {
            (next.as_slice(), at)
        };
        let mut lo = [self.cut_family.as_slice(), lo].concat();
        if forward {
            lo.extend(u64::MAX.to_be_bytes());
        }
        let hi = [self.cut_family.as_slice(), hi].concat();
        let mut point = Ok(None);
        self.engine
            .store
            .range(
                Range {
                    lo: Bound::Excluded(&lo),
                    hi: Bound::Excluded(&hi),
                    reverse: !forward,
                    limit: 1,
                },
                &mut |key, _| {
                    point = split_version(&key[self.cut_family.len()..])
                        .map(|(cut, _)| Some(cut.to_vec()));
                    false
                },
            )
            .map_err(store_refusal)?;
        Ok(point?.unwrap_or(next))
    }

    fn gap(&self, at: &[u8], forward: bool) -> Result<Edge, Refusal> {
        let tickets = self.engine.tickets.borrow();
        let loading = tickets.covers(self.collection.id, &self.keys.prefix, at, forward);
        Ok(Edge {
            state: if loading {
                EdgeState::Loading
            } else {
                EdgeState::Hole
            },
            cut: decode_cut(self.collection, self.prefix, at)?,
        })
    }

    pub fn patch(&self, lease: &Lease) -> Result<Rows, Refusal> {
        let mut held = lease.view.rows.as_ref().clone();
        if lease.points.is_empty() {
            return Ok(held);
        }
        for (key, _) in lease.points.iter() {
            if let Some(position) = lease.view.keys.get(key) {
                held.remove(position);
            }
        }
        let missing: Vec<_> = lease
            .points
            .iter()
            .filter_map(|(key, point)| matches!(point.body, Body::Gather).then_some(key.as_slice()))
            .collect();
        let mut fetched = if missing.is_empty() {
            Vec::new()
        } else {
            self.engine
                .store
                .get_many(&missing)
                .map_err(store_refusal)?
        }
        .into_iter();
        let low = self.cut(&lease.view.low.cut)?;
        let high = self.cut(&lease.view.high.cut)?;
        let mut buffer = Vec::new();
        for (key, point) in lease.points.iter() {
            let record = match &point.body {
                Body::Deleted => continue,
                Body::Ready(bytes) => {
                    PrimaryRecord::decode(bytes).map_err(|_| Refusal::DamagedStore)?
                }
                Body::Gather => read_primary(
                    self.collection,
                    key,
                    fetched.next().ok_or(Refusal::DamagedStore)?,
                )?
                .ok_or(Refusal::DamagedStore)?,
            };
            if record.position.order.starts_with(self.prefix) {
                let position = self.position(&record.position)?;
                if low < position && position < high {
                    held.insert(
                        position,
                        Arc::new(Held::new(key.clone(), record, &mut buffer)?),
                    );
                }
            }
        }
        Ok(held)
    }

    pub fn cut(&self, cut: &Cut) -> Result<Vec<u8>, Refusal> {
        self.collection
            .cut_key(self.prefix, cut)
            .map_err(|_| Refusal::WrongKey)
    }

    pub fn gather(
        &self,
        staged: impl Iterator<Item = (Vec<u8>, u64)>,
        mut rows: Rows,
    ) -> Result<Rows, Refusal> {
        let mut missing = Vec::new();
        for (position, generation) in staged {
            if rows
                .get(&position)
                .is_some_and(|row| row.generation == generation)
            {
                continue;
            }
            let key = primary_from_position(self.collection, &position)?;
            missing.push((position, generation, key));
        }
        if missing.is_empty() {
            return Ok(rows);
        }
        let keys: Vec<_> = missing.iter().map(|(_, _, key)| key.as_slice()).collect();
        let records = self.engine.store.get_many(&keys).map_err(store_refusal)?;
        if records.len() != missing.len() {
            return Err(Refusal::DamagedStore);
        }
        let mut buffer = Vec::new();
        for ((position, generation, key), value) in missing.into_iter().zip(records) {
            let record =
                read_primary(self.collection, &key, value)?.ok_or(Refusal::DamagedStore)?;
            if record.generation != generation || self.position(&record.position)? != position {
                return Err(Refusal::DamagedStore);
            }
            rows.insert(position, Arc::new(Held::new(key, record, &mut buffer)?));
        }
        Ok(rows)
    }
}

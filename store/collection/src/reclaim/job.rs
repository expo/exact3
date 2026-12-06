//! Durable records for detached generations.

use crate::{
    coverage::{number, SpanKeys},
    storage::family_key,
    store_refusal,
};
use exact_collection_api::ordered::Map;
use exact_collection_api::{CollectionId, Descriptor, Refusal, Wire};
use exact_store_api::{Bound, Range, StoreRead};

pub(crate) type Jobs = Map<CollectionId, Map<u64, Job>>;

#[derive(Clone)]
pub(crate) struct Job {
    pub(crate) span: SpanKeys,
    pub(super) displaced: u64,
    pub(super) cursor: Cursor,
    pub(super) pressured: bool,
}

impl Job {
    pub(crate) fn new(span: SpanKeys, displaced: u64) -> Self {
        Self {
            span,
            displaced,
            cursor: Cursor::default(),
            pressured: false,
        }
    }

    pub(crate) fn key(&self, collection: CollectionId, generation: u64) -> Vec<u8> {
        [
            family_key(collection, 4, false).as_slice(),
            &generation.to_be_bytes(),
        ]
        .concat()
    }

    pub(crate) fn encode(&self) -> Result<Vec<u8>, Refusal> {
        let mut bytes = Vec::new();
        self.span
            .prefix
            .write(&mut bytes)
            .map_err(|_| Refusal::DamagedStore)?;
        self.span
            .lo
            .write(&mut bytes)
            .map_err(|_| Refusal::DamagedStore)?;
        self.span
            .hi
            .write(&mut bytes)
            .map_err(|_| Refusal::DamagedStore)?;
        self.displaced
            .write(&mut bytes)
            .map_err(|_| Refusal::DamagedStore)?;
        if self.cursor != Cursor::default() {
            self.cursor
                .write(&mut bytes)
                .map_err(|_| Refusal::DamagedStore)?;
        }
        Ok(bytes)
    }

    fn decode(mut input: &[u8], generation: u64) -> Result<Self, Refusal> {
        let mut read = || -> Result<Self, exact_collection_api::Invalid> {
            let prefix = Vec::read(&mut input)?;
            let lo = Vec::read(&mut input)?;
            let hi = Vec::read(&mut input)?;
            let displaced = u64::read(&mut input)?;
            Ok(Self::new(SpanKeys { prefix, lo, hi }, displaced))
        };
        let mut job = read().map_err(|_| Refusal::DamagedStore)?;
        if !input.is_empty() {
            job.cursor = Cursor::read(&mut input).map_err(|_| Refusal::DamagedStore)?;
            job.cursor.validate(&job.span, generation)?;
        }
        if !input.is_empty() || job.displaced >= generation || job.span.lo >= job.span.hi {
            return Err(Refusal::DamagedStore);
        }
        Ok(job)
    }
}

pub(crate) fn load(
    descriptor: &Descriptor<'_>,
    store: &dyn StoreRead,
) -> Result<Jobs, (CollectionId, Refusal)> {
    let mut open = Jobs::new();
    for collection in descriptor.collections {
        let id = collection.id;
        let start = family_key(id, 4, false);
        let end = family_key(id, 5, false);
        let mut jobs = Map::new();
        let mut refusal = None;
        store
            .visit(
                Range {
                    lo: Bound::Included(&start),
                    hi: Bound::Excluded(&end),
                    limit: usize::MAX,
                    reverse: false,
                },
                &mut |key, value| match number(&key[start.len()..])
                    .and_then(|generation| Ok((generation, Job::decode(value, generation)?)))
                {
                    Ok((generation, job)) => {
                        jobs.insert(generation, job);
                        true
                    }
                    Err(error) => {
                        refusal = Some(error);
                        false
                    }
                },
            )
            .map_err(|error| (id, store_refusal(error)))?;
        if let Some(error) = refusal {
            return Err((id, error));
        }
        if !jobs.is_empty() {
            open.insert(id, jobs);
        }
    }
    Ok(open)
}

#[derive(Clone, Default, PartialEq)]
pub(super) struct Cursor {
    pub(super) point: Option<Change>,
    pub(super) position: Option<Vec<u8>>,
    pub(super) search: Search,
}

#[derive(Clone, PartialEq)]
pub(super) struct Change {
    pub(super) key: Vec<u8>,
    pub(super) generation: u64,
}

impl Change {
    pub(super) fn cut(&self) -> &[u8] {
        &self.key[..self.key.len() - 8]
    }
}

#[derive(Clone, Default, PartialEq)]
pub(super) enum Search {
    #[default]
    Start,
    After(Vec<u8>),
    Found(Change),
    End,
    Done,
    Right,
}

impl Cursor {
    fn validate(&self, span: &SpanKeys, generation: u64) -> Result<(), Refusal> {
        use crate::coverage::split_version;
        let check = |key: &[u8]| {
            let (cut, version) = split_version(key)?;
            if span.lo.as_slice() <= cut && cut < span.hi.as_slice() {
                Ok(version)
            } else {
                Err(Refusal::DamagedStore)
            }
        };
        let check_point = |point: &Change| {
            let version = check(&point.key)?;
            if version < generation && point.generation <= version {
                Ok(())
            } else {
                Err(Refusal::DamagedStore)
            }
        };
        if let Some(point) = &self.point {
            check_point(point)?;
        }
        match &self.search {
            Search::After(key) => check(key).map(drop),
            Search::Found(point) => check_point(point),
            _ => Ok(()),
        }
    }
}

impl Wire for Change {
    fn write(&self, out: &mut Vec<u8>) -> Result<(), exact_collection_api::Invalid> {
        self.key.write(out)?;
        self.generation.write(out)
    }

    fn read(input: &mut &[u8]) -> Result<Self, exact_collection_api::Invalid> {
        Ok(Self {
            key: Vec::read(input)?,
            generation: u64::read(input)?,
        })
    }
}

impl Wire for Cursor {
    fn write(&self, out: &mut Vec<u8>) -> Result<(), exact_collection_api::Invalid> {
        self.point.write(out)?;
        self.position.write(out)?;
        match &self.search {
            Search::Start => 0_u8.write(out),
            Search::After(key) => {
                1_u8.write(out)?;
                key.write(out)
            }
            Search::Found(point) => {
                2_u8.write(out)?;
                point.write(out)
            }
            Search::End => 3_u8.write(out),
            Search::Done => 4_u8.write(out),
            Search::Right => 5_u8.write(out),
        }
    }

    fn read(input: &mut &[u8]) -> Result<Self, exact_collection_api::Invalid> {
        let point = Option::read(input)?;
        let position = Option::read(input)?;
        let search = match u8::read(input)? {
            0 => Search::Start,
            1 => Search::After(Vec::read(input)?),
            2 => Search::Found(Change::read(input)?),
            3 => Search::End,
            4 => Search::Done,
            5 => Search::Right,
            _ => return Err(exact_collection_api::Invalid::Tag),
        };
        Ok(Self {
            point,
            position,
            search,
        })
    }
}

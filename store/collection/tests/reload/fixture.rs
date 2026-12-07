//! A paged collection on a store that logs every committed batch with its durability, so a
//! reopen at any cut can be replayed as a power cut would leave it, and counts the work each
//! call does. Seeds mutate a committed batch at this boundary to stand for a wrong reload;
//! production code has none.

use exact_collection::{
    layout::layout_key,
    storage::{collection_prefix, marker, PrimaryRecord},
    Checkpoint, PagedCollection, ServedPages,
};
use exact_collection_api::{
    origin::collection_id, Anchor, Collection, Demand, Descriptor, Field, Holding, Projection,
    Refusal, Row, Scalar, Source, Value, APART, DELETE_RECORD_BYTES, LOG_RECORD_HEADER,
};
use exact_store_api::{
    Batch, Bound, Durability, Range, Refusal as StoreRefusal, Space, Store, MAX_BATCH_BYTES,
};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

pub const APP: &str = "dev.example.reload";
pub const NAME: &str = "feed";
pub const SOURCE: u32 = 4;
/// `C7/0A/g/...`: the families of load space g ≥ 1.
pub const SPACES: u8 = 0x0A;
/// `C7/0A/g/07/page`: the receipt of a staged page of space g.
pub const RECEIPTS: u8 = 0x07;
/// `C7/0B/g`: a retired space owed to reclaim.
pub const JOBS: u8 = 0x0B;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Order {
    /// Ordered by a served rank the page port assigns.
    Served,
    /// Ordered by the primary key.
    Key,
    /// Ordered by served rank, with the text field stored apart (family 06).
    Apart,
}

pub const ORDERS: [Order; 3] = [Order::Served, Order::Key, Order::Apart];

pub fn schema(order: Order) -> &'static Descriptor<'static> {
    let id = collection_id(APP, NAME).unwrap();
    let field = |number, scalar| Field {
        number,
        scalar,
        nullable: false,
        apart: None,
    };
    let mut text = field(2, Scalar::Text);
    if order == Order::Apart {
        text.apart = APART;
    }
    let fields = vec![field(1, Scalar::Unsigned), text, field(3, Scalar::Unsigned)];
    let projection = Projection {
        field: if order == Order::Key { 1 } else { 3 },
        descending: false,
    };
    let collection = Collection {
        id,
        holding: Holding::Windowed,
        shape: 1,
        version: 1,
        fields: Vec::leak(fields),
        primary: &[1],
        order: Vec::leak(vec![projection]),
        prefix_len: 0,
    };
    let sources = vec![Source {
        id: SOURCE,
        collections: Vec::leak(vec![id]),
    }];
    Box::leak(Box::new(Descriptor {
        sources: Vec::leak(sources),
        collections: Vec::leak(vec![collection]),
    }))
}

/// A collection keyed by its text field (1) and ordered by an unsigned field (3), so its keys
/// grow with the text.
pub fn text_keyed() -> &'static Descriptor<'static> {
    let id = collection_id(APP, NAME).unwrap();
    let field = |number, scalar| Field {
        number,
        scalar,
        nullable: false,
        apart: None,
    };
    let fields = vec![field(1, Scalar::Text), field(3, Scalar::Unsigned)];
    let collection = Collection {
        id,
        holding: Holding::Windowed,
        shape: 1,
        version: 1,
        fields: Vec::leak(fields),
        primary: &[1],
        order: Vec::leak(vec![Projection {
            field: 3,
            descending: false,
        }]),
        prefix_len: 0,
    };
    let sources = vec![Source {
        id: SOURCE,
        collections: Vec::leak(vec![id]),
    }];
    Box::leak(Box::new(Descriptor {
        sources: Vec::leak(sources),
        collections: Vec::leak(vec![collection]),
    }))
}

pub fn text_row(text: &str) -> Row {
    Row {
        shape: 1,
        version: 1,
        fields: vec![Value::Text(text.into()), Value::Unsigned(0)],
    }
}

pub fn row(key: u64, tag: &str) -> Row {
    Row {
        shape: 1,
        version: 1,
        fields: vec![
            Value::Unsigned(key),
            Value::Text(format!("{tag}-{key}")),
            Value::Unsigned(7),
        ],
    }
}

/// One load as pages of rows, every key once.
pub fn paged(keys: impl IntoIterator<Item = u64>, per_page: usize, tag: &str) -> Vec<Vec<Row>> {
    let rows: Vec<_> = keys.into_iter().map(|key| row(key, tag)).collect();
    if rows.is_empty() {
        return vec![Vec::new()];
    }
    rows.chunks(per_page).map(<[Row]>::to_vec).collect()
}

pub fn key_of(row: &Row) -> u64 {
    match row.fields[0] {
        Value::Unsigned(key) => key,
        _ => unreachable!(),
    }
}

/// What a read shows once a load completes: served order with ranks from zero, or key order.
pub fn expected(order: Order, load: &[Vec<Row>]) -> Vec<Row> {
    let mut rows: Vec<Row> = load.iter().flatten().cloned().collect();
    match order {
        Order::Served | Order::Apart => {
            for (rank, row) in rows.iter_mut().enumerate() {
                row.fields[2] = Value::Unsigned(rank as u64);
            }
        }
        Order::Key => rows.sort_by_key(key_of),
    }
    rows
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Seed {
    #[default]
    None,
    /// A staging page also writes its rows into the active space.
    LeakLive,
    /// Page one of a reload also deletes the active space's records and order entries.
    ClearAtFirstPage,
    /// No commit hands a retired space to reclaim.
    ForgetRetired,
    /// A reclaim commit deletes every remaining key of its space at once.
    WholeReclaim,
    /// The final page of a reload commits relaxed.
    RelaxedPromotion,
    /// Every page before a reload's last commits relaxed.
    RelaxedStaging,
    /// Every page commit stores a zero row digest in its checkpoint.
    ForgetDigest,
    /// Every page of a reload also ranges over the active space's records.
    ScanServed,
    /// A reload's checkpoint is stored as version 2, without its spaces.
    LegacyVersion,
    /// No staged page leaves its receipt.
    ForgetReceipt,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Work {
    pub calls: usize,
    /// Keys asked for by `get` and `get_many`.
    pub gets: usize,
    /// Entries a range delivered.
    pub visited: usize,
    /// Entries a commit submitted.
    pub submitted: usize,
}

impl Work {
    pub fn total(self) -> usize {
        self.gets + self.visited + self.submitted
    }
}

pub type Entries = BTreeMap<Vec<u8>, Vec<u8>>;
pub type Ops = Vec<(Vec<u8>, Option<Vec<u8>>)>;
pub type Logged = Vec<(Durability, Ops)>;

#[derive(Default)]
struct Shared {
    entries: Entries,
    log: Logged,
    work: Work,
    /// At its allowance the store keeps room for one delete-only record and no more.
    full: bool,
}

/// The store a test hands the page port. Clones share one state.
#[derive(Clone)]
pub struct Log {
    shared: Rc<RefCell<Shared>>,
    seed: Seed,
    order: Order,
}

impl Log {
    pub fn new(order: Order, seed: Seed) -> Self {
        Self::from_entries(order, seed, Entries::new())
    }

    pub fn from_entries(order: Order, seed: Seed, entries: Entries) -> Self {
        Self {
            shared: Rc::new(RefCell::new(Shared {
                entries,
                ..Shared::default()
            })),
            seed,
            order,
        }
    }

    pub fn entries(&self) -> Entries {
        self.shared.borrow().entries.clone()
    }

    pub fn log(&self) -> Logged {
        self.shared.borrow().log.clone()
    }

    /// Fill the store to its allowance: from now on it refuses as full every commit but a
    /// delete-only record of at most 4,096 bytes.
    pub fn fill(&self) {
        self.shared.borrow_mut().full = true;
    }

    pub fn take_work(&self) -> Work {
        std::mem::take(&mut self.shared.borrow_mut().work)
    }

    /// The store a reopen finds when exactly the first `cut` commits are present.
    pub fn replay(log: &Logged, cut: usize) -> Entries {
        let mut entries = Entries::new();
        for (_, batch) in &log[..cut] {
            apply(&mut entries, batch);
        }
        entries
    }

    /// The store a power cut can leave once commit `acked` (1-based) has returned: every
    /// commit up to the last strict one at or before it, and none of the relaxed after it.
    pub fn after_ack(log: &Logged, acked: usize) -> Entries {
        let durable = log[..acked]
            .iter()
            .rposition(|(durability, _)| *durability == Durability::Strict)
            .map_or(0, |index| index + 1);
        Self::replay(log, durable)
    }

    fn seeded(&self, mut ops: Ops, mut durability: Durability) -> (Ops, Durability) {
        let entries = self.shared.borrow().entries.clone();
        let fields = fields_len(self.order);
        let layout = layout_key(collection_id(APP, NAME).unwrap());
        let Some(saved) = ops
            .iter()
            .find(|(key, _)| *key == layout)
            .and_then(|(_, value)| decode(value.as_deref()?, fields))
        else {
            if self.seed == Seed::WholeReclaim {
                whole_reclaim(&entries, &mut ops);
            }
            return (ops, durability);
        };
        let prior = checkpoint(&entries, self.order);
        let reload = saved.id > 1;
        match self.seed {
            Seed::LeakLive if reload && saved.next => {
                let leaked: Ops = ops
                    .iter()
                    .filter_map(|(key, value)| {
                        let (space, rest) = split(key)?;
                        (space == saved.staging && value.is_some())
                            .then(|| (named(saved.active, rest), value.clone()))
                    })
                    .collect();
                ops.extend(leaked);
            }
            Seed::ClearAtFirstPage if reload && saved.next && saved.page == 1 => {
                for key in entries.keys() {
                    if let Some((space, rest)) = split(key) {
                        if space == saved.active && [1, 2].contains(&rest[0]) {
                            ops.push((key.clone(), None));
                        }
                    }
                }
            }
            Seed::ForgetRetired => ops.retain(|(key, _)| !key.starts_with(&jobs_prefix())),
            Seed::ForgetReceipt => ops.retain(|(key, _)| {
                !split(key).is_some_and(|(space, rest)| space != 0 && rest[0] == RECEIPTS)
            }),
            Seed::RelaxedPromotion if reload && !saved.next => durability = Durability::Relaxed,
            Seed::RelaxedStaging if reload && saved.next => durability = Durability::Relaxed,
            Seed::ForgetDigest => {
                let (_, value) = ops.iter_mut().find(|(key, _)| *key == layout).unwrap();
                let value = value.as_mut().unwrap();
                let at = fields + 4 + 18;
                value[at..at + 32].fill(0);
            }
            Seed::ScanServed if reload => {
                let active = prior.map_or(0, |prior| prior.active);
                let [lo, hi] = [1, 2].map(|family| named(active, &[family]));
                self.range(
                    Range {
                        lo: Bound::Included(&lo),
                        hi: Bound::Excluded(&hi),
                        limit: usize::MAX,
                        reverse: false,
                    },
                    &mut |_, _| true,
                )
                .unwrap();
            }
            Seed::LegacyVersion if saved.version == 3 => {
                let (_, value) = ops.iter_mut().find(|(key, _)| *key == layout).unwrap();
                let value = value.as_mut().unwrap();
                value.truncate(value.len() - 8);
                value[fields + 4] = 2;
            }
            _ => {}
        }
        (ops, durability)
    }
}

/// Deletes every key the reclaim commit's space still holds, beside the slice's own deletes.
fn whole_reclaim(entries: &Entries, ops: &mut Ops) {
    let Some(job) = ops.iter().find(|(key, _)| key.starts_with(&jobs_prefix())) else {
        return;
    };
    let space = u32::from_be_bytes(job.0[jobs_prefix().len()..].try_into().unwrap());
    for key in entries.keys() {
        if split(key).is_some_and(|(found, _)| found == space) {
            ops.push((key.clone(), None));
        }
    }
}

fn apply(entries: &mut Entries, batch: &Ops) {
    for (key, value) in batch {
        match value {
            Some(value) => entries.insert(key.clone(), value.clone()),
            None => entries.remove(key),
        };
    }
}

/// The bytes of the log record these operations make when they are all deletes.
pub fn delete_record(ops: &Ops) -> Option<usize> {
    let deletes = ops.iter().all(|(_, value)| value.is_none());
    deletes.then(|| LOG_RECORD_HEADER + ops.iter().map(|(key, _)| 6 + key.len()).sum::<usize>())
}

/// The charge `Batch::new` makes for these operations.
pub fn charge(ops: &Ops) -> usize {
    ops.iter()
        .map(|(key, value)| 6 + key.len() + value.as_ref().map_or(0, Vec::len))
        .sum()
}

impl Store for Log {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, StoreRefusal> {
        let mut shared = self.shared.borrow_mut();
        shared.work.calls += 1;
        shared.work.gets += 1;
        Ok(shared.entries.get(key).cloned())
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Vec<u8>>>, StoreRefusal> {
        let mut shared = self.shared.borrow_mut();
        shared.work.calls += 1;
        shared.work.gets += keys.len();
        Ok(keys
            .iter()
            .map(|key| shared.entries.get(*key).cloned())
            .collect())
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), StoreRefusal> {
        if !range.has_entries()? {
            return Ok(());
        }
        // The visitor may read this store again, so visit a copy of the range.
        let found: Vec<_> = {
            let shared = self.shared.borrow();
            let entries = shared.entries.range::<[u8], _>((range.lo, range.hi));
            let take = |(key, value): (&Vec<u8>, &Vec<u8>)| (key.clone(), value.clone());
            if range.reverse {
                entries.rev().take(range.limit).map(take).collect()
            } else {
                entries.take(range.limit).map(take).collect()
            }
        };
        self.shared.borrow_mut().work.calls += 1;
        for (key, value) in found {
            self.shared.borrow_mut().work.visited += 1;
            if !visit(&key, &value) {
                break;
            }
        }
        Ok(())
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), StoreRefusal> {
        let ops = batch
            .entries()
            .map(|(key, value)| (key.to_vec(), value.map(<[u8]>::to_vec)))
            .collect();
        if self.shared.borrow().full
            && delete_record(&ops).is_none_or(|bytes| bytes > DELETE_RECORD_BYTES)
        {
            // A submission the store refuses is charged like one it keeps.
            let mut shared = self.shared.borrow_mut();
            shared.work.calls += 1;
            shared.work.submitted += ops.len();
            return Err(StoreRefusal::Full);
        }
        let (ops, durability) = self.seeded(ops, durability);
        let mut shared = self.shared.borrow_mut();
        shared.work.calls += 1;
        shared.work.submitted += ops.len();
        apply(&mut shared.entries, &ops);
        shared.log.push((durability, ops));
        Ok(())
    }

    fn maintain(&mut self) -> Result<bool, StoreRefusal> {
        Ok(false)
    }

    fn space(&self) -> Result<Space, StoreRefusal> {
        Ok(Space::default())
    }
}

pub fn attach<S: Store>(order: Order, store: S) -> ServedPages<'static, S> {
    PagedCollection::admit(schema(order), SOURCE, APP, NAME)
        .unwrap()
        .attach(store)
        .unwrap()
}

/// Post one page as the paged writer does: stage, then commit with a token unless final.
pub fn post<S: Store>(
    pages: &mut ServedPages<'_, S>,
    id: u64,
    page: u32,
    last: bool,
    rows: Vec<Row>,
) -> Result<(), Refusal> {
    post_limited(pages, id, page, last, rows, MAX_BATCH_BYTES)
}

pub fn post_limited<S: Store>(
    pages: &mut ServedPages<'_, S>,
    id: u64,
    page: u32,
    last: bool,
    rows: Vec<Row>,
    limit: usize,
) -> Result<(), Refusal> {
    let mut attempt = pages.page()?;
    attempt.rank_rows(rows, Checkpoint::new(id, page, !last, [0; 32]))?;
    attempt.commit(
        (!last).then(|| format!("load {id} after page {page}")),
        limit,
    )
}

/// Post every page of one load, the last one final.
pub fn load<S: Store>(
    pages: &mut ServedPages<'_, S>,
    id: u64,
    load: &[Vec<Row>],
) -> Result<(), Refusal> {
    resume(pages, id, 1, load)
}

/// Post the pages of one load from page `from` on.
pub fn resume<S: Store>(
    pages: &mut ServedPages<'_, S>,
    id: u64,
    from: u32,
    load: &[Vec<Row>],
) -> Result<(), Refusal> {
    for (index, rows) in load.iter().enumerate().skip(from as usize - 1) {
        let page = index as u32 + 1;
        post(pages, id, page, page as usize == load.len(), rows.clone())?;
    }
    Ok(())
}

/// Run reclaim slices of at most `limit` bytes until none is owed; the number of slices.
pub fn reclaim<S: Store>(pages: &mut ServedPages<'_, S>, limit: usize) -> usize {
    let mut slices = 0;
    while pages.reclaim(limit).unwrap() {
        slices += 1;
        assert!(slices < 100_000, "reclaim does not finish");
    }
    slices
}

pub fn demand(rows: u32) -> Demand {
    Demand {
        collection: collection_id(APP, NAME).unwrap(),
        prefix: Vec::new(),
        anchor: Anchor::Start,
        before: 0,
        after: rows - 1,
        velocity_rows_per_second: 0.0,
    }
}

/// The rows a reader sees, at most 256 (one window).
pub fn visible<S: Store>(pages: &ServedPages<'_, S>) -> Vec<Row> {
    let (_, rows) = pages.read(demand(256), 256).unwrap();
    rows.into_iter().map(|presented| presented.row).collect()
}

fn prefix() -> Vec<u8> {
    collection_prefix(collection_id(APP, NAME).unwrap()).to_vec()
}

fn jobs_prefix() -> Vec<u8> {
    [prefix().as_slice(), &[JOBS]].concat()
}

/// A key of the collection's own families as load space `space` stores it.
pub fn named(space: u32, rest: &[u8]) -> Vec<u8> {
    match space {
        0 => [prefix().as_slice(), rest].concat(),
        _ => [prefix().as_slice(), &[SPACES], &space.to_be_bytes(), rest].concat(),
    }
}

/// The load space of a key of families 01 to 06 and the key's rest from its family on.
pub fn split(key: &[u8]) -> Option<(u32, &[u8])> {
    let rest = key.strip_prefix(prefix().as_slice())?;
    match rest {
        [family, ..] if (1..7).contains(family) => Some((0, rest)),
        [SPACES, a, b, c, d, rest @ ..] => Some((u32::from_be_bytes([*a, *b, *c, *d]), rest)),
        _ => None,
    }
}

fn fields_len(order: Order) -> usize {
    if order == Order::Apart {
        4
    } else {
        0
    }
}

/// A stored checkpoint, read from the layout as the format states it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Saved {
    pub version: u8,
    pub id: u64,
    pub page: u32,
    pub next: bool,
    pub active: u32,
    pub staging: u32,
}

fn decode(layout: &[u8], fields: usize) -> Option<Saved> {
    let checkpoint = layout.get(fields + 4..)?;
    let number = |at: usize, len: usize| {
        checkpoint[at..at + len]
            .iter()
            .fold(0u64, |n, &byte| n << 8 | u64::from(byte))
    };
    let spaces = checkpoint.len() == 58;
    Some(Saved {
        version: checkpoint[0],
        id: number(1, 8),
        page: number(9, 4) as u32,
        next: checkpoint[17] == 1,
        active: if spaces { number(50, 4) as u32 } else { 0 },
        staging: if spaces { number(54, 4) as u32 } else { 0 },
    })
}

pub fn checkpoint(entries: &Entries, order: Order) -> Option<Saved> {
    let layout = entries.get(&layout_key(collection_id(APP, NAME).unwrap()))?;
    decode(layout, fields_len(order))
}

pub fn layout(entries: &Entries) -> Option<Vec<u8>> {
    entries
        .get(&layout_key(collection_id(APP, NAME).unwrap()))
        .cloned()
}

/// Keys of the collection's row families by load space and family, and the reclaim jobs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Census {
    pub spaces: BTreeMap<u32, BTreeMap<u8, usize>>,
    pub jobs: usize,
}

impl Census {
    pub fn family(&self, space: u32, family: u8) -> usize {
        self.spaces
            .get(&space)
            .and_then(|families| families.get(&family))
            .copied()
            .unwrap_or(0)
    }
}

pub fn census(entries: &Entries) -> Census {
    let mut census = Census::default();
    for key in entries.keys() {
        if let Some((space, rest)) = split(key) {
            *census
                .spaces
                .entry(space)
                .or_default()
                .entry(rest[0])
                .or_default() += 1;
        } else if key.starts_with(&jobs_prefix()) {
            census.jobs += 1;
        }
    }
    census
}

/// The keys of every primary record in the active space, checked against its order family
/// (one entry per record).
pub fn served(entries: &Entries, order: Order) -> Result<Vec<u64>, String> {
    let active = checkpoint(entries, order).map_or(0, |saved| saved.active);
    let collection = &schema(order).collections[0];
    let primary = named(active, &[1]);
    let keys: Vec<u64> = entries
        .iter()
        .filter(|(key, _)| key.starts_with(&primary))
        .map(|(_, value)| {
            let record = PrimaryRecord::decode(value, marker(collection)).unwrap();
            key_of(&record.body)
        })
        .collect();
    let orders = census(entries).family(active, 2);
    if orders != keys.len() {
        return Err(format!("{} records but {orders} order entries", keys.len()));
    }
    Ok(keys)
}

/// Keys outside the active space and any staging one: what reclaim still owes.
pub fn retired(entries: &Entries, order: Order) -> usize {
    let saved = checkpoint(entries, order);
    let (active, staging) = saved.map_or((0, 0), |saved| (saved.active, saved.staging));
    let census = census(entries);
    census
        .spaces
        .iter()
        .filter(|(&space, _)| space != active && (staging == 0 || space != staging))
        .flat_map(|(_, families)| families.values())
        .sum()
}

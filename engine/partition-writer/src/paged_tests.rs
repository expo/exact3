use super::*;
use crate::{
    tests::{directory, Backing, Dir, Fault, Lite, Native, ALL},
    Answer, Posted, Step, Writer,
};
use exact_collection::layout::layout_key;
use exact_collection::storage::{collection_prefix, head_key, state_key};
use exact_collection_api::{
    Collection, Descriptor, Field, Holding, Projection, Row, Scalar, Source, SourceId, Value,
};
use exact_collection_door::{collection_id, CollectionOp, CollectionReply, CollectionWork};
use exact_store_api::{
    Admission, Batch, Durability, Operation, Range, Space, Store, StoreRead, Value as StoreValue,
    ENTRY_HEADER_BYTES,
};
use std::time::Instant;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    rc::Rc,
};

const SOURCE: SourceId = 3;
const P: usize = 100;
const KEY_ORDER: &[Projection] = &[Projection {
    field: 1,
    descending: false,
}];
const SERVED_ORDER: &[Projection] = &[Projection {
    field: 3,
    descending: false,
}];
const KEY: Collection<'static> = Collection {
    id: 0,
    holding: Holding::Windowed,
    shape: 1,
    version: 1,
    fields: &[
        Field {
            number: 1,
            scalar: Scalar::Unsigned,
            nullable: false,
            apart: None,
        },
        Field {
            number: 2,
            scalar: Scalar::Text,
            nullable: false,
            apart: None,
        },
        Field {
            number: 3,
            scalar: Scalar::Unsigned,
            nullable: false,
            apart: None,
        },
    ],
    primary: &[1],
    order: KEY_ORDER,
    prefix_len: 0,
};
fn row(id: usize, changed: bool) -> Row {
    Row {
        shape: 1,
        version: 1,
        fields: vec![
            Value::Unsigned(id as u64),
            Value::Text(if changed { "b" } else { "a" }.repeat(100)),
            Value::Unsigned(id as u64),
        ],
    }
}

const APP: &str = "dev.exact.pages";
const NAME: &str = "feed";

fn collection(order: &'static [Projection]) -> Collection<'static> {
    Collection {
        id: collection_id(APP, NAME).unwrap(),
        order,
        ..KEY
    }
}

fn partition<'a>(schema: &'a Descriptor<'a>) -> Partition<'a> {
    Partition {
        schema,
        name: NAME,
        app_id: APP,
        origin_links: None,
    }
}

fn launch<'a, D: StoreDirectory + Clone>(
    dir: &D,
    path: &Path,
    schema: &'a Descriptor<'a>,
) -> PagedWriter<'a, D> {
    PagedWriter::launch(dir.clone(), path, partition(schema), MAX_BATCH_BYTES).unwrap()
}

fn request(load_id: Option<u64>, page: u32, final_page: bool, rows: Vec<Row>) -> PageCommit {
    PageCommit {
        load_id,
        page,
        final_page,
        rows,
        next_token: (!final_page).then(|| format!("next-\0☃-{page:010}")),
    }
}

fn rows(range: std::ops::Range<usize>, changed: bool) -> Vec<Row> {
    range.map(|id| row(id, changed)).collect()
}

fn visible(writer: &mut PagedWriter<'_, impl StoreDirectory>) -> Vec<Row> {
    writer
        .read(READ_LIMIT)
        .unwrap()
        .rows
        .into_iter()
        .map(|presented| presented.row)
        .collect()
}

type Records = Vec<(Vec<u8>, Vec<u8>)>;

fn records(store: &impl Store) -> Records {
    let mut rows = Vec::new();
    store
        .range(ALL, &mut |key, value| {
            rows.push((key.to_vec(), value.to_vec()));
            true
        })
        .unwrap();
    rows
}

fn stored<D: StoreDirectory>(writer: &PagedWriter<'_, D>) -> Records {
    records(writer.pages.as_ref().unwrap().store())
}

fn flat(writer: &mut Writer<'_, impl StoreDirectory, ()>, op: CollectionOp) -> CollectionReply {
    assert!(writer
        .post(Posted::Origin(CollectionWork { capability: (), op }))
        .unwrap()
        .is_none());
    match writer.step() {
        Step::Answered(Answer::Origin { reply, .. }) => reply,
        other => panic!("a flat request must answer: {other:?}"),
    }
}

fn replace(writer: &mut Writer<'_, impl StoreDirectory, ()>, rows: Vec<Row>) {
    assert!(matches!(
        flat(
            writer,
            CollectionOp::Open {
                app_id: APP.into(),
                name: NAME.into()
            }
        ),
        CollectionReply::Opened(Ok(_))
    ));
    assert!(matches!(
        flat(writer, CollectionOp::Replace { rows }),
        CollectionReply::Replaced(Ok(_))
    ));
}

fn ownership<B: Backing>(seed: Seed, flat_first: bool) -> Result<(), &'static str> {
    let id = collection(KEY_ORDER).id;
    let flat_schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[id],
        }],
        collections: &[collection(KEY_ORDER)],
    };
    let paged_schema = Descriptor {
        sources: &[Source {
            id: if flat_first { SOURCE + 1 } else { SOURCE },
            collections: &[id],
        }],
        collections: &[collection(KEY_ORDER)],
    };
    let (_temp, path) = directory();
    let dir = Dir::<B>::default();
    let before = if flat_first {
        let mut writer = Writer::launch(dir.clone(), &path, partition(&flat_schema)).unwrap();
        replace(&mut writer, rows(0..3, false));
        let before = records(writer.engine.as_ref().unwrap().store());
        writer.close().unwrap();
        before
    } else {
        let mut writer = launch(&dir, &path, &paged_schema);
        writer
            .post_page(request(None, 1, true, rows(0..3, false)))
            .unwrap();
        let before = stored(&writer);
        writer.close().unwrap();
        before
    };
    let masked = Observed(Rc::new(dir.clone()), seed);
    if flat_first {
        match PagedWriter::launch(masked, &path, partition(&paged_schema), MAX_BATCH_BYTES) {
            Err(Refused::MigrationRequired) => {}
            Ok(mut writer) => {
                writer
                    .post_page(request(None, 1, true, rows(6..8, false)))
                    .unwrap();
                return Err("paged writer adopted flat rows");
            }
            Err(other) => panic!("wrong paged refusal: {other}"),
        }
    } else {
        match Writer::<_, ()>::launch(masked, &path, partition(&flat_schema)) {
            Err(Refused::SourceMigrationRequired(SOURCE)) => {}
            Ok(mut writer) => {
                replace(&mut writer, rows(6..8, false));
                return Err("flat writer replaced paged rows");
            }
            Err(other) => panic!("wrong flat refusal: {other}"),
        }
    }
    let handle = dir.open_next(&path).unwrap().0;
    assert_eq!(records(&handle), before);
    Ok(())
}

#[test]
fn first_load_refuses_to_adopt_another_sources_flat_rows() {
    ownership::<Lite>(Seed::None, true).unwrap();
    ownership::<Native>(Seed::None, true).unwrap();
}

#[test]
fn flat_replace_refuses_a_lifetime_page_marker() {
    ownership::<Lite>(Seed::None, false).unwrap();
    ownership::<Native>(Seed::None, false).unwrap();
}

#[test]
fn seeded_missing_ownership_checks_admit_conflicting_writes() {
    assert_eq!(
        ownership::<Lite>(Seed::HidePopulation, true),
        Err("paged writer adopted flat rows")
    );
    assert_eq!(
        ownership::<Native>(Seed::HidePopulation, true),
        Err("paged writer adopted flat rows")
    );
    assert_eq!(
        ownership::<Lite>(Seed::HideLayout, false),
        Err("flat writer replaced paged rows")
    );
    assert_eq!(
        ownership::<Native>(Seed::HideLayout, false),
        Err("flat writer replaced paged rows")
    );
}

fn retry<B: Backing>() {
    let collection = collection(KEY_ORDER);
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[collection.id],
        }],
        collections: &[collection],
    };
    let (_temp, path) = directory();
    let dir = Dir::<B>::default();
    let mut writer = launch(&dir, &path, &schema);
    let first = request(None, 1, false, rows(5..8, false));
    let ack = writer.post_page(first.clone()).unwrap();
    assert_eq!(
        writer
            .pages
            .as_ref()
            .unwrap()
            .store()
            .get(&state_key(SOURCE))
            .unwrap(),
        first
            .next_token
            .as_ref()
            .map(|token| token.as_bytes().to_vec())
    );
    let final_page = request(Some(ack.load_id), 2, true, rows(0..5, false));
    let done = writer.post_page(final_page.clone()).unwrap();
    assert_eq!((done.head.seq, done.page, done.final_page), (2, 2, true));
    let before = stored(&writer);
    let mut retry = final_page.clone();
    retry.final_page = false;
    retry.next_token = Some("different token".into());
    let writes = dir.counts().strict;
    assert_eq!(writer.post_page(retry), Ok(done.clone()));
    let mut changed = final_page.clone();
    changed.rows = rows(1..6, false);
    assert_eq!(writer.post_page(changed), Err(PageRefusal::DifferentRows));
    let after_final = request(Some(ack.load_id), 3, true, Vec::new());
    let out_of_load = Err(PageRefusal::Store(Refusal::StatePrecondition));
    assert_eq!(writer.post_page(after_final.clone()), out_of_load);
    assert_eq!(dir.counts().strict, writes);
    assert_eq!(stored(&writer), before);
    drop(writer);
    let mut writer = launch(&dir, &path, &schema);
    assert_eq!(writer.post_page(final_page), Ok(done));
    assert_eq!(writer.post_page(after_final), out_of_load);
    assert_eq!(dir.counts().strict, writes);
    assert_eq!(stored(&writer), before);
    assert_eq!(visible(&mut writer), rows(0..8, false));
}

#[test]
fn first_load_retry_and_completion_keep_the_durable_answer() {
    retry::<Lite>();
    retry::<Native>();
}

fn restart<B: Backing>(order: &'static [Projection]) {
    let collection = collection(order);
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[collection.id],
        }],
        collections: &[collection],
    };
    let (_temp, path) = directory();
    let dir = Dir::<B>::default();
    let mut writer = launch(&dir, &path, &schema);
    let first = writer
        .post_page(request(None, 1, false, vec![row(2, false), row(1, false)]))
        .unwrap();
    let second_page = request(
        Some(first.load_id),
        2,
        false,
        vec![row(3, false), row(2, true)],
    );
    let second = writer.post_page(second_page.clone()).unwrap();
    assert_eq!(
        (second.load_id, second.page, second.head.seq),
        (first.load_id, 2, 2)
    );
    let before = stored(&writer);
    drop(writer);
    let mut writer = launch(&dir, &path, &schema);
    assert_eq!(writer.post_page(second_page), Ok(second));
    let third = request(Some(first.load_id), 3, true, vec![row(5, true)]);
    assert_eq!(
        writer.post_page(third),
        Err(Refusal::StatePrecondition.into())
    );
    assert_eq!(stored(&writer), before);
    let restarted = writer
        .post_page(request(
            Some(first.load_id),
            1,
            false,
            vec![row(4, true), row(1, true)],
        ))
        .unwrap();
    assert_eq!(
        (restarted.load_id, restarted.page, restarted.head.seq),
        (first.load_id, 1, 3)
    );
    let final_page = request(Some(first.load_id), 2, true, vec![row(2, false)]);
    let done = writer.post_page(final_page).unwrap();
    assert_eq!((done.head.seq, done.final_page), (4, true));
    let expected = if order[0].field == SERVED_ORDER[0].field {
        [2, 1, 3, 4]
    } else {
        [1, 2, 3, 4]
    };
    let expected = expected
        .into_iter()
        .enumerate()
        .map(|(i, key)| {
            let mut row = row(key, key == 1 || key == 4);
            if order[0].field == SERVED_ORDER[0].field {
                row.fields[2] = Value::Unsigned(i as u64);
            }
            row
        })
        .collect::<Vec<_>>();
    assert_eq!(visible(&mut writer), expected);
    drop(writer);
    assert_eq!(visible(&mut launch(&dir, &path, &schema)), expected);
}

#[test]
fn first_load_restarts_without_removing_rows_and_preserves_served_order() {
    for order in [KEY_ORDER, SERVED_ORDER] {
        restart::<Lite>(order);
        restart::<Native>(order);
    }
}

fn full_reopen<B: Backing>() {
    let collection = collection(KEY_ORDER);
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[collection.id],
        }],
        collections: &[collection],
    };
    let (_temp, path) = directory();
    let dir = Dir::<B>::default();
    let mut writer = launch(&dir, &path, &schema);
    let first = request(None, 1, false, rows(0..3, false));
    dir.arm(Fault::LostCommit);
    assert!(writer.post_page(first.clone()).is_err());
    dir.schedule(&[(0, crate::tests::Injected::Full)]);
    assert_eq!(
        writer.post_page(first.clone()),
        Err(PageRefusal::Writer(Refused::Store(StoreRefusal::Full)))
    );
    assert_eq!(writer.post_page(first).unwrap().head.seq, 1);
    assert_eq!(visible(&mut writer), rows(0..3, false));
}

#[test]
fn a_full_reopen_reports_full_and_leaves_the_page_retryable() {
    full_reopen::<Lite>();
    full_reopen::<Native>();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Seed {
    None,
    HideLayout,
    HideHeadOwner,
    HidePopulation,
    RewriteSpan,
    SplitCommit,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counts {
    seeks: usize,
    returned: usize,
    row_records: usize,
    entries: usize,
    bytes: usize,
    commits: usize,
    earlier: usize,
}

struct Counted<S> {
    inner: S,
    seed: Seed,
    counts: Cell<Counts>,
    earlier: RefCell<BTreeSet<Vec<u8>>>,
}

impl<S: Store> Counted<S> {
    fn record(&self, tally: impl FnOnce(&mut Counts)) {
        let mut counts = self.counts.get();
        tally(&mut counts);
        self.counts.set(counts);
    }

    fn touches_earlier(&self, key: &[u8]) -> bool {
        self.earlier.borrow().contains(key)
    }
}

fn read_value(seed: Seed, key: &[u8], mut value: Option<StoreValue>) -> Option<StoreValue> {
    if seed == Seed::HideLayout && family(key) == Some(7) {
        return None;
    }
    if matches!(seed, Seed::HideLayout | Seed::HideHeadOwner)
        && key.starts_with(b"S\x01")
        && key.ends_with(b"head")
    {
        if let Some(value) = &mut value {
            value.truncate(8);
        }
    }
    value
}

fn family(key: &[u8]) -> Option<u8> {
    key.starts_with(b"C\x01").then(|| key[6])
}

fn hides_range(seed: Seed, range: Range<'_>) -> bool {
    use exact_store_api::Bound::Included;
    seed == Seed::HidePopulation
        && range.limit == 1
        && matches!(range.lo, Included(key) if family(key) == Some(1))
}

impl<S: Store> Store for Counted<S> {
    fn opened_durable(&self) -> bool {
        self.inner.opened_durable()
    }

    fn get(&self, key: &[u8]) -> Result<Option<StoreValue>, StoreRefusal> {
        let value = self.inner.get(key)?;
        self.record(|at| {
            at.seeks += 1;
            at.returned += usize::from(value.is_some());
            at.row_records += usize::from(value.is_some() && family(key) == Some(1));
            at.earlier += usize::from(self.touches_earlier(key));
        });
        Ok(read_value(self.seed, key, value))
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<StoreValue>>, StoreRefusal> {
        let mut values = self.inner.get_many(keys)?;
        self.record(|at| {
            at.seeks += keys.len();
            at.returned += values.iter().flatten().count();
            at.row_records += keys
                .iter()
                .zip(values.iter())
                .filter(|(key, value)| value.is_some() && family(key) == Some(1))
                .count();
            at.earlier += keys.iter().filter(|key| self.touches_earlier(key)).count();
        });
        for (key, value) in keys.iter().zip(values.iter_mut()) {
            *value = read_value(self.seed, key, value.take());
        }
        Ok(values)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), StoreRefusal> {
        self.record(|at| at.seeks += 1);
        if hides_range(self.seed, range) {
            return Ok(());
        }
        self.inner.range(range, &mut |key, value| {
            self.record(|at| {
                at.returned += 1;
                at.row_records += usize::from(family(key) == Some(1));
                at.earlier += usize::from(self.touches_earlier(key));
            });
            visit(key, value)
        })
    }

    fn commit(&mut self, batch: &Batch, mode: Durability) -> Result<(), StoreRefusal> {
        let copy_entries = || {
            batch
                .entries()
                .map(|(key, value)| {
                    value.map_or_else(
                        || Operation::Delete(key.to_vec()),
                        |value| Operation::Put(key.to_vec(), value.to_vec()),
                    )
                })
                .collect::<Vec<_>>()
        };
        let mut mutated = None;
        if self.seed == Seed::RewriteSpan && !self.earlier.borrow().is_empty() {
            let mut entries = copy_entries();
            let prefix = collection_prefix(collection(KEY_ORDER).id);
            let [lo, hi] = [1, 2].map(|family| [prefix.as_slice(), &[family]].concat());
            self.range(
                Range {
                    lo: exact_store_api::Bound::Included(&lo),
                    hi: exact_store_api::Bound::Excluded(&hi),
                    limit: usize::MAX,
                    reverse: false,
                },
                &mut |key, value| {
                    if self.touches_earlier(key) {
                        entries.push(Operation::Put(key.to_vec(), value.to_vec()));
                    }
                    true
                },
            )?;
            mutated = Some(Batch::new(entries)?);
        }
        let batch = mutated.as_ref().unwrap_or(batch);
        self.record(|at| {
            at.commits += 1;
            for (key, value) in batch.entries() {
                at.entries += 1;
                at.bytes += ENTRY_HEADER_BYTES + key.len() + value.map_or(0, <[u8]>::len);
                at.earlier += usize::from(self.touches_earlier(key));
            }
        });
        assert_eq!(mode, Durability::Strict);
        if self.seed == Seed::SplitCommit {
            let (records, metadata): (Vec<_>, Vec<_>) =
                copy_entries().into_iter().partition(|op| match op {
                    Operation::Put(key, _) | Operation::Delete(key) => {
                        family(key).is_some_and(|family| family != 7)
                    }
                });
            self.inner.commit(&Batch::new(metadata)?, mode)?;
            return self.inner.commit(&Batch::new(records)?, mode);
        }
        self.inner.commit(batch, mode)
    }

    fn maintain(&mut self) -> Result<bool, StoreRefusal> {
        self.inner.maintain()
    }
    fn space(&self) -> Result<Space, StoreRefusal> {
        self.inner.space()
    }
}

struct SeededRead<'a>(&'a dyn StoreRead, Seed);

impl StoreRead for SeededRead<'_> {
    fn read(&self, key: &[u8]) -> Result<Option<StoreValue>, StoreRefusal> {
        self.0.read(key).map(|value| read_value(self.1, key, value))
    }

    fn read_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<StoreValue>>, StoreRefusal> {
        let mut values = self.0.read_many(keys)?;
        for (key, value) in keys.iter().zip(values.iter_mut()) {
            *value = read_value(self.1, key, value.take());
        }
        Ok(values)
    }

    fn visit(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), StoreRefusal> {
        if hides_range(self.1, range) {
            return Ok(());
        }
        self.0.visit(range, visit)
    }
}

struct Observed<D>(Rc<D>, Seed);

impl<D> Clone for Observed<D> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), self.1)
    }
}

impl<D: StoreDirectory> StoreDirectory for Observed<D> {
    type Handle = Counted<D::Handle>;

    fn open(&self, path: &Path, epoch: Epoch) -> Result<Self::Handle, StoreRefusal> {
        self.0.open(path, epoch).map(|inner| self.wrap(inner))
    }

    fn open_next(&self, path: &Path) -> Result<(Self::Handle, Epoch), StoreRefusal> {
        self.0
            .open_next(path)
            .map(|(inner, epoch)| (self.wrap(inner), epoch))
    }

    fn open_next_when(
        &self,
        path: &Path,
        admit: &mut Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, StoreRefusal> {
        match self
            .0
            .open_next_when(path, &mut |store| admit(&SeededRead(store, self.1)))
        {
            Ok(Some((inner, epoch))) => Ok(Some((self.wrap(inner), epoch))),
            Ok(None) => Ok(None),
            Err(why) => Err(why),
        }
    }

    fn close(&self, store: Self::Handle) -> Result<(), StoreRefusal> {
        self.0.close(store.inner)
    }
    fn destroy(&self, path: &Path) -> Result<(), StoreRefusal> {
        self.0.destroy(path)
    }
}

impl<D> Observed<D> {
    fn wrap<S>(&self, inner: S) -> Counted<S> {
        Counted {
            inner,
            seed: self.1,
            counts: Cell::default(),
            earlier: RefCell::default(),
        }
    }
}

fn counted_page<B: Backing>(order: &'static [Projection], n: usize, seed: Seed) -> Counts {
    let collection = collection(order);
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[collection.id],
        }],
        collections: &[collection],
    };
    let (_temp, path) = directory();
    let dir = Observed(Rc::new(Dir::<B>::default()), seed);
    let mut writer = launch(&dir, &path, &schema);
    const CHUNK: usize = 1_000;
    for (i, start) in (0..n).step_by(CHUNK).enumerate() {
        let load = (i != 0).then_some(1);
        writer
            .post_page(request(
                load,
                i as u32 + 1,
                false,
                rows(start..(start + CHUNK).min(n), false),
            ))
            .unwrap();
        while writer.maintain().unwrap() {}
    }
    let store = writer.pages.as_ref().unwrap().store();
    let retained = records(store);
    assert_eq!(
        retained
            .iter()
            .filter(|(key, _)| family(key) == Some(1))
            .count(),
        n
    );
    store.counts.take();
    *store.earlier.borrow_mut() = retained
        .into_iter()
        .filter_map(|(key, _)| matches!(family(&key), Some(1 | 2 | 6)).then_some(key))
        .collect();
    let start = Instant::now();
    let page = n.div_ceil(CHUNK) as u32 + 1;
    let input = request(Some(1), page, true, rows(20_000..20_000 + P, true));
    assert_eq!(writer.post_page(input.clone()).unwrap().page, page);
    let store = writer.pages.as_ref().unwrap().store();
    let counts = store.counts.take();
    eprintln!(
        "{} field={} N={n}: {counts:?} {:?}",
        std::any::type_name::<B>(),
        order[0].field,
        start.elapsed()
    );
    assert_eq!(writer.post_page(input).unwrap().page, page);
    let retry = writer.pages.as_ref().unwrap().store().counts.take();
    assert_eq!(
        retry,
        Counts {
            seeks: 3,
            returned: 3,
            ..Counts::default()
        }
    );
    writer.close().unwrap();
    counts
}

fn law<B: Backing>(seed: Seed) -> Result<(), String> {
    let mut failures = Vec::new();
    for order in [KEY_ORDER, SERVED_ORDER] {
        let sizes: &[usize] = if seed == Seed::None {
            &[250, 2_000, 20_000]
        } else {
            &[250, 2_000]
        };
        let readings: Vec<_> = sizes
            .iter()
            .map(|&n| counted_page::<B>(order, n, seed))
            .collect();
        for &reading in &readings {
            if reading.earlier != 0
                || reading.seeks > 3 * P + 4
                || reading.commits != 1
                || reading.entries != 2 * P + 3
                || reading.bytes > 27_000
                || reading.returned > P + 3
                || reading.row_records != 0
                || reading != readings[0]
            {
                failures.push(format!("page work exceeds its bound: {reading:?}"));
            }
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

#[test]
fn paged_commit_counts_are_independent_of_prior_rows() {
    law::<Native>(Seed::None).unwrap();
    law::<Lite>(Seed::None).unwrap();
}

#[test]
fn seeded_rewriting_the_span_is_refused_by_the_work_law() {
    for failure in [
        law::<Native>(Seed::RewriteSpan),
        law::<Lite>(Seed::RewriteSpan),
    ] {
        let failure = failure.unwrap_err();
        assert!(failure.contains("page work exceeds its bound"), "{failure}");
        eprintln!("{failure}");
    }
}

#[path = "paged_crash_tests.rs"]
mod crash;

#[test]
fn origin_partition_refuses_page_by_name_without_taking_a_handle() {
    let schema = Descriptor {
        sources: &[],
        collections: &[collection(KEY_ORDER)],
    };
    let (_temp, path) = directory();
    let dir = Dir::<Lite>::default();
    assert!(matches!(
        PagedWriter::launch(dir.clone(), &path, partition(&schema), MAX_BATCH_BYTES),
        Err(Refused::NotServed)
    ));
    assert_eq!(dir.counts().nexts, 0);
}

#[test]
fn a_restarted_page_one_keeps_earlier_keys_at_their_original_positions() {
    let collection = collection(SERVED_ORDER);
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[collection.id],
        }],
        collections: &[collection],
    };
    let (_temp, path) = directory();
    let dir = Dir::<Lite>::default();
    let mut writer = launch(&dir, &path, &schema);
    let first = writer
        .post_page(request(None, 1, false, rows(0..3, false)))
        .unwrap();
    drop(writer);
    let mut writer = launch(&dir, &path, &schema);
    let mut changed = row(1, true);
    changed.fields[2] = Value::Unsigned(1);
    let mut restart = request(
        Some(first.load_id),
        1,
        true,
        vec![row(3, false), changed.clone()],
    );
    assert_eq!(
        writer.post_page(restart.clone()),
        Err(PageRefusal::DifferentRows)
    );
    restart.load_id = None;
    let ack = writer.post_page(restart).unwrap();
    assert_eq!(
        (ack.load_id, ack.head.seq, ack.page, ack.final_page),
        (first.load_id, 2, 1, true)
    );
    assert_eq!(
        visible(&mut writer),
        vec![row(0, false), changed, row(2, false), row(3, false)]
    );
    // A single-page reload after the complete load replaces it whole, ranked afresh.
    let reload = writer.post_page(request(None, 1, true, vec![row(21, false)]));
    assert_eq!(reload.map(|ack| ack.load_id), Ok(first.load_id + 1));
    let mut ranked = row(21, false);
    ranked.fields[2] = Value::Unsigned(0);
    assert_eq!(visible(&mut writer), vec![ranked]);
}

#[test]
fn final_batch_counts_its_checkpoint_before_committing() {
    let collection = collection(KEY_ORDER);
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[collection.id],
        }],
        collections: &[collection],
    };
    let dir = Observed(Rc::new(Dir::<Lite>::default()), Seed::None);
    let first = request(None, 1, true, rows(0..3, false));
    let (_control, path) = directory();
    let mut writer = launch(&dir, &path, &schema);
    writer.post_page(first.clone()).unwrap();
    let count = writer.pages.as_ref().unwrap().store().counts.take();
    assert_eq!(count.commits, 1);
    let (_small, path) = directory();
    let mut writer = PagedWriter::launch(dir, &path, partition(&schema), count.bytes - 1).unwrap();
    let before = stored(&writer);
    let why = exact_collection_api::Size {
        actual: count.bytes as u64,
        limit: count.bytes as u64 - 1,
    };
    assert_eq!(
        writer.post_page(first),
        Err(Refusal::OversizeBatch(why).into())
    );
    assert_eq!(stored(&writer), before);
    assert_eq!(
        writer.pages.as_ref().unwrap().store().counts.get().commits,
        0
    );
    assert_eq!(
        writer
            .post_page(request(None, 1, true, rows(0..1, false)))
            .unwrap()
            .head
            .seq,
        1
    );
}

#[test]
fn flat_open_treats_the_source_token_as_opaque() {
    let collection = collection(KEY_ORDER);
    let id = collection.id;
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[id],
        }],
        collections: &[collection],
    };
    let (_temp, path) = directory();
    let dir = Dir::<Lite>::default();
    let (mut store, _) = dir.open_next(&path).unwrap();
    let token = vec![2, 0, 0xff, 0xfe, 2];
    let entries = vec![
        Operation::Put(head_key(SOURCE), 1_u64.to_be_bytes().to_vec()),
        Operation::Put(state_key(SOURCE), token.clone()),
    ];
    store
        .commit(&Batch::new(entries).unwrap(), Durability::Strict)
        .unwrap();
    dir.close(store).unwrap();
    let mut writer = Writer::launch(dir, &path, partition(&schema)).unwrap();
    replace(&mut writer, rows(0..3, false));
    assert_eq!(
        writer
            .engine
            .as_ref()
            .unwrap()
            .store()
            .get(&state_key(SOURCE))
            .unwrap(),
        Some(token)
    );
}

#[test]
fn the_paged_layout_keeps_fields_apart_on_reopen_and_refuses_flat_open() {
    let fields = KEY
        .fields
        .iter()
        .map(|field| Field {
            number: field.number,
            scalar: field.scalar,
            nullable: field.nullable,
            apart: if field.number == 2 {
                exact_collection_api::APART
            } else {
                field.apart
            },
        })
        .collect::<Vec<_>>();
    let id = collection(KEY_ORDER).id;
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[id],
        }],
        collections: &[Collection {
            fields: &fields,
            ..collection(KEY_ORDER)
        }],
    };
    let inline = Descriptor {
        sources: schema.sources,
        collections: &[collection(KEY_ORDER)],
    };
    let (_temp, path) = directory();
    let dir = Dir::<Lite>::default();
    let mut writer = launch(&dir, &path, &schema);
    let input = request(None, 1, true, rows(0..3, false));
    let ack = writer.post_page(input.clone()).unwrap();
    let before = stored(&writer);
    assert_eq!(
        before
            .iter()
            .filter(|(key, _)| family(key) == Some(6))
            .count(),
        3
    );
    writer.close().unwrap();

    assert!(matches!(
        Writer::<_, ()>::launch(dir.clone(), &path, partition(&schema)),
        Err(Refused::SourceMigrationRequired(SOURCE))
    ));
    assert!(matches!(
        PagedWriter::launch(dir.clone(), &path, partition(&inline), MAX_BATCH_BYTES),
        Err(Refused::MigrationRequired)
    ));

    let mut writer = launch(&dir, &path, &schema);
    assert_eq!(writer.post_page(input), Ok(ack));
    assert_eq!(stored(&writer), before);
    assert_eq!(visible(&mut writer), rows(0..3, false));
}

fn regression_source_head_owner<B: Backing>(seed: Seed) -> Result<(), &'static str> {
    let a = collection(KEY_ORDER);
    let b = Collection {
        id: collection_id(APP, "other").unwrap(),
        ..a
    };
    let paged = Descriptor {
        sources: &[Source {
            id: 1,
            collections: &[a.id],
        }],
        collections: &[a],
    };
    let flat = Descriptor {
        sources: &[Source {
            id: 1,
            collections: &[b.id],
        }],
        collections: &[b],
    };
    let (_temp, path) = directory();
    let dir = Dir::<B>::default();
    let mut writer = launch(&dir, &path, &paged);
    let first = request(None, 1, false, rows(0..3, false));
    let ack = writer.post_page(first.clone()).unwrap();
    let before = stored(&writer);
    writer.close().unwrap();

    let other = Partition {
        name: "other",
        ..partition(&flat)
    };
    let observed = Observed(Rc::new(dir.clone()), seed);
    match Writer::<_, ()>::launch(observed, &path, other) {
        Err(Refused::SourceMigrationRequired(id)) if id == flat.sources[0].id => {}
        Ok(_) => return Err("another collection took the paged source head"),
        Err(other) => panic!("wrong flat refusal: {other}"),
    }
    let mut writer = launch(&dir, &path, &paged);
    assert_eq!(writer.post_page(first), Ok(ack));
    assert_eq!(stored(&writer), before);
    assert_eq!(visible(&mut writer), rows(0..3, false));
    Ok(())
}

#[test]
fn regression_flat_cannot_take_a_paged_head_under_another_collection() {
    for case in [
        regression_source_head_owner::<Lite>,
        regression_source_head_owner::<Native>,
    ] {
        assert_eq!(case(Seed::None), Ok(()));
        assert_eq!(
            case(Seed::HideHeadOwner),
            Err("another collection took the paged source head")
        );
    }
}

#[test]
fn regression_name_collision_precedes_apart_layout_comparison() {
    let fields = [
        Field { ..KEY.fields[0] },
        Field {
            apart: exact_collection_api::APART,
            ..KEY.fields[1]
        },
        Field { ..KEY.fields[2] },
    ];
    let id = collection_id("collision.39281", "feed").unwrap();
    assert_eq!(collection_id("collision.85822", "feed"), Ok(id));
    let original = Descriptor {
        sources: &[Source {
            id: 1,
            collections: &[id],
        }],
        collections: &[Collection {
            id,
            fields: &fields,
            ..KEY
        }],
    };
    let changed = Descriptor {
        sources: original.sources,
        collections: &[Collection { id, ..KEY }],
    };
    let home = Partition {
        app_id: "collision.39281",
        ..partition(&original)
    };
    let other = Partition {
        app_id: "collision.85822",
        ..partition(&changed)
    };
    let (_temp, path) = directory();
    let dir = Dir::<Lite>::default();
    let mut writer = PagedWriter::launch(dir.clone(), &path, home, MAX_BATCH_BYTES).unwrap();
    let first = request(None, 1, true, rows(0..3, false));
    let ack = writer.post_page(first.clone()).unwrap();
    let before = stored(&writer);
    writer.close().unwrap();
    assert!(matches!(
        PagedWriter::launch(dir.clone(), &path, other, MAX_BATCH_BYTES),
        Err(Refused::MigrationRequired)
    ));
    let legacy = Observed(Rc::new(dir.clone()), Seed::HideHeadOwner);
    assert!(matches!(
        PagedWriter::launch(legacy, &path, home, MAX_BATCH_BYTES),
        Err(Refused::MigrationRequired)
    ));
    let mut writer = PagedWriter::launch(dir, &path, home, MAX_BATCH_BYTES).unwrap();
    assert_eq!(writer.post_page(first), Ok(ack));
    assert_eq!(stored(&writer), before);
}

fn regression_first_page_recovery<B: Backing>() {
    let collection = collection(SERVED_ORDER);
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[collection.id],
        }],
        collections: &[collection],
    };
    let (_temp, path) = directory();
    let dir = Dir::<B>::default();
    let mut writer = launch(&dir, &path, &schema);
    dir.arm(Fault::FailAfterCommit);
    assert_eq!(
        writer.post_page(request(None, 1, false, rows(0..3, false))),
        Err(PageRefusal::Store(Refusal::HostFailure))
    );
    let ack = writer
        .post_page(request(Some(1), 2, true, rows(3..5, false)))
        .unwrap();
    assert_eq!(
        (ack.load_id, ack.page, ack.head.seq, ack.final_page),
        (1, 2, 2, true)
    );
    assert_eq!(visible(&mut writer), rows(0..5, false));
}

#[test]
fn regression_a_lost_first_page_answer_allows_its_successor_on_the_same_writer() {
    regression_first_page_recovery::<Lite>();
    regression_first_page_recovery::<Native>();
}

#[path = "paged_epoch_tests.rs"]
mod epoch_tests;

#[test]
fn regression_page_port_commits_the_submitted_digest() {
    use exact_collection::Checkpoint;
    use exact_collection_api::Wire;
    use sha2::{Digest, Sha256};

    let collection = collection(SERVED_ORDER);
    let id = collection.id;
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[id],
        }],
        collections: &[collection],
    };
    let input = request(None, 1, false, rows(9..10, true));
    let wrong = request(None, 1, false, rows(9..10, false));
    let digest = |input: &PageCommit| {
        let mut bytes = Vec::new();
        for row in &input.rows {
            row.write(&mut bytes).unwrap();
        }
        <[u8; 32]>::from(Sha256::digest(bytes))
    };
    let (_temp, path) = directory();
    let dir = Dir::<Lite>::default();
    let mut writer = launch(&dir, &path, &schema);
    let before = stored(&writer);
    let forged = Checkpoint::new(1, 1, true, digest(&wrong));
    {
        let mut page = writer.pages().unwrap().page().unwrap();
        page.rank_rows(input.rows.clone(), forged).unwrap();
    }
    assert_eq!(stored(&writer), before);
    let mut page = writer.pages().unwrap().page().unwrap();
    page.rank_rows(input.rows.clone(), forged).unwrap();
    assert_eq!(page.commit(None, MAX_BATCH_BYTES), Err(Refusal::WrongPage));
    assert_eq!(stored(&writer), before);

    let mut page = writer.pages().unwrap().page().unwrap();
    page.rank_rows(input.rows.clone(), forged).unwrap();
    page.commit(input.next_token.clone(), MAX_BATCH_BYTES)
        .unwrap();
    let expected = digest(&input);
    assert_eq!(
        writer
            .pages()
            .unwrap()
            .page()
            .unwrap()
            .checkpoint()
            .unwrap()
            .rows,
        expected
    );
    let layout = writer
        .pages()
        .unwrap()
        .store()
        .get(&layout_key(id))
        .unwrap()
        .unwrap();
    assert_eq!(&layout[layout.len() - expected.len()..], &expected);
    assert_eq!(visible(&mut writer)[0].fields[2], Value::Unsigned(0));
    assert_eq!(
        writer.pages().unwrap().store().get(&state_key(SOURCE)),
        Ok(input.next_token.clone().map(String::into_bytes))
    );
    writer.close().unwrap();

    let mut writer = launch(&dir, &path, &schema);
    assert_eq!(writer.post_page(input).unwrap().head.seq, 1);
    let mut wrong = wrong;
    wrong.load_id = Some(1);
    assert_eq!(writer.post_page(wrong), Err(PageRefusal::DifferentRows));
    assert_eq!(visible(&mut writer)[0].fields[1], row(9, true).fields[1]);
}

#[test]
fn regression_bad_paged_orders_do_not_take_the_directory_epoch() {
    const DESCENDING: &[Projection] = &[Projection {
        field: 3,
        descending: true,
    }];
    let a = collection(SERVED_ORDER);
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[a.id],
        }],
        collections: &[a],
    };
    let (_temp, path) = directory();
    let dir = Dir::<Lite>::default();
    let mut writer = launch(&dir, &path, &schema);
    let first = request(None, 1, false, rows(0..3, false));
    let ack = writer.post_page(first.clone()).unwrap();
    let a = &schema.collections[0];
    for invalid in [
        Collection {
            prefix_len: 1,
            ..*a
        },
        Collection {
            order: DESCENDING,
            ..*a
        },
    ] {
        writer.pages = None;
        let nexts = dir.counts().nexts;
        let wrong = Descriptor {
            collections: &[invalid],
            ..schema
        };
        assert!(matches!(
            PagedWriter::launch(dir.clone(), &path, partition(&wrong), MAX_BATCH_BYTES),
            Err(Refused::Partition(OriginRefusal::Descriptor))
        ));
        assert_eq!(dir.counts().nexts, nexts);
        assert_eq!(writer.post_page(first.clone()), Ok(ack.clone()));
        assert_eq!(visible(&mut writer), rows(0..3, false));
    }
}

#[test]
fn regression_rank_rows_checks_fenced_authority_before_reading_again() {
    let collection = collection(SERVED_ORDER);
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[collection.id],
        }],
        collections: &[collection],
    };
    let (_temp, path) = directory();
    let dir = Dir::<Lite>::default();
    let mut writer = launch(&dir, &path, &schema);
    writer
        .post_page(request(None, 1, false, rows(0..3, false)))
        .unwrap();
    let mut page = writer.pages().unwrap().page().unwrap();
    let next = exact_collection::Checkpoint::new(1, 2, false, [0; 32]);
    dir.arm(Fault::GatherFails);
    assert_eq!(
        page.rank_rows(rows(0..1, true), next),
        Err(Refusal::HostFailure)
    );
    let gathers = dir.counts().gathers;
    assert_eq!(
        page.rank_rows(rows(0..1, true), next),
        Err(Refusal::LostAuthority)
    );
    assert_eq!(
        page.rank_rows(Vec::new(), next),
        Err(Refusal::LostAuthority)
    );
    assert_eq!(
        page.commit(None, MAX_BATCH_BYTES),
        Err(Refusal::LostAuthority)
    );
    assert_eq!(dir.counts().gathers, gathers);
}

#[test]
fn regression_page_port_cannot_commit_unranked_or_after_final() {
    let collection = collection(SERVED_ORDER);
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[collection.id],
        }],
        collections: &[collection],
    };
    let (_temp, path) = directory();
    let dir = Dir::<Lite>::default();
    let mut writer = launch(&dir, &path, &schema);
    let before = stored(&writer);
    let first = request(None, 1, true, rows(0..3, false));
    let checkpoint = exact_collection::Checkpoint::new(1, 1, false, [0; 32]);
    let mut page = writer.pages().unwrap().page().unwrap();
    page.rank_rows(rows(0..1, false), checkpoint).unwrap();
    assert_eq!(
        page.rank_rows(vec![row(0, false), row(0, true)], checkpoint),
        Err(Refusal::WrongPage),
    );
    assert_eq!(page.commit(None, MAX_BATCH_BYTES), Err(Refusal::WrongPage));
    assert_eq!(stored(&writer), before);
    writer.post_page(first).unwrap();
    let before = stored(&writer);
    let mut page = writer.pages().unwrap().page().unwrap();
    for number in [1, 2] {
        let next = exact_collection::Checkpoint::new(1, number, false, [0; 32]);
        assert_eq!(
            page.rank_rows(rows(3..4, false), next),
            Err(Refusal::StatePrecondition)
        );
    }
    assert_eq!(page.commit(None, MAX_BATCH_BYTES), Err(Refusal::WrongPage));
    assert_eq!(stored(&writer), before);
}

#[path = "paged/reload_tests.rs"]
mod reload_tests;

#[path = "paged/door_tests.rs"]
mod door_tests;

#[path = "../model/fixture.rs"]
#[allow(dead_code)]
mod fixture;
mod law;
pub(crate) mod reload_web;
mod sqlite;
mod web;

use self::fixture::{delta, Message, MESSAGES, SCHEMA};
use law::{Backend, Excess};

use exact_collection::storage::{order_key, primary_key, PrimaryRecord};
use exact_collection::Engine;
use exact_collection_api::{ApplyReply, DeltaEdit, Identity, Row, Wire};
use exact_store_api::{
    Batch, Bound, Durability, Range, Refusal, Space, Store, Value, ENTRY_HEADER_BYTES,
};
use std::cell::Cell;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default)]
struct Io {
    calls: u64,
    bytes: u64,
    wal_calls: u64,
    wal_bytes: u64,
    lengths: u64,
    index: u64,
}

fn milliseconds(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

#[derive(Clone, Copy, Debug)]
enum Shape {
    Control,
    Large,
}

#[derive(Clone, Copy, Debug)]
enum Distribution {
    Sequential,
    Scattered,
}

struct Data {
    shape: Shape,
    distribution: Distribution,
    ids: Vec<usize>,
}

impl Data {
    fn new(rows: usize, shape: Shape, distribution: Distribution) -> Self {
        let mut ids: Vec<_> = (0..rows).collect();
        if let Distribution::Scattered = distribution {
            // Fixed Fisher–Yates permutation driven by SplitMix64.
            let mut state = 0x6e33_90c2_75a1_de5bu64;
            for index in (1..rows).rev() {
                state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mixed = (state ^ (state >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                let random = mixed ^ (mixed >> 31);
                ids.swap(index, (random % (index as u64 + 1)) as usize);
            }
        }
        Self {
            shape,
            distribution,
            ids,
        }
    }

    fn label(&self) -> String {
        format!(
            "{:?} {:?} {}",
            self.shape,
            self.distribution,
            self.ids.len()
        )
    }

    fn batch_rows(&self) -> usize {
        match self.shape {
            Shape::Control => 1_000,
            // A thousand alternating bodies exceed the 4 MiB Store batch cap.
            // Keep each legal batch below the web log's 3 MiB replay budget as well.
            Shape::Large => 350,
        }
    }

    fn body_bytes(&self, position: usize) -> usize {
        match self.shape {
            Shape::Control => 500,
            Shape::Large if position.is_multiple_of(2) => 100,
            Shape::Large => 16 * 1024,
        }
    }

    fn row(&self, position: usize) -> Row {
        let mut body = format!("body-{position:08x}").into_bytes();
        body.resize(self.body_bytes(position), b'a' + (position % 26) as u8);
        Message {
            id: id(self.ids[position]),
            thread: "room\0".into(),
            sent_at: position as f64,
            from: "sender".into(),
            text: String::from_utf8(body).unwrap(),
        }
        .row()
    }

    fn expected(&self, position: usize) -> Expected {
        let body = self.row(position);
        let collection = SCHEMA.collection(MESSAGES).unwrap();
        let order = collection.position(&body).unwrap();
        Expected {
            order: order_key(collection, &order, 0).unwrap(),
            primary: primary_key(collection, &order.key).unwrap(),
            record: PrimaryRecord {
                identity: Identity {
                    collection: MESSAGES,
                    key: order.key.clone(),
                },
                body,
                position: order,
                generation: 0,
                stamp: (position / self.batch_rows() + 1) as u64,
                apart: Vec::new(),
            },
            text_bytes: self.body_bytes(position),
        }
    }

    fn primary_bounds(&self) -> (Vec<u8>, Vec<u8>) {
        let collection = SCHEMA.collection(MESSAGES).unwrap();
        let encode = |index| primary_key(collection, &fixture::key(&id(index))).unwrap();
        (encode(0), encode(self.ids.len() - 1))
    }
}

fn id(number: usize) -> String {
    format!("{number:08x}")
}

struct Expected {
    order: Vec<u8>,
    primary: Vec<u8>,
    record: PrimaryRecord,
    text_bytes: usize,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Logical {
    ranges: usize,
    entries: usize,
    gathers: usize,
    keys: usize,
}

#[derive(Default)]
struct Fill {
    commits: usize,
    barriers: usize,
    live: usize,
    min_batch: usize,
    max_batch: usize,
}

struct Meter<S> {
    inner: S,
    logical: Cell<Logical>,
    write: Fill,
}

impl<S> Meter<S> {
    fn new(inner: S) -> Self {
        Self {
            inner,
            logical: Cell::default(),
            write: Fill::default(),
        }
    }
}

impl<S: Store> Store for Meter<S> {
    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.inner.get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        let mut count = self.logical.get();
        count.gathers += 1;
        count.keys += keys.len();
        self.logical.set(count);
        self.inner.get_many(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        let mut count = self.logical.get();
        count.ranges += 1;
        let result = self.inner.range(range, &mut |key, value| {
            count.entries += 1;
            visit(key, value)
        });
        self.logical.set(count);
        result
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        self.inner.commit(batch, durability)?;
        let head = exact_collection::storage::head_key(fixture::CHAT);
        let mut submitted = 0;
        for (key, value) in batch.entries() {
            let value = value.expect("inserting fresh rows");
            submitted += ENTRY_HEADER_BYTES + key.len() + value.len();
            if key != head || self.write.commits == 0 {
                self.write.live += key.len() + value.len();
            }
        }
        if submitted == 0 {
            assert_eq!(durability, Durability::Strict);
            self.write.barriers += 1;
        } else {
            if self.write.commits == 0 {
                self.write.min_batch = submitted;
            }
            self.write.commits += 1;
            self.write.min_batch = self.write.min_batch.min(submitted);
            self.write.max_batch = self.write.max_batch.max(submitted);
        }
        Ok(())
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.inner.maintain()
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.inner.space()
    }
}

fn fill(store: impl Store, backend: Backend, data: &Data) {
    let start = Instant::now();
    let mut engine = Engine::new(&SCHEMA, Meter::new(store)).expect("valid message descriptor");
    let rows = data.ids.len();
    let batch_rows = data.batch_rows();
    for (seq, first) in (0..rows).step_by(batch_rows).enumerate() {
        while engine.maintain().unwrap() {}
        let end = (first + batch_rows).min(rows);
        let mut batch = fixture::batch(
            seq as u64 + 1,
            (first..end).map(|position| delta(DeltaEdit::Put(data.row(position)))),
        );
        batch.durability = exact_collection_api::Durability::Relaxed;
        let result = engine.source_grant(0).apply(&batch);
        let ApplyReply::Accepted(ack) = result else {
            panic!("{backend:?} {} fill at {first}: {result:?}", data.label());
        };
        assert_eq!(ack.counts.inserted as usize, end - first);
    }
    let mut store = engine.into_store();
    store.commit(&Batch::default(), Durability::Strict).unwrap();
    while store.maintain().unwrap() {}
    let counts = store.write;
    assert_eq!(counts.commits, rows.div_ceil(batch_rows));
    assert_eq!(counts.barriers, 1);
    println!(
        "fill {backend:?} {} batches={} barrier={} min_batch={} max_batch={} live={} ms={:.3}",
        data.label(),
        counts.commits,
        counts.barriers,
        counts.min_batch,
        counts.max_batch,
        counts.live,
        milliseconds(start),
    );
}

#[derive(Clone, Copy)]
struct Phase {
    io: Io,
    logical: Logical,
    text: usize,
    body: usize,
    primary: usize,
    ms: f64,
}

impl Phase {
    fn empty(io: Io, ms: f64) -> Self {
        Self {
            io,
            logical: Logical::default(),
            text: 0,
            body: 0,
            primary: 0,
            ms,
        }
    }

    fn print(&self, label: &str, phase: &str, hits: Option<u64>) {
        let Io {
            calls,
            bytes,
            wal_calls,
            wal_bytes,
            lengths,
            index,
        } = self.io;
        let Logical {
            ranges,
            entries,
            gathers,
            keys,
        } = self.logical;
        println!(
            "{label} {phase} calls={calls} bytes={bytes} wal_calls={wal_calls} wal_bytes={wal_bytes} lengths={lengths} index={index} hits={hits:?} ranges={ranges} entries={entries} gathers={gathers} keys={keys} text={} body={} primary={} ms={:.3}",
            self.text, self.body, self.primary, self.ms,
        );
    }
}

fn range(store: &impl Store, expected: &[Expected]) -> Vec<Vec<u8>> {
    let mut keys = Vec::with_capacity(expected.len());
    store
        .range(
            Range {
                lo: Bound::Included(&expected[0].order),
                hi: Bound::Included(&expected.last().unwrap().order),
                limit: expected.len(),
                reverse: false,
            },
            &mut |key, value| {
                assert!(value.is_empty(), "the order entry is thin");
                let next = &expected[keys.len()];
                assert_eq!(key, next.order, "order entry at {}", keys.len());
                // There is no order-key decoder at this seam. A byte-for-byte match
                // against the fixture's encoded order is the lookup for its typed key.
                keys.push(next.primary.clone());
                true
            },
        )
        .unwrap();
    assert_eq!(keys.len(), expected.len());
    keys
}

fn selection(
    store: &Meter<impl Store>,
    take_io: &dyn Fn() -> Io,
    expected: &[Expected],
    scan: Option<&(Vec<u8>, Vec<u8>)>,
) -> (Phase, Phase, Vec<PrimaryRecord>) {
    let start = Instant::now();
    let keys = range(store, expected);
    let elapsed = milliseconds(start);
    let mut order = Phase::empty(take_io(), elapsed);
    order.logical = store.logical.take();
    assert_eq!(
        order.logical,
        Logical {
            ranges: 1,
            entries: expected.len(),
            ..Logical::default()
        },
    );

    let start = Instant::now();
    let keys: Vec<_> = keys.iter().map(Vec::as_slice).collect();
    let values = store.get_many(&keys).unwrap();
    assert_eq!(values.len(), expected.len());
    if let Some((low, high)) = scan {
        // Keep the real gather and return its answer, but visit every neighbouring
        // body in the prefix on the same store and under the same reading.
        store
            .range(
                Range {
                    lo: Bound::Included(low),
                    hi: Bound::Included(high),
                    limit: usize::MAX,
                    reverse: false,
                },
                &mut |_, value| {
                    assert!(!value.is_empty());
                    true
                },
            )
            .unwrap();
    }
    let mut primary = 0;
    let bodies: Vec<_> = values
        .into_iter()
        .map(|value| {
            let value = value.expect("order entry has a primary record");
            primary += value.len();
            PrimaryRecord::decode(&value, None).unwrap()
        })
        .collect();
    let elapsed = milliseconds(start);
    let mut gathered = Phase::empty(take_io(), elapsed);
    gathered.logical = store.logical.take();

    assert_eq!(gathered.logical.gathers, 1);
    assert_eq!(gathered.logical.keys, expected.len());
    gathered.primary = primary;
    let mut wire = Vec::new();
    for (record, expected) in bodies.iter().zip(expected) {
        assert_eq!(record, &expected.record);
        wire.clear();
        record.body.write(&mut wire).unwrap();
        gathered.body += wire.len();
        gathered.text += expected.text_bytes;
    }
    (order, gathered, bodies)
}

struct Sample {
    open: Phase,
    range: Phase,
    gather: Phase,
}

fn sample(
    store: impl Store,
    open: Io,
    take_io: &dyn Fn() -> Io,
    elapsed: f64,
    data: &Data,
    seeded: bool,
) -> Sample {
    let store = Meter::new(store);
    let middle = data.ids.len() / 2;
    let (first, entries, retained) = match data.shape {
        Shape::Control => (middle, 50, Vec::new()),
        Shape::Large => {
            let expected: Vec<_> = (middle - 128..middle + 128)
                .map(|row| data.expected(row))
                .collect();
            let (_, _, retained) = selection(&store, take_io, &expected, None);
            (middle + 128, 64, retained)
        }
    };
    let expected: Vec<_> = (first..first + entries)
        .map(|row| data.expected(row))
        .collect();
    let scan = seeded.then(|| data.primary_bounds());
    let (range, gather, _) = selection(&store, take_io, &expected, scan.as_ref());
    if seeded {
        assert_eq!(gather.logical.entries, data.ids.len());
        assert_eq!(gather.logical.ranges, 1);
    } else {
        assert_eq!((gather.logical.ranges, gather.logical.entries), (0, 0));
    }
    std::hint::black_box(&retained);
    Sample {
        open: Phase::empty(open, elapsed),
        range,
        gather,
    }
}

fn read_case(backend: Backend, data: &Data, seed: bool, cache_probe: bool) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    match backend {
        Backend::Web => fill(web::Native::create(path), backend, data),
        Backend::Sqlite => fill(
            exact_store_sqlite::SqliteDirectory::open_exclusive(path, 1).unwrap(),
            backend,
            data,
        ),
    }
    let measure = |seed: bool, cache| match backend {
        Backend::Web => web::Native::cold(path, cache, |store, open, io, ms| {
            sample(store, open, io, ms, data, seed)
        }),
        Backend::Sqlite => sqlite::cold(path, |store, open, io, ms| {
            sample(store, open, io, ms, data, seed)
        }),
    };
    let label = format!("{backend:?} {}", data.label());
    let sample = measure(false, None);
    let cache_off = cache_probe.then(|| measure(false, Some(0)));
    let cache_hits = |observed: Phase, reference: Phase| {
        assert_eq!(
            observed.io.calls - observed.io.index,
            reference.io.calls - reference.io.index,
            "disabling the index cache changes only index reads",
        );
        reference.io.index.checked_sub(observed.io.index).unwrap()
    };
    sample.open.print(&label, "open", None);
    sample.range.print(
        &label,
        "range",
        cache_off
            .as_ref()
            .map(|off| cache_hits(sample.range, off.range)),
    );
    sample.gather.print(
        &label,
        "gather",
        cache_off
            .as_ref()
            .map(|off| cache_hits(sample.gather, off.gather)),
    );
    if let Some(off) = &cache_off {
        println!(
            "{label} cache_limit={} range_index_lookup={} gather_index_lookup={}",
            exact_store_web::Options::default().index_cache_bytes,
            off.range.io.index,
            off.gather.io.index,
        );
    }

    let mut errors = Vec::new();
    let check = |sample: &Sample| {
        law::check(
            backend,
            matches!(data.shape, Shape::Large),
            sample.gather.logical.keys as u64,
            sample.range.io.calls,
            sample.gather.io.calls,
        )
    };
    if let Err(excess) = check(&sample) {
        errors.push(format!("{label} normal {excess:?}"));
    }
    if seed {
        let seeded = measure(true, None);
        seeded.gather.print(&label, "seeded-gather", None);
        let verdict = check(&seeded);
        println!("{label} seeded refusal {verdict:?}");
        if verdict
            != Err(Excess {
                range: false,
                gather: true,
            })
        {
            errors.push(format!(
                "{label} prefix scan should fail the gather bound: {verdict:?}"
            ));
        }
    }
    errors
}

fn readings(cases: &[(usize, Shape)], seed_at: Option<usize>) {
    let mut errors = Vec::new();
    for &(rows, shape) in cases {
        for distribution in [Distribution::Sequential, Distribution::Scattered] {
            let data = Data::new(rows, shape, distribution);
            for backend in [Backend::Web, Backend::Sqlite] {
                let seed = Some(rows) == seed_at;
                let cache_probe = backend == Backend::Web && rows == 512_000;
                let run = || read_case(backend, &data, seed, cache_probe);
                errors.extend(match backend {
                    Backend::Web => run(),
                    Backend::Sqlite => sqlite::exclusive(run),
                });
            }
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

pub fn controls() {
    sqlite::exclusive(sqlite::verify_wal_reads);
    readings(
        &[
            (1_000, Shape::Control),
            (8_000, Shape::Control),
            (1_000, Shape::Large),
            (8_000, Shape::Large),
        ],
        Some(8_000),
    );
}

pub fn hourly() {
    readings(
        &[
            (64_000, Shape::Control),
            (512_000, Shape::Control),
            (24_000, Shape::Large),
        ],
        None,
    );
}

pub fn reclaim_web() {
    use exact_collection_api::{Coverage, Cut, Mark};
    use exact_store_api::Operation;
    let dir = tempfile::tempdir().unwrap();
    let allowance = 256 * 1024;
    let open = |reopen| web::Native::at_allowance(dir.path(), allowance, reopen);
    let mut engine = Engine::new(&SCHEMA, open(false)).unwrap();
    let mark = delta(DeltaEdit::Mark(Mark {
        span: fixture::all(),
        coverage: Coverage::Hole,
    }));
    let fill = fixture::batch(
        1,
        (0..400).map(|n| {
            let mut row = fixture::message(&n.to_string(), f64::from(n));
            row.fields[4] = exact_collection_api::Value::Text("x".repeat(90));
            delta(DeltaEdit::Put(row))
        }),
    );
    let refill = fixture::message("refill", 201.0);
    for batch in [
        fill,
        fixture::batch(2, [mark]),
        fixture::batch(3, [delta(DeltaEdit::Put(refill.clone()))]),
    ] {
        assert!(matches!(
            engine.source_grant(0).apply(&batch),
            ApplyReply::Accepted(_)
        ));
    }
    let mut store = engine.into_store();
    let mut filled = 0;
    for n in 0_u32..64 {
        let put = Batch::new([Operation::Put(
            [b"ballast".as_slice(), &n.to_be_bytes()].concat(),
            vec![0; 3000],
        )])
        .unwrap();
        let mut answer = store.commit(&put, Durability::Strict);
        if answer == Err(Refusal::Busy) {
            while store.maintain().unwrap() {}
            answer = store.commit(&put, Durability::Strict);
        }
        match answer {
            Err(Refusal::Full) => break,
            Ok(()) => filled += 1,
            Err(error) => panic!("{error}"),
        }
    }
    assert!(
        (1..64).contains(&filled),
        "fixed allowance must stop the ballast fill"
    );
    let job = [
        exact_collection::storage::collection_prefix(fixture::MESSAGES).as_slice(),
        &[4],
        &1_u64.to_be_bytes(),
    ]
    .concat();
    let initial = store.get(&job).unwrap().unwrap();
    let mut engine = Engine::new(&SCHEMA, store).unwrap();
    assert!(
        engine.reclaim().unwrap(),
        "reclaim must take a bounded part at allowance"
    );
    assert_eq!(
        engine.store().get(&job).unwrap(),
        Some(initial),
        "first accepted part must leave the durable cursor alone"
    );
    assert_eq!(
        engine
            .lookup(fixture::MESSAGES, &fixture::key("0"))
            .unwrap(),
        None
    );
    drop(engine);
    let mut engine = Engine::new(&SCHEMA, open(true)).unwrap();
    for i in 0..32 {
        if !engine.reclaim().unwrap() {
            break;
        }
        assert!(i < 31, "native web reclaim must finish");
    }
    assert!(engine.store().get(&job).unwrap().is_none());
    assert_eq!(
        engine
            .coverage(fixture::MESSAGES, &fixture::all().prefix, &Cut::Low, false)
            .unwrap(),
        Coverage::Hole
    );
    assert_eq!(
        engine
            .lookup(fixture::MESSAGES, &fixture::key("refill"))
            .unwrap(),
        Some(refill)
    );
    let after = fixture::batch(4, [delta(DeltaEdit::Put(fixture::message("after", 401.0)))]);
    assert!(matches!(
        engine.source_grant(0).apply(&after),
        ApplyReply::Accepted(_)
    ));
    println!("native web allowance {allowance} bytes: {filled} ballast puts, delete-only ack, reopen, job removed and put accepted");
}

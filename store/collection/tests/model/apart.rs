//! Fields stored apart against the same rows stored inline: one schedule of edits, deletes,
//! pages, holes and reclaim drives both engines, with a reopen between, and every step
//! compares replies, lookups, coverage and a full scan of each store.

use crate::{durable::audit_order, fixture::*};
use exact_collection::{
    storage::{collection_prefix, field_key, PrimaryRecord},
    Engine,
};
use exact_collection_api::*;
use exact_store_api::{
    Batch as WriteBatch, Bound, Durability as Flush, Operation, Range, Refusal as StoreError,
    Space, Store,
};
use std::{cell::Cell, rc::Rc};

const ROWS: usize = 40;

const fn notes(id: CollectionId, fields: &'static [Field]) -> [Collection<'static>; 1] {
    [Collection {
        id,
        holding: Holding::Windowed,
        shape: 9,
        version: 1,
        fields,
        primary: &[1],
        order: &[
            Projection {
                field: 2,
                descending: false,
            },
            Projection {
                field: 3,
                descending: false,
            },
        ],
        prefix_len: 1,
    }]
}

const fn field(number: u32, scalar: Scalar, nullable: bool, apart: Option<Apart>) -> Field {
    Field {
        number,
        scalar,
        nullable,
        apart,
    }
}

const SOURCES: &[Source<'static>] = &[Source {
    id: CHAT,
    collections: &[MESSAGES],
}];

/// Id, thread, time, sender, and a nullable body that `APART_NOTES` stores apart.
static NOTES: Descriptor<'static> = Descriptor {
    sources: SOURCES,
    collections: &notes(
        MESSAGES,
        &[
            field(1, Scalar::Text, false, None),
            field(2, Scalar::Text, false, None),
            field(3, Scalar::Number, false, None),
            field(4, Scalar::Text, false, None),
            field(5, Scalar::Text, true, None),
        ],
    ),
};

static APART_NOTES: Descriptor<'static> = Descriptor {
    sources: SOURCES,
    collections: &notes(
        MESSAGES,
        &[
            field(1, Scalar::Text, false, None),
            field(2, Scalar::Text, false, None),
            field(3, Scalar::Number, false, None),
            field(4, Scalar::Text, false, None),
            field(5, Scalar::Text, true, APART),
        ],
    ),
};

/// A store double that changes what the engine gives the store, as a wrong engine would.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seed {
    None,
    /// A field's put is dropped when its new length equals the stored one.
    LengthOnly,
    /// A field key's delete is dropped when the same commit puts its record.
    NullKeepsKey,
    /// A field key's delete is dropped when the same commit deletes its record.
    DeleteKeepsKey,
    /// Readers incorrectly see a nonempty set when the stored value is empty.
    NonemptyLayout,
    /// Abort the pending batch at the store boundary.
    BusyCommit,
}

pub struct Seeded<S> {
    pub inner: S,
    pub seed: Seed,
    pub commits: Rc<Cell<usize>>,
    /// Field keys asked for by point reads.
    pub field_reads: Cell<usize>,
    /// Point read calls.
    pub gets: Cell<usize>,
}

impl<S> Seeded<S> {
    pub fn new(inner: S, seed: Seed) -> Self {
        Self {
            inner,
            seed,
            commits: Rc::default(),
            field_reads: Cell::new(0),
            gets: Cell::new(0),
        }
    }

    fn read_value(&self, key: &[u8], value: Option<Vec<u8>>) -> Option<Vec<u8>> {
        if self.seed == Seed::NonemptyLayout
            && key.starts_with(b"C\x01")
            && key.get(6) == Some(&7)
            && value.as_ref().is_some_and(Vec::is_empty)
        {
            return Some(5_u32.to_be_bytes().to_vec());
        }
        value
    }

    fn count(&self, keys: &[&[u8]]) {
        self.gets.set(self.gets.get() + 1);
        let fields = keys.iter().filter(|key| is_field(key)).count();
        self.field_reads.set(self.field_reads.get() + fields);
    }
}

fn is_field(key: &[u8]) -> bool {
    key.starts_with(b"C\x01") && key.get(6) == Some(&6)
}

fn record_of(field: &[u8]) -> Vec<u8> {
    let mut record = field[..field.len() - 4].to_vec();
    record[6] = 1;
    record
}

impl<S: Store> Store for Seeded<S> {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        self.count(&[key]);
        Ok(self.read_value(key, self.inner.get(key)?))
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Vec<u8>>>, StoreError> {
        self.count(keys);
        let values = self.inner.get_many(keys)?;
        if self.seed != Seed::NonemptyLayout {
            return Ok(values);
        }
        Ok(keys
            .iter()
            .zip(values)
            .map(|(key, value)| self.read_value(key, value))
            .collect())
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), StoreError> {
        self.inner.range(range, visit)
    }

    fn commit(&mut self, batch: &WriteBatch, mode: Flush) -> Result<(), StoreError> {
        self.commits.set(self.commits.get() + 1);
        if self.seed == Seed::BusyCommit {
            return Err(StoreError::Busy);
        }
        let puts_record = |field: &[u8]| {
            let record = record_of(field);
            batch
                .entries()
                .any(|(key, value)| key == record && value.is_some())
        };
        let mut kept = Vec::new();
        for (key, value) in batch.entries() {
            let drop = is_field(key)
                && match (self.seed, value) {
                    (Seed::LengthOnly, Some(value)) => self
                        .inner
                        .get(key)?
                        .is_some_and(|old| old.len() == value.len()),
                    (Seed::NullKeepsKey, None) => puts_record(key),
                    (Seed::DeleteKeepsKey, None) => !puts_record(key),
                    _ => false,
                };
            if !drop {
                kept.push(match value {
                    Some(value) => Operation::Put(key.to_vec(), value.to_vec()),
                    None => Operation::Delete(key.to_vec()),
                });
            }
        }
        self.inner.commit(&WriteBatch::new(kept)?, mode)
    }

    fn maintain(&mut self) -> Result<bool, StoreError> {
        self.inner.maintain()
    }

    fn space(&self) -> Result<Space, StoreError> {
        self.inner.space()
    }
}

fn text(id: usize, version: usize, extra: usize) -> Option<String> {
    let size = (id * 97 + extra) % 3_000;
    let letter = (b'a' + ((id + version) % 26) as u8) as char;
    Some(std::iter::repeat_n(letter, size).collect())
}

fn row(id: usize, at: f64, from: &str, body: Option<String>) -> Row {
    Row {
        shape: 9,
        version: 1,
        fields: vec![
            Value::Text(format!("m{id:03}")),
            Value::Text("room\0".into()),
            Value::Number(at),
            Value::Text(from.into()),
            body.map_or(Value::Null, Value::Text),
        ],
    }
}

fn span(lo: Option<usize>, hi: Option<usize>) -> Span {
    let cut = |id: Option<usize>, end| match id {
        None => end,
        Some(id) => Cut::Before(
            NOTES
                .collection(MESSAGES)
                .unwrap()
                .position(&row(id, id as f64, "", None))
                .unwrap(),
        ),
    };
    Span {
        lo: cut(lo, Cut::Low),
        hi: cut(hi, Cut::High),
        ..all()
    }
}

/// One step of the schedule, run against both engines.
enum Step {
    Apply(Vec<DeltaEdit>),
    Page(Span, Vec<Row>),
    Hole(Span),
    Reclaim,
    Reopen,
}

fn schedule() -> Vec<Step> {
    let put = |id: usize, at: f64, from: &str, body: Option<String>| {
        DeltaEdit::Put(row(id, at, from, body))
    };
    let fill = (0..ROWS).map(|id| put(id, id as f64, "fill", text(id, 0, 0)));
    let mut steps = vec![Step::Apply(
        [DeltaEdit::Mark(Mark {
            span: all(),
            coverage: Coverage::Loaded,
        })]
        .into_iter()
        .chain(fill)
        .collect(),
    )];
    // A small field, the same row, the text at the same length, resized, and moved.
    steps.push(Step::Apply(
        (0..8)
            .map(|id| put(id, id as f64, "edited", text(id, 0, 0)))
            .collect(),
    ));
    steps.push(Step::Apply(
        (8..12)
            .map(|id| put(id, id as f64, "fill", text(id, 0, 0)))
            .collect(),
    ));
    steps.push(Step::Apply(
        (12..16)
            .map(|id| put(id, id as f64, "fill", text(id, 1, 0)))
            .collect(),
    ));
    steps.push(Step::Apply(
        (16..20)
            .map(|id| put(id, id as f64, "fill", text(id, 0, 5)))
            .collect(),
    ));
    steps.push(Step::Apply(vec![
        put(20, 100.0, "fill", text(20, 0, 0)),
        put(21, 101.0, "moved", text(21, 2, 0)),
        // Two puts of one key in one batch: the second restores the stored text.
        put(22, 22.0, "fill", text(22, 3, 0)),
        put(22, 22.0, "fill", text(22, 0, 0)),
    ]));
    // The body made null, then given again; an empty body is not null.
    steps.push(Step::Apply(vec![
        put(36, 36.0, "fill", None),
        put(37, 37.0, "fill", Some(String::new())),
    ]));
    steps.push(Step::Apply(vec![
        put(36, 36.0, "fill", text(36, 8, 0)),
        put(37, 37.0, "fill", None),
    ]));
    steps.push(Step::Apply(vec![
        DeltaEdit::Remove(key("m023")),
        DeltaEdit::Remove(key("m024")),
        DeltaEdit::Remove(key("absent")),
        put(24, 24.0, "back", text(24, 4, 0)),
    ]));
    // A page over ids 25..30 supplies three rows, one changed, and omits the other two.
    steps.push(Step::Page(
        span(Some(25), Some(30)),
        vec![
            row(25, 25.0, "fill", text(25, 0, 0)),
            row(26, 26.0, "paged", text(26, 5, 0)),
            row(28, 28.0, "fill", text(28, 0, 9)),
        ],
    ));
    steps.push(Step::Hole(span(Some(30), Some(36))));
    steps.push(Step::Apply(vec![put(31, 31.0, "hidden", text(31, 6, 0))]));
    steps.push(Step::Reopen);
    steps.push(Step::Reclaim);
    steps.push(Step::Page(
        span(Some(30), Some(36)),
        vec![
            row(30, 30.0, "refilled", text(30, 7, 0)),
            row(33, 33.0, "fill", text(33, 0, 0)),
        ],
    ));
    steps.push(Step::Hole(span(Some(0), Some(10))));
    steps.push(Step::Reclaim);
    steps.push(Step::Reopen);
    steps.push(Step::Apply(
        (10..20)
            .map(|id| DeltaEdit::Remove(key(&format!("m{id:03}"))))
            .collect(),
    ));
    steps
}

struct Pair<'a, S> {
    inline: Engine<'a, Seeded<S>>,
    apart: Engine<'a, Seeded<S>>,
    seq: u64,
    /// A window over every row, open on each engine and settled after each step.
    leases: Option<[u64; 2]>,
}

fn open_window<S: Store>(engine: &mut Engine<'_, S>) -> Result<u64, Refusal> {
    let receipt = engine.open(Demand {
        collection: MESSAGES,
        prefix: all().prefix,
        anchor: Anchor::Start,
        before: 0,
        after: 60,
        velocity_rows_per_second: 0.0,
    })?;
    let mut next = engine.return_credit(receipt.lease, receipt.next)?;
    while let Some(receipt) = next {
        next = engine.return_credit(receipt.lease, receipt.next)?;
    }
    Ok(receipt.lease)
}

/// Delivers every pending receipt, then reads the settled run and its edges.
fn settle<S: Store>(engine: &mut Engine<'_, S>, lease: u64) -> Result<String, Refusal> {
    while let Some(receipt) = engine.take_receipt(lease)? {
        let mut next = engine.return_credit(lease, receipt.next)?;
        while let Some(receipt) = next {
            next = engine.return_credit(lease, receipt.next)?;
        }
    }
    let view = engine.current(lease)?;
    let rows: Vec<_> = view.rows().map(|p| &p.row).collect();
    Ok(format!("{rows:?} {:?} {:?}", view.low, view.high))
}

/// Runs the schedule and returns the first divergence, naming its step.
pub fn compare<S: Store>(
    open: &dyn Fn(bool) -> S,
    close: &dyn Fn(S),
    seed: Seed,
) -> Result<usize, String> {
    let engine = |schema: &'static Descriptor<'static>, apart: bool| {
        let seed = if apart { seed } else { Seed::None };
        Engine::new(schema, Seeded::new(open(apart), seed)).unwrap()
    };
    let mut pair = Pair {
        inline: engine(&NOTES, false),
        apart: engine(&APART_NOTES, true),
        seq: 0,
        leases: None,
    };
    let steps = schedule();
    let count = steps.len();
    for (index, step) in steps.into_iter().enumerate() {
        let at = |error: String| format!("step {index}: {error}");
        let field_reads = pair.apart.store().field_reads.get();
        match step {
            Step::Apply(deltas) => {
                pair.seq += 1;
                let input = batch(pair.seq, deltas.into_iter().map(delta));
                both(&mut pair, &input).map_err(at)?;
            }
            Step::Page(span, rows) => {
                let begin = |engine: &mut Engine<'_, Seeded<S>>| {
                    engine
                        .source_grant(0)
                        .begin_page(MESSAGES, span.clone())
                        .unwrap()
                };
                let ticket = begin(&mut pair.inline);
                if begin(&mut pair.apart) != ticket {
                    return Err(at("page tickets differ".into()));
                }
                pair.seq += 1;
                let page = Page {
                    ticket,
                    served_position: None,
                    rows,
                };
                let input = batch(pair.seq, [delta(DeltaEdit::Replace(page))]);
                both(&mut pair, &input).map_err(at)?;
            }
            Step::Hole(span) => {
                for engine in [&mut pair.inline, &mut pair.apart] {
                    engine.mark_hole(MESSAGES, &span).unwrap();
                }
            }
            Step::Reclaim => {
                for engine in [&mut pair.inline, &mut pair.apart] {
                    while engine.reclaim().unwrap() {}
                }
            }
            Step::Reopen => {
                let reopen = |engine: Engine<'static, Seeded<S>>, apart: bool| {
                    let schema = if apart { &APART_NOTES } else { &NOTES };
                    let mut engine = engine;
                    while engine.maintain().unwrap() {}
                    let store = engine.into_store();
                    close(store.inner);
                    Engine::new(schema, Seeded::new(open(apart), store.seed)).unwrap()
                };
                pair.inline = reopen(pair.inline, false);
                pair.apart = reopen(pair.apart, true);
                pair.leases = None;
            }
        }
        if pair.leases.is_none() {
            let inline = open_window(&mut pair.inline).map_err(|e| at(format!("{e:?}")))?;
            let apart = open_window(&mut pair.apart).map_err(|e| at(format!("{e:?}")))?;
            pair.leases = Some([inline, apart]);
        }
        let [inline, apart] = pair.leases.unwrap();
        let settled = [
            settle(&mut pair.inline, inline),
            settle(&mut pair.apart, apart),
        ];
        if settled[0] != settled[1] {
            return Err(at("settled windows differ".into()));
        }
        // An edit of a small field of held rows keeps each held body: no field is read.
        if index == 1 && pair.apart.store().field_reads.get() != field_reads {
            return Err(at("a small-field edit read a field apart".into()));
        }
        check(&pair).map_err(at)?;
    }
    for engine in [pair.inline, pair.apart] {
        close(engine.into_store().inner);
    }
    Ok(count)
}

fn both<S: Store>(pair: &mut Pair<'_, S>, input: &Batch) -> Result<(), String> {
    let commits = pair.apart.store().commits.get();
    let inline = pair.inline.source_grant(0).apply(input);
    let apart = pair.apart.source_grant(0).apply(input);
    if !matches!(inline, ApplyReply::Accepted(_)) {
        return Err(format!("inline engine refused: {inline:?}"));
    }
    if inline != apart {
        return Err(format!("replies differ: {inline:?} and {apart:?}"));
    }
    // The record's put and its fields' puts are one store batch.
    if pair.apart.store().commits.get() != commits + 1 {
        return Err("an apply made more than one commit".into());
    }
    Ok(())
}

fn check<S: Store>(pair: &Pair<'_, S>) -> Result<(), String> {
    let ids = (0..ROWS)
        .map(|id| format!("m{id:03}"))
        .chain(["absent".into()]);
    for id in ids {
        let inline = pair.inline.lookup(MESSAGES, &key(&id));
        let apart = pair.apart.lookup(MESSAGES, &key(&id));
        if inline != apart {
            let short = |row: &Result<Option<Row>, Refusal>| {
                let mut text = format!("{row:?}");
                text.truncate(80);
                text
            };
            return Err(format!(
                "lookup of {id:?} differs: {} and {}",
                short(&inline),
                short(&apart)
            ));
        }
    }
    for cut in [Cut::Low, span(Some(30), None).lo, span(Some(5), None).lo] {
        let coverage =
            |engine: &Engine<'_, Seeded<S>>| engine.coverage(MESSAGES, &all().prefix, &cut, false);
        if coverage(&pair.inline) != coverage(&pair.apart) {
            return Err("coverage differs".into());
        }
    }
    audit_order(&NOTES, pair.inline.store()).map_err(String::from)?;
    audit_order(&APART_NOTES, pair.apart.store()).map_err(String::from)?;
    let inline = scan(&NOTES, &pair.inline.store().inner)?;
    let apart = scan(&APART_NOTES, &pair.apart.store().inner)?;
    if inline != apart {
        let first = inline.iter().zip(&apart).position(|(a, b)| a != b);
        return Err(format!(
            "full scans differ ({} and {} entries, first difference at {first:?})",
            inline.len(),
            apart.len()
        ));
    }
    Ok(())
}

/// Every entry of the store with each record decoded and its fields apart filled in from
/// their keys, which are then left out: equal for the two layouts of the same rows.
pub(super) fn raw_scan(store: &impl Store) -> Result<Vec<(Vec<u8>, Vec<u8>)>, String> {
    let mut entries = Vec::new();
    store
        .range(
            Range {
                lo: Bound::Unbounded,
                hi: Bound::Unbounded,
                limit: usize::MAX,
                reverse: false,
            },
            &mut |key, value| {
                entries.push((key.to_vec(), value.to_vec()));
                true
            },
        )
        .map_err(|error| format!("{error:?}"))?;
    Ok(entries)
}

fn scan(schema: &Descriptor<'_>, store: &impl Store) -> Result<Vec<(Vec<u8>, String)>, String> {
    let entries = raw_scan(store)?;
    let fields: std::collections::BTreeMap<_, _> = entries
        .iter()
        .filter(|(key, _)| is_field(key))
        .cloned()
        .collect();
    let collection = schema.collection(MESSAGES).unwrap();
    let mut records = collection_prefix(MESSAGES).to_vec();
    records.push(1);
    let mut scanned = Vec::new();
    let layout = exact_collection::layout::layout_key(MESSAGES);
    for (key, value) in entries
        .into_iter()
        .filter(|(key, _)| !is_field(key) && *key != layout)
    {
        if !key.starts_with(&records) {
            scanned.push((key, format!("{value:?}")));
            continue;
        }
        let mut record =
            PrimaryRecord::decode(&value, APART.as_ref()).map_err(|e| format!("{e:?}"))?;
        for summary in std::mem::take(&mut record.apart) {
            let field = &collection.fields[summary.slot as usize];
            let bytes = fields
                .get(&field_key(&key, field.number))
                .ok_or("a summary has no field key")?;
            // The summary is compared with its field, not dropped; the frozen version-2
            // fixture holds the hash as `sha256sum` computes it.
            let fill = field.apart.ok_or("a summary of a field not apart")?.fill;
            let Some(Value::Text(text)) = fill(field.scalar, &summary, bytes.clone()) else {
                return Err(format!("the summary of {key:02x?} differs from its field"));
            };
            record.body.fields[summary.slot as usize] = Value::Text(text);
        }
        scanned.push((key, format!("{record:?}")));
    }
    Ok(scanned)
}

/// The map store and SQLite; the native and numbered-file stores run it from their suites.
pub fn compare_backends() {
    use exact_store_api::StoreDirectory;
    let directories = exact_store_memory::Directories::default();
    let path = |apart: bool| std::path::Path::new(if apart { "apart" } else { "inline" });
    let steps = compare(
        &|apart| directories.open(path(apart), 1).unwrap(),
        &|store| directories.close(store).unwrap(),
        Seed::None,
    )
    .unwrap();
    println!("map: {steps} steps, fields apart scan as inline");
    #[cfg(not(target_arch = "wasm32"))]
    {
        use exact_store_sqlite::SqliteDirectory;
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let steps = compare(
            &|apart| SqliteDirectory::open_exclusive(dirs[usize::from(apart)].path(), 1).unwrap(),
            &|store| SqliteDirectory.close(store).unwrap(),
            Seed::None,
        )
        .unwrap();
        println!("SQLite: {steps} steps, fields apart scan as inline");
    }
}

/// Each seed's divergence on the map store, which must name the step it mutates.
pub fn seeded(seed: Seed) -> String {
    use exact_store_api::StoreDirectory;
    let directories = exact_store_memory::Directories::default();
    let path = |apart: bool| std::path::Path::new(if apart { "apart" } else { "inline" });
    compare(
        &|apart| directories.open(path(apart), 1).unwrap(),
        &|store| directories.close(store).unwrap(),
        seed,
    )
    .unwrap_err()
}

/// The rows `apart-v1.hex` holds: written by the engine before records had a version 2.
fn v1_row(id: usize) -> Row {
    let body = match id {
        3 => None,
        4 => Some(String::new()),
        _ => Some(std::iter::repeat_n((b'a' + id as u8) as char, 40 + 300 * id).collect()),
    };
    row(id, id as f64, if id == 1 { "edited" } else { "main" }, body)
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

fn load_v1<S: Store>(mut store: S) -> S {
    let entries = include_str!("apart-v1.hex").lines().map(|line| {
        let (key, value) = line.split_once(' ').unwrap();
        Operation::Put(hex(key), hex(value))
    });
    store
        .commit(&WriteBatch::new(entries).unwrap(), Flush::Strict)
        .unwrap();
    store
}

fn versions(store: &impl Store) -> Vec<u8> {
    let mut records = collection_prefix(MESSAGES).to_vec();
    records.push(1);
    let mut end = records.clone();
    end[6] = 2;
    let mut found = Vec::new();
    store
        .range(
            Range {
                lo: Bound::Included(&records),
                hi: Bound::Excluded(&end),
                limit: usize::MAX,
                reverse: false,
            },
            &mut |_, value| {
                found.push(value[0]);
                true
            },
        )
        .unwrap();
    found
}

fn window<S: Store>(engine: &mut Engine<'_, S>) -> Result<Vec<Row>, Refusal> {
    let receipt = engine.open(Demand {
        collection: MESSAGES,
        prefix: all().prefix,
        anchor: Anchor::Start,
        before: 0,
        after: 50,
        velocity_rows_per_second: 0.0,
    })?;
    let rows = engine
        .current(receipt.lease)?
        .rows()
        .map(|p| p.row.clone())
        .collect();
    engine.close(receipt.lease)?;
    Ok(rows)
}

fn apply<S: Store>(engine: &mut Engine<'_, S>, seq: u64, edits: Vec<DeltaEdit>) -> ApplyReply {
    let input = Batch {
        source: CHAT,
        ..batch(seq, edits.into_iter().map(delta))
    };
    engine.source_grant(0).apply(&input)
}

fn accepted<S: Store>(
    engine: &mut Engine<'_, S>,
    seq: u64,
    edits: Vec<DeltaEdit>,
) -> Result<(), String> {
    match apply(engine, seq, edits) {
        ApplyReply::Accepted(_) => Ok(()),
        reply => Err(format!("batch {seq} refused: {reply:?}")),
    }
}

/// Every key of the store, with the family byte of a collection key.
fn families(store: &impl Store) -> Vec<u8> {
    let mut found = Vec::new();
    store
        .range(
            Range {
                lo: Bound::Unbounded,
                hi: Bound::Unbounded,
                limit: usize::MAX,
                reverse: false,
            },
            &mut |key, _| {
                if key.starts_with(&collection_prefix(MESSAGES)) {
                    found.push(key[6]);
                }
                true
            },
        )
        .unwrap();
    found.dedup();
    found
}

fn refused_as_changed<S: Store>(
    opened: Result<Engine<'_, S>, DescriptorError>,
) -> Result<(), String> {
    let changed = DescriptorError::OpenStore(MESSAGES, Refusal::SchemaChanged);
    match opened {
        Err(error) if error == changed => Ok(()),
        Err(error) => Err(format!("open refused as {error:?}")),
        Ok(_) => Err("a changed set of fields apart opened".into()),
    }
}

#[derive(Clone, Copy)]
enum OpenSeed {
    Reput,
    Rewrite,
}

fn checked_open_refusal<S: Store>(
    schema: &Descriptor<'_>,
    store: S,
    open: &dyn Fn() -> S,
    expected: DescriptorError,
    seed: Option<OpenSeed>,
) -> Result<S, String> {
    let before = raw_scan(&store)?;
    let mut store = Seeded::new(store, Seed::None);
    let commits = Rc::clone(&store.commits);
    if let Some(seed) = seed {
        // Simulate a partial write into an existing family, without changing why open refuses.
        let layout = exact_collection::layout::layout_key(MESSAGES);
        let primary = [&layout[..6], &[1]].concat();
        let (key, mut value) = before
            .iter()
            .find(|(key, _)| key == &layout || key.starts_with(&primary))
            .cloned()
            .expect("the fixture has a row or a layout set");
        if matches!(seed, OpenSeed::Rewrite) {
            *value.last_mut().unwrap() ^= 1;
        }
        store
            .commit(
                &WriteBatch::new([Operation::Put(key, value)]).unwrap(),
                Flush::Strict,
            )
            .unwrap();
    }
    match Engine::new(schema, store) {
        Err(error) if error == expected => {}
        Err(error) => return Err(format!("open refused as {error:?}")),
        Ok(_) => return Err("a changed set of fields apart opened".into()),
    }
    let store = open();
    let scan_changed = raw_scan(&store)? != before;
    if scan_changed || commits.get() != 0 {
        return Err(format!(
            "refused open made {} commits; raw scan changed: {scan_changed}",
            commits.get()
        ));
    }
    Ok(store)
}

fn changed(id: CollectionId) -> DescriptorError {
    DescriptorError::OpenStore(id, Refusal::SchemaChanged)
}

fn paired(fields: &'static [Field]) -> [Collection<'static>; 2] {
    let [first] = notes(MESSAGES, fields);
    let [second] = notes(OTHER_MESSAGES, fields);
    [first, second]
}

pub fn atomic_open<S: Store>(open: &dyn Fn(&str) -> S, close: &dyn Fn(S)) -> Result<(), String> {
    let sources = [Source {
        id: CHAT,
        collections: &[MESSAGES, OTHER_MESSAGES],
    }];
    let inline = Descriptor {
        sources: &sources,
        collections: &paired(NOTES.collections[0].fields),
    };
    let marked = Descriptor {
        sources: &sources,
        collections: &paired(APART_NOTES.collections[0].fields),
    };
    let first = exact_collection::layout::layout_key(MESSAGES);
    let second = exact_collection::layout::layout_key(OTHER_MESSAGES);
    let store = Seeded::new(open("batch"), Seed::BusyCommit);
    let commits = Rc::clone(&store.commits);
    let expected = DescriptorError::OpenStore(MESSAGES, Refusal::Busy);
    assert_eq!(Engine::new(&marked, store).err(), Some(expected));
    assert_eq!(commits.get(), 1, "one aborted layout commit");
    let store = open("batch");
    assert!(raw_scan(&store)?.is_empty(), "aborted open wrote a layout");
    let engine = Engine::new(&marked, Seeded::new(store, Seed::None)).unwrap();
    assert_eq!(engine.store().commits.get(), 1, "one commit for two sets");
    assert_eq!(
        raw_scan(engine.store())?,
        vec![
            (first, 5_u32.to_be_bytes().to_vec()),
            (second, 5_u32.to_be_bytes().to_vec()),
        ]
    );
    close(engine.into_store().inner);

    let open_rows = || open("row");
    let mut engine = Engine::new(&inline, open_rows()).unwrap();
    let input = batch(
        1,
        [Delta {
            collection: OTHER_MESSAGES,
            edit: DeltaEdit::Put(v1_row(0)),
        }],
    );
    let reply = engine.source_grant(0).apply(&input);
    assert!(matches!(reply, ApplyReply::Accepted(_)), "{reply:?}");
    let store = checked_open_refusal(
        &marked,
        engine.into_store(),
        &open_rows,
        changed(OTHER_MESSAGES),
        None,
    )?;
    let before = raw_scan(&store)?;
    let engine = Engine::new(&inline, store).map_err(|error| format!("inline reopen: {error}"))?;
    assert_eq!(
        raw_scan(engine.store())?,
        before,
        "inline reopen changed the raw scan"
    );
    assert_eq!(
        engine.lookup(OTHER_MESSAGES, &key("m000")),
        Ok(Some(v1_row(0)))
    );
    close(engine.into_store());
    Ok(())
}

pub fn damaged_job_open() -> Result<(), String> {
    use exact_store_api::StoreDirectory;
    let dirs = exact_store_memory::Directories::default();
    let open = || dirs.open(std::path::Path::new("job"), 1).unwrap();
    let mut store = open();
    let mut job = collection_prefix(MESSAGES).to_vec();
    job.push(4);
    job.extend(1_u64.to_be_bytes());
    store
        .commit(
            &WriteBatch::new([Operation::Put(job, vec![0])]).unwrap(),
            Flush::Strict,
        )
        .unwrap();
    let expected = DescriptorError::OpenStore(MESSAGES, Refusal::DamagedStore);
    checked_open_refusal(&APART_NOTES, store, &open, expected, None)?;
    Ok(())
}

fn empty_layout(marked: bool, seed: Seed) -> Result<(), DescriptorError> {
    use exact_store_api::StoreDirectory;
    let dirs = exact_store_memory::Directories::default();
    let mut store = load_v1(dirs.open(std::path::Path::new("empty-set"), 1).unwrap());
    let empty = exact_collection::layout::layout_key(MESSAGES);
    store
        .commit(
            &WriteBatch::new([Operation::Put(empty, Vec::new())]).unwrap(),
            Flush::Strict,
        )
        .unwrap();
    let mut before = raw_scan(&store).unwrap();
    let sources = [Source {
        id: CHAT,
        collections: &[MESSAGES, OTHER_MESSAGES],
    }];
    let [inline] = notes(MESSAGES, NOTES.collections[0].fields);
    let [other] = notes(
        OTHER_MESSAGES,
        if marked {
            APART_NOTES.collections[0].fields
        } else {
            NOTES.collections[0].fields
        },
    );
    let schema = Descriptor {
        sources: &sources,
        collections: &[inline, other],
    };
    let engine = Engine::new(&schema, Seeded::new(store, seed))?;
    if marked {
        before.push((
            exact_collection::layout::layout_key(OTHER_MESSAGES),
            5_u32.to_be_bytes().to_vec(),
        ));
        before.sort();
    }
    assert_eq!(engine.store().commits.get(), usize::from(marked));
    assert_eq!(raw_scan(engine.store()).unwrap(), before);
    dirs.close(engine.into_store().inner).unwrap();
    Ok(())
}

pub fn empty_layouts() {
    for marked in [false, true] {
        empty_layout(marked, Seed::None)
            .unwrap_or_else(|e| panic!("empty set, schema marked={marked}: {e}"));
        let result = empty_layout(marked, Seed::NonemptyLayout);
        println!("seeded nonempty set, schema marked={marked}: {result:?}");
        assert_eq!(result, Err(changed(MESSAGES)));
    }
}

pub fn seeds_of_refused_open() {
    use exact_store_api::StoreDirectory;
    for (mode, seed) in [
        ("same value", OpenSeed::Reput),
        ("rewrite", OpenSeed::Rewrite),
    ] {
        for marked in [false, true] {
            let dirs = exact_store_memory::Directories::default();
            let path = std::path::Path::new("seed");
            let open = || dirs.open(path, 1).unwrap();
            let (schema, store) = if marked {
                (&APART_NOTES, load_v1(open()))
            } else {
                (
                    &NOTES,
                    Engine::new(&APART_NOTES, open()).unwrap().into_store(),
                )
            };
            let result = checked_open_refusal(schema, store, &open, changed(MESSAGES), Some(seed));
            let reason = result
                .err()
                .expect("a seeded write passed the refused-open check");
            println!("marked={marked}, {mode}: {reason}");
            assert_eq!(
                reason,
                format!(
                    "refused open made 1 commits; raw scan changed: {}",
                    matches!(seed, OpenSeed::Rewrite)
                )
            );
        }
    }
}

/// The store remembers which fields a collection stores apart. A store written by an engine
/// that marked nothing, then opened with the body marked, is a changed schema while it holds a
/// row, and nothing is written; the refill (a hole over the collection and reclaim to the end,
/// under the layout it was written with) clears its whole key space, field keys included,
/// after which the mark opens and edits write version-2 records.
pub fn version_one<S: Store>(open: &dyn Fn() -> S, close: &dyn Fn(S)) -> Result<(), String> {
    let expected: Vec<Row> = (0..6).map(v1_row).collect();
    let lookups = |engine: &Engine<'_, S>, expected: &[Row]| -> Result<(), String> {
        for (id, row) in expected.iter().enumerate() {
            let found = engine.lookup(MESSAGES, &key(&format!("m{id:03}")));
            if found.as_ref() != Ok(&Some(row.clone())) {
                return Err(format!("m{id:03} reads {found:?}"));
            }
        }
        Ok(())
    };
    let store = load_v1(open());
    if versions(&store) != [1; 6] {
        return Err("the fixture holds records other than version 1".into());
    }
    let engine = Engine::new(&NOTES, store).unwrap();
    lookups(&engine, &expected)?;
    let store = checked_open_refusal(
        &APART_NOTES,
        engine.into_store(),
        open,
        changed(MESSAGES),
        None,
    )?;
    let mut engine = Engine::new(&NOTES, store).unwrap();
    engine.mark_hole(MESSAGES, &all()).unwrap();
    while engine.reclaim().unwrap() {}
    let left = families(engine.store());
    if left.iter().any(|family| [1, 2, 6].contains(family)) {
        return Err(format!("the refill left families {left:?}"));
    }
    let mut engine = Engine::new(&APART_NOTES, engine.into_store()).unwrap();
    let mut seq = 3;
    accepted(
        &mut engine,
        seq,
        vec![DeltaEdit::Mark(Mark {
            span: all(),
            coverage: Coverage::Loaded,
        })],
    )?;
    for row in &expected {
        seq += 1;
        accepted(&mut engine, seq, vec![DeltaEdit::Put(row.clone())])?;
    }
    lookups(&engine, &expected)?;
    if window(&mut engine).map_err(|e| format!("{e:?}"))? != expected {
        return Err("a window of the refilled rows differs".into());
    }
    audit_order(&APART_NOTES, engine.store()).map_err(String::from)?;
    // The null body is no summary, so its record stays version 1.
    let want: Vec<u8> = (0..6).map(|id| u8::from(id != 3) + 1).collect();
    if versions(engine.store()) != want {
        return Err(format!(
            "record versions {:?}, not {want:?}",
            versions(engine.store())
        ));
    }
    close(engine.into_store());
    let mut engine = Engine::new(&APART_NOTES, open()).unwrap();
    lookups(&engine, &expected)?;
    // Emptied, the collection still holds its set: an engine that marks nothing reads only
    // that the set is there, and refuses it without writing.
    engine.mark_hole(MESSAGES, &all()).unwrap();
    while engine.reclaim().unwrap() {}
    let store = engine.into_store();
    let store = checked_open_refusal(&NOTES, store, open, changed(MESSAGES), None)?;
    close(store);
    Ok(())
}

/// The sequence two readings found strands a field key: a row with its body apart, a hole
/// over it, a reopen with the mark removed, reclaim, and a reopen with the mark restored. The
/// reopen without the mark is refused; were it opened, the rest is run and its reads reported.
pub fn changed_mark<S: Store>(open: &dyn Fn() -> S, close: &dyn Fn(S)) -> Result<(), String> {
    let mut engine = Engine::new(&APART_NOTES, open()).unwrap();
    let body = row(7, 7.0, "fill", text(7, 0, 0));
    accepted(
        &mut engine,
        1,
        vec![
            DeltaEdit::Mark(Mark {
                span: all(),
                coverage: Coverage::Loaded,
            }),
            DeltaEdit::Put(body),
        ],
    )?;
    engine.mark_hole(MESSAGES, &span(Some(7), Some(8))).unwrap();
    let store = engine.into_store();
    let mut engine = match Engine::new(&NOTES, store) {
        Ok(engine) => engine,
        Err(error) => {
            refused_as_changed::<S>(Err(error))?;
            let engine = Engine::new(&APART_NOTES, open()).unwrap();
            close(engine.into_store());
            return Ok(());
        }
    };
    while engine.reclaim().unwrap() {}
    let mut engine = Engine::new(&APART_NOTES, engine.into_store()).unwrap();
    let reply = apply(
        &mut engine,
        2,
        vec![DeltaEdit::Put(row(7, 7.0, "fill", None))],
    );
    let read = engine.lookup(MESSAGES, &key("m007"));
    let removed = apply(&mut engine, 3, vec![DeltaEdit::Remove(key("m007"))]);
    let after = engine.lookup(MESSAGES, &key("m007"));
    Err(format!(
        "a reopen without the mark opened; the null put answers {reply:?}, a read {read:?}, a remove {removed:?}, then a read {after:?}"
    ))
}

/// A remove deletes a row's field keys from its primary key, whether or not a record is there.
pub fn remove_without_record<S: Store>(open: &dyn Fn() -> S) -> Result<(), String> {
    let mut engine = Engine::new(&APART_NOTES, open()).unwrap();
    accepted(
        &mut engine,
        1,
        vec![DeltaEdit::Mark(Mark {
            span: all(),
            coverage: Coverage::Loaded,
        })],
    )?;
    let mut store = engine.into_store();
    let collection = APART_NOTES.collection(MESSAGES).unwrap();
    let record = exact_collection::storage::primary_key(collection, &key("m009")).unwrap();
    let stray = [Operation::Put(field_key(&record, 5), b"stray".to_vec())];
    store
        .commit(&WriteBatch::new(stray).unwrap(), Flush::Strict)
        .unwrap();
    let mut engine = Engine::new(&APART_NOTES, store).unwrap();
    accepted(&mut engine, 2, vec![DeltaEdit::Remove(key("m009"))])?;
    let left = families(engine.store());
    if left.contains(&6) {
        return Err(format!(
            "a remove of a row with no record left families {left:?}"
        ));
    }
    Ok(())
}

/// Damage to one row's field key refuses that row's read and no other row's.
pub fn damaged<S: Store>(open: &dyn Fn() -> S) -> Result<(), String> {
    let mut engine = Engine::new(&APART_NOTES, open()).unwrap();
    let rows: Vec<Row> = (0..6).map(v1_row).collect();
    let mut edits = vec![DeltaEdit::Mark(Mark {
        span: all(),
        coverage: Coverage::Loaded,
    })];
    edits.extend(rows.iter().cloned().map(DeltaEdit::Put));
    accepted(&mut engine, 1, edits)?;
    let mut store = engine.into_store();
    let collection = APART_NOTES.collection(MESSAGES).unwrap();
    let field = |id: usize| {
        let record = exact_collection::storage::primary_key(collection, &key(&format!("m{id:03}")));
        field_key(&record.unwrap(), 5)
    };
    let mut flipped = store.get(&field(0)).unwrap().unwrap();
    flipped[7] ^= 1;
    let mut longer = store.get(&field(2)).unwrap().unwrap();
    longer.push(b'c');
    let damage = [
        Operation::Put(field(0), flipped),
        Operation::Delete(field(1)),
        Operation::Put(field(2), longer),
        Operation::Put(field(3), b"unnamed".to_vec()),
    ];
    store
        .commit(&WriteBatch::new(damage).unwrap(), Flush::Strict)
        .unwrap();
    let mut engine = Engine::new(&APART_NOTES, store).unwrap();
    for (id, row) in rows.iter().enumerate() {
        let found = engine.lookup(MESSAGES, &key(&format!("m{id:03}")));
        let want = if id < 4 {
            Err(Refusal::DamagedStore)
        } else {
            Ok(Some(row.clone()))
        };
        if found != want {
            return Err(format!("m{id:03} reads {found:?}"));
        }
    }
    if window(&mut engine) != Err(Refusal::DamagedStore) {
        return Err("a window over a damaged row is not refused".into());
    }
    // A damaged record does the same: its lookup and every window that gathers it are refused.
    let mut store = engine.into_store();
    let record = exact_collection::storage::primary_key(collection, &key("m005")).unwrap();
    let mut value = store.get(&record).unwrap().unwrap();
    value[0] = 9;
    let damage = [Operation::Put(record, value)];
    store
        .commit(&WriteBatch::new(damage).unwrap(), Flush::Strict)
        .unwrap();
    let mut engine = Engine::new(&APART_NOTES, store).unwrap();
    let found = engine.lookup(MESSAGES, &key("m005"));
    if found != Err(Refusal::DamagedStore) || engine.lookup(MESSAGES, &key("m004")).is_err() {
        return Err(format!("a damaged record reads {found:?}"));
    }
    if window(&mut engine) != Err(Refusal::DamagedStore) {
        return Err("a window over a damaged record is not refused".into());
    }
    Ok(())
}

/// The body of the frozen version-2 row, and the first 16 bytes of its SHA-256 as `sha256sum`
/// prints them (`printf %s "$BODY" | sha256sum`), not as the engine's hash computes them.
const FROZEN_BODY: &str = "a field stored apart, frozen";
const FROZEN_HASH: &str = "705611afbf47f0d63cb90e76012ecfdd";

fn record_entries(store: &impl Store) -> Vec<String> {
    let mut lines = Vec::new();
    store
        .range(
            Range {
                lo: Bound::Unbounded,
                hi: Bound::Unbounded,
                limit: usize::MAX,
                reverse: false,
            },
            &mut |key, value| {
                if key.starts_with(&collection_prefix(MESSAGES)) && [1, 6, 7].contains(&key[6]) {
                    let hex =
                        |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
                    lines.push(format!("{} {}", hex(key), hex(value)));
                }
                true
            },
        )
        .unwrap();
    lines
}

/// One version-2 record, its field and the stored set, as bytes: an edit writes them and a
/// store holding them reads the row. The summary is the frozen truncated SHA-256.
pub fn frozen_v2<S: Store>(open: &dyn Fn() -> S) -> Result<(), String> {
    let frozen: Vec<String> = include_str!("apart-v2.hex")
        .lines()
        .map(String::from)
        .collect();
    let row = row(1, 1.0, "main", Some(FROZEN_BODY.into()));
    let mut engine = Engine::new(&APART_NOTES, open()).unwrap();
    let mark = DeltaEdit::Mark(Mark {
        span: all(),
        coverage: Coverage::Loaded,
    });
    accepted(&mut engine, 1, vec![mark, DeltaEdit::Put(row.clone())])?;
    let written = record_entries(engine.store());
    if written != frozen {
        return Err(format!("an edit wrote {written:#?}"));
    }
    let record = frozen[0].split_once(' ').unwrap().1;
    if !record.contains(&format!("07{:08x}{FROZEN_HASH}", FROZEN_BODY.len())) {
        return Err("the frozen record does not hold the length and the sha256sum prefix".into());
    }
    let entries = frozen.iter().map(|line| {
        let (key, value) = line.split_once(' ').unwrap();
        Operation::Put(hex(key), hex(value))
    });
    let mut store = open();
    store
        .commit(&WriteBatch::new(entries).unwrap(), Flush::Strict)
        .unwrap();
    let engine = Engine::new(&APART_NOTES, store).unwrap();
    match engine.lookup(MESSAGES, &key("m001")) {
        Ok(Some(found)) if found == row => Ok(()),
        found => Err(format!("the frozen row reads {found:?}")),
    }
}

/// A window holds a row with body A; one commit makes it B and, before the window takes credit
/// again, a second edits only a small field. Settling reads nothing from the store: the second
/// commit's point keeps the bytes of B the first delivered, since its summary still names them.
pub fn superseded_point() -> Result<(), String> {
    use exact_store_api::StoreDirectory;
    let directories = exact_store_memory::Directories::default();
    let store = directories
        .open(std::path::Path::new("superseded"), 1)
        .unwrap();
    let mut engine = Engine::new(&APART_NOTES, Seeded::new(store, Seed::None)).unwrap();
    let mark = DeltaEdit::Mark(Mark {
        span: all(),
        coverage: Coverage::Loaded,
    });
    let mut fill = vec![mark];
    fill.extend((0..10).map(|id| DeltaEdit::Put(row(id, id as f64, "fill", text(id, 0, 0)))));
    accepted(&mut engine, 1, fill)?;
    let lease = open_window(&mut engine).map_err(|e| format!("{e:?}"))?;
    let body = text(3, 1, 7);
    accepted(
        &mut engine,
        2,
        vec![DeltaEdit::Put(row(3, 3.0, "fill", body.clone()))],
    )?;
    accepted(
        &mut engine,
        3,
        vec![DeltaEdit::Put(row(3, 3.0, "edited", body.clone()))],
    )?;
    let (gets, fields) = (engine.store().gets.get(), engine.store().field_reads.get());
    let settled = settle(&mut engine, lease).map_err(|e| format!("{e:?}"))?;
    let read = (
        engine.store().gets.get() - gets,
        engine.store().field_reads.get() - fields,
    );
    let shown = engine
        .current(lease)
        .map_err(|e| format!("{e:?}"))?
        .rows()
        .any(|p| p.row == row(3, 3.0, "edited", body.clone()));
    if !shown {
        return Err(format!(
            "the settled window does not show the edit: {settled}"
        ));
    }
    match read {
        (0, 0) => Ok(()),
        (gets, fields) => Err(format!(
            "settling made {gets} point reads of {fields} field keys"
        )),
    }
}

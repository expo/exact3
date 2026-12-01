//! Values of 1,024 bytes and up kept apart (LLP 1172.026.004.002.004 §6): a store of one
//! value size filled in order, then given strict batches of 100 rows whose last four bytes
//! change, under the worker's service; what it writes for each byte given, its barriers and
//! offers at the replay bound, and what a get and a range read, warm and after a reopen, by
//! what they read.
use super::*;
use crate::pace::{EditKind, Row};
use exact_store_api::{Bound, Range};
use exact_store_file_host::Handle;
use exact_store_web::native::runs::Seed;
use std::collections::BTreeSet;

/// A store's values: all one length, or the mixed rows' alternating 100 B and 16 KiB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Values {
    Uniform(usize),
    Mixed,
}

impl Values {
    fn row(self, id: u32) -> Row {
        match self {
            Values::Uniform(len) => Row::sized(id, len),
            Values::Mixed => Row::new(true, id),
        }
    }
}

/// The reading's fixtures: rows and values.
pub(crate) const FIXTURES: [(u32, Values); 4] = [
    (24_000, Values::Uniform(2_048)),
    (24_000, Values::Uniform(1_024)),
    (64_000, Values::Uniform(600)),
    (24_000, Values::Mixed),
];

/// What the edits wrote, through rest.
#[derive(Debug, Default)]
pub(crate) struct Written {
    pub(crate) batches: u64,
    pub(crate) input: u64,
    pub(crate) written: u64,
    fill_bytes: u64,
    pub(crate) barriers: u64,
    pub(crate) directory_syncs: u64,
    /// Offers that met the replay bound once the slices owed were paid: all of them, and
    /// those of the last half.
    pub(crate) at_bound: (u64, u64),
    /// Value bytes relocation copied and the part bytes it rewrote.
    pub(crate) relocated: (u64, u64),
    /// The most the run files' physical bytes passed the space bound, twice their
    /// referenced bytes and 16 MiB, after any commit (negative inside it); and the offers
    /// made while the bound bound.
    pub(crate) over: i64,
    pub(crate) binds: u64,
    /// At rest: run files' bytes and their referenced bytes; value files' bytes and their
    /// referenced bytes; the live keys and values.
    pub(crate) runs: (u64, u64),
    pub(crate) value_files: (u64, u64),
    pub(crate) live: u64,
}

impl Written {
    pub(crate) fn ratio(&self) -> f64 {
        self.written as f64 / self.input as f64
    }
}

/// The block cache's bound a reading names in `EXACT_THRESHOLD_BLOCKS`; zero for 4 MiB.
fn blocks() -> usize {
    std::env::var("EXACT_THRESHOLD_BLOCKS").map_or(0, |b| b.parse().unwrap())
}

fn host(seed: Seed) -> NativeDirectory {
    NativeDirectory::new(1, Default::default())
        .with_seed(seed)
        .with_blocks(blocks())
}

fn bytes(batch: &Batch) -> (usize, usize) {
    let bytes = (batch.entries()).map(|(k, v)| 8 + k.len() + v.map_or(0, <[u8]>::len));
    (4 + bytes.sum::<usize>(), batch.entries().count())
}

fn edit_ids(rows: u32, batch: u32) -> impl Iterator<Item = u32> {
    (0..100).map(move |i| (u64::from(batch * 100 + i) * 7_919 % u64::from(rows)) as u32)
}

/// The store filled in order, in batches of 350, every tenth strict, then drained; then
/// `batches` strict batches of 100 scattered rows whose last four bytes change, each
/// offered once the slices owed are paid and waiting for room at the replay bound.
pub(crate) fn history(
    rows: u32,
    values: Values,
    batches: u32,
    seed: Seed,
) -> (tempfile::TempDir, Handle, Written) {
    let dir = tempfile::tempdir().unwrap();
    let mut h = host(seed).create(dir.path(), 1, 1).unwrap();
    for (n, first) in (0..rows).step_by(350).enumerate() {
        let puts = (first..(first + 350).min(rows))
            .map(|id| values.row(id).stamped_fill(0).put(None, EditKind::Stamp));
        let batch = Batch::new(puts).unwrap();
        let durability = match n % 10 {
            9 => Durability::Strict,
            _ => Durability::Relaxed,
        };
        while h.commit(&batch, durability) == Err(Refusal::Busy) {
            assert!(h.maintain().unwrap());
        }
    }
    while h.maintain().unwrap() {}
    h.take_io();
    let before = h.layout_counts();
    let mut w = Written {
        batches: batches.into(),
        over: i64::MIN,
        ..Written::default()
    };
    for n in 0..batches {
        let puts = edit_ids(rows, n).map(|id| values.row(id).put(Some(n + 1), EditKind::Stamp));
        let batch = Batch::new(puts).unwrap();
        let (bytes, entries) = bytes(&batch);
        w.input += (batch.entries())
            .map(|(k, v)| k.len() + v.map_or(0, <[u8]>::len))
            .sum::<usize>() as u64;
        while h.commit_held(0, 0) && h.maintain().unwrap() {}
        if h.commit_held(bytes, entries) {
            w.at_bound.0 += 1;
            w.at_bound.1 += u64::from(n >= batches / 2);
        }
        while h.commit_held(bytes, entries) {
            assert!(h.maintain().unwrap(), "a request waits with nothing owed");
        }
        w.binds += u64::from(h.space_binds());
        h.commit(&batch, Durability::Strict).unwrap();
        let (physical, referenced) = h.run_space().unwrap();
        w.over = w
            .over
            .max(physical as i64 - (2 * referenced + (16 << 20)) as i64);
    }
    while h.maintain().unwrap() {}
    let io = h.take_io();
    let after = h.layout_counts();
    (w.written, w.barriers, w.directory_syncs) =
        (io.write_bytes, io.sync_calls, io.directory_syncs);
    w.fill_bytes = io.fill_log_bytes;
    w.relocated = (
        after.values[0] - before.values[0],
        after.values[1] - before.values[1],
    );
    w.runs = h.run_space().unwrap();
    w.value_files = (h.value_files().iter()).fold((0, 0), |(b, r), f| (b + f.1, r + f.2));
    w.live = (0..rows)
        .map(|id| 4 + values.row(id).len(None, EditKind::Stamp) as u64)
        .sum();
    (dir, h, w)
}

/// What one kind of query read, a query: positioned reads and bytes, then by what was
/// read: table pages, parts opened (three reads each), values, index pages and row blocks,
/// and blocks the cache served; and the cache's most bytes.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Read {
    pub(crate) calls: f64,
    pub(crate) bytes: f64,
    pub(crate) kinds: [f64; 6],
    pub(crate) peak: usize,
}

/// A query kind: its name and how many are asked.
pub(crate) const QUERIES: [(&str, u32); 3] =
    [("get", 1_000), ("range 16", 100), ("range 1000", 10)];

fn ask(h: &Handle, rows: u32, (name, count): (&str, u32)) {
    for n in 0..count {
        one(h, rows, name, n);
    }
}

/// The `n`th query of kind `name`: a get, or a range of 16 or 1,000 rows, each from a key
/// spread over the store.
fn one(h: &Handle, rows: u32, name: &str, n: u32) {
    let start = |span: u32| (u64::from(n) * 104_729 % u64::from(rows - span)) as u32;
    let limit = match name {
        "get" => {
            let key = start(0).to_be_bytes();
            assert!(h.get(&key).unwrap().is_some());
            return;
        }
        "range 16" => 16,
        _ => 1_000,
    };
    let lo = start(limit).to_be_bytes();
    let range = Range {
        lo: Bound::Included(&lo),
        hi: Bound::Unbounded,
        limit: limit as usize,
        reverse: false,
    };
    let mut visited = 0;
    h.range(range, &mut |_, _| {
        visited += 1;
        true
    })
    .unwrap();
    assert_eq!(visited, limit);
}

/// What `query` reads a query on `h` as it stands.
pub(crate) fn read(h: &Handle, rows: u32, query: (&str, u32)) -> Read {
    h.take_io();
    let before = h.layout_counts().reads;
    ask(h, rows, query);
    let (io, after) = (h.take_io(), h.layout_counts().reads);
    let count = f64::from(query.1);
    let mut kinds = [0.0; 6];
    for (kind, (a, b)) in kinds.iter_mut().zip(after.iter().zip(before)) {
        *kind = (a - b) as f64 / count;
    }
    kinds[1] *= 3.0;
    Read {
        calls: io.read_calls as f64 / count,
        bytes: io.read_bytes as f64 / count,
        kinds,
        peak: h.layout_counts().block_peak,
    }
}

/// Each query's reads warm (asked twice, the second counted) and on a reopened store.
pub(crate) fn reads(dir: &Path, mut h: Handle, rows: u32) -> Vec<(&'static str, Read, Read)> {
    let mut out = Vec::new();
    for query in QUERIES {
        ask(&h, rows, query);
        let warm = read(&h, rows, query);
        drop(h);
        h = host(Seed::None).open(dir, 1).unwrap();
        let cold = read(&h, rows, query);
        out.push((query.0, warm, cold));
    }
    out
}

fn show(read: &Read) -> String {
    let k = read.kinds;
    format!(
        "{:.2} reads {:.0} B (tables {:.2}, opens {:.2}, index {:.2}, blocks {:.2}, values {:.2}; cached {:.2}, cache {} B)",
        read.calls, read.bytes, k[0], k[1], k[3], k[4], k[2], k[5], read.peak
    )
}

/// The reading of every fixture, or of the one `EXACT_THRESHOLD_FIXTURE` names by its
/// value length or `mixed`, printed; at `EXACT_THRESHOLD_ROWS` rows where it is set, and
/// with the threshold at 4,096 where `EXACT_THRESHOLD_AT_4096` is.
#[test]
#[ignore = "the reading at four fixtures of 1,000 strict batches, by hand"]
fn threshold_reading() {
    let only = std::env::var("EXACT_THRESHOLD_FIXTURE").ok();
    let batches = std::env::var("EXACT_THRESHOLD_BATCHES").map_or(1_000, |b| b.parse().unwrap());
    for (rows, values) in FIXTURES {
        let name = match values {
            Values::Uniform(len) => len.to_string(),
            Values::Mixed => "mixed".into(),
        };
        if only.as_ref().is_some_and(|only| *only != name) {
            continue;
        }
        let rows = std::env::var("EXACT_THRESHOLD_ROWS").map_or(rows, |r| r.parse().unwrap());
        let seed = match std::env::var_os("EXACT_THRESHOLD_AT_4096") {
            Some(_) => Seed::ApartAt4096,
            None => Seed::None,
        };
        let started = std::time::Instant::now();
        let (dir, h, w) = history(rows, values, batches, seed);
        println!(
            "READING {name} {rows}: written {:.3} a byte ({} of {}), barriers {:.2} and directory syncs {:.2} a batch, at the bound {} ({} of the last half), relocation {:.0} B of values and {:.0} B of parts a batch; at rest runs {} B referencing {} B, value files {} B referencing {} B, live {} B; {:?}",
            w.ratio(),
            w.written,
            w.input,
            w.barriers as f64 / w.batches as f64,
            w.directory_syncs as f64 / w.batches as f64,
            w.at_bound.0,
            w.at_bound.1,
            w.relocated.0 as f64 / w.batches as f64,
            w.relocated.1 as f64 / w.batches as f64,
            w.runs.0,
            w.runs.1,
            w.value_files.0,
            w.value_files.1,
            w.live,
            started.elapsed(),
        );
        for (query, warm, cold) in reads(dir.path(), h, rows) {
            println!("READING {name} {query}: warm {}", show(&warm));
            println!("READING {name} {query}: reopened {}", show(&cold));
        }
    }
}

/// The two sizes of each law, eightfold apart (LLP 1177.010 W10).
const SIZES: [u32; 2] = [3_000, 24_000];

/// Values of 2,048 and 1,024 bytes write at most 2.4 and 3.1 bytes a byte given through
/// 1,000 strict batches of 100 and rest, and no offer of the last 500 meets the replay bound.
fn written(sizes: &[u32], seed: Seed) -> Result<String, String> {
    let mut out = Vec::new();
    for &rows in sizes {
        for (len, bound) in [(2_048, 2.4), (1_024, 3.1)] {
            let (_dir, _h, w) = history(rows, Values::Uniform(len), 1_000, seed);
            let line = format!(
                "{len} B at {rows} rows: {:.3} a byte, {:.2} barriers a batch, {} offers at the bound ({} of the last 500)",
                w.ratio(),
                w.barriers as f64 / w.batches as f64,
                w.at_bound.0,
                w.at_bound.1
            );
            if w.ratio() > bound || w.at_bound.1 != 0 {
                return Err(format!("{line}, over {bound} or meeting the bound"));
            }
            out.push(line);
        }
    }
    Ok(out.join("; "))
}

#[test]
#[ignore = "1,000 strict batches at 3,000 and 24,000 rows of 2,048 and 1,024 bytes, hourly"]
fn values_of_one_and_two_kib_write_at_most_their_bounds() {
    println!("{}", written(&SIZES, Seed::None).unwrap());
    // The seed: the threshold at 4,096, so every merge rewrites these values.
    let refusal = written(&SIZES[..1], Seed::ApartAt4096).unwrap_err();
    assert!(refusal.starts_with("2048 B at 3000 rows"), "{refusal}");
    println!("{refusal}");
}

/// Histories whose values are under 1,024 bytes or 4,096 and more write the same bytes
/// at both thresholds. The pinned bytes are log headers, segment frames, groups, copies and
/// floors, run headers, rows, values and tables, slot roots and heads; each synced root
/// publication adds one 4,096-byte head witness (LLP 1172.026.004.002.003 §3). Optional log
/// zeros are counted apart.
#[test]
#[ignore = "1,000 strict batches of the mixed 24,000 and 64,000 rows of 600 bytes, hourly"]
fn histories_of_values_that_keep_their_form_write_the_same_bytes() {
    for (rows, values, base, witnesses) in [
        (24_000, Values::Mixed, 1_738_165_736, 624),
        (64_000, Values::Uniform(600), 460_168_254, 134),
    ] {
        let expected = base + witnesses * 4_096;
        let (_dir, _h, w) = history(rows, values, 1_000, Seed::None);
        let (_dir, _h, before) = history(rows, values, 1_000, Seed::ApartAt4096);
        let required = w.written - w.fill_bytes;
        let before_required = before.written - before.fill_bytes;
        println!(
            "{values:?} at {rows} rows: {required} B and {} B of fills",
            w.fill_bytes
        );
        assert_eq!(
            (required, before_required),
            (expected, expected),
            "{values:?} expected {base} B + {witnesses} × 4,096 B for head witnesses"
        );
        assert_eq!(w.fill_bytes, before.fill_bytes, "{values:?} fill bytes");
    }
}

/// A warm get of a present key whose value is apart makes at most 1.05 positioned reads,
/// at 3,000 and 24,000 rows of 2,048 and 1,024 bytes: the row blocks of the runs it
/// consults come from the block cache. Answers the readings, or the first over the bound.
fn gets(sizes: &[u32], cache: usize) -> Result<String, String> {
    let mut out = Vec::new();
    for &rows in sizes {
        for len in [2_048, 1_024] {
            let (dir, h, _) = history(rows, Values::Uniform(len), 1_000, Seed::None);
            drop(h);
            let h = host(Seed::None)
                .with_blocks(cache)
                .open(dir.path(), 1)
                .unwrap();
            ask(&h, rows, QUERIES[0]);
            let warm = read(&h, rows, QUERIES[0]);
            let line = format!("{len} B at {rows} rows: {}", show(&warm));
            if warm.calls > 1.05 {
                return Err(format!("{line}, over 1.05 a get"));
            }
            out.push(line);
        }
    }
    Ok(out.join("; "))
}

#[test]
#[ignore = "gets of stores of 3,000 and 24,000 rows of 2,048 and 1,024 bytes, hourly"]
fn a_warm_get_of_a_value_apart_reads_once() {
    println!("{}", gets(&SIZES, 0).unwrap());
    // The seed: a cache that holds nothing, so a get reads a row block of each run.
    let refusal = gets(&SIZES[..1], 1).unwrap_err();
    assert!(refusal.ends_with("over 1.05 a get"), "{refusal}");
    println!("{refusal}");
}

/// A get of every key of a store whose part blocks exceed the cache's bound: the cache never
/// holds more than the bound, at 8,000 and 64,000 rows of 600 bytes. Answers its peaks.
fn sweep(seed: Seed) -> Result<String, String> {
    let mut out = Vec::new();
    for rows in [8_000, 64_000] {
        let (_dir, h, w) = history(rows, Values::Uniform(600), 100, seed);
        for id in 0..rows {
            assert!(h.get(&id.to_be_bytes()).unwrap().is_some());
        }
        let peak = h.layout_counts().block_peak;
        let line = format!("{rows} rows, runs of {} B: cache peak {peak} B", w.runs.1);
        if peak > 4 << 20 {
            return Err(format!("{line}, over 4 MiB"));
        }
        out.push(line);
    }
    Ok(out.join("; "))
}

#[test]
#[ignore = "a get of each of 8,000 and 64,000 rows of 600 bytes, hourly"]
fn the_block_cache_holds_at_most_its_bound() {
    println!("{}", sweep(Seed::None).unwrap());
    let refusal = sweep(Seed::UnboundedBlocks).unwrap_err();
    assert!(refusal.ends_with("over 4 MiB"), "{refusal}");
    println!("seed: {refusal}");
}

fn check_advice_cap(calls: &[(usize, u64)]) -> Result<(), String> {
    for &(extents, _) in calls {
        if extents > 64 {
            return Err(format!("an advice past 64 extents names {extents}"));
        }
    }
    Ok(())
}

#[test]
fn the_advice_cap_rejects_an_oversized_call_even_if_the_total_fits() {
    let refusal = check_advice_cap(&[(65, 65 * 1024), (63, 63 * 1024)]).unwrap_err();
    assert!(refusal.contains("past 64 extents"));
}

/// Ranges of 16 and 1,000 rows of 2,048 bytes, by the order of the host calls each makes: a
/// query that reads two or more values apart reads each after an advice naming its extent,
/// an advice names at most 64 extents, and a get advises nothing. Answers the counts a query.
fn advised(sizes: &[u32], seed: Seed) -> Result<String, String> {
    let mut out = Vec::new();
    for &rows in sizes {
        let (_dir, h, _) = history(rows, Values::Uniform(2_048), 100, seed);
        let values: BTreeSet<u32> = h.value_files().iter().map(|f| f.0).collect();
        for (name, count) in [
            ("range 16", 100),
            ("range 1000", 10),
            ("gather 65", 100),
            ("get", 100),
        ] {
            let before = h.layout_counts().advised;
            let (mut extents, mut reads) = (0, 0);
            for n in 0..count {
                h.record_reads();
                if name == "gather 65" {
                    let keys: Vec<_> = (0..65)
                        .map(|i| ((n * 71 + i * 37) % rows).to_be_bytes())
                        .collect();
                    let keys: Vec<_> = keys.iter().map(|key| key.as_slice()).collect();
                    assert_eq!(h.get_many(&keys).unwrap().iter().flatten().count(), 65);
                } else {
                    one(&h, rows, name, n);
                }
                let trace = h.take_reads();
                check_advice_cap(&trace.advice)?;
                let calls = trace.extents;
                let read =
                    |c: &&(bool, u32, u64, u64)| !c.0 && c.2 >= 4096 && values.contains(&c.1);
                let read_here = calls.iter().filter(read).count();
                let mut named = BTreeSet::new();
                for &(advice, file, at, length) in &calls {
                    if advice {
                        named.insert((file, at, length));
                        extents += 1;
                    } else if at >= 4096 && values.contains(&file) {
                        reads += 1;
                        if read_here > 1 && !named.contains(&(file, at, length)) {
                            return Err(format!(
                                "{name} {n} at {rows} rows: a value read before its advice"
                            ));
                        }
                    }
                }
            }
            let after = h.layout_counts().advised;
            let advices = after[0] - before[0];
            let line = format!(
                "{name} at {rows} rows: {:.2} advice and {:.2} extents advised, {:.2} values read a query",
                advices as f64 / f64::from(count),
                extents as f64 / f64::from(count),
                reads as f64 / f64::from(count)
            );
            if name == "get" && advices != 0 {
                return Err(format!("{line}: a get advised"));
            }
            out.push(line);
        }
    }
    Ok(out.join("; "))
}

#[test]
#[ignore = "ranges over stores of 3,000 and 24,000 rows of 2,048 bytes, hourly"]
fn a_range_advises_every_value_before_it_reads_one() {
    println!("{}", advised(&SIZES, Seed::None).unwrap());
    // The seed: a range that reads its values before it advises them.
    let refusal = advised(&SIZES[..1], Seed::ReadsBeforeAdvising).unwrap_err();
    assert!(
        refusal.ends_with("a value read before its advice"),
        "{refusal}"
    );
    println!("seed: {refusal}");
}

fn check_live_space(w: &Written) -> Result<(), String> {
    let runs = w.runs.0;
    if runs > 2 * w.live + (16 << 20) {
        return Err(format!(
            "{runs} B of runs over {} B live: outside the space bound",
            w.live
        ));
    }
    Ok(())
}

#[test]
fn the_overwrite_bound_refuses_runs_that_only_fit_against_referenced_bytes() {
    let w = Written {
        runs: (45 << 20, 20 << 20),
        live: 10 << 20,
        ..Written::default()
    };
    let refusal = check_live_space(&w).unwrap_err();
    assert!(refusal.contains("outside the space bound"));
}

/// Rows of 1,024 bytes, each overwritten three times in strict batches of 100: the run files
/// stay inside the space bound after every commit, and at rest the value files hold at most
/// 1.5 times their referenced bytes and the rest allowance, at 8,000 and 64,000 rows.
/// Answers relocation's bytes a batch.
fn overwritten(sizes: &[u32], seed: Seed) -> Result<String, String> {
    let mut out = Vec::new();
    for &rows in sizes {
        let (_dir, _h, w) = history(rows, Values::Uniform(1_024), 3 * rows / 100, seed);
        check_live_space(&w)?;
        let (bytes, referenced) = w.value_files;
        let allowance = (referenced / 8).clamp(2 << 20, 16 << 20);
        let line = format!(
            "{rows} rows overwritten three times: {:.3} a byte, run files at most {} B past the space bound, {} offers while it bound, relocation {:.0} B of values and {:.0} B of parts a batch, value files at rest {bytes} B for {referenced} B referenced",
            w.ratio(),
            w.over,
            w.binds,
            w.relocated.0 as f64 / w.batches as f64,
            w.relocated.1 as f64 / w.batches as f64,
        );
        if w.over > 0 || 2 * bytes > 3 * referenced + 2 * allowance {
            return Err(format!("{line}: outside the space bound"));
        }
        out.push(line);
    }
    Ok(out.join("; "))
}

#[test]
#[ignore = "8,000 and 64,000 rows of 1,024 bytes overwritten three times, hourly"]
fn many_small_values_apart_stay_inside_the_space_bound() {
    println!("{}", overwritten(&[8_000, 64_000], Seed::None).unwrap());
    // The seed: no cleaning, so dead values stay in their files.
    let refusal = overwritten(&[8_000], Seed::NoCleaning).unwrap_err();
    assert!(refusal.ends_with("outside the space bound"), "{refusal}");
    println!("seed: {refusal}");
}

/// A get whose row block fails its checksum is refused, twice, and the second refusal reads
/// the block from its file again: the cache keeps nothing a refused read put in it. Answers
/// the second get's row blocks read from the file and served by the cache.
fn refused_twice(seed: Seed) -> Result<String, String> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let root = tempfile::tempdir().unwrap();
    let options = exact_store_web::Options {
        freeze_bytes: 1,
        ..Default::default()
    };
    let host = NativeDirectory::new(7, options).with_seed(seed);
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let batch = Batch::new([Operation::Put(b"key".to_vec(), vec![1; 88])]).unwrap();
    h.commit(&batch, Durability::Strict).unwrap();
    while h.maintain().unwrap() {}
    let part = h.layout_tables().unwrap()[0][0].clone();
    host.close(h).unwrap();
    let path = host
        .active(root.path())
        .unwrap()
        .join(format!("r{}", part.file));
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    let mut byte = [0];
    file.seek(SeekFrom::Start(part.offset + 16 + 6 + 3))
        .unwrap();
    file.read_exact(&mut byte).unwrap();
    file.seek(SeekFrom::Start(part.offset + 16 + 6 + 3))
        .unwrap();
    file.write_all(&[byte[0] ^ 1]).unwrap();
    let h = host.open(root.path(), 1).unwrap();
    let mut second = [0; 2];
    for at in 0..2 {
        let before = h.layout_counts().reads;
        let error = h.get(b"key").unwrap_err().to_string();
        if !error.contains("run block checksum failed") {
            return Err(format!("get {at} answered {error}"));
        }
        let after = h.layout_counts().reads;
        second = [after[4] - before[4], after[5] - before[5]];
    }
    let line = format!(
        "the second refused get read {} row blocks from the file and {} from the cache",
        second[0], second[1]
    );
    match second {
        [1, 0] => Ok(line),
        _ => Err(line),
    }
}

#[test]
fn a_refused_read_leaves_no_block_in_the_cache() {
    println!("{}", refused_twice(Seed::None).unwrap());
    // The seed: a refused read leaves its blocks in the cache, which serves the next.
    let refusal = refused_twice(Seed::KeepsRefusedBlocks).unwrap_err();
    assert!(refusal.ends_with("and 1 from the cache"), "{refusal}");
    println!("seed: {refusal}");
}

/// The written rows are the oracle on the live handle and after a reopen.
fn windows_agree(rows: u32, seed: Seed) -> Result<String, String> {
    let values = Values::Uniform(2_048);
    let (dir, h, _) = history(rows, values, 100, seed);
    let mut stamps = vec![0; rows as usize];
    for batch in 0..100 {
        for id in edit_ids(rows, batch) {
            stamps[id as usize] = batch + 1;
        }
    }
    let expected = |id: u32| {
        values
            .row(id)
            .value(Some(stamps[id as usize]), EditKind::Stamp)
    };
    let warm = compare_windows(&h, rows, expected)?;
    drop(h);
    let h = host(seed)
        .open(dir.path(), 1)
        .map_err(|e| format!("reopen refused: {e:?}"))?;
    let reopened = compare_windows(&h, rows, expected)?;
    Ok(format!("{rows} rows: {warm} answers before reopen and {reopened} after agree with the written rows"))
}

fn compare_windows(
    h: &Handle,
    rows: u32,
    expected: impl Fn(u32) -> Vec<u8>,
) -> Result<usize, String> {
    let mut compared = 0;
    for reverse in [false, true] {
        let first = if reverse { rows - 1 } else { 0 };
        for (start, limit, stop) in [
            (first, usize::MAX, usize::MAX),
            (17, 1, usize::MAX),
            (500, 63, usize::MAX),
            (900, 64, usize::MAX),
            (1_300, 65, usize::MAX),
            (2_000, 1_000, 65),
            (2_500, usize::MAX, 130),
        ] {
            let key = start.to_be_bytes();
            let (lo, hi) = if reverse {
                (Bound::Unbounded, Bound::Included(key.as_slice()))
            } else {
                (Bound::Included(key.as_slice()), Bound::Unbounded)
            };
            let available = if reverse { start + 1 } else { rows - start };
            let want = (available as usize).min(limit).min(stop);
            let mut seen = 0;
            let mut mismatch = None;
            h.range(
                Range {
                    lo,
                    hi,
                    limit,
                    reverse,
                },
                &mut |k, v| {
                    if seen == want {
                        seen += 1;
                        return false;
                    }
                    let id = if reverse {
                        start - seen as u32
                    } else {
                        start + seen as u32
                    };
                    if k != id.to_be_bytes() || v != expected(id) {
                        mismatch = Some(id);
                        return false;
                    }
                    seen += 1;
                    seen < stop && seen <= want
                },
            )
            .map_err(|e| format!("range refused: {e:?}"))?;
            if let Some(id) = mismatch {
                return Err(format!(
                    "{reverse} {start} {limit}: row {id} disagrees with the written row"
                ));
            }
            if seen != want {
                return Err(format!(
                    "{reverse} {start} {limit}: visited {seen} rows, expected {want}"
                ));
            }
            compared += seen;
        }
    }
    let ids: Vec<_> = (0..rows).rev().step_by(7).chain([17, 17, rows]).collect();
    let keys: Vec<_> = ids.iter().copied().map(u32::to_be_bytes).collect();
    let asked: Vec<_> = keys.iter().map(|k| k.as_slice()).collect();
    let answers = h
        .get_many(&asked)
        .map_err(|e| format!("gather refused: {e:?}"))?;
    if answers.len() != ids.len() {
        return Err(format!(
            "gather answered {} keys, expected {}",
            answers.len(),
            ids.len()
        ));
    }
    for (id, answer) in ids.into_iter().zip(answers) {
        if answer != (id < rows).then(|| expected(id)) {
            return Err(format!("gather row {id} disagrees with the written row"));
        }
        compared += 1;
    }
    Ok(compared)
}

#[test]
#[ignore = "ranges and gathers over 3,000 and 24,000 rows of 2,048 bytes, hourly"]
fn windowed_ranges_and_gathers_agree_with_written_rows() {
    for rows in SIZES {
        println!("{}", windows_agree(rows, Seed::None).unwrap());
    }
}

#[test]
fn windows_reject_a_value_changed_in_all_three_read_paths() {
    let refusal = windows_agree(SIZES[0], Seed::ChangesReadValue).unwrap_err();
    assert!(refusal.contains("disagrees with"));
    println!("seed: {refusal}");
}

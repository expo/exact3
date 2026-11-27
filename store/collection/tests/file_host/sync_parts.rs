//! The first sync on native format 2 with runs as parts, beside format 1 on the same
//! history (LLP 1172.026.004.002.000 §4): bytes written a body byte, by cause.
use super::{
    sync_data::Case,
    sync_meter::{Calls, Metered},
    sync_run::{self, Run},
};
use exact_store_api::StoreDirectory;
use exact_store_file_host::{Directory, Handle, NativeDirectory};
use exact_store_web::native::parts::{Families, Limits, Part};
use exact_store_web::native::runs::{Counts, Seed};
use std::{path::Path, time::Instant};

/// The collection's key families in these histories: its bodies, order locators and the
/// three coverage families as one, and the source's head and state.
pub(super) fn families() -> Vec<Vec<u8>> {
    let collection = |family: u8| vec![b'C', 1, 0, 0, 0, 7, family];
    let source = |id: u8| vec![b'S', 1, 0, 0, 0, id];
    vec![
        collection(1),
        collection(2),
        collection(3),
        collection(6),
        source(3),
        source(4),
    ]
}

fn worker<'a>() -> sync_run::NativeWorker<Metered<'a, Handle>> {
    sync_run::NativeWorker {
        held: |s, bytes, entries| s.inner.commit_held(bytes, entries),
        accepted_page: Metered::accepted_page,
        flush_log: |s| s.flush_log(Handle::maintain_for_commit),
        slice_bound: |s| s.inner.held_slice_bound(),
    }
}

/// A first sync on the format 2 host with parts, and what the layout counted.
pub(super) fn parts(case: Case) -> (Run<Calls>, Counts) {
    let dir = tempfile::tempdir().unwrap();
    let (run, counts, _) = parts_in(case, Seed::None, dir.path());
    (run, counts)
}

/// A first sync into `dir` with `seed`; then what an open of the result read and its tables.
fn parts_in(case: Case, seed: Seed, dir: &Path) -> (Run<Calls>, Counts, Opened) {
    let directory = NativeDirectory::new(1, Default::default())
        .with_families(families())
        .with_seed(seed);
    drop(directory.create(dir, 1, 1).unwrap());
    let counts = std::cell::Cell::new(Counts::default());
    let peak = std::cell::Cell::new(0);
    // A reopen at the end meters a fresh handle, whose counts begin again.
    let meter = |h: &Handle| {
        let now: Counts = h.layout_counts();
        if now.written.iter().sum::<u64>() >= counts.get().written.iter().sum::<u64>() {
            counts.set(now);
        }
        peak.set(peak.get().max(size(dir)));
        h.take_io()
    };
    let run = sync_run::run_queued(
        case,
        case.chunk(),
        || Metered::new(directory.open(dir, 1).unwrap(), &meter, true),
        Metered::take,
        Some(worker()),
    )
    .unwrap();
    let mut h = directory.open(dir, 2).unwrap();
    let reads = h.layout_counts().reads;
    let opened = Opened {
        pages: reads[0],
        tables: h.layout_tables().unwrap(),
        peak: peak.get(),
        rest: size(dir),
        files: run_files(dir),
    };
    (run, counts.get(), opened)
}

/// The bytes of every file under `dir`.
fn size(dir: &Path) -> u64 {
    std::fs::read_dir(dir).map_or(0, |entries| {
        entries
            .flatten()
            .map(|e| match e.metadata() {
                Ok(m) if m.is_dir() => size(&e.path()),
                Ok(m) => m.len(),
                Err(_) => 0,
            })
            .sum()
    })
}

/// The run files under `dir`.
fn run_files(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |entries| {
        entries
            .flatten()
            .map(|e| match e.file_type() {
                Ok(t) if t.is_dir() => run_files(&e.path()),
                _ => usize::from(e.file_name().to_string_lossy().starts_with('r')),
            })
            .sum()
    })
}

/// What an open read, in table pages, and the tables it lists; the most the directory
/// held through the history, what it holds at rest, and its run files.
struct Opened {
    pages: u64,
    tables: Vec<Vec<Part>>,
    peak: u64,
    rest: u64,
    files: usize,
}

/// The floor on real parts (§2.3): every part but one a family a run is at least 53 KiB,
/// less the 128 bytes a pair may repack below its summed charge. Answers each run's
/// short parts beyond one a family.
fn below_floor(tables: &[Vec<Part>]) -> Vec<(usize, usize, u32)> {
    let starts = Families::new(families());
    let floor = Limits::default().floor - 128;
    let mut short = Vec::new();
    for (at, run) in tables.iter().enumerate() {
        let mut seen = std::collections::BTreeSet::new();
        for part in run.iter().filter(|p| u64::from(p.length) < floor) {
            let family = starts.of(&part.first);
            if !seen.insert(family) {
                short.push((at, family, part.length));
            }
        }
    }
    short
}

/// The most one publication of a job writes (LLP 1172.026.004.002.000 §3): parts and table
/// pages.
pub(super) const SLICE: u64 = 4 << 20;

/// The most keys and values a job holds at once: the cutter's three parts and a moved part
/// it joins, at 256 KiB each.
const HELD: u64 = 1 << 20;

/// A first sync's checks (§4): bytes a body byte where its ids are sequential, an open's
/// reads, and the floor in every job's output and at rest.
fn first_sync(rows: usize, scattered: bool, seed: Seed) -> Result<String, String> {
    let dir = tempfile::tempdir().unwrap();
    let case = Case {
        rows,
        mixed: false,
        scattered,
        reverse: false,
    };
    let started = Instant::now();
    let (run, counts, opened) = parts_in(case, seed, dir.path());
    let ratio = run.io.total.write_bytes as f64 / run.input_bytes as f64;
    let short = below_floor(&opened.tables);
    let parts: usize = opened.tables.iter().map(Vec::len).sum();
    let live = run.live_bytes as f64;
    let reading = format!(
        "{rows} rows{}: {ratio:.2} bytes a body byte, peak {:.2} and rest {:.2} of live, {} run files, {} jobs, {} runs, {parts} parts, open read {} table pages, {} short parts written and {} at rest, charge over encoded at most {} bytes, {} publications of jobs, the largest {} B (by kind {:?}), a job held at most {} rows and {} B, written by kind {:?}, {:?}",
        if scattered { " scattered" } else { "" },
        opened.peak as f64 / live,
        opened.rest as f64 / live,
        opened.files,
        counts.jobs.iter().sum::<u64>(),
        opened.tables.len(),
        opened.pages,
        counts.short,
        short.len(),
        counts.slack,
        counts.slices,
        counts.largest,
        counts.by_kind,
        counts.held[0],
        counts.held[1],
        counts.written,
        started.elapsed(),
    );
    if counts.largest > SLICE {
        return Err(format!("{reading}: a publication wrote more than 4 MiB"));
    }
    if counts.held[1] > HELD {
        return Err(format!("{reading}: a job held more than 1 MiB of rows"));
    }
    if !scattered && ratio > 4.5 {
        return Err(format!("{reading}: more than 4.5 bytes a body byte"));
    }
    if opened.pages * 4096 > 24 << 10 || opened.pages > opened.tables.len() as u64 {
        return Err(format!("{reading}: an open read more than a root a run"));
    }
    if counts.short > 0 || !short.is_empty() {
        return Err(format!("{reading}: short parts {short:?}"));
    }
    Ok(reading)
}

#[test]
fn a_sequential_first_sync_writes_at_most_4_5_bytes_a_body_byte() {
    println!("{}", first_sync(64_000, false, Seed::None).unwrap());
}

#[test]
#[ignore = "the 512,000-row first syncs, hourly"]
fn first_syncs_at_512_000_rows() {
    println!("{}", first_sync(512_000, false, Seed::None).unwrap());
    println!("{}", first_sync(512_000, true, Seed::None).unwrap());
}

#[test]
fn a_scattered_first_sync_keeps_the_floor() {
    println!("{}", first_sync(64_000, true, Seed::None).unwrap());
}

#[test]
fn seeded_merge_rewriting_every_older_part_is_refused() {
    let refusal = first_sync(64_000, false, Seed::RewriteAll).unwrap_err();
    assert!(refusal.contains("more than 4.5 bytes"), "{refusal}");
    println!("{refusal}");
}

#[test]
fn seeded_merge_publishing_once_at_its_end_is_refused() {
    let refusal = first_sync(64_000, true, Seed::PublishAtEnd).unwrap_err();
    assert!(refusal.contains("more than 4 MiB"), "{refusal}");
    println!("{refusal}");
}

#[test]
fn seeded_job_collecting_a_component_is_refused() {
    let refusal = first_sync(64_000, true, Seed::CollectComponent).unwrap_err();
    assert!(refusal.contains("held more than"), "{refusal}");
    println!("{refusal}");
}

#[test]
fn seeded_open_reading_every_leaf_is_refused() {
    let refusal = first_sync(64_000, false, Seed::OpenReadsLeaves).unwrap_err();
    assert!(refusal.contains("more than a root a run"), "{refusal}");
    println!("{refusal}");
}

/// The same history on format 1's files, and its job outputs by reason.
pub(super) fn format1(case: Case) -> (Run<Calls>, Vec<(&'static str, u64)>) {
    let dir = tempfile::tempdir().unwrap();
    format1_in(case, dir.path(), &std::cell::Cell::new(0))
}

fn format1_in(
    case: Case,
    dir: &Path,
    peak: &std::cell::Cell<u64>,
) -> (Run<Calls>, Vec<(&'static str, u64)>) {
    let directory = Directory::default();
    exact_store_web::observe::write::start(|_, _| {});
    let meter = |h: &Handle| {
        peak.set(peak.get().max(size(dir)));
        h.take_io()
    };
    let run = sync_run::run_queued(
        case,
        case.chunk(),
        || Metered::new(directory.open(dir, 1).unwrap(), &meter, false),
        Metered::take,
        None,
    )
    .unwrap();
    let reading = exact_store_web::observe::write::finish();
    let mut by: Vec<(&'static str, u64)> = Vec::new();
    for job in reading.jobs.values() {
        let reason = if job.frozen != 0 { "flush" } else { job.reason };
        let bytes = job.output.unwrap_or(0);
        match by.iter_mut().find(|(r, _)| *r == reason) {
            Some((_, b)) => *b += bytes,
            None => by.push((reason, bytes)),
        }
    }
    (run, by)
}

#[test]
#[ignore = "the layout's first-sync reading at 64,000 rows"]
fn parts_first_sync_reading() {
    let rows = std::env::var("EXACT_PARTS_ROWS").map_or(64_000, |r| r.parse().unwrap());
    let case = Case {
        rows,
        mixed: false,
        scattered: false,
        reverse: false,
    };
    let started = Instant::now();
    let (run, counts) = parts(case);
    let body = run.input_bytes as f64;
    let total = run.io.total.write_bytes;
    let jobs: u64 = counts.written.iter().sum();
    println!(
        "format 2 parts, {rows} rows: {:.2} bytes a body byte ({total} B), flush {:.2}, join {:.2}, level {:.2}, oldest {:.2}, table {:.3}, log and slots {:.2}; jobs {:?}, parts written {} moved {}, largest job {} B, {:?}",
        total as f64 / body,
        counts.written[0] as f64 / body,
        counts.written[1] as f64 / body,
        counts.written[2] as f64 / body,
        counts.written[3] as f64 / body,
        counts.written[4] as f64 / body,
        (total - jobs) as f64 / body,
        counts.jobs,
        counts.parts[0],
        counts.parts[1],
        counts.largest,
        started.elapsed(),
    );
    let started = Instant::now();
    let (run, by) = format1(case);
    let total = run.io.total.write_bytes;
    let jobs: u64 = by.iter().map(|(_, b)| b).sum();
    let causes: Vec<String> = by
        .iter()
        .map(|(r, b)| format!("{r} {:.2}", *b as f64 / body))
        .collect();
    println!(
        "format 1, {rows} rows: {:.2} bytes a body byte ({total} B), {}, log and manifests {:.2}, {:?}",
        total as f64 / body,
        causes.join(", "),
        (total - jobs) as f64 / body,
        started.elapsed(),
    );
}

#[test]
#[ignore = "format 1's first syncs beside the layout's, at EXACT_PARTS_ROWS rows"]
fn format1_first_syncs() {
    let rows = std::env::var("EXACT_PARTS_ROWS").map_or(64_000, |r| r.parse().unwrap());
    for scattered in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let case = Case {
            rows,
            mixed: false,
            scattered,
            reverse: false,
        };
        let (started, peak) = (Instant::now(), std::cell::Cell::new(0));
        let (run, _) = format1_in(case, dir.path(), &peak);
        let live = run.live_bytes as f64;
        println!(
            "format 1, {rows} rows{}: {:.2} bytes a body byte, peak {:.2} and rest {:.2} of live, {:?}",
            if scattered { " scattered" } else { "" },
            run.io.total.write_bytes as f64 / run.input_bytes as f64,
            peak.get() as f64 / live,
            size(dir.path()) as f64 / live,
            started.elapsed(),
        );
    }
}

/// Page replaces after a first sync of `rows` (§4), at the store: each rewrites the
/// bodies of 1,000 consecutive ids in one strict batch, and its maintenance runs out. The
/// first page is replaced right after the sync, its last rows still in the log; then 64
/// consecutive pages. Answers MB written by the first page, and the mean and worst of
/// the 64, and the reading.
fn replaces(rows: usize, seed: Seed, format1: bool) -> (f64, f64, f64, String) {
    use exact_store_api::{Batch, Bound, Durability, Operation, Range, Store};
    let dir = tempfile::tempdir().unwrap();
    let case = Case {
        rows,
        mixed: false,
        scattered: false,
        reverse: false,
    };
    let directory = NativeDirectory::new(1, Default::default())
        .with_families(families())
        .with_seed(seed);
    let mut store: Box<dyn FnMut(Option<&Batch>) -> u64> = if format1 {
        format1_in(case, dir.path(), &std::cell::Cell::new(0));
        let mut h = Directory::default().open(dir.path(), 2).unwrap();
        h.take_io();
        Box::new(move |batch| step(&mut h, batch))
    } else {
        parts_in(case, seed, dir.path());
        let mut h = directory.open(dir.path(), 3).unwrap();
        h.take_io();
        Box::new(move |batch| {
            let written = step(&mut h, batch);
            let counts = h.layout_counts();
            LARGEST.with(|l| l.set(l.get().max(counts.largest)));
            SHORT.with(|l| l.set(l.get().max(counts.short)));
            written
        })
    };
    let largest = || LARGEST.with(std::cell::Cell::take);
    fn step(h: &mut Handle, batch: Option<&Batch>) -> u64 {
        if let Some(batch) = batch {
            h.commit(batch, Durability::Strict).unwrap();
            while h.maintain().unwrap() {}
        } else {
            let prefix = [b'C', 1, 0, 0, 0, 7, 1];
            let mut end = prefix.to_vec();
            end[6] += 1;
            let mut rows = Vec::new();
            let range = Range {
                lo: Bound::Included(&prefix[..]),
                hi: Bound::Excluded(&end[..]),
                limit: usize::MAX,
                reverse: false,
            };
            h.range(range, &mut |k, v| {
                rows.push((k.to_vec(), v.to_vec()));
                true
            })
            .unwrap();
            BODIES.with(|b| *b.borrow_mut() = rows);
        }
        h.take_io().write_bytes
    }
    thread_local!(static SHORT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });
    thread_local!(static LARGEST: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });
    thread_local!(static BODIES: std::cell::RefCell<Vec<(Vec<u8>, Vec<u8>)>> = Default::default());
    store(None);
    let bodies = BODIES.with(|b| std::mem::take(&mut *b.borrow_mut()));
    let started = Instant::now();
    let mut pages = Vec::new();
    for page in 0..65 {
        let first = (bodies.len() / 4 + page * 1_000) % (bodies.len() - 1_000);
        let ops = bodies[first..first + 1_000].iter().map(|(k, v)| {
            let mut v = v.clone();
            let at = v.len() - 1;
            v[at] ^= 0x5a;
            Operation::Put(k.clone(), v)
        });
        pages.push(store(Some(&Batch::new(ops).unwrap())) as f64 / 1e6);
    }
    let largest = largest();
    let short = SHORT.with(std::cell::Cell::take);
    let (first, rest) = (pages[0], &pages[1..]);
    let mean = rest.iter().sum::<f64>() / rest.len() as f64;
    let worst = rest.iter().copied().fold(0.0, f64::max);
    let reading = format!(
        "{} page replaces after {rows} rows: first {first:.3} MB, 64 consecutive mean {mean:.3} and worst {worst:.3} MB, the largest publication {largest} B, {short} short parts written, {:?}",
        if format1 { "format 1" } else { "parts" },
        started.elapsed()
    );
    assert!(format1 || largest <= SLICE, "{reading}");
    // The floor on real parts (§2.3): every part a job writes but one a family meets it.
    let floorless = seed == Seed::NoFloor;
    assert!(format1 || floorless || short == 0, "{reading}");
    (first, mean, worst, reading)
}

#[test]
#[ignore = "page replaces at 512,000 rows, hourly"]
fn page_replaces_at_512_000_rows() {
    let (first, mean, worst, reading) = replaces(512_000, Seed::None, false);
    println!("{reading}");
    assert!(first <= 1.8 && mean <= 0.9 && worst <= 1.8, "{reading}");
}

#[test]
#[ignore = "page replaces at 512,000 rows, hourly"]
fn seeded_no_gap_cut_fails_the_consecutive_pages() {
    let (_, mean, worst, reading) = replaces(512_000, Seed::NoGapCut, false);
    println!("{reading}");
    assert!(mean > 0.9 || worst > 1.8, "{reading}");
}

#[test]
#[ignore = "page replaces at 64,000 rows, hourly"]
fn page_replaces_at_64_000_rows() {
    println!("{}", replaces(64_000, Seed::None, false).3);
}

#[test]
#[ignore = "page replaces at EXACT_PARTS_ROWS rows beside format 1"]
fn page_replace_readings() {
    let rows = std::env::var("EXACT_PARTS_ROWS").map_or(64_000, |r| r.parse().unwrap());
    for format1 in [false, true] {
        println!("{}", replaces(rows, Seed::None, format1).3);
    }
}

#[test]
#[ignore = "three alternating first-sync readings at 512,000 scattered rows"]
fn parts_first_sync_readings() {
    for pass in 1..=3 {
        let order = match pass % 2 {
            1 => ["native", "files", "sqlite"],
            _ => ["sqlite", "files", "native"],
        };
        for reverse in [false, true] {
            let case = Case {
                rows: 512_000,
                mixed: false,
                scattered: true,
                reverse,
            };
            for backend in order {
                super::sync_reading::read(case, backend, pass, case.chunk()).unwrap();
            }
        }
    }
}

#[test]
#[ignore = "one first-sync reading a backend, at EXACT_PARTS_ROWS rows of EXACT_PARTS_KEYS"]
fn parts_first_sync_reading_once() {
    let rows = std::env::var("EXACT_PARTS_ROWS").map_or(64_000, |r| r.parse().unwrap());
    let keys = std::env::var("EXACT_PARTS_KEYS").unwrap_or_else(|_| "scattered".into());
    let backends = std::env::var("EXACT_PARTS_BACKENDS").unwrap_or_else(|_| "native,files".into());
    let case = Case {
        rows,
        mixed: false,
        scattered: keys != "sequential",
        reverse: keys == "reverse",
    };
    for backend in backends.split(',') {
        super::sync_reading::read(case, backend, 1, case.chunk()).unwrap();
    }
}

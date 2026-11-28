//! The first sync on native format 2 with runs as parts, beside format 1 on the same
//! history (LLP 1172.026.004.002.000 §4): bytes written a body byte, by cause.
use super::{
    sync_data::Case,
    sync_meter::{Calls, Metered},
    sync_run::{self, Pace, Run},
};
use exact_store_api::StoreDirectory;
use exact_store_file_host::{Directory, Handle, NativeDirectory};
use exact_store_web::native::parts::{Families, Limits, Part};
use exact_store_web::native::runs::{Counts, Seed};
use exact_store_web::Options;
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
        // A refused page recorded its need for log room, which an ordinary slice owes.
        flush_log: |s| s.flush_log(<Handle as exact_store_api::Store>::maintain),
        slice_bound: |s| s.inner.held_slice_bound(),
    }
}

/// A first sync on the format 2 host with parts, paced by the wall clock, and what the
/// layout counted.
pub(super) fn parts(case: Case) -> (Run<Calls>, Counts) {
    let dir = tempfile::tempdir().unwrap();
    let (run, counts, _) = parts_in(case, Seed::None, dir.path(), Pace::Wall);
    (run, counts)
}

/// The pace of every check's first sync: one maintenance slice after each commit, on the
/// counted clock, so each check reads one history on every machine.
const COUNTED: Pace = Pace::Counted { slices: 1 };

/// A first sync into `dir` with `seed` and `pace`; then what an open of the result read
/// and its tables.
fn parts_in(case: Case, seed: Seed, dir: &Path, pace: Pace) -> (Run<Calls>, Counts, Opened) {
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
    let run = sync_run::run_paced(
        case,
        case.chunk(),
        || Metered::new(directory.open(dir, 1).unwrap(), &meter, true),
        Metered::take,
        Some(worker()),
        pace,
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
    let (run, counts, opened) = parts_in(case, seed, dir.path(), COUNTED);
    let ratio = run.io.total.write_bytes as f64 / run.input_bytes as f64;
    let short = below_floor(&opened.tables);
    let parts: usize = opened.tables.iter().map(Vec::len).sum();
    let live = run.live_bytes as f64;
    let reading = format!(
        "{rows} rows{} and {} edits: {ratio:.2} bytes a body byte, peak {:.2} and rest {:.2} of live, {} run files, {} jobs, {} runs, {parts} parts, open read {} table pages, {} short parts written and {} at rest, charge over encoded at most {} bytes, {} publications of jobs, the largest {} B (by kind {:?}), a job held at most {} rows and {} B, written by kind {:?}, by stream {:?}; cleaning wrote {} B in {} publications and emptied {} files; {} run files made ahead of need, {} appends past a seal; {:?}",
        if scattered { " scattered" } else { "" },
        run.edits,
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
        counts.streams,
        counts.cleaned,
        counts.cleanings,
        counts.emptied,
        counts.created,
        counts.overrun,
        started.elapsed(),
    );
    if counts.largest > SLICE {
        return Err(format!("{reading}: a publication wrote more than 4 MiB"));
    }
    if let Err(refusal) = rest(dir.path(), &counts) {
        return Err(format!("{reading}: {refusal}"));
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

/// What run files may hold at rest (LLP 1172.026.004.002.000 §2.5): at most 1.5 times the
/// bytes the published root reaches in them plus a seal's 16 MiB, every append within its
/// file's seal.
fn rest(dir: &Path, counts: &Counts) -> Result<(), String> {
    let (runs, referenced) = (run_bytes(dir), counts.files[1]);
    if runs * 2 > referenced * 3 + (32 << 20) {
        return Err(format!(
            "run files hold {runs} B at rest over {referenced} B referenced"
        ));
    }
    if counts.overrun > 0 {
        return Err(format!("{} appends went past a seal", counts.overrun));
    }
    Ok(())
}

/// The bytes of the run files under `dir`.
fn run_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir).map_or(0, |entries| {
        entries
            .flatten()
            .map(|e| match e.metadata() {
                Ok(m) if m.is_dir() => run_bytes(&e.path()),
                Ok(m) if e.file_name().to_string_lossy().starts_with('r') => m.len(),
                _ => 0,
            })
            .sum()
    })
}

/// An aged store (LLP 1172.026.004.002.000 §1): a sequential first sync of `rows`, then
/// `batches` strict batches of 300 operations on the bodies, a third each inserts beside a
/// random body, replaces of a random body and deletes of one, so the live size stays
/// fixed; each batch's maintenance run out. Answers the reading, and whether it holds rest,
/// the slice's bound and `bound` bytes written a byte the batches wrote.
fn aged(rows: usize, batches: usize, seed: Seed, bound: f64) -> Result<String, String> {
    aged_past(0, rows, batches, seed, bound)
}

/// An aged store whose run-file list passes to list pages past `slot` files (zero for the
/// slot's 138), and whose open files, spares and newest files the slot lists.
fn aged_past(
    slot: usize,
    rows: usize,
    batches: usize,
    seed: Seed,
    bound: f64,
) -> Result<String, String> {
    use exact_store_api::{Batch, Bound, Durability, Operation, Range, Store};
    let dir = tempfile::tempdir().unwrap();
    let case = Case {
        rows,
        mixed: false,
        scattered: false,
        reverse: false,
    };
    let (run, _, _) = parts_in(case, seed, dir.path(), COUNTED);
    let directory = NativeDirectory::new(1, Default::default())
        .with_families(families())
        .with_seed(seed)
        .with_slot(slot);
    let mut h = directory.open(dir.path(), 3).unwrap();
    let prefix = [b'C', 1, 0, 0, 0, 7, 1];
    let end = [b'C', 1, 0, 0, 0, 7, 2];
    let mut keys = Vec::new();
    let range = Range {
        lo: Bound::Included(&prefix[..]),
        hi: Bound::Excluded(&end[..]),
        limit: usize::MAX,
        reverse: false,
    };
    h.range(range, &mut |k, _| {
        keys.push(k.to_vec());
        true
    })
    .unwrap();
    h.take_io();
    let started = Instant::now();
    let (mut random, mut written, mut body, mut peak) = (0x1172_0264_u64, 0, 0, 0);
    let mut next = || {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        random
    };
    let live = run.live_bytes as u64;
    let mut worst = 0f64;
    for batch in 0..batches {
        let mut ops = Vec::new();
        let mut touched = std::collections::BTreeSet::new();
        for op in 0..300u64 {
            let at = (next() % keys.len() as u64) as usize;
            if !touched.insert(keys[at].clone()) {
                continue;
            }
            let value = vec![(batch % 251) as u8; 200];
            match op % 3 {
                0 => {
                    let mut key = keys[at].clone();
                    key.extend((next() as u32).to_be_bytes());
                    if !touched.insert(key.clone()) {
                        continue;
                    }
                    body += value.len() as u64;
                    ops.push(Operation::Put(key.clone(), value));
                    keys.push(key);
                }
                1 => {
                    body += value.len() as u64;
                    ops.push(Operation::Put(keys[at].clone(), value));
                }
                _ => ops.push(Operation::Delete(keys.swap_remove(at))),
            }
        }
        h.commit(&Batch::new(ops).unwrap(), Durability::Strict)
            .map_err(|e| format!("{e:?}"))?;
        while h.maintain().map_err(|e| format!("{e:?}"))? {}
        written += h.take_io().write_bytes;
        if batch % 128 == 127 {
            let size = size(dir.path());
            peak = peak.max(size);
            worst = worst.max(size as f64 / live as f64);
        }
    }
    let counts = h.layout_counts();
    let tables = h.layout_tables().unwrap();
    let parts: usize = tables.iter().map(Vec::len).sum();
    let at_rest = size(dir.path());
    let ratio = written as f64 / body as f64;
    let reading = format!(
        "aged {rows} rows and {batches} batches: {ratio:.2} bytes written a byte the batches wrote, rest {:.3} of live (run files {} B over {} B referenced), at most {worst:.3} of live at every 128th batch, {parts} parts in {} runs, the largest publication {} B; {:?} run files, past the slot and list bytes written {:?}; cleaning wrote {} B in {} publications and emptied {} files; written by kind {:?}, by stream {:?}, dead by stream {:?}; {:?}",
        at_rest as f64 / live as f64,
        run_bytes(dir.path()),
        counts.files[1],
        tables.len(),
        counts.largest,
        counts.run_files,
        counts.list,
        counts.cleaned,
        counts.cleanings,
        counts.emptied,
        counts.written,
        counts.streams,
        counts.dead,
        started.elapsed(),
    );
    if slot != 0 && (counts.list[2] == 0 || counts.run_files[0] <= slot as u64) {
        return Err(format!(
            "{reading}: the run-file list did not pass the slot"
        ));
    }
    rest(dir.path(), &counts).map_err(|e| format!("{reading}: {e}"))?;
    if counts.largest > SLICE {
        return Err(format!("{reading}: a publication wrote more than 4 MiB"));
    }
    if ratio > bound {
        return Err(format!("{reading}: more than {bound} bytes a byte"));
    }
    Ok(reading)
}

#[test]
#[ignore = "an aged store of 64,000 rows, hourly"]
fn an_aged_store_at_64_000_rows_rests_within_its_bound() {
    println!("{}", aged(64_000, 1_024, Seed::None, AGED).unwrap());
}

#[test]
#[ignore = "an aged store of 512,000 rows, hourly"]
fn an_aged_store_at_512_000_rows_rests_within_its_bound() {
    println!("{}", aged(512_000, 1_024, Seed::None, 25.0).unwrap());
}

#[test]
#[ignore = "an aged store of 512,000 rows, hourly"]
fn an_aged_store_at_512_000_rows_past_a_slot_of_eight_files_rests_within_its_bound() {
    let reading = aged_past(8, 512_000, 1_024, Seed::None, 25.0).unwrap();
    println!("{reading}");
}

#[test]
#[ignore = "an aged store of 512,000 rows, hourly"]
fn seeded_store_past_a_slot_of_eight_files_without_cleaning_is_refused_at_rest() {
    let refusal = aged_past(8, 512_000, 1_024, Seed::NoCleaning, 25.0).unwrap_err();
    assert!(refusal.contains("at rest over"), "{refusal}");
    println!("{refusal}");
}

#[test]
#[ignore = "an aged store of 64,000 rows, hourly"]
fn seeded_cleaning_of_the_densest_file_is_refused() {
    let refusal = aged(64_000, 1_024, Seed::DensestFirst, AGED).unwrap_err();
    println!("{refusal}");
}

#[test]
#[ignore = "an aged store of 64,000 rows, hourly"]
fn seeded_store_without_cleaning_is_refused_at_rest() {
    let refusal = aged(64_000, 1_024, Seed::NoCleaning, AGED).unwrap_err();
    assert!(refusal.contains("at rest over"), "{refusal}");
    println!("{refusal}");
}

/// The most an aged store of 64,000 rows writes a byte its batches wrote: its reading on
/// the counted pace, 12.33, and a third more. At 512,000 rows the reading is 22.08 and the
/// bound 25.
const AGED: f64 = 16.0;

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

/// The input boundaries that make a first-sync layout. Maintenance drains between
/// groups of source pages, then leaves a fixed tail in the live log.
#[derive(Clone, Copy, Debug)]
struct Checkpoint {
    pages_per_flush: usize,
    tail_rows: usize,
    compact_through: Option<usize>,
    edit_after: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
enum FirstSync {
    Paced(Pace),
    Fixed(Checkpoint),
}

fn make_checkpoint(case: Case, dir: &Path, checkpoint: Checkpoint) -> usize {
    use super::{sync_data::GRANT, sync_reopen, sync_store::SessionStore, sync_work::Work};
    use crate::fixture::*;
    use exact_collection_api::{DeltaEdit, Durability};
    use exact_store_web::Options;

    // A flush is owed even for a short group. The replacement opens with default options.
    let options = Options {
        freeze_bytes: 1,
        ..Default::default()
    };
    let directory = |options| NativeDirectory::new(1, options).with_families(families());
    let mut engine = sync_run::setup(directory(options).create(dir, 1, 1).unwrap());
    engine.store().schedule_maintenance();
    let reopen = |options| {
        let handle = directory(options).open(dir, 1).unwrap();
        let engine = exact_collection::Engine::new(&SCHEMA, SessionStore::new(handle)).unwrap();
        engine.store().schedule_maintenance();
        engine
    };

    let mut ledger = sync_reopen::Ledger::default();
    let mut edits = 0;
    let mut pages = 0usize;
    let mut pending = 0;
    let flushed = case.rows - checkpoint.tail_rows;
    while ledger.cursor < case.rows {
        let count = match pages {
            0 => case.chunk() - 2,
            1 => 1,
            _ => case.chunk(),
        };
        pages += 1;
        let rows = case.next(ledger.cursor, count);
        let durability = if pages.is_multiple_of(10) {
            Durability::Strict
        } else {
            Durability::Relaxed
        };
        let input = sync_run::capture(&mut engine, case, &ledger, rows.clone(), durability, GRANT);
        sync_run::accepted(engine.source_grant(GRANT).apply(&input));
        ledger.accept_page(rows);
        pending += 1;

        if checkpoint.edit_after == Some(ledger.cursor) {
            let input = batch(ledger.head + 1, [delta(DeltaEdit::Put(case.row(0, true)))]);
            sync_run::accepted(engine.source_grant(GRANT).apply(&input));
            ledger.head += 1;
            edits += 1;
        }
        if ledger.cursor == flushed {
            engine.store().take();
            let mut work = Work::default();
            sync_run::hole(&mut engine, &mut ledger, &mut work);
            while sync_run::reclaim(&mut engine, &mut ledger, &mut work) {}
        }
        let compact = checkpoint.compact_through == Some(ledger.cursor);
        if compact
            || ledger.cursor == flushed
            || (ledger.cursor < flushed && pending == checkpoint.pages_per_flush)
        {
            while engine.store().debt() {}
            pending = 0;
        }
        if compact {
            // During fixture construction, put all existing runs at the same level so
            // that draining maintenance builds one older run through this input boundary.
            drop(engine);
            engine = reopen(Options {
                level_bytes: 1,
                ..options
            });
            while engine.store().debt() {}
            drop(engine);
            engine = reopen(options);
        }
    }
    engine.store().barrier();
    assert_eq!(sync_reopen::resume(&engine, &ledger).unwrap(), case.rows);
    edits
}

/// What 64 consecutive page replaces wrote, in MB: the first, right after the sync, and the
/// mean and worst of the 64 after it; the runs the first sync rested with, and the reading.
struct Replaced {
    first: f64,
    mean: f64,
    worst: f64,
    runs: usize,
    /// The bytes the worst page merged into the oldest run.
    oldest: u64,
    reading: String,
}

/// Page replaces after a first sync (§4), at the store. Each rewrites the bodies of
/// 1,000 consecutive ids in one strict batch and runs its maintenance out. The first
/// page is replaced with the sync's last rows still in the log.
fn replaces(rows: usize, seed: Seed, format1: bool, first_sync: FirstSync) -> Replaced {
    use exact_store_api::{Batch, Bound, Durability, Operation, Range, Store};
    let dir = tempfile::tempdir().unwrap();
    let case = Case {
        rows,
        mixed: false,
        scattered: false,
        reverse: false,
    };
    let directory = NativeDirectory::new(1, Options::default())
        .with_families(families())
        .with_seed(seed);
    let (mut runs, mut edits) = (0, 0);
    let mut store: Box<dyn FnMut(Option<&Batch>) -> u64> = if format1 {
        format1_in(case, dir.path(), &std::cell::Cell::new(0));
        let mut h = Directory::default().open(dir.path(), 2).unwrap();
        h.take_io();
        Box::new(move |batch| step(&mut h, batch))
    } else {
        let mut h = match first_sync {
            FirstSync::Paced(pace) => {
                let (run, _, opened) = parts_in(case, seed, dir.path(), pace);
                (runs, edits) = (opened.tables.len(), run.edits);
                directory.open(dir.path(), 3).unwrap()
            }
            FirstSync::Fixed(checkpoint) => {
                edits = make_checkpoint(case, dir.path(), checkpoint);
                let mut h = directory.open(dir.path(), 3).unwrap();
                runs = h.layout_tables().unwrap().len();
                h
            }
        };
        h.take_io();
        Box::new(move |batch| {
            let written = step(&mut h, batch);
            let counts = h.layout_counts();
            LARGEST.with(|l| l.set(l.get().max(counts.largest)));
            SHORT.with(|l| l.set(l.get().max(counts.short)));
            COUNTS.with(|c| c.set(counts));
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
    thread_local!(static COUNTS: std::cell::Cell<Counts> = std::cell::Cell::new(Counts::default()));
    thread_local!(static LARGEST: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });
    thread_local!(static BODIES: std::cell::RefCell<Vec<(Vec<u8>, Vec<u8>)>> = Default::default());
    store(None);
    let bodies = BODIES.with(|b| std::mem::take(&mut *b.borrow_mut()));
    assert_eq!(bodies.len(), rows, "{first_sync:?}");
    let started = Instant::now();
    let (mut pages, mut worst_page) = (Vec::new(), (0.0, [0; 4], [0; 5], 0));
    for page in 0..65 {
        let before = COUNTS.with(std::cell::Cell::get);
        let first = (bodies.len() / 4 + page * 1_000) % (bodies.len() - 1_000);
        let ops = bodies[first..first + 1_000].iter().map(|(k, v)| {
            let mut v = v.clone();
            let at = v.len() - 1;
            v[at] ^= 0x5a;
            Operation::Put(k.clone(), v)
        });
        let written = store(Some(&Batch::new(ops).unwrap())) as f64 / 1e6;
        let after = COUNTS.with(std::cell::Cell::get);
        if page > 0 && written > worst_page.0 {
            let jobs = std::array::from_fn(|i| after.jobs[i] - before.jobs[i]);
            let by = std::array::from_fn(|i| after.written[i] - before.written[i]);
            worst_page = (written, jobs, by, after.cleaned - before.cleaned);
        }
        pages.push(written);
    }
    let largest = largest();
    let short = SHORT.with(std::cell::Cell::take);
    let (first, rest) = (pages[0], &pages[1..]);
    let mean = rest.iter().sum::<f64>() / rest.len() as f64;
    let worst = rest.iter().copied().fold(0.0, f64::max);
    let reading = format!(
        "{} page replaces after {rows} rows ({first_sync:?}, {edits} edits, resting with {runs} runs): first {first:.3} MB, 64 consecutive mean {mean:.3} and worst {worst:.6} MB (jobs {:?} and bytes {:?} by flush, join, level, oldest and tables, cleaning {} B), the largest publication {largest} B, {short} short parts written, {:?}",
        if format1 { "format 1" } else { "parts" },
        worst_page.1,
        worst_page.2,
        worst_page.3,
        started.elapsed()
    );
    assert!(format1 || largest <= SLICE, "{reading}");
    let counts = COUNTS.with(std::cell::Cell::take);
    let held = self::rest(dir.path(), &counts);
    assert!(format1 || held.is_ok(), "{reading}: {held:?}");
    // The floor on real parts (§2.3): every part a job writes but one a family meets it.
    let floorless = seed == Seed::NoFloor;
    assert!(format1 || floorless || short == 0, "{reading}");
    Replaced {
        first,
        mean,
        worst,
        runs,
        oldest: worst_page.2[3],
        reading,
    }
}

/// A first-sync layout and the write limits for 64 consecutive page replaces.
struct RestState {
    checkpoint: Checkpoint,
    runs: usize,
    mean: f64,
    worst: f64,
    why: &'static str,
}

const TWO_RUNS: Checkpoint = Checkpoint {
    pages_per_flush: 3,
    tail_rows: 1,
    compact_through: Some(502_999),
    edit_after: Some(510_999),
};

/// The 2 MiB default concentrates more flush work in one page. The three higher
/// peaks hold their readings plus a twentieth (LLP 1172.026.004.002.002 §4).
const REST_STATES: [RestState; 4] = [
    RestState {
        checkpoint: TWO_RUNS,
        runs: 2,
        mean: 0.9,
        // The flush doubles to 2,220,790 B of parts beside a 224,651 B join.
        worst: 2.865337 * 1.05,
        why: "two runs with the edit in the newer run",
    },
    RestState {
        checkpoint: Checkpoint {
            pages_per_flush: 3,
            tail_rows: 2_001,
            compact_through: Some(509_999),
            edit_after: None,
        },
        runs: 1,
        mean: 0.9,
        // A later flush takes the tail and writes 2,330,017 B of parts.
        worst: 2.729433 * 1.05,
        why: "one run with a 2,001-row log tail",
    },
    RestState {
        checkpoint: Checkpoint {
            pages_per_flush: 2,
            tail_rows: 1_001,
            compact_through: None,
            edit_after: None,
        },
        runs: 4,
        mean: 1.08,
        worst: 19.9,
        why: "four runs with a merge into the oldest run",
    },
    RestState {
        checkpoint: Checkpoint {
            edit_after: Some(512_000),
            ..TWO_RUNS
        },
        runs: 2,
        mean: 0.9,
        // The flush doubles to 2,220,790 B of parts and the join adds 60,625 B.
        worst: 6.277657 * 1.05,
        why: "two runs with the edit in the live log",
    },
];

fn worst_page_within(worst: f64, ceiling: f64) -> Result<(), String> {
    if worst <= ceiling {
        Ok(())
    } else {
        Err(format!("worst page {worst:.6} MB over {ceiling:.6} MB"))
    }
}

#[test]
fn page_replace_limits_refuse_ten_percent_excess() {
    for state in &REST_STATES {
        let refusal = worst_page_within(state.worst * 1.10, state.worst).unwrap_err();
        println!("{}: {refusal}", state.why);
    }
}

#[test]
#[ignore = "page replaces at 512,000 rows, hourly"]
fn page_replaces_at_512_000_rows() {
    let read = std::thread::scope(|s| {
        let threads: Vec<_> = REST_STATES
            .iter()
            .map(|state| {
                s.spawn(|| {
                    replaces(
                        512_000,
                        Seed::None,
                        false,
                        FirstSync::Fixed(state.checkpoint),
                    )
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Vec<_>>()
    });
    let mut failures = Vec::new();
    for (state, r) in REST_STATES.iter().zip(&read) {
        println!("{}: {}", state.why, r.reading);
        let four = state.runs > 3;
        if r.runs != state.runs || r.first > 1.8 || r.mean > state.mean {
            failures.push(format!(
                "{}: {} runs at rest where {} are stated, or past first 1.8 or mean {} MB",
                state.why, r.runs, state.runs, state.mean
            ));
        }
        if let Err(refusal) = worst_page_within(r.worst, state.worst) {
            failures.push(format!("{}: {refusal}", state.why));
        }
        if four && r.oldest == 0 {
            failures.push(format!(
                "{}: the worst page merged nothing into the oldest run",
                state.why
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The same worst-page limit must refuse a join that rewrites the gap between edits.
#[test]
#[ignore = "page replaces at 512,000 rows, hourly"]
fn seeded_no_gap_cut_fails_the_consecutive_pages() {
    let r = replaces(512_000, Seed::NoGapCut, false, FirstSync::Fixed(TWO_RUNS));
    println!("{}", r.reading);
    let refusal = worst_page_within(r.worst, REST_STATES[0].worst).unwrap_err();
    println!("{refusal}");
}

#[test]
#[ignore = "page replaces at 64,000 rows, hourly"]
fn page_replaces_at_64_000_rows() {
    println!(
        "{}",
        replaces(64_000, Seed::None, false, FirstSync::Paced(COUNTED)).reading
    );
}

#[test]
#[ignore = "page replaces at EXACT_PARTS_ROWS rows beside format 1, from each of EXACT_PARTS_SLICES"]
fn page_replace_readings() {
    let rows = std::env::var("EXACT_PARTS_ROWS").map_or(64_000, |r| r.parse().unwrap());
    let slices = std::env::var("EXACT_PARTS_SLICES").unwrap_or_else(|_| "1".into());
    for slices in slices.split(',') {
        let slices = slices.parse().unwrap_or(usize::MAX);
        let r = replaces(
            rows,
            Seed::None,
            false,
            FirstSync::Paced(Pace::Counted { slices }),
        );
        println!("{}", r.reading);
    }
    println!(
        "{}",
        replaces(rows, Seed::None, true, FirstSync::Paced(Pace::Wall)).reading
    );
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

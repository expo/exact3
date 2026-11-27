use super::{
    sync_clock::Input,
    sync_data::Case,
    sync_meter::{Calls, Metered},
    sync_run::{self, Pace, Run},
};
use exact_store_api::{
    Batch, Durability, Operation, Range, Refusal, Space, Store, StoreDirectory, Value,
};
use exact_store_file_host::{Directory, Handle, NativeDirectory};
use exact_store_sqlite::{Sqlite, SqliteDirectory};
use std::{
    cell::{Cell, RefCell},
    fs,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

#[allow(dead_code)]
#[derive(Clone, Copy, Default)]
struct Io {
    calls: u64,
    bytes: u64,
    wal_calls: u64,
    wal_bytes: u64,
}

#[allow(dead_code)]
#[path = "../../../file-host/tests/comparison/vfs.rs"]
mod vfs;

const CASE: &str = "EXACT_COLLECTION_FIRST_SYNC_CASE";

#[derive(Default)]
struct SqliteCalls {
    largest: (&'static str, Duration, vfs::WalWork),
    maintenance: Vec<Duration>,
    peak_wal: u64,
    commit_checkpoints: usize,
    max_units: usize,
    wal_sync: Duration,
    database_sync: Duration,
}

struct MeasuredSqlite<'a> {
    store: Sqlite,
    meter: &'a vfs::Meter,
    calls: &'a RefCell<SqliteCalls>,
    measuring: &'a Cell<bool>,
    seed: Option<(&'a str, &'a rusqlite::Connection)>,
}

impl MeasuredSqlite<'_> {
    fn record(&self, name: &'static str, start: Instant) {
        let duration = start.elapsed();
        let work = self.meter.take_wal_work();
        if !self.measuring.get() {
            return;
        }
        let mut calls = self.calls.borrow_mut();
        calls.peak_wal = calls.peak_wal.max(work.peak_bytes);
        calls.wal_sync = calls.wal_sync.max(work.wal_sync);
        calls.database_sync = calls.database_sync.max(work.database_sync);
        if duration > calls.largest.1 {
            calls.largest = (name, duration, work);
        }
        if name == "maintenance" {
            calls.maintenance.push(duration);
            calls.max_units = calls.max_units.max(work.checkpoints);
        }
        if name.ends_with("commit") {
            calls.commit_checkpoints += work.checkpoints;
        }
    }
}

impl Store for MeasuredSqlite<'_> {
    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        let start = Instant::now();
        let value = self.store.get(key);
        self.record("get", start);
        value
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        let start = Instant::now();
        let values = self.store.get_many(keys);
        self.record("get_many", start);
        values
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        let start = Instant::now();
        let result = self.store.range(range, visit);
        self.record("range", start);
        result
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        let start = Instant::now();
        if let Some(("admission", db)) = self.seed {
            if self.measuring.get() && durability == Durability::Strict {
                seed_checkpoint(db, "PRAGMA wal_checkpoint(TRUNCATE)");
            }
        }
        let result = self.store.commit(batch, durability);
        let name = match durability {
            Durability::Strict => "strict commit",
            Durability::Relaxed => "relaxed commit",
        };
        self.record(name, start);
        result
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        let start = Instant::now();
        let result = if let Some(("drain", db)) = self.seed {
            seed_checkpoint(db, "PRAGMA wal_checkpoint(PASSIVE)");
            seed_checkpoint(db, "PRAGMA wal_checkpoint(TRUNCATE)");
            Ok(false)
        } else {
            self.store.maintain()
        };
        self.record("maintenance", start);
        result
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.store.space()
    }
}

fn seed_checkpoint(db: &rusqlite::Connection, sql: &str) {
    let busy: i64 = db.query_row(sql, [], |row| row.get(0)).unwrap();
    assert_eq!(busy, 0, "seed checkpoint was busy");
}

fn sqlite(case: Case, chunk: usize, dir: &Path, seed: Option<&str>) -> (Run<Calls>, SqliteCalls) {
    let meter = vfs::Meter::new();
    let calls = RefCell::new(SqliteCalls::default());
    let measuring = Cell::new(false);
    let seed = seed.map(|name| {
        // Open the test connection after creation and keep it off the close checkpoint path.
        drop(SqliteDirectory::open_exclusive(dir, 1).unwrap());
        let db = rusqlite::Connection::open(dir.join("store.sqlite")).unwrap();
        db.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            true,
        )
        .unwrap();
        (name, db)
    });
    let io = |_: &MeasuredSqlite<'_>| meter.take();
    let result = sync_run::run_with_chunk(
        case,
        chunk,
        || {
            let store = SqliteDirectory::open_exclusive(dir, 1).unwrap();
            meter.take_wal_work();
            Metered::new(
                MeasuredSqlite {
                    store,
                    meter: &meter,
                    calls: &calls,
                    measuring: &measuring,
                    seed: seed.as_ref().map(|(name, db)| (*name, db)),
                },
                &io,
                false,
            )
        },
        |store| {
            measuring.set(!measuring.get());
            store.take()
        },
    );
    (result, calls.into_inner())
}

fn narrow_chunk(case: Case) -> usize {
    if case.mixed {
        32
    } else {
        64
    }
}

fn check_sqlite_calls(calls: &SqliteCalls, frames: u64) -> Result<(), &'static str> {
    if calls.commit_checkpoints != 0 {
        return Err("a commit acquired the checkpoint lock");
    }
    if calls.max_units > 1 {
        return Err("a maintenance call ran more than one checkpoint");
    }
    if calls.peak_wal > 32 + frames * (4096 + 24) {
        return Err("first sync exceeded its WAL frame bound");
    }
    Ok(())
}

#[test]
#[ignore = "counted release first sync on real files"]
fn first_sync_sqlite_checkpoint_law() {
    let admission = Err("a commit acquired the checkpoint lock");
    let drain = Err("a maintenance call ran more than one checkpoint");
    let extent = Err("first sync exceeded its WAL frame bound");
    for (rows, mixed, reverse, wide, frames, seed, refusal) in [
        (8_000, false, false, true, 4_096, None, Ok(())),
        (64_000, false, false, true, 4_096, None, Ok(())),
        (8_000, false, false, false, 512, None, Ok(())),
        (64_000, false, false, false, 512, None, Ok(())),
        (8_000, false, true, false, 512, None, Ok(())),
        (64_000, false, true, false, 512, None, Ok(())),
        (3_000, true, false, false, 512, None, Ok(())),
        (24_000, true, false, false, 512, None, Ok(())),
        (
            8_000,
            false,
            false,
            true,
            4_096,
            Some("admission"),
            admission,
        ),
        (8_000, false, false, true, 4_096, Some("drain"), drain),
        (8_000, false, false, true, 512, None, extent),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let case = Case {
            rows,
            mixed,
            scattered: true,
            reverse,
        };
        let chunk = if wide {
            case.chunk()
        } else {
            narrow_chunk(case)
        };
        let (run, calls) = sqlite(case, chunk, dir.path(), seed);
        let result = check_sqlite_calls(&calls, frames);
        println!("{} in {:?}, {chunk} rows per page: {} commit checkpoints, {} checkpoints per slice max, {} WAL bytes, {result:?}", case.label(), run.rest, calls.commit_checkpoints, calls.max_units, calls.peak_wal);
        assert_eq!(result, refusal);
    }
}

fn cut_before_checkpoint(durability: Durability) -> Result<(), &'static str> {
    const FILE: &str = "store.sqlite";
    const WAL: &str = "store.sqlite-wal";
    let disk = tempfile::tempdir().unwrap();
    let recovered = tempfile::tempdir().unwrap();
    let meter = vfs::Meter::new();
    drop(SqliteDirectory::open_exclusive(disk.path(), 1).unwrap());
    fs::copy(disk.path().join(FILE), recovered.path().join(FILE)).unwrap();

    let mut store = SqliteDirectory::open_exclusive(disk.path(), 1).unwrap();
    let write = |store: &mut Sqlite, key, mode| {
        let batch = Batch::new([Operation::Put(vec![key], vec![key; 8_192])]).unwrap();
        meter.take_wal_work();
        store.commit(&batch, mode).unwrap();
        let work = meter.take_wal_work();
        assert_eq!(work.checkpoints, 0);
        work
    };
    let prior = write(&mut store, 1, Durability::Strict);
    assert_eq!(prior.synced_bytes, prior.peak_bytes);
    assert!(prior.synced_bytes > 32);
    let ack = write(&mut store, 2, durability);
    let tail = write(&mut store, 3, Durability::Relaxed);
    let durable = prior.synced_bytes.max(ack.synced_bytes) as usize;
    assert_eq!(tail.synced_bytes, 0);
    let wal = fs::read(disk.path().join(WAL)).unwrap();
    assert!(wal.len() > durable);
    // Rebuild the WAL index from the prefix that reached a successful sync.
    fs::write(recovered.path().join(WAL), &wal[..durable]).unwrap();
    drop(store);

    let mut store = SqliteDirectory::open_exclusive(recovered.path(), 1).unwrap();
    assert_eq!(store.get(&[1]).unwrap(), Some(vec![1; 8_192]));
    assert_eq!(store.get(&[3]).unwrap(), None);
    if store.get(&[2]).unwrap() != Some(vec![2; 8_192]) {
        return Err("acknowledged edit was lost before checkpoint");
    }
    assert!(!store.maintain().unwrap());
    assert_eq!(store.get(&[2]).unwrap(), Some(vec![2; 8_192]));
    Ok(())
}

#[test]
#[ignore = "release power-loss replay using the real WAL sync boundary"]
fn first_sync_sqlite_cut_before_checkpoint() {
    assert_eq!(cut_before_checkpoint(Durability::Strict), Ok(()));
    let reason = cut_before_checkpoint(Durability::Relaxed).unwrap_err();
    assert_eq!(reason, "acknowledged edit was lost before checkpoint");
    println!("seeded unsynced acknowledgement: {reason}");
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}

#[allow(dead_code)]
fn milliseconds(start: Instant) -> f64 {
    ms(start.elapsed())
}

fn percentiles(mut samples: Vec<Duration>) -> [f64; 4] {
    samples.sort_unstable();
    let n = samples.len();
    assert!(n != 0);
    let median = (ms(samples[(n - 1) / 2]) + ms(samples[n / 2])) / 2.0;
    [
        median,
        ms(samples[(n * 95).div_ceil(100) - 1]),
        ms(samples[(n * 99).div_ceil(100) - 1]),
        ms(samples[n - 1]),
    ]
}

fn report(case: Case, backend: &str, pass: &str, chunk: usize, run: Run<Calls>) {
    let mut label = case.label();
    if chunk != case.chunk() {
        label.push_str(&format!("-p{chunk}"));
    }
    let work = &run.work;
    println!(
        "TOTAL,{label},{backend},{pass},{:.6},{:.6},{:.2},{:.5},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{:.6},{:.6},{:.6},{:.6}",
        ms(run.barrier), ms(run.rest), case.rows as f64 / run.rest.as_secs_f64(),
        run.io.total.write_bytes as f64 / run.input_bytes as f64,
        run.input_bytes, run.live_bytes, run.io.total.write_bytes, run.io.total.read_calls, run.io.total.read_bytes,
        run.min_packet, run.max_packet, run.bulk,
        work.actual.seeks, work.limit.seeks, work.actual.returned, work.limit.returned,
        work.actual.submitted, work.limit.submitted,
        work.commits, work.barriers, work.maintenance, work.receipts,
        ms(run.source), ms(run.apply), ms(run.store.commit), ms(run.store.maintenance),
    );
    if backend == "native" {
        println!(
            "PAGE,{label},{backend},{pass},{},{},{},{}",
            run.bulk, run.io.page_barriers, run.io.page_renames, run.io.page_directory_syncs
        );
    }
    let longest = run.io.longest;
    let io = longest.io;
    println!(
        "CALL,{label},{backend},{pass},{},{:.6},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
        longest.name,
        ms(longest.elapsed),
        io.read_calls,
        io.read_bytes,
        io.write_calls,
        io.write_bytes,
        io.sync_calls,
        io.renames,
        io.directory_syncs,
        run.io.total.sync_calls,
        run.io.total.renames,
        run.io.total.directory_syncs,
        run.io.total.maintenance_slices,
        run.max_record,
        run.held_pages,
        run.most_slices,
        run.slice_bound
    );
    println!(
        "POINT,{label},{backend},{pass},{},{},{}",
        work.point_max.seeks, work.point_max.returned, work.point_max.submitted
    );
    for input in [Input::Edit, Input::Demand] {
        let selected: Vec<_> = run
            .samples
            .iter()
            .filter(|sample| sample.due.input == input)
            .collect();
        let n = selected.len();
        let [median, p95, p99, max] =
            percentiles(selected.iter().map(|sample| sample.latency).collect());
        let waited = selected
            .iter()
            .filter(|sample| sample.issued > sample.due.at + Duration::from_millis(1))
            .count();
        println!("LATENCY,{label},{backend},{pass},{input:?},{n},{median:.6},{p95:.6},{p99:.6},{max:.6},{waited}");
        for &(measure, rank) in &[("p95", (n * 95).div_ceil(100) - 1), ("max", n - 1)] {
            let mut ordered = selected.clone();
            ordered.sort_by_key(|sample| sample.latency);
            let sample = ordered[rank];
            if sample.latency <= Duration::from_millis(50) {
                continue;
            }
            let due = run.started + sample.due.at;
            let reply = run.started + sample.replied;
            let blocker = run
                .io
                .slow
                .iter()
                .filter_map(|call| {
                    let start = call.started.unwrap();
                    let overlap = (start + call.elapsed)
                        .min(reply)
                        .saturating_duration_since(due.max(start));
                    (!overlap.is_zero()).then_some((overlap, call))
                })
                .max_by_key(|&(overlap, _)| overlap);
            if let Some((overlap, call)) = blocker {
                println!(
                    "WAIT,{label},{backend},{pass},{input:?},{measure},{},{:.6},{:.6},{},{},{}",
                    call.name,
                    ms(overlap),
                    ms(call.elapsed),
                    call.io.sync_calls,
                    call.io.renames,
                    call.io.directory_syncs
                );
            } else {
                println!("WAIT,{label},{backend},{pass},{input:?},{measure},queue");
            }
        }
        for sample in selected {
            println!(
                "SAMPLE,{label},{backend},{pass},{input:?},{:.6},{:.6},{:.6}",
                ms(sample.due.at),
                ms(sample.issued),
                ms(sample.replied)
            );
        }
    }
}

#[test]
#[ignore = "launched in a fresh process by first_sync_readings"]
fn first_sync_reading_child() {
    let case = std::env::var(CASE).expect("run first_sync_readings to select a reading");
    let fields: Vec<_> = case.split(',').collect();
    let ([backend, rows, shape, keys, direction, pass], page) = fields.split_at(6) else {
        panic!("expected backend, rows, shape, key order, direction and pass")
    };
    let (backend, pass) = (*backend, *pass);
    let case = Case {
        rows: rows.parse().unwrap(),
        mixed: shape.parse().unwrap(),
        scattered: keys.parse().unwrap(),
        reverse: direction.parse().unwrap(),
    };
    let default_chunk = if backend == "sqlite-narrow" {
        narrow_chunk(case)
    } else {
        case.chunk()
    };
    let chunk = page.first().map_or(default_chunk, |n| n.parse().unwrap());
    let dir = tempfile::tempdir().unwrap();
    let run = match backend {
        "files" => {
            let directory = Directory::default();
            sync_run::run_queued(
                case,
                chunk,
                || {
                    Metered::new(
                        directory.open(dir.path(), 1).unwrap(),
                        &Handle::take_io,
                        false,
                    )
                },
                Metered::take,
                None,
            )
        }
        "native" => native(case, chunk, Pace::Wall, false),
        "sqlite" | "sqlite-narrow" => {
            let (result, calls) = sqlite(case, chunk, dir.path(), None);
            let SqliteCalls {
                largest: (name, elapsed, largest),
                maintenance,
                peak_wal,
                commit_checkpoints,
                max_units,
                wal_sync,
                database_sync,
            } = calls;
            let n = maintenance.len();
            let [_, _, p99, max] = percentiles(maintenance);
            println!("SQLITE,{},{pass},{name},{:.6},{},{:.6},{:.6},{n},{p99:.6},{max:.6},{peak_wal},{commit_checkpoints},{max_units},{:.6},{:.6}", case.label(), ms(elapsed), largest.checkpoints, ms(largest.wal_sync), ms(largest.database_sync), ms(wal_sync), ms(database_sync));
            Ok(result)
        }
        _ => panic!("unknown first sync backend {backend}"),
    };
    let run = run.expect("native page remained busy after its flush");
    report(case, backend, pass, chunk, run);
}

fn native_worker<'a>() -> sync_run::NativeWorker<Metered<'a, Handle>> {
    sync_run::NativeWorker {
        held: |s, bytes, entries| s.inner.commit_held(bytes, entries),
        accepted_page: Metered::accepted_page,
        // A refused page recorded its need for log room, which an ordinary slice owes.
        flush_log: |s| s.flush_log(<Handle as exact_store_api::Store>::maintain),
        slice_bound: |s| s.inner.held_slice_bound(),
    }
}

fn native(
    case: Case,
    chunk: usize,
    pace: Pace,
    seed_commit_slice: bool,
) -> Result<Run<Calls>, sync_run::BusyAtRest> {
    let dir = tempfile::tempdir().unwrap();
    let directory =
        NativeDirectory::new(1, Default::default()).with_families(super::sync_parts::families());
    drop(directory.create(dir.path(), 1, 1).unwrap());
    sync_run::run_paced(
        case,
        chunk,
        || {
            Metered::new(
                directory.open(dir.path(), 1).unwrap(),
                &Handle::take_io,
                true,
            )
            .seed_commit_slice(seed_commit_slice)
        },
        Metered::take,
        Some(native_worker()),
        pace,
    )
}

#[test]
#[ignore = "count every engine slice of three native fills on real files"]
fn counted_native_first_sync() {
    for (rows, mixed, chunk) in [
        (3_000, true, 480),
        (8_000, false, 1_000),
        (24_000, true, 480),
    ] {
        let case = Case {
            rows,
            mixed,
            scattered: true,
            reverse: false,
        };
        // Service a held page when it needs room. This puts the control under
        // log pressure as well as the mixed fills.
        let run = native(case, chunk, Pace::Counted { slices: 0 }, false).unwrap();
        assert!(run.held_pages > 0 && run.most_slices > 0);
        assert!(run.most_slices <= run.slice_bound);
        assert_eq!(run.io.total.maintenance_slices, run.work.maintenance as u64);
        println!(
            "{rows} rows, {} held pages, 0 inline slices, {} worker slices, at most {} per held page (bound {}), maintenance {:?}, elapsed {:?}",
            run.held_pages, run.work.maintenance, run.most_slices, run.slice_bound, run.store.maintenance, run.started.elapsed()
        );
    }
}

#[test]
#[ignore = "run beside the counted release first sync"]
#[should_panic(expected = "relaxed ran an unexpected number of native slices")]
fn counted_native_first_sync_refuses_a_slice_in_commit() {
    let case = Case {
        rows: 3_000,
        mixed: true,
        scattered: true,
        reverse: false,
    };
    native(case, 480, Pace::Counted { slices: 0 }, true).unwrap();
}

#[test]
#[ignore = "release reverse-edit counts on the native worker"]
fn native_reverse_edit_passes_a_held_page() {
    for (rows, seed, expected) in [
        (3_000, false, Ok(())),
        (24_000, false, Ok(())),
        (
            3_000,
            true,
            Err("held reverse edit ran a maintenance slice"),
        ),
    ] {
        let case = Case {
            rows,
            mixed: true,
            scattered: true,
            reverse: true,
        };
        let dir = tempfile::tempdir().unwrap();
        let directory = NativeDirectory::new(1, Default::default());
        let store = Metered::new(
            directory.create(dir.path(), 1, 1).unwrap(),
            &Handle::take_io,
            true,
        );
        let result = sync_run::reverse_edit_while_bulk_waits(case, store, native_worker(), seed);
        println!("{rows} rows, reverse edit: {result:?}");
        assert_eq!(result, expected);
    }
}

#[test]
#[ignore = "native replay-edge histories on real files"]
fn native_first_sync_replay_edge() {
    for (rows, chunk) in [(3_000, 370), (3_000, 480), (24_000, 370)] {
        for scattered in [false, true] {
            for reverse in [false, true] {
                let case = Case {
                    rows,
                    mixed: true,
                    scattered,
                    reverse,
                };
                replay_edge(case, chunk, false);
            }
        }
    }
}

fn replay_edge(case: Case, chunk: usize, seed_commit_slice: bool) {
    // Leave service to held pages so the log-room edge is exercised on every machine.
    let run = native(case, chunk, Pace::Counted { slices: 0 }, seed_commit_slice).unwrap();
    assert!(
        run.held_pages > 0 && run.most_slices > 0,
        "replay edge held no page for log room"
    );
    assert!(run.most_slices <= run.slice_bound);
    assert_eq!(run.io.total.maintenance_slices, run.work.maintenance as u64);
    println!(
        "{} rows/page {chunk}, {} record bytes, {} held pages, {} worker slices, {}/{} max/bound, maintenance {:?}, elapsed {:?}",
        case.label(), run.max_record, run.held_pages, run.work.maintenance, run.most_slices,
        run.slice_bound, run.store.maintenance, run.started.elapsed()
    );
}

#[test]
#[ignore = "run beside the native replay edge"]
#[should_panic(expected = "relaxed ran an unexpected number of native slices")]
fn native_first_sync_replay_edge_refuses_a_slice_in_commit() {
    replay_edge(
        Case {
            rows: 3_000,
            mixed: true,
            scattered: false,
            reverse: false,
        },
        370,
        true,
    );
}

fn peak_bytes(report: &str) -> Option<u64> {
    if cfg!(target_os = "macos") {
        report.lines().find_map(|line| {
            let (value, _) = line.trim().split_once("  maximum resident set size")?;
            value.trim().parse().ok()
        })
    } else {
        report.lines().find_map(|line| {
            let (_, value) = line
                .trim()
                .split_once("Maximum resident set size (kbytes):")?;
            Some(value.trim().parse::<u64>().ok()? * 1024)
        })
    }
}

pub(super) fn read(case: Case, backend: &str, pass: usize, chunk: usize) -> Result<(), String> {
    let label = case.label();
    let selection = format!(
        "{backend},{},{},{},{},{pass},{chunk}",
        case.rows, case.mixed, case.scattered, case.reverse
    );
    let flag = if cfg!(target_os = "macos") {
        "-l"
    } else {
        "-v"
    };
    let result = Command::new("/usr/bin/time")
        .arg(flag)
        .arg(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "sync_reading::first_sync_reading_child",
            "--ignored",
            "--nocapture",
        ])
        .env(CASE, selection)
        .output()
        .unwrap();
    let stderr = String::from_utf8(result.stderr).unwrap();
    let stdout = String::from_utf8(result.stdout).unwrap();
    if !result.status.success() {
        return Err(format!(
            "{label},{backend},{pass}: {}\n{stdout}{stderr}",
            result.status
        ));
    }
    let rss = peak_bytes(&stderr).ok_or_else(|| format!("no peak resident memory: {stderr}"))?;
    for line in stdout.lines().filter(|line| {
        line.starts_with("TOTAL,")
            || line.starts_with("SQLITE,")
            || line.starts_with("CALL,")
            || line.starts_with("PAGE,")
            || line.starts_with("POINT,")
            || line.starts_with("LATENCY,")
            || line.starts_with("SAMPLE,")
            || line.starts_with("WAIT,")
    }) {
        println!("{line}");
    }
    assert!(stdout.lines().any(|line| line.starts_with("TOTAL,")));
    println!("RSS,{label},{backend},{pass},{rss}");
    Ok(())
}

fn readings(sizes: &[(usize, bool)], passes: usize) {
    let mut failures = Vec::new();
    for pass in 0..passes {
        let order = if pass % 2 == 0 {
            ["files", "sqlite", "native"]
        } else {
            ["native", "sqlite", "files"]
        };
        for &(rows, mixed) in sizes {
            for scattered in [false, true] {
                for reverse in [false, true] {
                    let case = Case {
                        rows,
                        mixed,
                        scattered,
                        reverse,
                    };
                    for backend in order {
                        if let Err(error) = read(case, backend, pass + 1, case.chunk()) {
                            eprintln!("{error}");
                            failures.push(error);
                        }
                    }
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} first-sync readings failed",
        failures.len()
    );
}

#[test]
#[ignore = "hourly large first-sync readings"]
fn first_sync_hourly() {
    readings(
        &[
            (64_000, false),
            (512_000, false),
            (3_000, true),
            (24_000, true),
        ],
        1,
    );
    native_reverse_edit_passes_a_held_page();
    first_sync_sqlite_checkpoint_law();
    first_sync_sqlite_cut_before_checkpoint();
}

#[test]
#[ignore = "three alternating release runs of every first-sync case"]
fn first_sync_readings() {
    readings(
        &[
            (1_000, false),
            (8_000, false),
            (64_000, false),
            (512_000, false),
            (3_000, true),
            (24_000, true),
        ],
        3,
    );
}

use super::{
    collection,
    session::{Request, Session},
    vfs, FileIo,
};
use exact_store_api::{Batch, Bound, Durability, Operation, Range, Refusal, Store, StoreDirectory};
use exact_store_file_host::{Directory, Handle, NativeDirectory};
use exact_store_sqlite::SqliteDirectory;
use std::{
    cell::{Cell, RefCell},
    fs,
    hint::black_box,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{self, Command},
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub(super) struct Reading<'a> {
    pub backend: &'a str,
    pub shape: &'a str,
    run: usize,
    json: bool,
    collection_evicted: bool,
}

impl Reading<'_> {
    pub fn row(self, phase: &str, start: Instant, io: FileIo, a: u64, b: u64) {
        self.elapsed_row(phase, start.elapsed(), io, a, b);
    }

    fn elapsed_row(self, phase: &str, elapsed: Duration, io: FileIo, a: u64, b: u64) {
        let ms = elapsed.as_secs_f64() * 1_000.0;
        if self.json {
            let phase = if phase == "cold-50" && !self.collection_evicted {
                "open-50-unverified-cache"
            } else {
                phase
            };
            self.samples(phase, &[elapsed.as_nanos().try_into().unwrap()], io, a, b);
            return;
        }
        #[cfg(feature = "profile-reads")]
        if self.backend == "files" && matches!(phase, "gets" | "gathers" | "forward" | "reverse") {
            let reading = exact_store_web::observe::finish();
            println!(
                "PROFILE,{},{phase},{},{},{:?},{:?}",
                self.shape, reading.runs, reading.merged_runs, reading.nanos, reading.spans
            );
        }
        println!(
            "ROW,{},{},{},{phase},{ms:.6},{},{},{},{},{},{a},{b}",
            self.backend,
            self.shape,
            self.run,
            io.read_calls,
            io.read_bytes,
            io.write_calls,
            io.write_bytes,
            io.sync_calls
        );
        if matches!(phase, "fill" | "scattered-fill") {
            let rows_per_second = b as f64 / elapsed.as_secs_f64();
            let writes_per_input_byte = io.write_bytes as f64 / a as f64;
            println!(
                "ROW,{},{},{},fill-rates,{ms:.6},{rows_per_second:.6},{writes_per_input_byte:.6}",
                self.backend, self.shape, self.run
            );
        }
    }

    fn opening(self, index: usize, elapsed: Duration, mut io: FileIo) {
        // An exclusive open of an existing SQLite store calls the host's
        // directory sync once, outside the SQLite VFS meter.
        if self.backend == "sqlite" {
            io.directory_syncs = 1;
        }
        self.elapsed_row("open-cost", elapsed, io, io.directory_syncs, index as u64);
    }

    pub fn resting(self, (allocated, apparent): (u64, u64), live: u64) {
        assert!(live > 0, "rest ratio needs live store bytes");
        let ratio = apparent as f64 / live as f64;
        let allocated_ratio = allocated as f64 / live as f64;
        let (backend, shape, run) = (self.backend, self.shape, self.run);
        if self.json {
            println!(
                r#"{{"kind":"store","backend":"{backend}","shape":"{shape}","session":{run},"phase":"disk-rest","ns":[],"io":[0,0,0,0,0],"a":{allocated},"b":{apparent},"live_bytes":{live},"rest_ratio":{ratio:.6},"allocated_ratio":{allocated_ratio:.6}}}"#
            );
        } else {
            println!("ROW,{backend},{shape},{run},disk-rest,0,0,0,0,0,0,{allocated},{apparent},{live},{ratio:.6},{allocated_ratio:.6}");
        }
    }
}

pub(super) const BACKENDS: [&str; 3] = ["files", "native", "sqlite"];

#[derive(Clone, Copy)]
pub(super) struct Shape {
    pub rows: u32,
    pub mixed: bool,
}

impl Shape {
    pub fn chunk(self) -> usize {
        if self.mixed {
            350
        } else {
            1_000
        }
    }

    pub fn payload(self) -> u64 {
        if self.mixed {
            let rows = u64::from(self.rows);
            rows.div_ceil(2) * 104 + (rows / 2) * (16 * 1024 + 4)
        } else {
            204 * u64::from(self.rows)
        }
    }
}

pub(super) fn shape(label: &str) -> Shape {
    match label {
        "mixed" => Shape {
            rows: 24_000,
            mixed: true,
        },
        label if label.starts_with("mixed-") => Shape {
            rows: label["mixed-".len()..].parse().unwrap(),
            mixed: true,
        },
        _ => Shape {
            rows: label.parse().unwrap(),
            mixed: false,
        },
    }
}

fn value(shape: Shape, id: u32) -> Vec<u8> {
    let len = match (shape.mixed, id % 2) {
        (false, _) => 200,
        (true, 0) => 100,
        (true, _) => 16 * 1024,
    };
    vec![(id % 251) as u8; len]
}

pub(super) fn put(shape: Shape, id: u32) -> Operation {
    Operation::Put(id.to_be_bytes().into(), value(shape, id))
}

pub(super) fn change(shape: Shape, id: u32, revision: u32) -> Operation {
    let mut bytes = value(shape, id);
    let tail = bytes.len() - 4;
    bytes[tail..].copy_from_slice(&revision.to_be_bytes());
    Operation::Put(id.to_be_bytes().into(), bytes)
}

pub(super) fn durability(i: usize) -> Durability {
    if (i + 1).is_multiple_of(10) {
        Durability::Strict
    } else {
        Durability::Relaxed
    }
}

pub(super) fn drain(store: &mut impl Store) {
    for _ in 0..1_000_000 {
        if !store.maintain().unwrap() {
            return;
        }
    }
    panic!("maintenance did not settle");
}

pub(super) fn files(path: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(path).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            files.extend(self::files(&entry.path()));
        } else {
            assert!(kind.is_file(), "expected a store file: {:?}", entry.path());
            files.push(entry.path());
        }
    }
    files
}

pub(super) fn disk(path: &Path) -> (u64, u64) {
    files(path)
        .into_iter()
        .map(|file| file.metadata().unwrap())
        .fold((0, 0), |(allocated, apparent), file| {
            (allocated + 512 * file.blocks(), apparent + file.len())
        })
}

fn live_bytes(store: &impl Store) -> u64 {
    let mut live = 0;
    store
        .range(
            Range {
                lo: Bound::Unbounded,
                hi: Bound::Unbounded,
                limit: usize::MAX,
                reverse: false,
            },
            &mut |key, value| {
                live += (key.len() + value.len()) as u64;
                true
            },
        )
        .unwrap();
    live
}

pub(super) fn resident() -> (u64, u64) {
    let pid = process::id().to_string();
    let rss = Command::new("ps")
        .args(["-p", &pid, "-o", "rss="])
        .output()
        .unwrap();
    assert!(rss.status.success());
    let rss: u64 = String::from_utf8(rss.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    #[cfg(target_os = "macos")]
    let threads = {
        let found = Command::new("ps")
            .args(["-M", "-p", &pid, "-o", "pid="])
            .output()
            .unwrap();
        assert!(found.status.success());
        String::from_utf8(found.stdout)
            .unwrap()
            .lines()
            .skip(1)
            .count() as u64
    };
    #[cfg(not(target_os = "macos"))]
    let threads = fs::read_dir("/proc/self/task").unwrap().count() as u64;
    (rss * 1024, threads)
}

fn memory(reading: Reading<'_>, label: &str) {
    let (rss, threads) = resident();
    reading.row(label, Instant::now(), FileIo::default(), rss, threads);
}

fn cold<S: Store>(reading: Reading<'_>, store: &Session<'_, S>, opened: (Duration, FileIo)) {
    let (elapsed, mut io) = opened;
    memory(reading, "rss-open");
    let start = Instant::now();
    let id = shape(reading.shape).rows / 2;
    assert_eq!(
        store.get(&id.to_be_bytes()).unwrap(),
        Some(value(shape(reading.shape), id))
    );
    elapsed_sum(
        reading,
        "open-first",
        elapsed + start.elapsed(),
        {
            count_io(&mut io, store.take());
            io
        },
        0,
    );
}

fn fill<S: Store>(reading: Reading<'_>, store: &mut Session<'_, S>, path: &Path) {
    let shape = shape(reading.shape);
    let chunk = shape.chunk();
    let start = Instant::now();
    for (i, at) in (0..shape.rows).step_by(chunk).enumerate() {
        let edits =
            Batch::new((at..shape.rows.min(at + chunk as u32)).map(|id| put(shape, id))).unwrap();
        store.commit_timed(&edits, durability(i));
    }
    store.commit_timed(&Batch::default(), Durability::Strict);
    drain(store);
    reading.row(
        "fill",
        start,
        store.take(),
        shape.payload(),
        shape.rows as u64,
    );
    reading.resting(disk(path), shape.payload());
    if !reading.json {
        memory(reading, "rss-fill");
    }
}

pub(super) fn count_io(total: &mut FileIo, io: FileIo) {
    total.read_calls += io.read_calls;
    total.read_bytes += io.read_bytes;
    total.write_calls += io.write_calls;
    total.write_bytes += io.write_bytes;
    total.sync_calls += io.sync_calls;
    total.directory_syncs += io.directory_syncs;
    total.renames += io.renames;
    total.maintenance_slices += io.maintenance_slices;
}

fn start_read(_reading: Reading<'_>, take: impl Fn() -> FileIo) -> Instant {
    take();
    #[cfg(feature = "profile-reads")]
    if _reading.backend == "files" {
        exact_store_web::observe::start();
    }
    Instant::now()
}

const READS: [(&str, u32, usize); 7] = [
    ("gets", 10_000, 1),
    ("gathers", 100, 64),
    ("forward", 100, 1_000),
    ("reverse", 100, 1_000),
    ("reverse-one", 100, 1),
    ("first-50", 1, 50),
    ("absent", 10_000, 1),
];

#[cfg(feature = "profile-reads")]
const SHORT_READS: [(&str, u32, usize); 2] =
    [("short-forward", 100, 16), ("short-reverse", 100, 16)];

fn query(store: &impl Store, shape: Shape, phase: &str, n: u32, limit: usize) {
    let id = |n: u32| n.wrapping_mul(2_654_435_761) % shape.rows;
    match phase {
        "gets" => {
            let key = id(n);
            let found = store.get(&key.to_be_bytes()).unwrap().unwrap();
            assert_eq!(found[0], (key % 251) as u8);
            black_box(found);
        }
        "absent" => assert!(store
            .get(&(shape.rows + id(n)).to_be_bytes())
            .unwrap()
            .is_none()),
        "gathers" => {
            let keys: Vec<_> = (0..limit as u32)
                .map(|i| id(n * limit as u32 + i).to_be_bytes())
                .collect();
            let keys: Vec<_> = keys.iter().map(|key| key.as_slice()).collect();
            let found = store.get_many(&keys).unwrap();
            assert_eq!(found.len(), limit);
            assert!(found.iter().all(Option::is_some));
            black_box(found);
        }
        "forward" | "reverse" | "reverse-one" | "first-50" | "short-forward" | "short-reverse" => {
            let first = id(n).min(shape.rows - 1_000);
            let last = first + 999;
            let reverse = matches!(phase, "reverse" | "reverse-one" | "short-reverse");
            let mut rows = 0;
            store
                .range(
                    Range {
                        lo: Bound::Included(&first.to_be_bytes()),
                        hi: Bound::Included(&last.to_be_bytes()),
                        limit,
                        reverse,
                    },
                    &mut |key, bytes| {
                        let expected = if reverse { last - rows } else { first + rows };
                        assert_eq!(key, expected.to_be_bytes());
                        assert_eq!(bytes[0], (expected % 251) as u8);
                        black_box(bytes);
                        rows += 1;
                        true
                    },
                )
                .unwrap();
            assert_eq!(rows as usize, limit);
        }
        _ => unreachable!("unknown read phase: {phase}"),
    }
}

#[cfg(feature = "profile-reads")]
fn probe_read<S: Store>(
    reading: Reading<'_>,
    state: &str,
    store: &S,
    take: impl Fn(&S) -> FileIo,
    (phase, count, limit): (&str, u32, usize),
    opened: Option<(Instant, FileIo)>,
) {
    let shape = shape(reading.shape);
    let query = |n| query(store, shape, phase, n, limit);
    if state == "settled" {
        (0..count).for_each(query);
    }
    if opened.is_none() {
        take(store);
    }
    let times: Vec<_> = (0..count)
        .map(|n| {
            let start = opened.map_or_else(Instant::now, |(start, _)| start);
            query(n);
            super::nanos(start)
        })
        .collect();
    let mut io = take(store);
    if let Some((_, open_io)) = opened {
        count_io(&mut io, open_io);
    }
    let phase = format!("{state}-{phase}");
    let runs = if reading.backend == "files" {
        exact_store_web::observe::start();
        (0..count).for_each(query);
        let profile = exact_store_web::observe::finish();
        let Reading { shape, run, .. } = reading;
        println!(
            r#"{{"kind":"read-profile","shape":"{shape}","session":{run},"phase":"{phase}","ns":{:?},"spans":{:?}}}"#,
            profile.nanos, profile.spans
        );
        profile.runs
    } else {
        0
    };
    reading.samples(&phase, &times, io, runs, limit as u64);
}

fn reads(reading: Reading<'_>, store: &impl Store, take: impl Fn() -> FileIo) {
    for (phase, count, limit) in READS.into_iter().take(4) {
        let start = start_read(reading, &take);
        let shape = shape(reading.shape);
        for n in 0..count {
            query(store, shape, phase, n, limit);
        }
        reading.row(phase, start, take(), count as u64 * limit as u64, 0);
    }
}

fn elapsed_sum(
    reading: Reading<'_>,
    name: &str,
    elapsed: std::time::Duration,
    take: FileIo,
    count: u64,
) {
    reading.elapsed_row(name, elapsed, take, count, 0);
}

fn writes<S: Store>(reading: Reading<'_>, store: &mut Session<'_, S>, path: &Path) {
    let shape = shape(reading.shape);
    for (phase, mode, width, n, first) in [
        ("strict", Durability::Strict, 1, 200, 0),
        ("relaxed", Durability::Relaxed, 1, 2_000, 10_000),
        ("strict-100", Durability::Strict, 100, 100, 0),
    ] {
        if width > 1 && !reading.json {
            break;
        }
        store.take();
        let times: Vec<_> = (0..n)
            .map(|n| {
                let batch =
                    Batch::new((0..width).map(|i| {
                        change(shape, ((n * width + i) * 7_919) % shape.rows, first + n + 1)
                    }))
                    .unwrap();
                store.commit_timed(&batch, mode).as_nanos() as u64
            })
            .collect();
        if reading.json {
            reading.samples(phase, &times, store.take(), width.into(), 0);
        } else {
            let elapsed = std::time::Duration::from_nanos(times.into_iter().sum());
            elapsed_sum(reading, phase, elapsed, store.take(), n as u64);
            store.commit_timed(&Batch::default(), Durability::Strict);
            drain(store);
        }
    }
    if reading.json {
        return;
    }

    let step = if shape.mixed { 2 } else { 1 };
    let edits = Batch::new((0..1_000).map(|id| change(shape, id * step, 20_001))).unwrap();
    store.take();
    let start = Instant::now();
    store.commit_timed(&edits, Durability::Strict);
    reading.row("put-1000", start, store.take(), 1_000, 0);
    drain(store);
    store.take();
    let start = Instant::now();
    for first in (0..shape.rows).step_by(2_000) {
        let edits = Batch::new(
            (first..(first + 2_000).min(shape.rows))
                .filter(|id| id % 4 < 2)
                .map(|id| Operation::Delete(id.to_be_bytes().into())),
        )
        .unwrap();
        store.commit_timed(&edits, Durability::Relaxed);
    }
    store.commit_timed(&Batch::default(), Durability::Strict);
    let (allocated, apparent) = disk(path);
    reading.row(
        "delete-before-maintain",
        start,
        store.take(),
        allocated,
        apparent,
    );
    let start = Instant::now();
    drain(store);
    let (allocated, apparent) = disk(path);
    reading.row(
        "delete-after-maintain",
        start,
        store.take(),
        allocated,
        apparent,
    );
    assert_eq!(store.get(&0_u32.to_be_bytes()).unwrap(), None);
    assert_eq!(store.get(&2_u32.to_be_bytes()).unwrap().unwrap()[0], 2);
    if reading.backend == "sqlite" {
        let start = Instant::now();
        let db = rusqlite::Connection::open(path.join("store.sqlite")).unwrap();
        let (busy, _, _): (u32, u32, u32) = db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap();
        assert_eq!(busy, 0);
        drop(db);
        let (allocated, apparent) = disk(path);
        reading.row(
            "delete-after-truncate",
            start,
            store.take(),
            allocated,
            apparent,
        );
    }
}

fn collection_work<'a, S: Store + 'a>(
    reading: Reading<'_>,
    open: impl Fn(&Path) -> (Session<'a, S>, (Duration, FileIo)),
    path: &Path,
) {
    let bytes = disk(path);
    let (store, _) = open(path);
    reading.resting(bytes, live_bytes(&store));
    drop(store);
    #[cfg(feature = "profile-reads")]
    let snapshot = reading
        .json
        .then(|| super::cache::snapshot(path, "collection first 50"))
        .flatten();
    #[cfg(feature = "profile-reads")]
    let reading = Reading {
        collection_evicted: snapshot.is_some(),
        ..reading
    };
    #[cfg(feature = "profile-reads")]
    let path = snapshot.as_ref().map_or(path, tempfile::TempDir::path);
    collection::run(reading, || open(path).0, Session::take);
}

fn byte_work<'a, S: Store + 'a>(
    reading: Reading<'_>,
    open: impl Fn(&Path) -> (Session<'a, S>, (Duration, FileIo)),
    path: &Path,
) {
    let (mut store, _) = open(path);
    if reading.shape == "collections" {
        collection::prepare(store);
        collection_work(reading, open, path);
        return;
    }
    fill(reading, &mut store, path);
    let meter = Session::take;
    #[cfg(feature = "profile-reads")]
    if reading.json {
        for leg in READS.into_iter().chain(SHORT_READS) {
            probe_read(reading, "settled", &store, meter, leg, None);
        }
        let profile =
            reading.backend == "files" && std::env::var_os("EXACT_STORE_WRITE_PROFILE").is_some();
        if profile {
            exact_store_web::observe::write::start(|_, _| {});
        }
        writes(reading, &mut store, path);
        if profile {
            exact_store_web::observe::write::driver("reads");
        }
        for leg in READS.into_iter().chain(SHORT_READS) {
            probe_read(reading, "written", &store, meter, leg, None);
        }
        // The preceding query's second pass counts consulted runs. Its file calls
        // belong to that query. The empty strict barrier belongs to the drain.
        meter(&store);
        if profile {
            exact_store_web::observe::write::driver("rest");
        }
        let start = Instant::now();
        store.commit_timed(&Batch::default(), Durability::Strict);
        drain(&mut store);
        let io = meter(&store);
        reading.row("edit-rest", start, io, 0, 0);
        if profile {
            super::write::finish_profile(io, Some("rest"));
        }
        drop(store);
        drop(open(path).0);
        for leg @ (phase, _, _) in READS.into_iter().chain(SHORT_READS) {
            let Some(snapshot) = super::cache::snapshot(path, phase) else {
                let unverified = format!("cold-unverified-{phase}");
                reading.samples(&unverified, &[], FileIo::default(), 0, 0);
                continue;
            };
            let (store, (elapsed, io)) = open(snapshot.path());
            probe_read(
                reading,
                "cold-start",
                &store,
                meter,
                leg,
                (phase == "first-50").then(|| (Instant::now() - elapsed, io)),
            );
        }
        return;
    }
    // The measured fresh process opens only after this writer closes.
    drop(store);
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "open",
            reading.backend,
            reading.shape,
            &reading.run.to_string(),
        ])
        .arg(path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    print!("{}", String::from_utf8(output.stdout).unwrap());
    let (allocated, apparent) = disk(path);
    reading.row(
        "disk-fill",
        Instant::now(),
        FileIo::default(),
        allocated,
        apparent,
    );
    let (mut store, _) = open(path);
    reads(reading, &store, || meter(&store));
    memory(reading, "rss-reads");
    writes(reading, &mut store, path);
}

pub(super) fn child(exe: &Path, mode: &str, backend: &str, shape: &str, run: usize, path: &Path) {
    let status = Command::new(exe)
        .args([mode, backend, shape, &run.to_string()])
        .arg(path)
        .status()
        .unwrap();
    assert!(
        status.success(),
        "{backend} {shape} {mode} run {run}: {status}"
    );
}

pub(super) fn copy_files(source: &Path, destination: &Path) {
    for path in files(source) {
        let copy = destination.join(path.strip_prefix(source).unwrap());
        fs::create_dir_all(copy.parent().unwrap()).unwrap();
        fs::copy(path, copy).unwrap();
    }
}

fn drive<S: Store>(
    mode: &str,
    reading: Reading<'_>,
    path: &Path,
    open: impl Fn(&Path) -> S,
    close: impl Fn(S) -> Result<(), Refusal>,
    take: impl Fn(&S) -> FileIo,
    pending: fn(&mut S, Request) -> Result<bool, Refusal>,
) {
    let retries = Cell::new(0);
    let openings = RefCell::new(Vec::new());
    let open = |path: &Path| {
        let start = Instant::now();
        let inner = open(path);
        let elapsed = start.elapsed();
        let store = Session::new(
            inner,
            &close,
            &take,
            pending,
            &retries,
            reading.backend == "native",
        );
        let io = store.take();
        openings.borrow_mut().push((elapsed, io));
        (store, (elapsed, io))
    };
    match mode {
        "open" => {
            let (store, opened) = open(path);
            cold(reading, &store, opened);
        }
        "byte" => byte_work(reading, open, path),
        #[cfg(feature = "profile-reads")]
        "probe" => byte_work(reading, open, path),
        #[cfg(feature = "profile-reads")]
        "probe-maintenance" => {
            super::maintenance::run(reading, open(path).0, path);
            drop(open(path).0);
        }
        "fill" => fill(reading, &mut open(path).0, path),
        mode if mode.starts_with("write-") => {
            let run =
                || super::write::run(reading.backend, mode, reading.shape, path, || open(path).0);
            #[cfg(feature = "profile-reads")]
            if std::env::var_os("EXACT_STORE_WRITE_MEMORY").is_some() {
                let ((), count, _) = super::allocations::measured(1, run);
                println!("ALLOC,{},{},{}", count.calls, count.bytes, count.peak);
            } else {
                run();
            }
            #[cfg(not(feature = "profile-reads"))]
            run();
        }
        "read" => {
            let (store, _) = open(path);
            reads(reading, &store, || store.take());
            memory(reading, "rss-reads");
        }
        "collection" => collection_work(reading, open, path),
        "collection-fill" => collection::prepare(open(path).0),
        _ => panic!("unknown comparison phase {mode}"),
    }
    for (index, (time, io)) in openings.into_inner().into_iter().enumerate() {
        reading.opening(index, time, io);
    }
    reading.row(
        "busy-retries",
        Instant::now(),
        FileIo::default(),
        retries.get(),
        0,
    );
}

fn new_store(path: &Path) -> bool {
    match fs::read_dir(path) {
        Ok(mut entries) => entries.next().is_none(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(error) => panic!("cannot inspect store directory: {error}"),
    }
}

pub(super) fn dispatch(mode: &str, backend: &str, shape: &str, run: usize, path: &Path) {
    let reading = Reading {
        backend,
        shape,
        run,
        json: matches!(mode, "probe" | "probe-maintenance"),
        collection_evicted: false,
    };
    let setup = (matches!(
        mode,
        "byte" | "probe" | "probe-maintenance" | "fill" | "collection-fill"
    ) || mode.starts_with("write-"))
        && new_store(path);
    match backend {
        "files" => {
            let directory = Directory::default();
            let open = |path: &Path| directory.open(path, 1).unwrap();
            let close = |store| directory.close(store);
            if setup {
                close(open(path)).unwrap();
            }
            drive(
                mode,
                reading,
                path,
                open,
                close,
                Handle::take_io,
                |store, _| store.maintain(),
            );
        }
        "native" => {
            let directory = NativeDirectory::new(1, Default::default());
            if setup {
                directory
                    .close(directory.create(path, 1, 1).unwrap())
                    .unwrap();
            }
            drive(
                mode,
                reading,
                path,
                |path| directory.open(path, 1).unwrap(),
                |store| directory.close(store),
                Handle::take_io,
                |store, (bytes, entries)| {
                    if store.commit_held(0, 0) && store.commit_held(bytes, entries) {
                        store.maintain()
                    } else {
                        store.maintain_for_commit()
                    }
                },
            );
        }
        "sqlite" => {
            let vfs = vfs::Meter::new();
            let open = |path: &Path| SqliteDirectory::open_exclusive(path, 1).unwrap();
            let close = |store| {
                let answer = SqliteDirectory.close(store);
                vfs.take();
                answer
            };
            if setup {
                close(open(path)).unwrap();
            }
            drive(
                mode,
                reading,
                path,
                open,
                close,
                |_| vfs.take(),
                |store, _| store.maintain(),
            );
        }
        _ => panic!("unknown comparison backend {backend}: use files, native or sqlite"),
    }
}

pub fn run() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [mode] if mode == "read-law" => super::ratios::run(),
        [mode] if mode == "retry-law" => super::session::retry_law(),
        [mode, backend, shape, run, path] if mode != "compare" =>
            dispatch(mode, backend, shape, run.parse().unwrap(), Path::new(path)),
        [command, runs, shapes @ ..] if command == "compare" => {
            let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
            let root = tempfile::tempdir_in(target).unwrap();
            let exe = std::env::current_exe().unwrap();
            let runs: usize = runs.parse().unwrap();
            assert!(
                runs > 0 && !shapes.is_empty(),
                "compare needs a run count and a workload"
            );
            super::session::retry_law();
            for run in 0..runs {
                let mut order = BACKENDS;
                order.rotate_left(run % BACKENDS.len());
                for label in shapes {
                    for backend in order {
                        let path = root.path().join(format!("{backend}-{label}-{run}"));
                        if label == "collections" {
                            let base = root.path().join(format!("base-{backend}"));
                            if !base.exists() {
                                child(&exe, "collection-fill", backend, label, run, &base);
                            }
                            fs::create_dir(&path).unwrap();
                            copy_files(&base, &path);
                            child(&exe, "collection", backend, label, run, &path);
                        } else {
                            child(&exe, "byte", backend, label, run, &path);
                        }
                        fs::remove_dir_all(path).unwrap();
                    }
                }
            }
        }
        options
            if options
                .iter()
                .all(|arg| arg == "--nocapture" || arg.starts_with("--test-threads=")) => {}
        _ => panic!("usage: compare <runs> <1000|64000|512000|mixed-3000|mixed|collections>... or read-law or retry-law"),
    }
}

impl Reading<'_> {
    pub fn samples(self, phase: &str, times: &[u64], io: FileIo, a: u64, b: u64) {
        let (backend, shape, run) = (self.backend, self.shape, self.run);
        let io = [
            io.read_calls,
            io.read_bytes,
            io.write_calls,
            io.write_bytes,
            io.sync_calls,
        ];
        let details = match phase {
            "open-cost" => format!(
                r#", "ms":{:.6},"write_calls":{},"write_bytes":{},"barriers":{},"directory_syncs":{a},"open_index":{b}"#,
                times[0] as f64 / 1e6,
                io[2],
                io[3],
                io[4]
            ),
            "fill" | "scattered-fill" => format!(
                r#", "rows_per_second":{:.6},"writes_per_input_byte":{:.6}"#,
                b as f64 * 1e9 / times[0] as f64,
                io[3] as f64 / a as f64
            ),
            "busy-retries" => format!(r#", "retries":{a}"#),
            _ => String::new(),
        };
        println!(
            r#"{{"kind":"store","backend":"{backend}","shape":"{shape}","session":{run},"phase":"{phase}","ns":{times:?},"io":{io:?},"a":{a},"b":{b}{details}}}"#
        );
    }
}

//! Real-file write workloads, one fresh process per reading.

use super::{
    session::Session,
    split::{Batches, STRICT_BATCHES, STRICT_WIDTH},
    values::{EditKind, Revisions, Row},
    workload, FileIo,
};
use exact_store_api::{Batch, Durability, Store};
use std::{path::Path, time::Instant};

fn row(shape: workload::Shape, id: u32) -> Row {
    shape.row(id).stamped_fill(0)
}

struct Phase {
    start: Instant,
    edits: EditKind,
    input: usize,
    calls: Vec<u64>,
    drain: Vec<u64>,
    strict: Option<Batches>,
    #[cfg(feature = "profile-reads")]
    profile: bool,
}

impl Phase {
    fn new(edits: EditKind) -> Self {
        Self {
            start: Instant::now(),
            edits,
            input: 0,
            calls: Vec::new(),
            drain: Vec::new(),
            strict: None,
            #[cfg(feature = "profile-reads")]
            profile: false,
        }
    }

    fn commit(&mut self, store: &mut Session<'_, impl Store>, batch: Batch, mode: Durability) {
        #[cfg(feature = "profile-reads")]
        for (key, value) in batch.entries().filter(|_| self.profile) {
            profile::input(key, value.unwrap(), self.edits);
        }
        self.input += batch
            .entries()
            .map(|(k, v)| k.len() + v.unwrap().len())
            .sum::<usize>();
        let elapsed = match &mut self.strict {
            Some(batches) if batch.entries().next().is_some() => {
                let work = store.commit_counted(&batch, mode);
                let reply = work.reply;
                batches.0.push(work);
                reply
            }
            _ => store.commit_timed(&batch, mode),
        };
        self.calls.push(elapsed.as_nanos() as u64);
    }

    fn settle(&mut self, store: &mut impl Store) {
        for _ in 0..1_000_000 {
            let start = Instant::now();
            let more = store.maintain().unwrap();
            self.drain.push(super::nanos(start));
            if !more {
                return;
            }
        }
        panic!("maintenance did not settle");
    }

    fn emit(mut self, name: &str, io: FileIo, disk: u64, wall: u64) {
        let kept = self.calls.len();
        let drain = self.drain.len();
        let settle: u64 = self.drain.iter().sum();
        self.calls.sort_unstable();
        let p = |pct: usize| {
            self.calls
                .get((pct * kept).div_ceil(100).saturating_sub(1))
                .copied()
                .unwrap_or(0)
        };
        let max_slice = self.drain.into_iter().max().unwrap_or(0);
        let [reads, read, writes, written, syncs] = [
            io.read_calls,
            io.read_bytes,
            io.write_calls,
            io.write_bytes,
            io.sync_calls,
        ];
        let edit = if name == "write-fill" {
            String::new()
        } else {
            format!(",edits={}", self.edits)
        };
        println!(
            "WRITE,{name},{kept},{drain},{},{wall},{settle},{},{},{},{max_slice},{reads},{read},{writes},{written},{syncs},{disk}{edit}",
            self.input,
            p(95),
            p(99),
            p(100),
        );
    }
}

pub(super) fn run<'a, S: Store + 'a>(
    backend: &str,
    mode: &str,
    label: &str,
    edits: EditKind,
    path: &Path,
    open: impl Fn() -> Session<'a, S>,
) -> Option<StrictIo> {
    let (label, scattered) = label
        .strip_suffix("-scattered")
        .map_or((label, false), |label| (label, true));
    let shape = workload::shape(label);
    let scatter = |at| (u64::from(at) * 7_919 % u64::from(shape.rows)) as u32;
    let mut check = None;
    let mut store = open();
    store.take();
    #[cfg(feature = "profile-reads")]
    let profile = backend == "files" && std::env::var_os("EXACT_STORE_WRITE_PROFILE").is_some();
    #[cfg(feature = "profile-reads")]
    if profile {
        exact_store_web::observe::write::start(match edits {
            EditKind::Stamp => profile::output_stamp,
            EditKind::Whole | EditKind::Resize => profile::output_replacement,
        });
    }
    let mut phase = Phase::new(edits);
    if mode == "write-strict" {
        phase.strict = Some(Default::default());
    }
    #[cfg(feature = "profile-reads")]
    {
        phase.profile = profile;
    }
    match mode {
        "write-fill" => {
            let width = if shape.mixed { 350 } else { 1_000 };
            for (n, at) in (0..shape.rows).step_by(width).enumerate() {
                let batch = Batch::new((at..shape.rows.min(at + width as u32)).map(|at| {
                    let id = if scattered { scatter(at) } else { at };
                    row(shape, id).put(None, EditKind::Stamp)
                }))
                .unwrap();
                phase.commit(&mut store, batch, workload::durability(n));
            }
            phase.commit(&mut store, Batch::default(), Durability::Strict);
        }
        "write-edit" | "write-page" => {
            // The single edit is to a large value in the mixed workload.
            let width = if mode == "write-edit" { 1 } else { 1_000 };
            let step = if shape.mixed && width > 1 { 2 } else { 1 };
            let first = shape.rows / 2 + u32::from(width == 1);
            let batch = Batch::new((0..width).map(|at| {
                let id = first + at * step;
                row(shape, id).put(Some(1), edits)
            }))
            .unwrap();
            phase.commit(&mut store, batch, Durability::Strict);
        }
        "write-relaxed" | "write-strict" => {
            let (width, count, durability) = if mode == "write-relaxed" {
                (1, 2_000, Durability::Relaxed)
            } else {
                (STRICT_WIDTH, STRICT_BATCHES, Durability::Strict)
            };
            let mut revisions = Revisions::new(edits, shape.rows);
            for n in 0..count {
                let batch = Batch::new((n * width..(n + 1) * width).map(|at| {
                    let id = scatter(at);
                    row(shape, id).put(Some(revisions.next(id, n + 1)), edits)
                }))
                .unwrap();
                phase.commit(&mut store, batch, durability);
            }
            phase.commit(&mut store, Batch::default(), Durability::Strict);
            if mode == "write-strict" {
                check = Some(revisions);
            }
        }
        _ => unreachable!("{mode}"),
    }
    #[cfg(feature = "profile-reads")]
    if profile {
        exact_store_web::observe::write::driver("rest");
    }
    phase.settle(&mut store);
    let io = store.take();
    let wall = super::nanos(phase.start);
    let (_, disk) = workload::disk(path);
    let mut total = io;
    let strict = phase.strict.take().map(|batches| {
        batches.check(backend, STRICT_BATCHES as usize);
        let (offer, batch_io) = batches.io();
        workload::count_io(&mut total, batch_io);
        println!(
            "STRICT-IO,{backend},{label},{edits},{STRICT_BATCHES},{},{},{},{},{wall}",
            offer.write_bytes,
            offer.sync_calls,
            total.write_bytes - offer.write_bytes,
            total.sync_calls - offer.sync_calls,
        );
        StrictIo { offer, batches }
    });
    phase.emit(mode, total, disk, wall);
    #[cfg(feature = "profile-reads")]
    if profile {
        finish_profile(total, None);
    }
    if let Some(revisions) = check {
        drop(store);
        let store = open();
        for id in 0..shape.rows {
            if let Some(revision) = revisions.get(id) {
                assert_eq!(
                    store.get(&id.to_be_bytes()).unwrap(),
                    Some(row(shape, id).value(Some(revision), edits)),
                    "{edits} edit of row {id} disagrees after reopen"
                );
            }
        }
    }
    strict
}

pub(super) struct StrictIo {
    pub offer: FileIo,
    pub batches: Batches,
}

#[cfg(feature = "profile-reads")]
pub(super) fn finish_profile(io: FileIo, driver: Option<&str>) {
    profile::finish(io, driver);
}

#[cfg(feature = "profile-reads")]
mod profile {
    use super::{EditKind, FileIo};
    use exact_store_web::observe::write::{self, Cause, Work};
    use std::{
        cell::RefCell,
        collections::{BTreeMap, HashMap},
        hash::{DefaultHasher, Hash, Hasher},
    };

    type Version = (u32, u64, usize, bool);
    thread_local! {
        static VERSIONS: RefCell<HashMap<Version, u32>> = RefCell::new(HashMap::new());
    }

    fn version(key: &[u8], value: &[u8], edits: EditKind) -> Version {
        let id = u32::from_be_bytes(key.try_into().unwrap());
        let (fingerprint, edited) = match edits {
            EditKind::Stamp => {
                let revision = u32::from_be_bytes(value[value.len() - 4..].try_into().unwrap());
                (u64::from(revision), revision != 0)
            }
            EditKind::Whole | EditKind::Resize => {
                let mut version = DefaultHasher::new();
                value.hash(&mut version);
                (version.finish(), value[0] != (id % 251) as u8)
            }
        };
        (id, fingerprint, value.len(), edited)
    }

    pub(super) fn input(key: &[u8], value: &[u8], edits: EditKind) {
        VERSIONS.with_borrow_mut(|rows| {
            assert!(rows.insert(version(key, value, edits), 0).is_none());
        });
    }

    fn output(key: &[u8], value: &[u8], edits: EditKind) {
        VERSIONS.with_borrow_mut(|rows| {
            *rows.entry(version(key, value, edits)).or_default() += 1;
        });
    }

    pub(super) fn output_stamp(key: &[u8], value: &[u8]) {
        output(key, value, EditKind::Stamp);
    }

    pub(super) fn output_replacement(key: &[u8], value: &[u8]) {
        output(key, value, EditKind::Whole);
    }

    fn check_io(read: Work, written: Work, sync: Work, io: FileIo) -> Result<(), &'static str> {
        if read.bytes != io.read_bytes {
            return Err("unaccounted read bytes");
        }
        if written.bytes != io.write_bytes {
            return Err("unaccounted written bytes");
        }
        if sync.calls != io.sync_calls {
            return Err("unaccounted sync");
        }
        Ok(())
    }

    pub(super) fn finish(io: FileIo, driver: Option<&str>) {
        let reading = write::finish();
        let work = driver.map_or(reading.work, |driver| reading.drivers[driver]);
        check_io(
            work[Cause::Read as usize],
            work[Cause::Write as usize],
            work[Cause::Sync as usize],
            io,
        )
        .expect("the profile must account for the native host's file calls");
        let [mut read, mut written, mut sync] =
            [Cause::Read, Cause::Write, Cause::Sync].map(|cause| work[cause as usize]);
        read.bytes ^= 1;
        assert_eq!(
            check_io(read, written, sync, io),
            Err("unaccounted read bytes")
        );
        read.bytes ^= 1;
        written.bytes ^= 1;
        assert_eq!(
            check_io(read, written, sync, io),
            Err("unaccounted written bytes")
        );
        written.bytes ^= 1;
        sync.calls ^= 1;
        assert_eq!(check_io(read, written, sync, io), Err("unaccounted sync"));
        println!("PROFILE CHECK read, write and sync omissions refused");
        println!("WORK {work:?}");
        for (driver, work) in reading.drivers {
            println!("DRIVER {driver} {work:?}");
        }
        for job in reading.jobs.values() {
            println!("JOB {job:?}");
        }
        VERSIONS.with_borrow(|rows| {
            let mut buckets = BTreeMap::new();
            for (&(_, _, size, edited), &depth) in rows {
                *buckets.entry((edited, size, depth)).or_insert(0) += 1;
            }
            for ((edited, size, depth), count) in buckets {
                println!("HIST {edited},{size},{depth},{count}");
            }
        });
    }
}

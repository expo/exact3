//! Real-file write workloads, one fresh process per reading.

use super::{session::Session, workload, FileIo};
use exact_store_api::{Batch, Durability, Operation, Store};
use std::{path::Path, time::Instant};

#[derive(Clone, Copy)]
struct Shape {
    rows: u32,
    mixed: bool,
    scattered: bool,
}

fn shape(label: &str) -> Shape {
    let (label, scattered) = label
        .strip_suffix("-scattered")
        .map_or((label, false), |label| (label, true));
    let workload::Shape { rows, mixed } = workload::shape(label);
    Shape {
        rows,
        mixed,
        scattered,
    }
}

impl Shape {
    fn put(self, at: u32, revision: u32) -> Operation {
        let key = if self.scattered {
            // Both workload sizes are coprime to 7,919. Reduce after multiplying.
            (u64::from(at) * 7_919 % u64::from(self.rows)) as u32
        } else {
            at
        };
        let bytes = match (self.mixed, key % 2) {
            (false, _) => 200,
            (true, 0) => 100,
            (true, _) => 16 * 1024,
        };
        let mut value = vec![(key % 251) as u8; bytes];
        value[bytes - 4..].copy_from_slice(&revision.to_be_bytes());
        Operation::Put(key.to_be_bytes().into(), value)
    }
}

struct Phase {
    start: Instant,
    input: usize,
    calls: Vec<u64>,
    drain: Vec<u64>,
    #[cfg(feature = "profile-reads")]
    profile: bool,
}

impl Phase {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            input: 0,
            calls: Vec::new(),
            drain: Vec::new(),
            #[cfg(feature = "profile-reads")]
            profile: false,
        }
    }

    fn commit(&mut self, store: &mut Session<'_, impl Store>, batch: Batch, mode: Durability) {
        #[cfg(feature = "profile-reads")]
        for (key, value) in batch.entries().filter(|_| self.profile) {
            profile::input(key, value.unwrap());
        }
        self.input += batch
            .entries()
            .map(|(k, v)| k.len() + v.unwrap().len())
            .sum::<usize>();
        let elapsed = store.commit_timed(&batch, mode);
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
        println!(
            "WRITE,{name},{kept},{drain},{},{wall},{settle},{},{},{},{max_slice},{reads},{read},{writes},{written},{syncs},{disk}",
            self.input, p(95), p(99), p(100),
        );
    }
}

pub(super) fn run<'a, S: Store + 'a>(
    _backend: &str,
    mode: &str,
    label: &str,
    path: &Path,
    open: impl Fn() -> Session<'a, S>,
) {
    let shape = shape(label);
    let mut store = open();
    store.take();
    #[cfg(feature = "profile-reads")]
    let profile = _backend == "files" && std::env::var_os("EXACT_STORE_WRITE_PROFILE").is_some();
    #[cfg(feature = "profile-reads")]
    if profile {
        exact_store_web::observe::write::start(profile::output);
    }
    let mut phase = Phase::new();
    #[cfg(feature = "profile-reads")]
    {
        phase.profile = profile;
    }
    match mode {
        "write-fill" => {
            let width = if shape.mixed { 350 } else { 1_000 };
            for (n, at) in (0..shape.rows).step_by(width).enumerate() {
                let batch =
                    Batch::new((at..shape.rows.min(at + width as u32)).map(|at| shape.put(at, 0)))
                        .unwrap();
                phase.commit(&mut store, batch, workload::durability(n));
            }
            phase.commit(&mut store, Batch::default(), Durability::Strict);
        }
        "write-edit" | "write-page" => {
            // The single edit is to a large value in the mixed workload.
            let width = if mode == "write-edit" { 1 } else { 1_000 };
            let page = Shape {
                scattered: false,
                ..shape
            };
            let small = shape.mixed && width > 1;
            let first = shape.rows / 2 + u32::from(width == 1);
            let step = if small { 2 } else { 1 };
            let batch = Batch::new((0..width).map(|at| page.put(first + at * step, 1))).unwrap();
            phase.commit(&mut store, batch, Durability::Strict);
        }
        "write-relaxed" | "write-strict" => {
            let (width, count, mode) = if mode == "write-relaxed" {
                (1, 2_000, Durability::Relaxed)
            } else {
                (100, 100, Durability::Strict)
            };
            for n in 0..count {
                let batch = Batch::new((n * width..(n + 1) * width).map(|at| {
                    Shape {
                        scattered: true,
                        ..shape
                    }
                    .put(at, n + 1)
                }))
                .unwrap();
                phase.commit(&mut store, batch, mode);
            }
            phase.commit(&mut store, Batch::default(), Durability::Strict);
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
    phase.emit(mode, io, disk, wall);
    #[cfg(feature = "profile-reads")]
    if profile {
        finish_profile(io, None);
    }
}

#[cfg(feature = "profile-reads")]
pub(super) fn finish_profile(io: FileIo, driver: Option<&str>) {
    profile::finish(io, driver);
}

#[cfg(feature = "profile-reads")]
mod profile {
    use super::FileIo;
    use exact_store_web::observe::write::{self, Cause, Work};
    use std::{
        cell::RefCell,
        collections::{BTreeMap, HashMap},
    };

    type Version = (u32, u32, usize);
    thread_local! {
        static VERSIONS: RefCell<HashMap<Version, u32>> = RefCell::new(HashMap::new());
    }

    fn version(key: &[u8], value: &[u8]) -> Version {
        (
            u32::from_be_bytes(key.try_into().unwrap()),
            u32::from_be_bytes(value[value.len() - 4..].try_into().unwrap()),
            value.len(),
        )
    }

    pub(super) fn input(key: &[u8], value: &[u8]) {
        VERSIONS.with_borrow_mut(|rows| {
            assert!(rows.insert(version(key, value), 0).is_none());
        });
    }

    pub(super) fn output(key: &[u8], value: &[u8]) {
        VERSIONS.with_borrow_mut(|rows| {
            *rows.entry(version(key, value)).or_default() += 1;
        });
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
            for (&(_, revision, size), &depth) in rows {
                *buckets.entry((revision != 0, size, depth)).or_insert(0) += 1;
            }
            for ((edited, size, depth), count) in buckets {
                println!("HIST {edited},{size},{depth},{count}");
            }
        });
    }
}

//! A native store of 500 run files under a soft descriptor limit of 64 (LLP
//! 1172.026.004.002.001 §1, item 5): it fills, reads every row and reopens, and the
//! descriptors it holds, counted by the host and by the kernel's listing, never pass the
//! ceiling. Each child sets its own process limit. This binary holds only the driver
//! and its child because a process started while other tests hold a lease keeps their
//! descriptors open until it replaces itself.
#![cfg(unix)]

use exact_store_api::{Batch, Bound, Durability, Operation, Range, Refusal, Store, StoreDirectory};
use exact_store_file_host::{DescriptorSeed, Handle, Io, NativeDirectory};
use exact_store_web::Options;
use std::collections::BTreeMap;

/// The run files' cap, the live and frozen logs, the slots and the lease.
const BETWEEN_CALLS: u64 = 32 + 4;

fn all() -> Range<'static> {
    Range {
        lo: Bound::Unbounded,
        hi: Bound::Unbounded,
        limit: usize::MAX,
        reverse: false,
    }
}

/// The descriptors the process holds, by the kernel's own listing of them.
fn process_descriptors() -> u64 {
    #[cfg(target_os = "linux")]
    let listing = "/proc/self/fd";
    #[cfg(not(target_os = "linux"))]
    let listing = "/dev/fd";
    match std::fs::read_dir(listing) {
        // The listing's own descriptor is among those it names.
        Ok(names) => names.count() as u64 - 1,
        // No place is left for the listing's descriptor: the process holds its limit.
        Err(e) if e.raw_os_error() == Some(rustix::io::Errno::MFILE.raw_os_error()) => {
            let limit = rustix::process::getrlimit(rustix::process::Resource::Nofile);
            limit.current.expect("a soft limit")
        }
        Err(e) => panic!("{listing}: {e}"),
    }
}

fn soft_limit(to: u64) {
    use rustix::process::{getrlimit, setrlimit, Resource, Rlimit};
    let maximum = getrlimit(Resource::Nofile).maximum;
    setrlimit(
        Resource::Nofile,
        Rlimit {
            current: Some(to),
            maximum,
        },
    )
    .unwrap();
}

/// A store on the scaled layout, where each flush's part opens a file of its own, and the
/// rows it holds.
struct Grown {
    root: tempfile::TempDir,
    host: NativeDirectory,
    h: Option<Handle>,
    map: BTreeMap<Vec<u8>, Vec<u8>>,
    next: u64,
    baseline: u64,
    bounded: bool,
    most: [u64; 2],
    closes: u64,
    io: Io,
}

impl Grown {
    fn new(cap: usize, seed: DescriptorSeed) -> Self {
        let options = Options {
            freeze_bytes: 1,
            level_bytes: 24 << 10,
            ..Default::default()
        };
        let limits = exact_store_web::native::parts::Limits {
            cap: 2_560,
            floor: 530,
        };
        let host = NativeDirectory::new(7, options)
            .with_seal(4096)
            .with_parts(limits, 8 << 10)
            .with_descriptors(cap)
            .with_descriptor_seed(seed);
        let root = tempfile::tempdir().unwrap();
        let baseline = process_descriptors();
        let h = host.create(root.path(), 11, 1).unwrap();
        let io = h.take_io();
        Self {
            root,
            host,
            h: Some(h),
            map: BTreeMap::new(),
            next: 0,
            baseline,
            bounded: true,
            most: [0; 2],
            closes: 0,
            io,
        }
    }
    fn h(&self) -> &Handle {
        self.h.as_ref().expect("an open store")
    }
    fn files(&self) -> u64 {
        self.h().layout_counts().run_files[0]
    }
    /// After a call: neither the host's count nor the kernel's passed the ceiling.
    fn check(&mut self, what: &str) -> Result<Io, String> {
        let io = self.count_io();
        // Unbounded, the store may fill the table the listing itself needs a place in.
        let listed = match self.bounded {
            true => process_descriptors().saturating_sub(self.baseline),
            false => 0,
        };
        self.most = [
            self.most[0].max(io.most_descriptors),
            self.most[1].max(listed),
        ];
        self.closes += io.closes;
        let most = io.most_descriptors.max(listed);
        if self.bounded && most > BETWEEN_CALLS {
            let files = self.files();
            return Err(format!(
                "{what} at {files} run files held {most}, over {BETWEEN_CALLS}"
            ));
        }
        Ok(io)
    }
    fn count_io(&mut self) -> Io {
        let io = self.h().take_io();
        self.io.sync_calls += io.sync_calls;
        self.io.directory_syncs += io.directory_syncs;
        self.io.write_bytes += io.write_bytes;
        io
    }
    /// Ten rows, each tenth rewriting an older key, then maintenance to rest.
    fn batch(&mut self) -> Result<(), String> {
        let mut ops = Vec::new();
        for _ in 0..10 {
            let n = self.next;
            self.next += 1;
            let key = match n % 10 {
                5 => n.wrapping_mul(0x9E37_79B9_7F4A_7C15) % n,
                _ => n,
            };
            let (key, value) = (format!("k{key:08}").into_bytes(), vec![n as u8; 120]);
            self.map.insert(key.clone(), value.clone());
            ops.push(Operation::Put(key, value));
        }
        let h = self.h.as_mut().expect("an open store");
        (h.commit(&Batch::new(ops).unwrap(), Durability::Strict))
            .map_err(|e| format!("commit: {e:?}"))?;
        self.check("a commit")?;
        loop {
            let more = (self.h.as_mut().expect("an open store").maintain())
                .map_err(|e| format!("a slice at {} run files: {e:?}", self.files()))?;
            self.check("a slice")?;
            if !more {
                return Ok(());
            }
        }
    }
    fn grow(&mut self, files: u64) -> Result<(), String> {
        while self.files() < files {
            self.batch()?;
        }
        Ok(())
    }
    /// Every row by a get and by one range, agreeing with the map.
    fn read_all(&mut self) -> Result<(), String> {
        let keys: Vec<Vec<u8>> = self.map.keys().cloned().collect();
        for key in &keys {
            let got = self.h().get(key).map_err(|e| format!("get: {e:?}"))?;
            if got.as_ref() != self.map.get(key) {
                return Err(format!("a get of {key:?} disagrees"));
            }
            self.check("a get")?;
        }
        self.scan()
    }
    fn scan(&mut self) -> Result<(), String> {
        let mut rows = Vec::new();
        (self.h().range(all(), &mut |k, v| {
            rows.push((k.to_vec(), v.to_vec()));
            true
        }))
        .map_err(|e| format!("range: {e:?}"))?;
        let want: Vec<_> = self
            .map
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if rows != want {
            return Err(format!(
                "a range of {} rows read {}",
                want.len(),
                rows.len()
            ));
        }
        self.check("a range").map(drop)
    }
    fn reopen(&mut self) -> Result<(), String> {
        let h = self.h.take().expect("an open store");
        self.host.close(h).map_err(|e| format!("close: {e:?}"))?;
        let h = (self.host.open(self.root.path(), 1)).map_err(|e| format!("open: {e:?}"))?;
        self.h = Some(h);
        self.check("an open").map(drop)
    }
}

impl Drop for Grown {
    fn drop(&mut self) {
        // Include the refused call when a seed panics. The handle's counters do not
        // include pre-handle setup or the close that consumes the handle.
        if self.h.is_some() {
            self.count_io();
        }
        println!(
            "descriptor I/O: {} file barriers, {} directory syncs, {} bytes written",
            self.io.sync_calls, self.io.directory_syncs, self.io.write_bytes,
        );
    }
}

fn run(mode: &str) -> std::process::Output {
    let me = std::env::current_exe().unwrap();
    let name = "store_of_500_run_files_under_a_limit_of_64";
    std::process::Command::new(me)
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env("EXACT_DESCRIPTOR_LIMIT", mode)
        .output()
        .unwrap()
}

/// `cap` holds 32 run files' descriptors; `limit` holds any number once grown and closes
/// only where the limit refuses an open; `exhausted` meets the limit with nothing of the
/// store's left to close, a definite refusal that stops nothing; the seed closes nothing.
#[test]
#[ignore = "hourly: 93,889 file barriers and 38,574 directory syncs across six child processes"]
fn a_store_of_500_run_files_fills_reads_and_reopens_under_a_limit_of_64() {
    let text = |o: &std::process::Output| {
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
    };
    let print_io = |mode, out: &str| {
        let counts = out
            .lines()
            .find_map(|line| {
                line.split_once("descriptor I/O: ")
                    .map(|(_, counts)| counts)
            })
            .expect("the child reported its I/O counts");
        println!("{mode}: {counts}");
    };
    for mode in ["cap", "limit", "exhausted"] {
        let out = run(mode);
        let all = text(&out);
        assert!(out.status.success(), "{mode}: {all}");
        print_io(mode, &all);
        for reading in ["under 64,", "at the limit:"] {
            if let Some(at) = all.find(reading) {
                println!("{}", all[at..].lines().next().unwrap_or_default());
            }
        }
    }
    let seeded = run("none");
    let out = text(&seeded);
    assert!(!seeded.status.success(), "{out}");
    let line = out.lines().find(|l| l.contains("Too many open files"));
    println!(
        "seeded no eviction: {}",
        line.expect("the limit's error, by name")
    );
    print_io("none", &out);
    let creates = run("create");
    let all = text(&creates);
    assert!(creates.status.success(), "create: {all}");
    print_io("create", &all);
    for reading in ["near the limit,", "making at the limit:"] {
        let at = all.find(reading).expect("each reading");
        println!("{}", all[at..].lines().next().unwrap_or_default());
    }
    let seeded = run("create-none");
    let out = text(&seeded);
    assert!(!seeded.status.success(), "{out}");
    let line = out.lines().find(|l| l.contains("Too many open files"));
    let line = line.expect("the limit's error, by name");
    assert!(!line.contains("refused run file"), "{line}");
    println!("seeded no retry at a create: {line}");
    print_io("create-none", &out);
}

/// Descriptors the process may hold past its baseline and the handle's ceiling between
/// calls, in `creates`. A call holds one more for a moment (a file made, a directory opened
/// to sync or list, the generator), so at one or more nothing meets the limit.
const ABOVE: u64 = 0;

/// The process's limit `ABOVE` its baseline and the handle's ceiling between calls: run-file
/// opens stay under the cap, so what meets the limit is a file made, a directory opened to
/// sync or list or the generator, which closes idle run files and is tried once more. Then
/// the limit at three, where nothing is left to close: the call is refused and the handle
/// holds the fewest descriptors it runs with.
fn creates(seed: DescriptorSeed) {
    let mut g = Grown::new(32, seed);
    soft_limit(g.baseline + BETWEEN_CALLS + ABOVE);
    g.grow(150).unwrap();
    g.read_all().unwrap();
    g.reopen().unwrap();
    g.batch().unwrap();
    println!(
        "near the limit, {} above the ceiling: {} run files, {} rows; closes {}",
        ABOVE,
        g.files(),
        g.map.len(),
        g.closes
    );
    g.reopen().unwrap();
    soft_limit(3);
    let h = g.h.as_mut().expect("an open store");
    let mut refused = None;
    for n in 0..64u32 {
        let key = format!("z{n:04}").into_bytes();
        let batch = Batch::new([Operation::Put(key.clone(), vec![1; 120])]).unwrap();
        match h.commit(&batch, Durability::Strict) {
            Ok(_) => g.map.insert(key, vec![1; 120]),
            Err(e) => {
                refused = Some(("a commit", e));
                break;
            }
        };
        if let Err(e) = h.maintain() {
            refused = Some(("a slice", e));
            break;
        }
    }
    soft_limit(64);
    g.count_io();
    let held = g.h().take_io().most_descriptors;
    let Some((what, Refusal::HostFailure(m))) = refused else {
        panic!("nothing was refused at a limit of three: {refused:?}");
    };
    assert!(m.contains("descriptor limit refused"), "{what}: {m}");
    let stopped = g.h().get(b"k00000000").is_err();
    println!(
        "making at the limit: {what} answered {m}; the handle then holds {held} descriptors, \
         and its writer {}",
        match stopped {
            true => "stopped",
            false => "goes on",
        }
    );
    g.reopen().unwrap();
    g.scan().unwrap();
    g.batch().unwrap();
}

#[test]
fn store_of_500_run_files_under_a_limit_of_64() {
    let Ok(mode) = std::env::var("EXACT_DESCRIPTOR_LIMIT") else {
        return;
    };
    match mode.as_str() {
        "create" => return creates(DescriptorSeed::None),
        "create-none" => return creates(DescriptorSeed::NoCreateRetry),
        _ => {}
    }
    soft_limit(64);
    let (cap, seed) = match mode.as_str() {
        "none" => (usize::MAX, DescriptorSeed::NoEviction),
        _ => (32, DescriptorSeed::None),
    };
    let mut g = Grown::new(cap, seed);
    g.bounded = mode != "none";
    g.grow(500).unwrap();
    if mode == "limit" {
        // No cap from here: only the process's limit closes a descriptor.
        g.bounded = false;
        g.host = std::mem::replace(&mut g.host, NativeDirectory::new(0, Options::default()))
            .with_descriptors(usize::MAX);
    }
    let grown = g.closes;
    g.reopen().unwrap();
    g.read_all().unwrap();
    let read = g.closes - grown;
    if mode == "limit" {
        assert!(read > 0, "the limit closed nothing: no retry was tested");
    }
    if mode == "exhausted" {
        exhaust(&mut g);
    }
    println!(
        "under 64, {mode}: {} run files, {} rows; most descriptors {} by the host, {} by the \
         kernel's listing; closes {grown} growing, {read} reading",
        g.files(),
        g.map.len(),
        g.most[0],
        g.most[1],
    );
}

/// The soft limit set below every descriptor the process holds: a read that must open a
/// run file closes what the store holds and is still refused, definitely and naming the
/// limit; with the limit restored, the same read and a commit succeed.
fn exhaust(g: &mut Grown) {
    g.reopen().unwrap();
    // Standard input, output and error take the three descriptors the limit allows.
    soft_limit(3);
    let refused = g.h().range(all(), &mut |_, _| true);
    soft_limit(64);
    let Err(Refusal::HostFailure(m)) = &refused else {
        panic!("a read at the limit answered {refused:?}");
    };
    assert!(m.contains("descriptor limit refused run file"), "{m}");
    println!("at the limit: {m}");
    g.scan().unwrap();
    g.batch().unwrap();
}

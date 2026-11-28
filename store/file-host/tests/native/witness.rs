//! The witness window (LLP 1172.026.004.002.003 §8): after every call of the service's
//! histories, each acknowledged uncopied strict group is witnessed, by a barrier on its log
//! past the group's end or by its log's retirement, or is within eight requests and 4.5 MiB
//! of maintenance of its reply. The count: floors a strict batch outside freezes. Beside
//! it, the freezes' barriers and directory syncs, and the operations on a manifest's name,
//! which none may make (LLP 1172.026.004.002.003 §4).
//!
//! Retirement (§10): an unlink makes no directory sync of its own. After every call at most
//! 4 unlinked files and 16 MiB of their lengths are outstanding, nothing is at rest, and
//! retirement's own directory syncs stay under 0.1 a strict batch on the aged history.
use crate::pace::{commits, history_edits, EditKind, History};
use exact_store_api::{Batch, Durability, Operation, Range, Refusal, Store, StoreDirectory};
use exact_store_file_host::{Handle, Io, NativeDirectory, Retired, ServiceSeed, Witnesses};
use exact_store_web::Options;
use std::ops::Bound;

const REQUESTS: u64 = 8;
const MAINTAINED: u64 = 9 << 19;
/// Floors a strict batch outside freezes, on the aged history (LLP 1172.026.004.002.003
/// §12, slice 4).
const FLOORS: f64 = 0.05;
/// Retirement's own directory syncs a strict batch, on the aged history (§12, slice 2).
const RETIREMENT_SYNCS: f64 = 0.1;
/// Unlinked files and lengths outstanding after a call, at most (§10).
const UNLINKED: (usize, u64) = (4, 16 << 20);

/// A history the window is judged on.
#[derive(Clone, Copy, Debug)]
enum Shape {
    Mixed(History, u32),
    /// One strict commit of an uncopied group, then only reads, with no maintenance: the
    /// worker never reaches idle.
    Reads,
    /// One strict commit of an uncopied group, then only relaxed commits, served.
    Relaxed,
    /// The aged history at `rows`, then one strict commit of an uncopied group and the
    /// maintenance left owed, slices of up to 3.4 MiB with no request: the window is the
    /// worker's.
    Backlog(u32),
}

/// An acknowledged uncopied strict group: its log, the end its barrier covered, and the
/// requests and maintenance bytes since its reply.
struct Owed {
    log: u32,
    end: u64,
    requests: u64,
    bytes: u64,
    late: bool,
}

#[derive(Default)]
struct Reading {
    batches: u64,
    /// Witnesses by cause: a freeze, the deadline, idle and a seeded slice, whose floor in
    /// a slice that froze is the freeze's.
    counts: [u64; 4],
    barriers: u64,
    directory_syncs: u64,
    /// The most requests and maintenance bytes a group had waited, unwitnessed, after a
    /// call; and the most at the end of the call that witnessed it.
    largest: (u64, u64),
    closing: (u64, u64),
    groups: u64,
    /// Bytes of keys and values the history commits.
    input: u64,
    late: Vec<String>,
    /// The calls that froze, their barriers, and their directory syncs besides
    /// retirement's.
    freeze: [u64; 3],
    /// Unlinks of logs and of run files.
    unlinks: [u64; 2],
    /// Retirement's work over the history, and its count where the history began.
    retired: Retired,
    base: Retired,
    /// The most unlinked files and lengths outstanding after a call.
    most: (usize, u64),
    /// Calls that left more outstanding than the cap, or anything at rest, and a call
    /// whose directory syncs were fewer than the retirement syncs it counted.
    over: Vec<String>,
    /// Operations on a manifest's name.
    manifest: u64,
}

impl Reading {
    fn floors(&self) -> f64 {
        self.counts[1..].iter().sum::<u64>() as f64 / self.batches.max(1) as f64
    }
}

struct Explorer {
    h: Handle,
    /// The logs and witnesses after the last call.
    last: Witnesses,
    owed: Vec<Owed>,
    r: Reading,
}

impl Explorer {
    /// Counts a call's file operations, `io`, by what made them: a freeze, an unlink, a
    /// manifest's name.
    fn files(&mut self, io: &Io) {
        let work = NativeDirectory::take_work();
        let m = work.by[3];
        self.r.manifest += m.opens + m.reads + m.lengths + m.listings + m.creates + m.unlinks;
        (self.r.unlinks[0], self.r.unlinks[1]) = (
            self.r.unlinks[0] + work.by[4].unlinks,
            self.r.unlinks[1] + work.by[5].unlinks,
        );
        let w = self.h.witnesses();
        let syncs = w.retired.syncs - self.last.retired.syncs;
        if syncs > io.directory_syncs {
            let why = format!(
                "a call counted {syncs} retirement directory syncs and made {}",
                io.directory_syncs
            );
            self.r.over.push(why);
        }
        let idle = (w.retired.idles > self.last.retired.idles).then_some("at idle");
        if w.live != self.last.live {
            let f = &mut self.r.freeze;
            (f[0], f[1]) = (f[0] + 1, f[1] + io.sync_calls);
            f[2] += io.directory_syncs.saturating_sub(syncs);
        }
        self.unlinked(&w, idle);
    }

    /// Judges the unlinks outstanding after a call: at most the cap, and none `at` rest.
    fn unlinked(&mut self, w: &Witnesses, at: Option<&str>) {
        let bytes: u64 = w.unlinked.iter().map(|u| u.1).sum();
        let files = w.unlinked.len();
        self.r.most = (self.r.most.0.max(files), self.r.most.1.max(bytes));
        let over = files > UNLINKED.0 || bytes > UNLINKED.1;
        if over || (at.is_some() && files > 0) {
            let names: Vec<_> = w.unlinked.iter().map(|u| u.0.as_str()).collect();
            self.r.over.push(format!(
                "{files} unlinked files and {bytes} bytes outstanding {}: {}",
                at.unwrap_or("after a call"),
                names.join(", ")
            ));
        }
        let (now, base) = (w.retired, self.r.base);
        self.r.retired = Retired {
            unlinked: now.unlinked - base.unlinked,
            carried: now.carried - base.carried,
            synced: now.synced - base.synced,
            syncs: now.syncs - base.syncs,
            idles: now.idles - base.idles,
        };
    }

    /// Judges every owed group after a call: `request` it served, `bytes` of maintenance.
    fn after(&mut self, request: bool, bytes: u64, call: &str) {
        let w = self.h.witnesses();
        let mut counts = [0; 4];
        for (i, c) in counts.iter_mut().enumerate() {
            *c = w.counts[i] - self.last.counts[i];
        }
        if w.live != self.last.live {
            (counts[0], counts[3]) = (counts[0] + counts[3], 0);
        }
        for (i, c) in self.r.counts.iter_mut().enumerate() {
            *c += counts[i];
        }
        self.last = w.clone();
        let synced = |log: u32| w.logs.iter().find(|l| l.0 == log).map(|l| l.1);
        let r = &mut self.r;
        self.owed.retain_mut(|o| {
            o.requests += u64::from(request);
            o.bytes += bytes;
            if synced(o.log).is_none_or(|end| end > o.end) {
                r.closing = (r.closing.0.max(o.requests), r.closing.1.max(o.bytes));
                return false;
            }
            r.largest = (r.largest.0.max(o.requests), r.largest.1.max(o.bytes));
            if (o.requests > REQUESTS || o.bytes > MAINTAINED) && !o.late {
                o.late = true;
                r.late.push(format!(
                    "a group of l{} ending at {} waited {} requests and {} bytes of maintenance unwitnessed, at {call}",
                    o.log, o.end, o.requests, o.bytes
                ));
            }
            true
        });
    }

    fn slice(&mut self) -> bool {
        self.h.take_io();
        let more = self.h.maintain().unwrap();
        let io = self.h.take_io();
        (self.r.barriers, self.r.directory_syncs) = (
            self.r.barriers + io.sync_calls,
            self.r.directory_syncs + io.directory_syncs,
        );
        self.files(&io);
        self.after(false, io.write_bytes, "a slice");
        more
    }

    /// Offers `batch` under the service of LLP 1172.026.004.002.002 §3.3 until admitted.
    fn offer(&mut self, batch: &Batch, durability: Durability) {
        let bytes = 4 + batch
            .entries()
            .map(|(k, v)| 8 + k.len() + v.map_or(0, <[u8]>::len))
            .sum::<usize>();
        let entries = batch.entries().count();
        let mut idle = 0;
        loop {
            while self.h.commit_held(bytes, entries) && self.slice() {}
            self.h.take_io();
            let reply = self.h.commit(batch, durability);
            let io = self.h.take_io();
            self.r.barriers += io.sync_calls;
            self.r.directory_syncs += io.directory_syncs;
            self.files(&io);
            self.after(reply.is_ok(), 0, "a commit");
            match reply {
                Ok(()) => break,
                Err(Refusal::Busy) if idle < 3 => idle += usize::from(!self.slice()),
                Err(e) => panic!("refused {e:?}"),
            }
        }
        let w = self.h.witnesses();
        let live = w.logs.iter().find(|l| l.0 == w.live);
        if let (Durability::Strict, Some(&(log, end, true))) = (durability, live) {
            self.r.groups += 1;
            self.owed.push(Owed {
                log,
                end,
                requests: 0,
                bytes: 0,
                late: false,
            });
        }
    }

    fn read(&mut self, n: u32) {
        let key = n.to_be_bytes();
        let served = match n % 3 {
            0 => self.h.get(&key).is_ok(),
            1 => self.h.get_many(&[&key[..], &b"large"[..]]).is_ok(),
            _ => {
                let all = Range {
                    lo: Bound::Unbounded,
                    hi: Bound::Unbounded,
                    limit: 4,
                    reverse: false,
                };
                self.h.range(all, &mut |_, _| true).is_ok()
            }
        };
        self.after(served, 0, "a read");
    }
}

fn large() -> Batch {
    Batch::new([Operation::Put(b"large".to_vec(), vec![7; 300 << 10])]).unwrap()
}

fn explore(shape: Shape, seed: ServiceSeed) -> Reading {
    let dir = tempfile::tempdir().unwrap();
    let h = NativeDirectory::new(1, Options::default())
        .create(dir.path(), 1, 1)
        .unwrap();
    let mut x = Explorer {
        h,
        last: Witnesses::default(),
        owed: Vec::new(),
        r: Reading::default(),
    };
    x.h.seed_service(seed);
    let edits = history_edits();
    if let Shape::Mixed(History::Aged, rows) | Shape::Backlog(rows) = shape {
        for (batch, durability) in commits(History::Sequential, rows, EditKind::Stamp) {
            x.offer(&batch, durability);
        }
        while x.slice() {}
        x.r = Reading {
            base: x.last.retired,
            ..Reading::default()
        };
        NativeDirectory::take_work();
        x.owed.clear();
    }
    x.r.counts = Default::default();
    match shape {
        Shape::Mixed(_, rows) | Shape::Backlog(rows) => {
            let history = match shape {
                Shape::Mixed(history, _) => history,
                _ => History::Aged,
            };
            for (batch, durability) in commits(history, rows, edits) {
                x.r.batches += u64::from(durability == Durability::Strict);
                x.r.input += batch
                    .entries()
                    .map(|(k, v)| (k.len() + v.map_or(0, <[u8]>::len)) as u64)
                    .sum::<u64>();
                x.offer(&batch, durability);
            }
            if let Shape::Backlog(_) = shape {
                x.offer(&large(), Durability::Strict);
            }
        }
        Shape::Reads => {
            x.offer(&large(), Durability::Strict);
            (0..24).for_each(|n| x.read(n));
        }
        Shape::Relaxed => {
            x.offer(&large(), Durability::Strict);
            for n in 0..24u32 {
                let row = Operation::Put(n.to_be_bytes().to_vec(), vec![1; 100]);
                x.offer(&Batch::new([row]).unwrap(), Durability::Relaxed);
            }
        }
    }
    while x.slice() {}
    let w = x.h.witnesses();
    x.unlinked(&w, Some("at rest"));
    x.r.batches = x.r.batches.max(1);
    x.r
}

fn judged(shape: Shape, seed: ServiceSeed) -> Result<String, String> {
    let r = explore(shape, seed);
    let [freeze, deadline, idle, slice] = r.counts;
    let mib = (r.input as f64 / f64::from(1 << 20)).max(1.0 / 1024.0);
    let reading = format!(
        "WITNESS {shape:?} {seed:?}: {} groups, most unwitnessed after a call {} requests and {} bytes, at the witnessing call {} and {}; floors a batch outside freezes {:.3} (freeze {freeze}, deadline {deadline}, idle {idle}, slice {slice}) over {} batches; barriers a batch {:.3}, directory syncs {:.3}; a MiB of input: floors outside freezes {:.4}, barriers {:.3}",
        r.groups,
        r.largest.0,
        r.largest.1,
        r.closing.0,
        r.closing.1,
        r.floors(),
        r.batches,
        r.barriers as f64 / r.batches as f64,
        r.directory_syncs as f64 / r.batches as f64,
        r.counts[1..].iter().sum::<u64>() as f64 / mib,
        r.barriers as f64 / mib,
    );
    let (b, f) = (r.batches as f64, r.freeze);
    let files = format!(
        "FILES {shape:?} {seed:?}: {} freezes; a batch: freeze barriers {:.3}, freeze directory syncs {:.3}, retirement directory syncs {:.3}; a MiB: {:.3}, {:.3}, {:.3}; {} operations on a manifest's name",
        f[0],
        f[1] as f64 / b,
        f[2] as f64 / b,
        r.retired.syncs as f64 / b,
        f[1] as f64 / mib,
        f[2] as f64 / mib,
        r.retired.syncs as f64 / mib,
        r.manifest,
    );
    let t = r.retired;
    let retired = format!(
        "RETIRED {shape:?} {seed:?}: unlinks a batch {:.3} (logs {:.3}, run files {:.3}); {} unlinked, {} carried by another cause's directory sync, {} by retirement's own; retirement directory syncs {} ({:.4} a batch, {:.4} a MiB); most outstanding after a call {} files and {} bytes; {} idles",
        (r.unlinks[0] + r.unlinks[1]) as f64 / b,
        r.unlinks[0] as f64 / b,
        r.unlinks[1] as f64 / b,
        t.unlinked,
        t.carried,
        t.synced,
        t.syncs,
        t.syncs as f64 / b,
        t.syncs as f64 / mib,
        r.most.0,
        r.most.1,
        t.idles,
    );
    println!("{reading}\n{files}\n{retired}");
    if r.manifest != 0 {
        return Err(format!("{} operations on a manifest's name", r.manifest));
    }
    if let Some(over) = r.over.first() {
        return Err(format!(
            "{} calls over retirement's rule; first: {over}",
            r.over.len()
        ));
    }
    let aged = matches!(shape, Shape::Mixed(History::Aged, _));
    if aged && t.syncs as f64 / b > RETIREMENT_SYNCS {
        return Err(format!(
            "{:.3} retirement directory syncs a batch, above {RETIREMENT_SYNCS}",
            t.syncs as f64 / b
        ));
    }
    if let Some(late) = r.late.first() {
        return Err(format!("{} late groups; first: {late}", r.late.len()));
    }
    if r.groups == 0 {
        return Err(format!("{shape:?} acknowledged no uncopied strict group"));
    }
    if matches!(shape, Shape::Mixed(History::Aged, _)) && r.floors() > FLOORS {
        return Err(format!(
            "{:.3} floors a batch outside freezes, above {FLOORS}",
            r.floors()
        ));
    }
    Ok(reading)
}

#[test]
fn a_group_followed_only_by_reads_or_relaxed_commits_is_witnessed_within_eight_requests() {
    for shape in [Shape::Reads, Shape::Relaxed] {
        judged(shape, ServiceSeed::None).unwrap();
    }
}

#[test]
fn seeded_floor_only_at_idle_is_refused() {
    let refusal = judged(Shape::Reads, ServiceSeed::FloorAtIdleOnly).unwrap_err();
    assert!(refusal.contains("waited 9 requests"), "{refusal}");
    println!("seed: {refusal}");
}

#[test]
#[ignore = "the aged histories at 3,000 and 24,000 rows, the fills and the backlogs, hourly"]
fn every_owed_witness_comes_within_its_window_on_the_histories() {
    let rows = std::env::var("EXACT_WITNESS_ROWS").map_or(vec![3_000, 24_000], |r| {
        r.split(',').map(|n| n.parse().unwrap()).collect()
    });
    let mut failures = Vec::new();
    for &rows in &rows {
        let mixed = [History::Aged, History::Sequential, History::Scattered];
        let shapes = mixed.map(|h| Shape::Mixed(h, rows));
        for shape in shapes.into_iter().chain([Shape::Backlog(rows)]) {
            if let Err(e) = judged(shape, ServiceSeed::None) {
                failures.push(format!("{shape:?}: {e}"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
#[ignore = "the aged history at 3,000 rows (EXACT_WITNESS_ROWS), seeded, hourly"]
fn seeded_deadline_in_slices_or_a_floor_every_slice_is_refused() {
    let rows = std::env::var("EXACT_WITNESS_ROWS").map_or(3_000, |r| r.parse().unwrap());
    let backlog = judged(Shape::Backlog(rows), ServiceSeed::None);
    let every = judged(
        Shape::Mixed(History::Aged, rows),
        ServiceSeed::FloorEverySlice,
    );
    backlog.unwrap();
    // A slice appends at most 512 KiB and a part, so eight slices rarely pass the window:
    // a deadline counted in slices is refused by its window or by the deadline floors it
    // writes past the deadline counted in work.
    let (work, slices) = (
        explore(Shape::Backlog(rows), ServiceSeed::None),
        explore(Shape::Backlog(rows), ServiceSeed::DeadlineInSlices),
    );
    let refused = match slices.late.first() {
        Some(late) => format!("{late}"),
        None if slices.counts[1] > work.counts[1] => format!(
            "{} deadline floors where the deadline in work writes {}",
            slices.counts[1], work.counts[1]
        ),
        None => panic!("the deadline in slices is refused by nothing"),
    };
    println!("seed DeadlineInSlices: {refused}");
    let every = every.unwrap_err();
    assert!(every.contains("floors a batch outside freezes"), "{every}");
    println!("seed FloorEverySlice: {every}");
}

#[test]
#[ignore = "the aged history at 3,000 and 24,000 rows, seeded, hourly"]
fn seeded_unlink_with_its_own_sync_a_fifth_outstanding_file_or_an_idle_one_is_refused() {
    let aged = |rows| Shape::Mixed(History::Aged, rows);
    let synced = judged(aged(3_000), ServiceSeed::UnlinkSynced).unwrap_err();
    assert!(
        synced.contains("retirement directory syncs a batch, above"),
        "{synced}"
    );
    println!("seed UnlinkSynced: {synced}");
    let idle = judged(aged(3_000), ServiceSeed::IdleKeepsUnlinked).unwrap_err();
    assert!(idle.contains("outstanding at idle: "), "{idle}");
    println!("seed IdleKeepsUnlinked: {idle}");
    let fifth = explore(aged(24_000), ServiceSeed::FifthUnlinked).over;
    let named = fifth.iter().find(|o| o.starts_with("5 unlinked files"));
    println!("seed FifthUnlinked: {} calls over; {named:?}", fifth.len());
    assert!(named.is_some(), "{fifth:?}");
}

/// The files under `from`, each path relative to it.
fn files(
    from: &std::path::Path,
    at: &std::path::Path,
    out: &mut Vec<(std::path::PathBuf, Vec<u8>)>,
) {
    for e in std::fs::read_dir(from.join(at))
        .unwrap()
        .map(Result::unwrap)
    {
        let path = at.join(e.file_name());
        match e.file_type().unwrap().is_dir() {
            true => files(from, &path, out),
            false => out.push((path, std::fs::read(e.path()).unwrap())),
        }
    }
}

/// A copy of the store's files with one bit flipped in the 4 KiB unit of the live log
/// that holds `at` bytes into the large value; what the writer's open and the independent
/// reader return of it.
fn damaged(dir: &std::path::Path, host: &NativeDirectory, at: usize) -> Vec<String> {
    let mut image = Vec::new();
    files(dir, std::path::Path::new(""), &mut image);
    let copy = tempfile::tempdir().unwrap();
    let mut flipped = false;
    for (path, mut bytes) in image {
        let log = path.file_name().unwrap().to_string_lossy().starts_with('l');
        if log && !flipped {
            let value = bytes.windows(1024).position(|w| w.iter().all(|&b| b == 7));
            if let Some(start) = value {
                bytes[start + at] ^= 1;
                flipped = true;
            }
        }
        std::fs::create_dir_all(copy.path().join(&path).parent().unwrap()).unwrap();
        std::fs::write(copy.path().join(&path), bytes).unwrap();
    }
    assert!(flipped, "the large value is in a log");
    let opened = host.open(copy.path(), 2).map(|h| {
        let (small, large) = (h.get(b"small").unwrap(), h.get(b"large").unwrap());
        (
            small.map(|v| v.len()),
            large.map(|v| v.len() == 300 << 10 && v.iter().all(|&b| b == 7)),
        )
    });
    vec![format!("{opened:?}")]
}

/// Single-unit damage inside an acknowledged uncopied strict group before its witness drops
/// the group whole (LLP 1172.026.004.002 R2), never returns it short or corrupt; after the
/// eighth request's witness it is refused.
#[test]
fn damage_inside_the_window_drops_the_group_whole_and_after_it_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Options::default());
    let mut h = host.create(dir.path(), 11, 1).unwrap();
    let small = Operation::Put(b"small".to_vec(), vec![1; 100]);
    h.commit(&Batch::new([small]).unwrap(), Durability::Strict)
        .unwrap();
    h.commit(&large(), Durability::Strict).unwrap();
    let mut readings = Vec::new();
    for n in 0..REQUESTS {
        drop(h.get(&n.to_be_bytes()));
        let at = [0, 150 << 10, (300 << 10) - 4096][n as usize % 3];
        readings.push((n + 1, at, damaged(dir.path(), &host, at)));
    }
    for (requests, at, reading) in &readings {
        let inside = *requests < REQUESTS;
        let dropped = reading[0] == "Ok((Some(100), None))";
        let refused = reading[0].starts_with("Err(CannotRecover");
        assert!(
            if inside { dropped } else { refused },
            "damage {at} bytes into the group after {requests} requests read {reading:?}"
        );
    }
    println!("WITNESS damage: {readings:?}");
}

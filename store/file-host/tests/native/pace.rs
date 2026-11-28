use exact_store_api::{Batch, Durability, Operation, Refusal, Store, StoreDirectory};
use exact_store_file_host::{NativeDirectory, ServiceSeed};
use exact_store_web::Options;
use std::collections::BTreeMap;

#[path = "../comparison/values.rs"]
mod values;
pub(crate) use values::EditKind;
use values::{Revisions, Row};

/// The caller pays one slice, then checks admission again. A paced offer never
/// reaches the store's refusal at either replay bound.
#[test]
fn strict_fill_stays_inside_the_log_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let options = Options::default();
    let mut h = NativeDirectory::new(1, options)
        .create(dir.path(), 1, 1)
        .unwrap();
    let start = std::time::Instant::now();
    let (mut total, mut max, mut holds) = (0, 0, 0);
    for base in (0..512_000u32).step_by(100) {
        let batch = Batch::new(
            (base..base + 100).map(|n| Operation::Put(n.to_be_bytes().to_vec(), vec![0x76; 342])),
        )
        .unwrap();
        let bytes = 4 + 100 * (8 + 4 + 342);
        let mut slices = 0;
        let bound = h.held_slice_bound();
        // The slices owed before a bulk commit, then as many as a refused one needs.
        while h.commit_held(0, 0) && h.maintain().unwrap() {
            slices += 1;
        }
        if h.commit_held(bytes, 100) {
            assert_eq!(h.commit(&batch, Durability::Strict), Err(Refusal::Busy));
            holds += 1;
        }
        while h.commit_held(bytes, 100) {
            h.maintain().unwrap();
            slices += 1;
            assert!(slices <= bound, "bulk admission exceeded {bound} slices");
        }
        assert_eq!(
            h.commit(&batch, Durability::Strict),
            Ok(()),
            "log bound refused batch at row {base}"
        );
        assert!(h.pace().held <= exact_store_web::Pace::FULL);
        total += slices;
        max = max.max(slices);
    }
    while h.maintain().unwrap() {}
    // The service keeps every paced offer inside the logs' bound.
    assert_eq!(holds, 0);
    drop(h);
    let h = NativeDirectory::new(1, options)
        .open(dir.path(), 1)
        .unwrap();
    let mut count = 0u32;
    h.range(
        exact_store_api::Range {
            lo: exact_store_api::Bound::Unbounded,
            hi: exact_store_api::Bound::Unbounded,
            limit: usize::MAX,
            reverse: false,
        },
        &mut |key, value| {
            assert_eq!(key, count.to_be_bytes());
            assert_eq!(value, &[0x76; 342]);
            count += 1;
            true
        },
    )
    .unwrap();
    assert_eq!(count, 512_000);
    println!(
        "strict fill {count} rows, {holds} holds, {total} slices, max {max}, {:?}",
        start.elapsed()
    );
}

/// The slices of one freeze and the flush of `bytes` of log it froze: the bound counts
/// both logs, so the freeze alone makes no room. The flush before it took the spares of
/// its part stream and of the value stream, its values being apart, and each is made
/// again in a slice of its own before the next flush; the flush appends 512 KiB a slice,
/// then syncs its files in one and writes its root in the next.
fn freeze_slices(bytes: usize) -> usize {
    3 + bytes.div_ceil(512 << 10) + 2
}

fn row(key: u8, bytes: usize) -> Batch {
    Batch::new([Operation::Put(vec![key], vec![key; bytes])]).unwrap()
}

fn replay_room(small: usize, seed: ServiceSeed) -> Result<(), &'static str> {
    let dir = tempfile::tempdir().unwrap();
    let options = Options::default();
    let directory = NativeDirectory::new(1, options);
    let mut store = directory.create(dir.path(), 1, 1).unwrap();
    store.seed_service(seed);
    while store.maintain().unwrap() {}
    store.commit(&row(1, small), Durability::Relaxed).unwrap();

    let reserve = 65_562;
    let limit = exact_store_api::MAX_BATCH_BYTES - reserve - 7;
    let page = row(2, limit);
    let too_large = row(2, limit + 1);
    assert!(store.commit_held(limit + 13, 1));
    assert!(!store.commit_held(0, 0));
    assert!(!store.commit_held(limit + 14, 1));
    store.take_io();
    let before = store.pace().added;
    assert_eq!(
        store.commit(&too_large, Durability::Relaxed),
        Err(Refusal::BatchOutOfBounds)
    );
    assert_eq!(store.commit(&page, Durability::Relaxed), Err(Refusal::Busy));
    assert_eq!(store.get(&[2]).unwrap(), None);
    let io = store.take_io();
    assert_eq!(
        (io.maintenance_slices, io.write_calls, io.sync_calls),
        (0, 0, 0)
    );

    // The refused offer was withdrawn, and its need for room with it. A normal queue
    // turn leaves the small log alone.
    store.withdraw(limit + 13, 1);
    assert!(!store.maintain().unwrap());
    assert_eq!(store.pace().added, before);
    assert_eq!(store.take_io().write_calls, 0);

    // Reoffer the same page. A small live log with one value has at most two
    // streams of its size plus a tear unit (input and output), and eight calls
    // for the file requests, freeze, run metadata, publication and retirement.
    let bound = 2 * (small + 4096).div_ceil(options.slice_bytes) + 8;
    let started = std::time::Instant::now();
    // The refusal records the page's need for room, which the worker's slices owe.
    assert_eq!(store.commit(&page, Durability::Relaxed), Err(Refusal::Busy));
    for calls in 1..=bound {
        let more = store.maintain().unwrap();
        match store.commit(&page, Durability::Relaxed) {
            Err(Refusal::Busy) if !more => return Err("large page still busy at rest"),
            Err(Refusal::Busy) => continue,
            reply => reply.unwrap(),
        }
        let edit = row(1, 65_536 - 13);
        store.take_io();
        store.commit(&edit, Durability::Strict).unwrap();
        let io = store.take_io();
        assert_eq!(
            (
                io.maintenance_slices,
                io.sync_calls,
                io.renames,
                io.directory_syncs
            ),
            (0, 1, 0, 0)
        );
        assert_eq!(
            store.commit(&row(3, 0), Durability::Relaxed),
            Err(Refusal::Busy),
            "replay ceiling allowed a second edit after the reservation filled"
        );
        // The second edit's need freezes the live log at once; it waits for that freeze
        // and its flush.
        let mut waited = 0;
        while store.commit(&row(3, 0), Durability::Relaxed) == Err(Refusal::Busy) {
            waited += 1;
            if !store.maintain().unwrap() || waited > freeze_slices(limit + small + (128 << 10)) {
                return Err("a light edit waited past one freeze");
            }
        }
        while store.maintain().unwrap() {}
        drop(store);
        let store = directory.open(dir.path(), 1).unwrap();
        assert_eq!(store.get(&[1]).unwrap(), Some(vec![1; 65_536 - 13]));
        assert_eq!(store.get(&[2]).unwrap(), Some(vec![2; limit]));
        assert_eq!(store.get(&[3]).unwrap(), Some(Vec::new()));
        println!(
            "{small} log bytes, {calls}/{bound} slices, one edit barrier, second edit after {waited} slices, {:?}",
            started.elapsed()
        );
        return Ok(());
    }
    Err("large page exceeded its flush slice bound")
}

#[test]
fn native_replay_room_is_reserved_for_a_light_edit() {
    for small in [120 << 10, 960 << 10] {
        assert_eq!(replay_room(small, ServiceSeed::None), Ok(()));
    }
    // The seed: the need for room is not recorded, so the worker owes nothing.
    let refusal = replay_room(120 << 10, ServiceSeed::NoNeed).unwrap_err();
    assert_eq!(refusal, "large page still busy at rest");
    println!("{refusal}");
}

#[test]
fn native_reservation_includes_padding_when_a_relaxed_page_freezes() {
    let dir = tempfile::tempdir().unwrap();
    let options = Options {
        backpressure_bytes: 4_206_700,
        ..Options::default()
    };
    let mut store = NativeDirectory::new(1, options)
        .create(dir.path(), 1, 1)
        .unwrap();
    while store.maintain().unwrap() {}
    let limit = exact_store_api::MAX_BATCH_BYTES - 65_562 - 7;
    // The largest page clears an unpadded check, but its freeze can spend
    // some of the extent left for the edit.
    assert_eq!(
        store.commit(&row(1, limit), Durability::Relaxed),
        Err(Refusal::BatchOutOfBounds)
    );
    assert_eq!(store.get(&[1]).unwrap(), None);
    store
        .commit(&row(1, limit - 4096), Durability::Relaxed)
        .unwrap();
    assert!(store.maintain().unwrap());
    store.take_io();
    store
        .commit(&row(2, 65_536 - 13), Durability::Strict)
        .unwrap();
    let io = store.take_io();
    assert_eq!((io.maintenance_slices, io.sync_calls), (0, 1));
}

#[test]
fn native_replay_entry_bound_leaves_thirty_two_entries_for_the_edit() {
    let dir = tempfile::tempdir().unwrap();
    let options = Options {
        replay_entries: 64,
        ..Options::default()
    };
    let mut store = NativeDirectory::new(1, options)
        .create(dir.path(), 1, 1)
        .unwrap();
    let batch = |keys: std::ops::Range<u8>, body: usize| {
        Batch::new(keys.map(|key| Operation::Put(vec![key], vec![key; body]))).unwrap()
    };
    store.take_io();
    assert_eq!(
        store.commit(&batch(0..33, 2_100), Durability::Relaxed),
        Err(Refusal::BatchOutOfBounds)
    );
    assert_eq!(store.take_io().write_calls, 0);
    store
        .commit(&batch(0..32, 2_100), Durability::Relaxed)
        .unwrap();
    store.take_io();
    store.commit(&batch(32..64, 0), Durability::Strict).unwrap();
    let io = store.take_io();
    assert_eq!((io.maintenance_slices, io.sync_calls), (0, 1));
    assert_eq!(
        store.commit(&row(64, 0), Durability::Relaxed),
        Err(Refusal::Busy)
    );
    assert_eq!(store.take_io().write_calls, 0);
}

/// A recorded history of mixed rows (LLP 1172.026.004.002.002 §1): values alternate 100
/// bytes and 16 KiB.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum History {
    Sequential,
    Scattered,
    Edits,
    Aged,
    /// The aged history's strict batches, each of 90 overwrites and 10 new keys, so every
    /// value file keeps a tenth of its values for good.
    Accreting,
}

pub(crate) fn mixed(key: u32, revision: u32, edits: EditKind) -> Operation {
    Row::new(true, key)
        .stamped_fill(0)
        .put((revision != 0).then_some(revision), edits)
}

const FILL_WIDTH: u32 = 350;

/// The mixed history's commits after its preparation.
pub(crate) fn commits(history: History, rows: u32, edits: EditKind) -> Vec<(Batch, Durability)> {
    shaped(history, rows, false, edits)
}

/// The control uses 200-byte rows with stamped tails and fills in batches of 1,000.
/// Mixed fills use batches of 350. Edits run in batches of 100, strict for the aged
/// and accreting histories and every tenth otherwise.
fn shaped(history: History, rows: u32, control: bool, edits: EditKind) -> Vec<(Batch, Durability)> {
    let edits = if control { EditKind::Stamp } else { edits };
    let fill = if control { 1_000 } else { FILL_WIDTH };
    let fill_count = rows.div_ceil(fill);
    let wrapped = fill_count * fill - rows;
    let scatter = |at: u32| (u64::from(at) * 7_919 % u64::from(rows)) as u32;
    let every_tenth = |n: usize| match (n + 1) % 10 {
        0 => Durability::Strict,
        _ => Durability::Relaxed,
    };
    let chunks = |width: u32,
                  count: u32,
                  key: &dyn Fn(u32) -> u32,
                  put: &mut dyn FnMut(u32, u32) -> Operation| {
        (0..count)
            .map(|n| {
                let keys = n * width..(n + 1) * width;
                Batch::new(keys.map(|at| put(key(at % rows), n))).unwrap()
            })
            .collect::<Vec<_>>()
    };
    let mut filled = |id, n| {
        Row::new(!control, id)
            .stamped_fill(n)
            .put(None, EditKind::Stamp)
    };
    let aged_count = rows * 1_024 / 24_000;
    let new_rows = if history == History::Accreting {
        aged_count * 10
    } else {
        0
    };
    let mut revisions = Revisions::new(edits, rows + new_rows);
    let mut edited = |id, n| {
        let mut row = Row::new(!control, id);
        if id < rows {
            // The last preparation batch wraps to the first rows.
            let stamp = if id < wrapped {
                fill_count - 1
            } else {
                id / fill
            };
            row = row.stamped_fill(stamp);
        }
        row.put(Some(revisions.next(id, n + 1)), edits)
    };
    let batches = match history {
        History::Sequential => chunks(fill, fill_count, &|at| at, &mut filled),
        History::Scattered => chunks(fill, fill_count, &scatter, &mut filled),
        History::Edits => chunks(100, rows / 100, &scatter, &mut edited),
        History::Aged => chunks(100, aged_count, &scatter, &mut edited),
        History::Accreting => (0..aged_count)
            .map(|n| {
                let hot = (0..90).map(|at| scatter((n * 90 + at) % rows));
                let new = rows + n * 10..rows + (n + 1) * 10;
                Batch::new(hot.chain(new).map(|id| edited(id, n))).unwrap()
            })
            .collect(),
    };
    let strict = matches!(history, History::Aged | History::Accreting);
    let mut commits: Vec<_> = (batches.into_iter().enumerate())
        .map(|(n, b)| {
            (
                b,
                if strict {
                    Durability::Strict
                } else {
                    every_tenth(n)
                },
            )
        })
        .collect();
    commits.push((Batch::default(), Durability::Strict));
    commits
}

/// What a history served at a supply of worker opportunities wrote and held.
#[derive(Debug, Default)]
pub(crate) struct Served {
    pub(crate) input: u64,
    pub(crate) written: u64,
    pub(crate) offers: u64,
    pub(crate) waits: u64,
    /// Requests refused at least once.
    pub(crate) waited: u64,
    /// The most runs listed, and both logs' most records, entries and charged extent.
    pub(crate) runs: usize,
    pub(crate) logs: (u64, u64, u64),
    /// The most one commit call wrote, its syncs and the slices it ran.
    pub(crate) call: (u64, u64, u64),
    /// The slices the service owed and the records' 256 KiB units of the commits that
    /// owed them.
    pub(crate) owed: (u64, u64),
    pub(crate) rest: f64,
    /// The most one worker slice wrote: the most a request waited behind.
    pub(crate) slice: u64,
    /// Each strict batch's time from its enqueueing to its reply, in nanoseconds.
    pub(crate) strict: Vec<u64>,
    /// At rest, the value files' bytes no listed pointer names, and their most at any
    /// sample.
    pub(crate) dead: u64,
    pub(crate) peak_dead: u64,
    /// A request refused with no slice left to run: the store refuses it for good.
    pub(crate) stuck: bool,
    /// The bytes of every live key and value at the end.
    pub(crate) live: u64,
    /// What the layout counted, at rest.
    pub(crate) counts: exact_store_web::native::runs::Counts,
    /// Offers refused while the space bound bound, the bytes refused offers wrote, and the
    /// most slices one request waited on space.
    pub(crate) space: (u64, u64, u64),
    /// Worker slices run.
    pub(crate) slices: u64,
    /// At rest, the value files' bytes past their header units and their referenced bytes.
    pub(crate) values: (u64, u64),
    /// At rest, the files of parts by kind (`at_rest`).
    pub(crate) parts: String,
}

/// Serves `history` at `rows`: `supply` worker slices before each offer, or with `None`
/// the service of §3.3 (the slices owed, then as many as a refused request needs), on a
/// layout seeded with `seed`.
pub(crate) fn serve(
    history: History,
    rows: u32,
    supply: Option<usize>,
    edits: EditKind,
    seed: exact_store_web::native::runs::Seed,
) -> Served {
    serve_shaped(history, rows, false, supply, edits, seed)
}

/// `serve` of mixed rows, or with `control` of the control rows.
pub(crate) fn serve_shaped(
    history: History,
    rows: u32,
    control: bool,
    supply: Option<usize>,
    edits: EditKind,
    seed: exact_store_web::native::runs::Seed,
) -> Served {
    serve_seeded(
        history,
        rows,
        control,
        supply,
        edits,
        seed,
        ServiceSeed::None,
    )
}

/// `serve_shaped` with the worker's service seeded.
pub(crate) fn serve_seeded(
    history: History,
    rows: u32,
    control: bool,
    supply: Option<usize>,
    edits: EditKind,
    seed: exact_store_web::native::runs::Seed,
    service: ServiceSeed,
) -> Served {
    let host = NativeDirectory::new(1, Options::default()).with_seed(seed);
    serve_on(host, history, rows, control, supply, edits, service)
}

pub(crate) fn one_mib_directory() -> NativeDirectory {
    NativeDirectory::with_options(
        1,
        Options {
            freeze_bytes: 1 << 20,
            ..Options::default()
        },
    )
}

pub(crate) fn serve_on(
    host: NativeDirectory,
    history: History,
    rows: u32,
    control: bool,
    supply: Option<usize>,
    edits: EditKind,
    service: ServiceSeed,
) -> Served {
    let dir = tempfile::tempdir().unwrap();
    let mut h = host.with_descriptors(8).create(dir.path(), 1, 1).unwrap();
    h.seed_service(service);
    let mut live = BTreeMap::new();
    let put = |batch: &Batch, live: &mut BTreeMap<Vec<u8>, usize>| {
        for (key, value) in batch.entries() {
            live.insert(key.to_vec(), key.len() + value.map_or(0, <[u8]>::len));
        }
    };
    if matches!(history, History::Edits | History::Aged | History::Accreting) {
        for (batch, durability) in shaped(History::Sequential, rows, control, EditKind::Stamp) {
            put(&batch, &mut live);
            while h.commit(&batch, durability) == Err(Refusal::Busy) {
                h.maintain().unwrap();
            }
        }
        while h.maintain().unwrap() {}
    }
    h.take_io();
    let mut s = Served::default();
    let sample = |h: &mut exact_store_file_host::Handle, s: &mut Served| {
        let (records, entries, extent) = h.log_occupancy();
        s.logs = (
            s.logs.0.max(records),
            s.logs.1.max(entries),
            s.logs.2.max(extent),
        );
        s.runs = s.runs.max(h.layout_tables().unwrap().len());
        s.peak_dead = s.peak_dead.max(h.layout_counts().dead[3]);
    };
    let slice = |h: &mut exact_store_file_host::Handle, s: &mut Served| {
        if s.stuck {
            return false;
        }
        let io = h.take_io();
        s.slices += 1;
        let more = h.maintain().unwrap();
        let wrote = h.take_io().write_bytes;
        s.written += io.write_bytes + wrote;
        s.slice = s.slice.max(wrote);
        sample(h, s);
        more
    };
    for (batch, durability) in shaped(history, rows, control, edits) {
        put(&batch, &mut live);
        s.input += batch
            .entries()
            .map(|(k, v)| k.len() + v.map_or(0, <[u8]>::len))
            .sum::<usize>() as u64;
        let bytes = 4 + batch
            .entries()
            .map(|(k, v)| 8 + k.len() + v.map_or(0, <[u8]>::len))
            .sum::<usize>();
        let entries = batch.entries().count();
        let offers = s.offers;
        let enqueued = std::time::Instant::now();
        let mut idle = 0;
        let mut waited_on_space = None;
        while !s.stuck {
            match supply {
                Some(k) => {
                    for at in 0..k {
                        if !slice(&mut h, &mut s) {
                            idle += usize::from(at == 0);
                            break;
                        }
                    }
                }
                None => loop {
                    if !h.commit_held(bytes, entries) {
                        break;
                    }
                    if !slice(&mut h, &mut s) {
                        idle += 1;
                        break;
                    }
                    idle = 0;
                },
            }
            s.written += h.take_io().write_bytes;
            s.offers += 1;
            let owed = h.owed_slices();
            let binds = h.space_binds();
            let reply = h.commit(&batch, durability);
            let io = h.take_io();
            if reply.is_err() {
                s.space.1 += io.write_bytes;
            }
            if reply == Err(Refusal::Busy) && binds {
                s.space.0 += 1;
                waited_on_space.get_or_insert(s.slices);
            }
            s.written += io.write_bytes;
            assert_eq!(io.maintenance_slices, 0, "a commit call ran maintenance");
            s.call = (s.call.0.max(io.write_bytes), s.call.1.max(io.sync_calls), 0);
            sample(&mut h, &mut s);
            match reply {
                Ok(()) => {
                    if durability == Durability::Strict {
                        s.strict.push(enqueued.elapsed().as_nanos() as u64);
                    }
                    if h.owed_slices() > owed {
                        s.owed.0 += h.owed_slices() - owed;
                        s.owed.1 +=
                            (bytes as u64 - 4 - 4 * entries as u64 + 32).div_ceil(256 << 10);
                    }
                    s.waited += u64::from(s.offers > offers + 1);
                    if let Some(since) = waited_on_space {
                        s.space.2 = s.space.2.max(s.slices - since);
                    }
                    break;
                }
                Err(Refusal::Busy) => {
                    s.waits += 1;
                    s.stuck = idle > 2 || s.waits > 1_000_000;
                }
                Err(e) => panic!("{history:?} refused {e:?}"),
            }
        }
    }
    while slice(&mut h, &mut s) {}
    s.dead = h.layout_counts().dead[3];
    s.counts = h.layout_counts();
    s.values = (h.value_files().iter()).fold((0, 0), |(u, r), f| (u + f.1, r + f.2));
    s.parts = at_rest(&h, 16 << 20);
    let disk: u64 = std::fs::read_dir(dir.path())
        .unwrap()
        .flat_map(|e| {
            let e = e.unwrap();
            match e.file_type().unwrap().is_dir() {
                true => std::fs::read_dir(e.path())
                    .unwrap()
                    .map(|f| f.unwrap().metadata().unwrap().len())
                    .collect(),
                false => vec![e.metadata().unwrap().len()],
            }
        })
        .sum();
    s.live = live.values().sum::<usize>() as u64;
    s.rest = disk as f64 / s.live as f64;
    s
}

/// The four histories at one, two and three worker opportunities an offer and under the
/// service: no commit call runs maintenance, the runs a read consults never pass six, and
/// both logs stay inside their bound. Waits and bytes are recorded, not bounded.
#[test]
#[ignore = "the four mixed histories at 24,000 rows (EXACT_HISTORY_ROWS), hourly"]
fn four_histories_keep_runs_and_logs_within_their_bounds() {
    let rows = std::env::var("EXACT_HISTORY_ROWS").map_or(24_000, |r| r.parse().unwrap());
    let only = std::env::var("EXACT_HISTORY").ok();
    let edits = history_edits();
    for history in [
        History::Sequential,
        History::Scattered,
        History::Edits,
        History::Aged,
    ] {
        if only
            .as_ref()
            .is_some_and(|o| !format!("{history:?}").eq_ignore_ascii_case(o))
        {
            continue;
        }
        for supply in [Some(1), Some(2), Some(3), None] {
            let started = std::time::Instant::now();
            let s = serve(history, rows, supply, edits, Default::default());
            println!(
                "HISTORY {history:?} {rows} edits={edits} supply {supply:?}: {:.3} written a byte, {} waits of {} offers by {} requests, runs {}, logs {:?}, call {:?}, owed {:?}, rest {:.3}, largest slice {}, dead value bytes {}, {:?}",
                s.written as f64 / s.input as f64, s.waits, s.offers, s.waited, s.runs, s.logs, s.call, s.owed, s.rest, s.slice, s.dead, started.elapsed()
            );
            let options = Options::default();
            let (records, entries, extent) = s.logs;
            assert!(!s.stuck, "{history:?} refused a request at rest");
            assert!(s.runs <= 6, "{history:?} consulted {} runs", s.runs);
            assert!(
                records <= (exact_store_api::MAX_BATCH_BYTES + 32) as u64
                    && entries <= options.replay_entries
                    && extent <= options.backpressure_bytes,
                "{history:?} passed the logs' bound: {:?}",
                s.logs
            );
        }
    }
}

/// The aged history's strict batches of 100 under the service, from enqueueing to reply:
/// their count, median, 95th and 99th percentiles and most, at 3,000 and 24,000 rows.
#[test]
#[ignore = "timed strict batches of the aged history, run alternately against a control"]
fn strict_batches_from_enqueue_to_reply() {
    let edits = history_edits();
    for rows in [3_000, 24_000] {
        let mut t = serve(History::Aged, rows, None, edits, Default::default()).strict;
        t.sort_unstable();
        let at = |q: f64| t[((t.len() - 1) as f64 * q).round() as usize] as f64 / 1e6;
        println!(
            "STRICT {rows} edits={edits}: {} batches, p50 {:.2} ms, p95 {:.2}, p99 {:.2}, most {:.2}",
            t.len(),
            at(0.5),
            at(0.95),
            at(0.99),
            at(1.0)
        );
    }
}

pub(crate) fn history_edits() -> EditKind {
    let word = std::env::var("EXACT_HISTORY_EDITS")
        .ok()
        .map(|kind| format!("edits={kind}"));
    EditKind::argument(word.as_deref())
}

/// The files of parts at rest by kind: open by stream and sealed, each with its
/// count, its bytes past the header unit and the dead among them, and the sealed files a
/// quarter dead or more, which cleaning would take.
pub(crate) fn at_rest(h: &exact_store_file_host::Handle, seal: u64) -> String {
    let files = h.part_files();
    let mut kinds = std::collections::BTreeMap::<String, [u64; 3]>::new();
    let mut takeable = 0;
    for &(_, stream, used, live) in &files {
        let kind = match stream {
            Some(s) => format!("open in stream {s}"),
            None => "sealed".to_string(),
        };
        let dead = used.saturating_sub(live);
        takeable += u64::from(stream.is_none() && dead > 0 && dead * 4 >= used);
        let k = kinds.entry(kind).or_default();
        (k[0], k[1], k[2]) = (k[0] + 1, k[1] + used, k[2] + dead);
    }
    let (used, live) = files.iter().fold((0, 0), |(u, l), f| (u + f.2, l + f.3));
    let dead = used - live;
    let over = (used * 2 > live * 3 && dead > seal / 4) || dead > seal;
    format!(
        "files of parts at rest (count, bytes past headers, dead) {kinds:?}; {used} B over {live} B reachable, {dead} B dead; the trigger is {over}, {takeable} sealed files a quarter dead"
    )
}

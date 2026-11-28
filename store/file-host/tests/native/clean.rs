//! Cleaning of value files under the worker's service (LLP 1172.026.004.002.002, its fourth
//! slice), each law counted at 3,000 and 24,000 mixed rows, eightfold apart.
use crate::pace::{
    history_edits, one_mib_directory, serve_on, serve_shaped, EditKind, History, Served,
};
use exact_store_file_host::{NativeDirectory, ServiceSeed};
use exact_store_web::native::runs::Seed;
use exact_store_web::Options;

/// One history's reading under the service.
fn line(history: History, rows: u32, s: &Served) -> String {
    format!(
        "{history:?} {rows}: {:.3} written a byte ({} / {}), {} refusals of {} offers, stuck {}, dead value bytes peak {} rest {}, rest {:.3} of live, largest slice {}, values {:?} plan {} admitted {}, files {:?}; {}",
        s.written as f64 / s.input as f64,
        s.written,
        s.input,
        s.waits,
        s.offers,
        s.stuck,
        s.peak_dead,
        s.dead,
        s.rest,
        s.slice,
        s.counts.values,
        s.counts.plan,
        s.counts.admitted,
        s.counts.files,
        s.parts
    )
}

#[test]
#[ignore = "a reading of the mixed histories under the service (EXACT_HISTORY, EXACT_HISTORY_ROWS)"]
fn mixed_histories_reading() {
    let rows = std::env::var("EXACT_HISTORY_ROWS").map_or(24_000, |r| r.parse().unwrap());
    let only = std::env::var("EXACT_HISTORY").ok();
    let control = std::env::var("EXACT_CONTROL").is_ok();
    let edits = history_edits();
    for history in [
        History::Sequential,
        History::Scattered,
        History::Edits,
        History::Aged,
    ] {
        let named = format!("{history:?}");
        if only
            .as_ref()
            .is_some_and(|o| !named.eq_ignore_ascii_case(o))
        {
            continue;
        }
        let started = std::time::Instant::now();
        let seed = match std::env::var("EXACT_SEED").as_deref() {
            Ok("flat") => Seed::FlatValueTrigger,
            Ok("fullest") => Seed::FullestValuesFirst,
            Ok("rest") => Seed::FlatRestAllowance,
            _ => Seed::None,
        };
        let s = serve_shaped(history, rows, control, None, edits, seed);
        println!("{} {:?}", line(history, rows, &s), started.elapsed());
    }
}

/// A small deterministic generator.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % u64::from(n)) as u32
    }
}

/// The hard case's batch: key `n`'s value of 4,097 bytes, and with `pad` three inline rows
/// of 4,000 bytes after it, so each pointer has a part of about 16 KiB to itself.
fn hard_batch(keys: &[u32], revision: u32, pad: bool) -> exact_store_api::Batch {
    use exact_store_api::Operation;
    let mut ops = Vec::new();
    for &n in keys {
        let mut value = vec![(n % 251) as u8; 4_097];
        value[..4].copy_from_slice(&revision.to_be_bytes());
        ops.push(Operation::Put([&n.to_be_bytes()[..], &[0]].concat(), value));
        for at in 1..4u8 {
            if pad {
                let key = [&n.to_be_bytes()[..], &[at]].concat();
                ops.push(Operation::Put(key, vec![at; 4_000]));
            }
        }
    }
    exact_store_api::Batch::new(ops).unwrap()
}

/// What the hard case did: bulk batches offered and refused, the most batches a marked file
/// waited to retire, the owed merges' bytes written and freed, and the largest publication.
#[derive(Debug, Default)]
struct Hard {
    batches: u64,
    refused: u64,
    marked: usize,
    waited: u64,
    forced: [u64; 2],
    largest: u64,
}

/// `keys` keys of 4,097-byte values, each beside 12,000 bytes of inline rows in parts of at
/// most 16 KiB, then random overwrites of the values in bulk batches of 100 for seven
/// turnovers of the live set, under the service. A request the worker cannot make room for
/// is refused for good.
fn hard(keys: u32, seed: Seed) -> Result<Hard, String> {
    use exact_store_api::{Durability, Refusal, Store};
    let dir = tempfile::tempdir().unwrap();
    let limits = exact_store_web::native::parts::Limits {
        cap: 16 << 10,
        floor: 4 << 10,
    };
    let mut h = exact_store_file_host::NativeDirectory::new(1, Default::default())
        .with_seed(seed)
        .with_descriptors(8)
        .with_parts(limits, 0)
        .create(dir.path(), 1, 1)
        .unwrap();
    let all: Vec<u32> = (0..keys).collect();
    for chunk in all.chunks(100) {
        let batch = hard_batch(chunk, 0, true);
        while h.commit(&batch, Durability::Relaxed) == Err(Refusal::Busy) {
            h.maintain().unwrap();
        }
    }
    while h.maintain().unwrap() {}
    let mut r = Random(0x1172_0264);
    let mut out = Hard::default();
    let mut first: std::collections::BTreeMap<u32, u64> = Default::default();
    for revision in 1..=keys * 7 / 100 {
        let chosen: Vec<u32> = (0..100).map(|_| r.below(keys)).collect();
        let batch = hard_batch(&chosen, revision, false);
        let (bytes, entries) = (4 + 100 * (8 + 5 + 4_097), 100);
        out.batches += 1;
        let mut idle = 0;
        loop {
            while h.commit_held(bytes, entries) {
                if !h.maintain().map_err(|e| format!("a slice failed: {e:?}"))? {
                    idle += 1;
                    break;
                }
            }
            match h.commit(&batch, Durability::Strict) {
                Ok(()) => break,
                Err(Refusal::Busy) if idle < 3 => out.refused += 1,
                Err(e) => {
                    return Err(format!(
                        "the store refused a bulk commit for good at batch {revision}: {e:?}, {:?}",
                        h.layout_counts().values
                    ))
                }
            }
        }
        let files = h.value_files();
        for &(number, ..) in files.iter().filter(|f| f.3) {
            first.entry(number).or_insert(revision.into());
        }
        out.marked = out.marked.max(first.len());
        first.retain(|number, since| {
            let listed = files.iter().any(|f| f.0 == *number);
            if !listed {
                out.waited = out.waited.max(u64::from(revision) - *since);
            }
            listed
        });
    }
    while h.maintain().unwrap() {}
    let counts = h.layout_counts();
    (out.forced, out.largest) = (counts.forced, counts.largest);
    Ok(out)
}

/// The bulk batches a marked file may wait to retire.
const MARKED_WAIT: u64 = 16;

#[test]
#[ignore = "the hard case at 1,024 and 8,192 keys (EXACT_HARD_KEYS), hourly"]
fn the_hard_case_never_stops_the_store() {
    let sizes = std::env::var("EXACT_HARD_KEYS").map_or(vec![1_024, 8_192], |k| {
        k.split(',').map(|k| k.parse().unwrap()).collect()
    });
    for keys in sizes {
        let started = std::time::Instant::now();
        let hard = hard(keys, Seed::None).unwrap();
        println!("HARD {keys}: {hard:?} {:?}", started.elapsed());
        assert!(hard.waited <= MARKED_WAIT, "{hard:?}");
        // An owed merge writes at most four bytes for each it frees.
        assert!(hard.forced[0] <= hard.forced[1] * 4, "{hard:?}");
        assert!(hard.largest <= 4 << 20, "{hard:?}");
    }
}

/// The aged history at one worker opportunity an offer: whether the space bound bound, a
/// refused commit wrote nothing, and how many slices the worker took to release it.
fn bound(
    rows: u32,
    seed: Seed,
    service: exact_store_file_host::ServiceSeed,
) -> Result<String, String> {
    let history = match std::env::var("EXACT_HISTORY").as_deref() {
        Ok("aged") => History::Aged,
        _ => History::Accreting,
    };
    let s = crate::pace::serve_seeded(
        history,
        rows,
        false,
        Some(1),
        history_edits(),
        seed,
        service,
    );
    let reading = format!(
        "{}, refused on space {}, refused writes {} B, most slices waiting on space {}",
        line(history, rows, &s),
        s.space.0,
        s.space.1,
        s.space.2
    );
    Ok(reading)
}

/// The calls a request may wait on space: sixteen publications, each at most seven calls
/// of 512 KiB, its sync and its root (LLP 1172.026.004.002.003 §9); and the dead value
/// bytes the accreting history may peak at with the bound and must pass without it.
const SPACE_WAIT: u64 = 16 * (7 + 2);
const DEAD_PEAK: u64 = 450 << 20;

#[test]
#[ignore = "the space bound on the accreting history at one opportunity an offer, hourly"]
fn the_space_bound_binds_and_the_worker_releases_it() {
    let read = |host, seed| {
        serve_on(
            host,
            History::Accreting,
            24_000,
            false,
            Some(1),
            EditKind::Stamp,
            seed,
        )
    };
    let current = read(
        NativeDirectory::new(1, Options::default()),
        ServiceSeed::None,
    );
    println!(
        "2 MiB: {}, space {:?}",
        line(History::Accreting, 24_000, &current),
        current.space
    );
    assert_eq!(current.space.1, 0);
    assert!(current.space.2 <= SPACE_WAIT && current.peak_dead <= DEAD_PEAK && !current.stuck);
    // This history at 2 MiB stays below the space admission threshold.
    // Keep the 1 MiB fixture to exercise actual space refusals.
    let s = read(one_mib_directory(), ServiceSeed::None);
    let reading = line(History::Accreting, 24_000, &s);
    println!("{reading}, space {:?}", s.space);
    assert!(s.space.0 > 0, "the bound never bound: {reading}");
    assert_eq!(s.space.1, 0, "a refused commit wrote: {reading}");
    assert!(s.space.2 <= SPACE_WAIT, "{:?}: {reading}", s.space);
    assert!(s.peak_dead <= DEAD_PEAK && !s.stuck, "{reading}");
    // The seed: no space bound, and dead value bytes pass the peak.
    let seeded = read(one_mib_directory(), ServiceSeed::NoSpaceBound);
    println!(
        "NoSpaceBound: {}",
        line(History::Accreting, 24_000, &seeded)
    );
    assert!(seeded.peak_dead > DEAD_PEAK);
}

#[test]
#[ignore = "a reading of the space bound at one opportunity an offer (EXACT_BOUND_SEED)"]
fn space_bound_reading() {
    let rows = std::env::var("EXACT_HISTORY_ROWS").map_or(24_000, |r| r.parse().unwrap());
    let (seed, service) = match std::env::var("EXACT_BOUND_SEED").as_deref() {
        Ok("none") => (Seed::None, exact_store_file_host::ServiceSeed::NoSpaceBound),
        Ok("shared") => (Seed::SharedStalled, Default::default()),
        _ => (Seed::None, Default::default()),
    };
    println!("BOUND {}", bound(rows, seed, service).unwrap());
}

/// A 16 KiB value of key `n` at `revision`.
fn large(n: u32, revision: u32) -> Vec<u8> {
    let mut value = vec![(n % 251) as u8; 16 << 10];
    value[..4].copy_from_slice(&revision.to_be_bytes());
    value
}

/// What relocations did over a two-wave store.
#[derive(Debug, Default)]
struct Relocations {
    slices: u64,
    read: u32,
    retired: u64,
    idle: u64,
    plan: i64,
    admitted: i64,
    largest: u64,
}

/// Two waves of `keys` 16 KiB values in 1 MiB value files and parts of at most 16 KiB: the
/// first in key order, so each of its files is named by the one or two parts that hold its
/// keys; the second overwriting three keys in four in scattered order, so its files' bits
/// alias the first's in every part's set. At rest, cleaning relocates the first wave's
/// files, a slice of at most 192 KiB at a time; the independent reader reads the layout
/// each relocation slice publishes, at most `samples` of them, the store is reopened once
/// mid-relocation, and every get agrees with the map at rest.
fn relocations(keys: u32, samples: u32, seed: Seed) -> Result<Relocations, String> {
    use super::reference;
    use exact_store_api::{Batch, Durability, Operation, Refusal, Store, StoreDirectory};
    let root = tempfile::tempdir().unwrap();
    let limits = exact_store_web::native::parts::Limits {
        cap: 16 << 10,
        floor: 4 << 10,
    };
    let host = exact_store_file_host::NativeDirectory::new(7, Default::default())
        .with_seed(seed)
        .with_descriptors(8)
        .with_seal(1 << 20)
        .with_parts(limits, 0);
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let mut map = std::collections::BTreeMap::new();
    let scatter = |n: u32| (u64::from(n) * 7_919 % u64::from(keys)) as u32;
    let waves: [Vec<u32>; 2] = [
        (0..keys).collect(),
        (0..keys).map(scatter).filter(|n| n % 4 != 0).collect(),
    ];
    for (revision, wave) in waves.iter().enumerate() {
        for chunk in wave.chunks(48) {
            let ops = chunk.iter().map(|&n| {
                let value = large(n, revision as u32);
                map.insert(n.to_be_bytes().to_vec(), value.clone());
                Operation::Put(n.to_be_bytes().to_vec(), value)
            });
            let batch = Batch::new(ops).unwrap();
            while h.commit(&batch, Durability::Relaxed) == Err(Refusal::Busy) {
                h.maintain().map_err(|e| format!("a slice failed: {e:?}"))?;
            }
        }
    }
    let mut out = Relocations::default();
    let mut reopened = false;
    loop {
        let before = h.layout_counts().values[6];
        let more = h.maintain().map_err(|e| format!("a slice failed: {e:?}"))?;
        if h.layout_counts().values[6] > before {
            out.slices += 1;
            if out.read < samples {
                out.read += 1;
                let outcome = reference(root.path());
                if !matches!(outcome, exact_store_reader::Outcome::Store(_)) {
                    return Err(format!(
                        "the reader refused relocation slice {} at {keys} keys: {outcome:?}",
                        out.slices
                    ));
                }
            }
            if out.slices == 3 && !reopened {
                reopened = true;
                drop(h);
                h = host.open(root.path(), 2).unwrap();
                continue;
            }
        }
        if !more {
            break;
        }
    }
    let counts = h.layout_counts();
    agree_rows(&h, &map).map_err(|e| format!("at rest: {e}"))?;
    let exact_store_reader::Outcome::Store(s) = reference(root.path()) else {
        return Err(format!(
            "the reader refused the store at rest at {keys} keys"
        ));
    };
    if s.rows != map.into_iter().collect::<Vec<_>>() {
        return Err(format!("the reader read other rows at rest at {keys} keys"));
    }
    out.retired = counts.values[2];
    out.idle = counts.values[5];
    (out.plan, out.admitted, out.largest) = (counts.plan, counts.admitted, counts.largest);
    Ok(out)
}

#[test]
#[ignore = "a reading of relocations over two waves (EXACT_RELOCATION_SEED)"]
fn relocation_reading() {
    let seed = match std::env::var("EXACT_RELOCATION_SEED").as_deref() {
        Ok("unconfirmed") => Seed::Unconfirmed,
        Ok("set") => Seed::SetOnlyR,
        Ok("skip") => Seed::SkipsOnePart,
        _ => Seed::None,
    };
    for keys in [1_024, 8_192] {
        println!("RELOCATIONS {keys}: {:?}", relocations(keys, 24, seed));
    }
}

/// Every get, gather and range of `h` agrees with `map`.
fn agree_rows(
    h: &exact_store_file_host::Handle,
    map: &std::collections::BTreeMap<Vec<u8>, Vec<u8>>,
) -> Result<(), String> {
    use exact_store_api::{Bound, Range, Store};
    for (key, value) in map {
        if h.get(key).map_err(|e| format!("get: {e:?}"))?.as_ref() != Some(value) {
            return Err(format!("a get of {key:?} disagrees with the map"));
        }
    }
    let keys: Vec<&Vec<u8>> = map.keys().collect();
    for chunk in keys.chunks(64) {
        let asked: Vec<&[u8]> = chunk.iter().map(|k| k.as_slice()).collect();
        let answers = h.get_many(&asked).map_err(|e| format!("gather: {e:?}"))?;
        for (key, answer) in asked.iter().zip(answers) {
            if answer.as_ref() != map.get(*key) {
                return Err("a gather disagrees with the map".into());
            }
        }
    }
    let mut ranged = Vec::new();
    let all = Range {
        lo: Bound::Unbounded,
        hi: Bound::Unbounded,
        limit: usize::MAX,
        reverse: false,
    };
    (h.range(all, &mut |k, v| {
        ranged.push((k.to_vec(), v.to_vec()));
        true
    }))
    .map_err(|e| format!("range: {e:?}"))?;
    if ranged.len() != map.len() || ranged.iter().zip(map).any(|(a, b)| (&a.0, &a.1) != b) {
        return Err("a range disagrees with the map".into());
    }
    Ok(())
}

#[test]
#[ignore = "relocations over two waves at 1,024 and 8,192 keys, hourly"]
fn relocations_resume_and_never_leave_a_dangling_pointer() {
    for keys in [1_024, 8_192] {
        let r = relocations(keys, 24, Seed::None).unwrap();
        println!("{keys} keys: {r:?}");
        // Every candidate rewritten was confirmed, and no file's rewrites passed the plan's
        // R, nor its R the bound it was taken under.
        assert!(r.retired > 0 && r.slices > r.retired, "{r:?}");
        assert_eq!((r.idle, r.plan, r.admitted), (0, 0, 0), "{r:?}");
    }
    // The seeds: R from the set alone, which a part rewritten in two slices passes; a
    // relocation that passes over a part naming its file, whose pointer the reader then
    // finds dangling; and relocated pointers moved, dropped or duplicated.
    let set = relocations(1_024, 24, Seed::SetOnlyR).unwrap();
    assert!(set.plan > 0, "{set:?}");
    println!("set-only R: rewrote {} B past its plan", set.plan);
    for seed in [
        Seed::SkipsOnePart,
        Seed::RelocatedMoved,
        Seed::RelocatedDropped,
        Seed::RelocatedDuplicated,
    ] {
        let refusal = relocations(1_024, 24, seed).unwrap_err();
        assert!(
            refusal.contains("the reader refused"),
            "{seed:?}: {refusal}"
        );
        println!("{seed:?}: {refusal}");
    }
}

#[test]
#[ignore = "relocations over two waves at 8,192 keys, hourly"]
fn a_two_wave_store_rewrites_only_the_parts_that_point_into_a_file() {
    let r = relocations(8_192, 0, Seed::None).unwrap();
    assert_eq!(r.idle, 0, "{r:?}");
    // The seed: every candidate the file's bit suggests rewritten unconfirmed.
    let seeded = relocations(8_192, 0, Seed::Unconfirmed).unwrap();
    assert!(seeded.idle > 0, "{seeded:?}");
    println!(
        "{} parts rewritten that named no relocated file",
        seeded.idle
    );
}

/// Each history holds the 2 MiB reading plus a twentieth. The mixed histories
/// also hold the replay's figure plus a twentieth (LLP 1172.026.004.002.002 §6).
type Figure = (History, u32, bool, Option<f64>, f64);
const FIGURES: [Figure; 12] = [
    (History::Sequential, 3_000, false, Some(2.030), 2.031),
    (History::Scattered, 3_000, false, Some(2.038), 2.042),
    (History::Edits, 3_000, false, Some(2.566), 2.609),
    (History::Aged, 3_000, false, Some(2.658), 2.274),
    (History::Sequential, 24_000, false, Some(2.029), 2.028),
    (History::Scattered, 24_000, false, Some(2.071), 2.070),
    (History::Edits, 24_000, false, Some(3.321), 2.261),
    (History::Aged, 24_000, false, Some(3.017), 2.109),
    // Seven larger flushes append 424,842 B more than twelve smaller ones.
    (History::Sequential, 64_000, true, None, 2.078144),
    // Merges into the oldest run save 5,307,288 B. Part cleaning adds 1,914,778 B.
    (History::Scattered, 64_000, true, None, 3.400876),
    // Larger flushes owe eight part-cleaning publications (18,363,960 B).
    // Fewer join bytes offset part of the cost, for 12,730,960 B added overall.
    (History::Edits, 64_000, true, None, 6.291857),
    // Fewer joins and smaller level-merge writes save 59,733,930 B together.
    // The larger flush cadence adds 18,363,960 B of part cleaning.
    (History::Aged, 64_000, true, None, 7.073706),
];

fn write_ratchet(ratio: f64, ceiling: f64) -> Result<(), String> {
    if ratio <= ceiling {
        Ok(())
    } else {
        Err(format!(
            "{ratio:.6} B/B over its ratchet of {ceiling:.6} B/B"
        ))
    }
}

#[test]
fn uniform_write_ratchets_refuse_ten_percent_excess() {
    for &(history, rows, _, _, ours) in FIGURES.iter().filter(|f| f.2) {
        let ceiling = ours * 1.05;
        let refusal = write_ratchet(ceiling * 1.10, ceiling).unwrap_err();
        println!("{history:?} {rows}: {refusal}");
    }
}

/// The mixed aged history's outer limit, bytes written a byte. The control's figure is
/// over it: its parts, not its value files, are rewritten.
const AGED: f64 = 4.19;

/// The checks of one history's reading: nothing refused, bytes within the replay's bound
/// and the ratchet, value files at rest within 1.5 times their referenced bytes and the
/// rest allowance, the mixed edits and aged histories resting within 1.5 times live, and
/// no publication over 4 MiB.
fn judged((history, rows, control, replay, ours): Figure, s: &Served) -> Result<String, String> {
    let reading = line(history, rows, s);
    let ratio = s.written as f64 / s.input as f64;
    let (used, referenced) = s.values;
    let allowance = (referenced / 8).clamp(2 << 20, 16 << 20);
    let failed: Vec<String> = [
        (s.waits > 0 || s.stuck, "a request was refused".into()),
        (
            history == History::Aged && !control && ratio > AGED,
            format!("over the aged history's {AGED}"),
        ),
        (
            used * 2 > referenced * 3 + allowance * 2,
            format!("value files rest at {used} B over {referenced} B referenced"),
        ),
        (
            matches!(history, History::Edits | History::Aged) && !control && s.rest > 1.5,
            format!("rests at {:.3} of live", s.rest),
        ),
        (
            s.counts.largest > 4 << 20,
            format!("a publication wrote {}", s.counts.largest),
        ),
    ]
    .into_iter()
    .filter_map(|(failed, why)| failed.then_some(why))
    .chain(
        replay
            .filter(|r| ratio > r * 1.05)
            .map(|r| format!("{ratio:.6} B/B over the replay's {r} and a twentieth")),
    )
    .chain(write_ratchet(ratio, ours * 1.05).err())
    .collect();
    match failed.is_empty() {
        true => Ok(reading),
        false => Err(format!("{reading}: {}", failed.join("; "))),
    }
}

/// Serves the histories `only` names (all where it is empty) on four threads, each judged.
fn histories(seed: Seed, only: &[(History, u32)]) -> Vec<Result<String, String>> {
    let chosen: Vec<_> = (FIGURES.iter().copied())
        .filter(|f| only.is_empty() || only.contains(&(f.0, f.1)))
        .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| loop {
                let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(&figure) = chosen.get(at) else { break };
                let s = serve_on(
                    NativeDirectory::new(1, Options::default()).with_seed(seed),
                    figure.0,
                    figure.1,
                    figure.2,
                    None,
                    EditKind::Stamp,
                    ServiceSeed::None,
                );
                results.lock().unwrap().push((at, judged(figure, &s)));
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|r| r.0);
    results.into_iter().map(|r| r.1).collect()
}

#[test]
#[ignore = "the twelve histories under the service and three seeds, about ten minutes, hourly"]
fn the_histories_write_within_their_bounds_under_the_service() {
    let readings = histories(Seed::None, &[]);
    for reading in &readings {
        println!("{}", reading.as_ref().unwrap_or_else(|e| e));
    }
    assert!(readings.iter().all(Result::is_ok));
    // The seeds: the flat trigger, over the 24,000-row aged history's ratchet, and the
    // fullest file first, which with jobs appended over calls writes within the 3,000-row
    // one's and rests it past 1.5 times live; the flat 16 MiB allowance, resting the
    // 3,000-row edits past 1.5 times live.
    for (seed, rows) in [
        (Seed::FlatValueTrigger, 24_000),
        (Seed::FullestValuesFirst, 3_000),
    ] {
        let refusal = histories(seed, &[(History::Aged, rows)])
            .remove(0)
            .unwrap_err();
        assert!(
            refusal.contains("ratchet")
                || refusal.contains("replay")
                || refusal.contains("rests at"),
            "{seed:?}: {refusal}"
        );
        println!("{seed:?}: {refusal}");
    }
    let refusal =
        (histories(Seed::FlatRestAllowance, &[(History::Edits, 3_000)]).remove(0)).unwrap_err();
    assert!(refusal.contains("rests at"), "{refusal}");
    println!("FlatRestAllowance: {refusal}");
}

//! Runs as parts on native format 2 (LLP 1172.026.004.002.000 §2.6).
use super::*;

#[cfg(feature = "observe")]
#[path = "apart.rs"]
mod apart;

#[cfg(feature = "observe")]
#[path = "clean.rs"]
mod clean;

#[cfg(feature = "observe")]
#[path = "threshold.rs"]
mod threshold;

fn page_needing_empty_logs() -> (Batch, usize) {
    let key = b"page";
    let value_len =
        exact_store_api::MAX_BATCH_BYTES - 65_562 - exact_store_api::ENTRY_HEADER_BYTES - key.len();
    let page = Batch::new([Operation::Put(key.to_vec(), vec![0; value_len])]).unwrap();
    (page, 4 + 8 + key.len() + value_len)
}

fn options() -> exact_store_web::Options {
    exact_store_web::Options {
        freeze_bytes: 1,
        slice_bytes: 4096,
        ..Default::default()
    }
}

#[test]
fn a_reopened_store_takes_commits() {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, options()).with_descriptors(8);
    let mut h = host.create(root.path(), 11, 1).unwrap();
    for n in 0..4 {
        h.commit(&row(&format!("k{n}"), 40), Durability::Strict)
            .unwrap();
        while h.maintain().unwrap() {}
    }
    drop(h);
    let mut h = host.open(root.path(), 3).unwrap();
    h.commit(&row("k9", 40), Durability::Strict).unwrap();
    while h.maintain().unwrap() {}
    agree(root.path(), &h, 5);
}

/// A small deterministic generator.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

// The two 400-batch workloads. Each entry advances the batch generator past six
// draws per probe group in the original workload, regardless of this run's calls.
const MOSTLY_ONE_PAGE: [u8; 400] = [
    5, 1, 1, 1, 1, 1, 1, 4, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 3, 1, 1, 1, 1, 1, 1, 1, 1, 7, 4, 1, 1,
    1, 1, 1, 1, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 6, 5, 1, 1, 1, 1, 1, 1, 14, 8, 1, 1, 1, 1, 1, 3, 1,
    1, 1, 1, 1, 1, 1, 1, 6, 4, 1, 1, 1, 1, 1, 1, 18, 11, 1, 1, 1, 1, 1, 1, 3, 1, 1, 1, 1, 1, 1, 6,
    5, 13, 1, 1, 1, 1, 1, 1, 1, 4, 1, 1, 1, 1, 1, 1, 1, 1, 24, 4, 3, 6, 4, 4, 4, 8, 1, 1, 1, 1, 1,
    1, 4, 9, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 4, 26, 5, 3, 20, 1, 1, 1, 1, 1, 1, 1, 1, 4, 7, 5, 2,
    6, 4, 7, 9, 1, 1, 1, 1, 1, 1, 1, 48, 1, 1, 1, 1, 1, 1, 1, 1, 1, 4, 4, 6, 4, 3, 1, 1, 1, 1, 1,
    1, 1, 1, 6, 11, 1, 1, 1, 1, 1, 1, 1, 58, 1, 1, 1, 1, 1, 1, 1, 1, 1, 4, 4, 6, 4, 6, 5, 11, 1, 1,
    1, 1, 1, 1, 4, 7, 1, 1, 1, 1, 1, 1, 1, 75, 1, 1, 1, 1, 1, 1, 1, 13, 1, 1, 1, 1, 1, 1, 3, 10, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 4, 9, 4, 3, 5, 4, 8, 1, 1, 1, 1, 1, 1, 6, 9, 1, 1, 1, 1, 1, 1, 6, 17,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 17, 4, 3, 4, 4, 5, 13, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 6, 5, 6, 4, 6,
    10, 1, 1, 1, 1, 1, 19, 5, 20, 1, 1, 1, 1, 1, 1, 1, 1, 6, 5, 6, 4, 2, 7, 4, 10, 1, 1, 1, 1, 1,
    1, 1, 11, 1, 1, 1, 1, 1, 1, 1, 1, 1, 24, 5, 3, 5, 4, 5, 23, 1, 1, 1, 1, 1, 1, 1, 1, 6, 5, 6, 4,
    2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 25, 24, 1, 1, 1, 1, 1, 1, 1, 1, 3, 6, 4, 6, 4, 3, 6, 6,
];
const MULTI_PAGE: [u8; 400] = [
    5, 1, 1, 1, 1, 1, 1, 4, 1, 1, 1, 1, 1, 1, 1, 3, 1, 1, 1, 1, 1, 1, 1, 1, 7, 4, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 3, 1, 1, 1, 1, 1, 1, 6, 5, 1, 1, 1, 1, 1, 1, 1, 15, 4, 2, 1, 1, 1, 1, 1, 1, 1, 3,
    1, 1, 1, 1, 1, 1, 1, 6, 6, 1, 1, 1, 1, 1, 1, 1, 1, 17, 5, 3, 5, 4, 5, 4, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 6, 4, 6, 4, 2, 7, 4, 7, 1, 1, 1, 1, 1, 1, 1, 33, 1, 1, 1, 1, 1, 23, 5, 7, 1, 1, 1, 1, 1,
    1, 1, 1, 5, 5, 4, 4, 7, 4, 2, 9, 1, 1, 1, 1, 1, 1, 1, 1, 1, 4, 27, 4, 3, 3, 5, 23, 1, 1, 1, 1,
    1, 1, 1, 1, 6, 5, 6, 4, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 28, 20, 1, 1, 1, 1, 1, 1, 3, 25, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 4, 7, 4, 2, 1, 1, 1, 1, 1, 1, 1, 32, 5, 30, 1, 1, 1, 1, 1, 1, 1, 10, 1, 1,
    1, 1, 1, 1, 1, 10, 1, 1, 1, 1, 1, 1, 34, 41, 1, 1, 1, 1, 1, 1, 3, 15, 1, 1, 1, 1, 1, 1, 1, 7,
    1, 1, 1, 1, 1, 1, 1, 12, 1, 1, 1, 1, 1, 1, 1, 1, 4, 4, 5, 4, 3, 1, 1, 1, 1, 1, 1, 5, 4, 6, 4,
    7, 1, 1, 1, 1, 1, 17, 5, 5, 1, 1, 1, 1, 1, 1, 1, 10, 1, 1, 1, 1, 1, 1, 1, 1, 6, 5, 2, 18, 4, 3,
    3, 30, 1, 1, 1, 1, 4, 6, 4, 18, 1, 1, 1, 1, 1, 1, 1, 1, 4, 22, 4, 3, 1, 1, 1, 1, 1, 1, 1, 1, 3,
    5, 4, 6, 1, 1, 1, 1, 1, 1, 4, 3, 1, 1, 1, 1, 1, 1, 1, 51, 1, 1, 1, 1, 1, 1, 4, 6, 1, 1, 1, 1,
    1, 1, 1, 15, 1, 1, 1, 1, 1, 4, 30, 31, 1, 1, 1, 1, 1, 1, 1, 13, 1, 1, 1, 1, 1, 1, 1, 1,
];

/// Every get and range agrees with an in-memory map after every maintenance call of two
/// histories (LLP 1172.026.004.002.000 §4). The second has a cleaned file hold a table page
/// that no changed part's path reaches, which the first, of mostly one-page tables, lacks.
fn agrees(seed: exact_store_web::native::runs::Seed) -> Result<String, String> {
    let first = agrees_from(seed, 0x1172_0264, &MOSTLY_ONE_PAGE)?;
    let second = agrees_from(seed, 0x1172_026e, &MULTI_PAGE)?;
    Ok(format!("{first}; then {second}"))
}

/// One history from `start`: sequential, scattered and deleting batches, with a small level
/// size and seal so every kind of job, file creation and retirement occur.
fn agrees_from(
    seed: exact_store_web::native::runs::Seed,
    start: u64,
    probe_groups: &[u8; 400],
) -> Result<String, String> {
    agrees_paced(seed, start, probe_groups, false, true)
}

/// The history from `start`, with `follow` its probes drawn from the batches' generator, so
/// each batch follows the calls the product took before it, as `probe_groups` replays.
fn agrees_paced(
    seed: exact_store_web::native::runs::Seed,
    start: u64,
    probe_groups: &[u8; 400],
    follow: bool,
    fills: bool,
) -> Result<String, String> {
    use exact_store_api::Bound;
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(
        7,
        exact_store_web::Options {
            freeze_bytes: 8 << 10,
            level_bytes: 24 << 10,
            ..Default::default()
        },
    )
    .with_seed(seed)
    .with_descriptors(8)
    .with_seal(256 << 10)
    // Parts a hundredth of their size, so merges stop within and narrow parts.
    .with_parts(
        exact_store_web::native::parts::Limits {
            cap: 2_560,
            floor: 530,
        },
        8 << 10,
    );
    let mut h = host.create(root.path(), 11, 1).unwrap();
    if !fills {
        h.seed_fill(exact_store_file_host::FillSeed::Off);
    }
    let mut map = BTreeMap::<Vec<u8>, Vec<u8>>::new();
    let (mut batches, mut checks, mut midway) = (Random(start), 0, 0);
    let mut midway_cleaning = false;
    // The layouts the reader accepted once a root had left a table page behind.
    let mut accepted_left = 0;
    for (batch, &groups) in probe_groups.iter().enumerate() {
        let mut ops = Vec::new();
        for i in 0..1 + batches.below(40) {
            let n = match batch % 3 {
                0 => batch as u64 * 40 + i,
                _ => batches.below(20_000),
            };
            let key = format!("k{n:08}").into_bytes();
            if batch % 3 == 2 && batches.below(3) == 0 {
                map.remove(&key);
                ops.push(Operation::Delete(key));
            } else {
                let value = vec![(n % 251) as u8; 10 + batches.below(60) as usize];
                map.insert(key.clone(), value.clone());
                ops.push(Operation::Put(key, value));
            }
        }
        let mut probes = Random(batches.0);
        for _ in 0..6 * usize::from(groups) * usize::from(!follow) {
            batches.below(1);
        }
        let batch_ops = Batch::new(ops).unwrap();
        // A commit the log has no room for waits on a maintenance call.
        while let Err(e) = h.commit(&batch_ops, Durability::Relaxed) {
            if e != Refusal::Busy && e != Refusal::Full {
                return Err(format!("{e:?}"));
            }
            h.maintain().map_err(|e| format!("{e:?}"))?;
        }
        // Most batches stop maintenance after a slice of cleaning, so the next batch's
        // jobs fall due beside a cleaning in progress.
        let rest = batch % 8 == 7;
        for call in 0.. {
            let (cleaned, emptied) = (h.layout_counts().cleanings, h.layout_counts().emptied);
            // After a stop within a cleaning, the first call freezes the log, so a flush and
            // the merges it makes due follow beside it.
            let more = match (call, midway_cleaning) {
                (0, true) => {
                    // A page that fits only into empty logs is refused, and its need for
                    // room freezes the live log.
                    let (page, request_bytes) = page_needing_empty_logs();
                    assert_eq!(h.commit(&page, Durability::Relaxed), Err(Refusal::Busy));
                    let more = h.maintain();
                    h.withdraw(request_bytes, 1);
                    more
                }
                _ => h.maintain(),
            };
            let more = more.map_err(|e| format!("{e:?}"))?;
            let stop = !rest && h.layout_counts().cleanings > cleaned;
            midway_cleaning = stop;
            for (key, value) in map.iter().skip(probes.below(29) as usize).step_by(29) {
                if h.get(key).map_err(|e| format!("{e:?}"))?.as_ref() != Some(value) {
                    return Err(format!("batch {batch}: get of {key:?} disagrees"));
                }
            }
            if h.layout_counts().table_retired != 0 {
                return Err(format!(
                    "batch {batch}: a retired file's table pages are still held"
                ));
            }
            // The gets above went through the block cache, which holds no retired file's
            // block: each get after a retirement read the file that now holds its row.
            if h.layout_counts().block_retired != 0 {
                return Err(format!(
                    "batch {batch}: a retired file's blocks are still held"
                ));
            }
            let probe = format!("k{:08}x", probes.below(20_000)).into_bytes();
            let mut gather: Vec<_> = map
                .keys()
                .skip(batch)
                .step_by(29)
                .take(6)
                .map(Vec::as_slice)
                .collect();
            gather.reverse();
            gather.extend([probe.as_slice(), probe.as_slice()]);
            if h.get_many(&gather).map_err(|e| format!("{e:?}"))?
                != gather
                    .iter()
                    .map(|&key| map.get(key).cloned())
                    .collect::<Vec<_>>()
            {
                return Err(format!("batch {batch}: a gather disagrees"));
            }
            if h.get(&probe).map_err(|e| format!("{e:?}"))?.is_some() {
                return Err(format!("batch {batch}: an absent key is found"));
            }
            let (a, b) = (probes.below(20_000), probes.below(20_000));
            let (lo, hi) = (format!("k{:08}", a.min(b)), format!("k{:08}", a.max(b)));
            for reverse in [false, true] {
                let range = exact_store_api::Range {
                    lo: Bound::Included(lo.as_bytes()),
                    hi: Bound::Excluded(hi.as_bytes()),
                    limit: 1 + probes.below(200) as usize,
                    reverse,
                };
                let mut got = Vec::new();
                h.range(range, &mut |k, v| {
                    got.push((k.to_vec(), v.to_vec()));
                    true
                })
                .map_err(|e| format!("{e:?}"))?;
                let within = map.range(lo.clone().into_bytes()..hi.clone().into_bytes());
                let want: Vec<_> = match reverse {
                    false => within
                        .take(range.limit)
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                    true => within
                        .rev()
                        .take(range.limit)
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                };
                if got != want {
                    return Err(format!(
                        "batch {batch}: a range from {lo} to {hi} disagrees"
                    ));
                }
            }
            // A layout with a merge in progress or after cleaning retired a file, as the
            // independent reader reads it; and every layout once a seeded cleaning has left
            // a table page behind, so its refusal does not wait on the pacing.
            let counts = h.layout_counts();
            if counts.merging || counts.emptied > emptied || counts.left_publications > 0 {
                midway += 1;
                let s = match reference(root.path()) {
                    exact_store_reader::Outcome::Store(s) => s,
                    outcome => {
                        return Err(format!(
                            "batch {batch}: the reader refused a layout, {outcome:?}, merging {}, after {} roots left table pages in the file cleaning empties and it accepted {accepted_left} layouts since the first",
                            counts.merging, counts.left_publications
                        ))
                    }
                };
                let rows: Vec<_> = map.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                if s.rows != rows {
                    return Err(format!("batch {batch}: the reader read other rows midway"));
                }
                accepted_left += u64::from(counts.left_publications > 0);
            }
            checks += 1;
            // The floor on real parts (§2.3), at the scaled limits, after every publication.
            if h.layout_counts().short > 0 {
                return Err(format!(
                    "batch {batch}: {} short parts written",
                    h.layout_counts().short
                ));
            }
            if !more || stop {
                break;
            }
        }
        if follow {
            batches = Random(probes.0);
        }
    }
    while h.maintain().map_err(|e| format!("{e:?}"))? {}
    let counts = h.layout_counts();
    let (runs, referenced) = (run_bytes(root.path()), counts.files[1]);
    let reading = format!(
        "{checks} checks of {} rows, {midway} of them read midway by the reader; jobs {:?}, {} publications of jobs and cleaning, {} parts narrowed; {} cleaning publications emptied {} files, {} merges began beside a cleaning; {} roots left table pages in the file cleaning empties; run files {runs} B at rest over {referenced} B referenced",
        map.len(),
        counts.jobs,
        counts.slices,
        counts.narrowed,
        counts.cleanings,
        counts.emptied,
        counts.beside,
        counts.left_publications,
    );
    let reading = format!("{reading}; {}", crate::pace::at_rest(&h, 256 << 10));
    let jobs: u64 = counts.jobs.iter().sum();
    if counts.slices < jobs + 20 || counts.narrowed < 20 || midway < 20 {
        return Err(format!("{reading}: too few merges were sliced"));
    }
    let cleaned = seed == exact_store_web::native::runs::Seed::NoCleaning;
    if !cleaned && (counts.emptied < 10 || counts.beside < 5) {
        return Err(format!("{reading}: too little cleaning"));
    }
    // At rest the run files hold at most 1.5 times what they reference plus a seal.
    if runs * 2 > referenced * 3 + 2 * (256 << 10) {
        return Err(format!("{reading}: the run files hold too much at rest"));
    }
    // The floor on real parts (§2.3), at the scaled limits: every part but one a family
    // that a publication lists is at least the floor, less what a pair repacks.
    if counts.short > 0 {
        return Err(format!("{reading}: {} short parts written", counts.short));
    }
    Ok(reading)
}

#[test]
#[ignore = "a job-driven check of several seconds, hourly"]
fn every_get_and_range_agrees_with_a_map_through_every_job() {
    let reading = agrees(exact_store_web::native::runs::Seed::None).unwrap();
    println!("{reading}");
}

#[test]
#[ignore = "a seed refused only late in its history, hourly"]
fn seeded_cleaning_that_leaves_a_table_page_in_the_file_it_empties_is_refused() {
    use exact_store_web::native::runs::Seed;
    // The seed leaves a page behind only where the file cleaning empties holds a table page
    // off the paths its rewrite moves, which the pacing decides: of the 24 histories from
    // 0x1172_026f, 19 do, and the unseeded runs of 0x1172_0279, 0x1172_0282 and
    // 0x1172_0286 end over the bound on space at rest. This one leaves a page, its worker
    // turns paced and without the log's fill taking some of them. The root that leaves it
    // still lists the file, so the reader refuses it on that file's referenced bytes
    // (`RunFooter`); no layout of the history names a page in a file it no longer lists.
    let history = 0x1172_0272;
    agrees_paced(Seed::None, history, &MULTI_PAGE, true, false).unwrap();
    let refusal = agrees_paced(Seed::PartsOnly, history, &MULTI_PAGE, true, false).unwrap_err();
    // Refused on its referenced bytes at the first root that left a page, the first layout
    // read once it was written.
    assert!(
        refusal.contains("refused a layout, CannotRecover(RunFooter),"),
        "{refusal}"
    );
    assert!(refusal.contains("after 1 roots left"), "{refusal}");
    assert!(
        refusal.contains("accepted 0 layouts since the first"),
        "{refusal}"
    );
    println!("{refusal}");
}

#[test]
#[ignore = "a seed refused only late in its history, hourly"]
fn seeded_store_without_cleaning_is_refused() {
    let seed = exact_store_web::native::runs::Seed::NoCleaning;
    let refusal = agrees(seed).unwrap_err();
    assert!(refusal.contains("too much at rest"), "{refusal}");
    println!("{refusal}");
}

/// The bytes of the run files under `dir`.
fn run_bytes(dir: &Path) -> u64 {
    fs::read_dir(dir).map_or(0, |entries| {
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

#[test]
fn seeded_slice_listing_its_output_beside_a_whole_straddling_part_is_refused() {
    let seed = exact_store_web::native::runs::Seed::Unnarrowed;
    println!("{}", agrees(seed).unwrap_err());
}

#[test]
fn seeded_merge_dropping_a_delete_an_older_run_may_hold_is_refused() {
    let seed = exact_store_web::native::runs::Seed::DropDeletes;
    println!("{}", agrees(seed).unwrap_err());
}

#[test]
fn seeded_cutter_without_a_floor_is_refused() {
    let seed = exact_store_web::native::runs::Seed::NoFloor;
    println!("{}", agrees(seed).unwrap_err());
}

#[test]
fn seeded_move_decided_by_first_keys_is_refused() {
    let seed = exact_store_web::native::runs::Seed::FirstKeyOnly;
    println!("{}", agrees(seed).unwrap_err());
}

#[test]
fn seeded_part_search_taking_the_next_part_at_a_boundary_key_is_refused() {
    let seed = exact_store_web::native::runs::Seed::NextAtBoundary;
    println!("{}", agrees(seed).unwrap_err());
}

/// The bytes of every file under `dir`.
fn size(dir: &Path) -> u64 {
    fs::read_dir(dir).map_or(0, |entries| {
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

thread_local!(static LARGEST: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });
thread_local!(static REFERENCED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });

/// A bare fill (LLP 1172.026.004.002.000 §1): `rows` 200-byte values under 4-byte keys in
/// strict batches of 1,000, sequential or scattered, each batch's maintenance run out.
/// Answers bytes written a key-and-value byte, and the peak and rest over live.
fn fill(
    rows: u32,
    scattered: bool,
    seed: exact_store_web::native::runs::Seed,
    format1: bool,
) -> (f64, f64, f64, String) {
    let root = tempfile::tempdir().unwrap();
    let started = std::time::Instant::now();
    let (mut written, mut peak) = (0, 0);
    let live = u64::from(rows) * 204;
    let mut run = |h: &mut dyn FnMut(&Batch) -> u64, at: &Path| {
        for first in (0..rows).step_by(1_000) {
            let ops = (first..(first + 1_000).min(rows)).map(|i| {
                let n = if scattered {
                    i.wrapping_mul(2_654_435_761)
                } else {
                    i
                };
                Operation::Put(n.to_be_bytes().to_vec(), vec![(i % 251) as u8; 200])
            });
            written += h(&Batch::new(ops).unwrap());
            peak = peak.max(size(at));
        }
    };
    if format1 {
        let h = std::cell::RefCell::new(Directory::default().open(root.path(), 1).unwrap());
        run(
            &mut |b| {
                let mut h = h.borrow_mut();
                h.commit(b, Durability::Strict).unwrap();
                while h.maintain().unwrap() {}
                h.take_io().write_bytes
            },
            root.path(),
        );
    } else {
        let host = NativeDirectory::new(7, Default::default())
            .with_seed(seed)
            .with_descriptors(8);
        let h = std::cell::RefCell::new(host.create(root.path(), 11, 1).unwrap());
        run(
            &mut |b| {
                let mut h = h.borrow_mut();
                h.commit(b, Durability::Strict).unwrap();
                while h.maintain().unwrap() {}
                LARGEST.with(|l| l.set(l.get().max(h.layout_counts().largest)));
                REFERENCED.with(|r| r.set(h.layout_counts().files[1]));
                crate::pace::written(h.take_io())
            },
            root.path(),
        );
    }
    let rest = size(root.path());
    let largest = LARGEST.with(std::cell::Cell::take);
    let (ratio, peak, rest) = (
        written as f64 / live as f64,
        peak as f64 / live as f64,
        rest as f64 / live as f64,
    );
    let reading = format!(
        "{} bare fill, {rows} rows{}: {ratio:.2} bytes a key-and-value byte, peak {peak:.2} and rest {rest:.2} of live, the largest publication {largest} B, {:?}",
        if format1 { "format 1" } else { "parts" },
        if scattered { " scattered" } else { "" },
        started.elapsed()
    );
    // No publication writes more than a slice's bound (LLP 1172.026.004.002.000 §3). A
    // seeded fill is judged by its own test.
    let seeded = seed != exact_store_web::native::runs::Seed::None;
    assert!(format1 || seeded || largest <= 4 << 20, "{reading}");
    // At rest the run files hold at most 1.5 times what they reference plus 16 MiB (§2.5).
    let (runs, referenced) = (
        run_bytes(root.path()),
        REFERENCED.with(std::cell::Cell::take),
    );
    assert!(
        format1 || runs * 2 <= referenced * 3 + (32 << 20),
        "{reading}: run files {runs} B at rest over {referenced} B referenced"
    );
    (ratio, peak, rest, reading)
}

#[test]
#[ignore = "a job-driven check of several seconds, hourly"]
fn a_sequential_bare_fill_writes_at_most_2_3_bytes_a_byte() {
    let (ratio, .., reading) = fill(
        64_000,
        false,
        exact_store_web::native::runs::Seed::None,
        false,
    );
    println!("{reading}");
    assert!(ratio <= 2.3, "{reading}");
}

#[test]
#[ignore = "a job-driven check of several seconds, hourly"]
fn seeded_move_that_copies_the_part_is_refused() {
    let seed = exact_store_web::native::runs::Seed::CopyMove;
    let (ratio, .., reading) = fill(64_000, false, seed, false);
    println!("{reading}");
    assert!(ratio > 2.3, "{reading}");
}

#[test]
#[ignore = "bare fills at 64,000 and 512,000 rows, daily"]
fn fills_publish_at_most_4_mib() {
    for (rows, scattered) in [(64_000, true), (512_000, false), (512_000, true)] {
        let seed = exact_store_web::native::runs::Seed::None;
        println!("{}", fill(rows, scattered, seed, false).3);
    }
}

#[test]
#[ignore = "bare fills at EXACT_PARTS_ROWS rows, beside format 1"]
fn bare_fills() {
    let rows = std::env::var("EXACT_PARTS_ROWS").map_or(64_000, |r| r.parse().unwrap());
    for scattered in [false, true] {
        for format1 in [false, true] {
            let reading = fill(
                rows,
                scattered,
                exact_store_web::native::runs::Seed::None,
                format1,
            );
            println!("{}", reading.3);
        }
    }
}

#[test]
#[ignore = "a seed refused after a published file retirement, hourly"]
fn seeded_blocks_kept_after_retirement_are_refused() {
    let refusal = agrees(exact_store_web::native::runs::Seed::RetainedRetiredBlocks).unwrap_err();
    assert!(
        refusal.contains("a retired file's blocks are still held"),
        "{refusal}"
    );
    println!("{refusal}");
}

#[test]
#[ignore = "a seed refused after a published file retirement, hourly"]
fn seeded_table_pages_kept_after_retirement_are_refused() {
    let refusal = agrees(exact_store_web::native::runs::Seed::RetainedRetiredTable).unwrap_err();
    assert!(
        refusal.contains("a retired file's table pages are still held"),
        "{refusal}"
    );
    println!("{refusal}");
}

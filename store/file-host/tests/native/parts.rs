//! Runs as parts on native format 2 (LLP 1172.026.004.002.000 §2.6).
use super::*;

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
    let host = NativeDirectory::new(7, options());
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

/// Every get and range agrees with an in-memory map after every maintenance call of two
/// histories (LLP 1172.026.004.002.000 §4). The second has a cleaned file hold a table page
/// that no changed part's path reaches, which the first, of mostly one-page tables, lacks.
fn agrees(seed: exact_store_web::native::runs::Seed) -> Result<String, String> {
    let first = agrees_from(seed, 0x1172_0264)?;
    let second = agrees_from(seed, 0x1172_026a)?;
    Ok(format!("{first}; then {second}"))
}

/// One history from `start`: sequential, scattered and deleting batches, with a small level
/// size and seal so every kind of job, file creation and retirement occur.
fn agrees_from(seed: exact_store_web::native::runs::Seed, start: u64) -> Result<String, String> {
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
    let mut map = BTreeMap::<Vec<u8>, Vec<u8>>::new();
    let (mut r, mut checks, mut midway) = (Random(start), 0, 0);
    let mut midway_cleaning = false;
    for batch in 0..400u64 {
        let mut ops = Vec::new();
        for i in 0..1 + r.below(40) {
            let n = match batch % 3 {
                0 => batch * 40 + i,
                _ => r.below(20_000),
            };
            let key = format!("k{n:08}").into_bytes();
            if batch % 3 == 2 && r.below(3) == 0 {
                map.remove(&key);
                ops.push(Operation::Delete(key));
            } else {
                let value = vec![(n % 251) as u8; 10 + r.below(60) as usize];
                map.insert(key.clone(), value.clone());
                ops.push(Operation::Put(key, value));
            }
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
                (0, true) => h.maintain_for_commit(),
                _ => h.maintain(),
            };
            let more = more.map_err(|e| format!("{e:?}"))?;
            let stop = !rest && h.layout_counts().cleanings > cleaned;
            midway_cleaning = stop;
            for (key, value) in map.iter().skip(r.below(29) as usize).step_by(29) {
                if h.get(key).map_err(|e| format!("{e:?}"))?.as_ref() != Some(value) {
                    return Err(format!("batch {batch}: get of {key:?} disagrees"));
                }
            }
            let probe = format!("k{:08}x", r.below(20_000)).into_bytes();
            if h.get(&probe).map_err(|e| format!("{e:?}"))?.is_some() {
                return Err(format!("batch {batch}: an absent key is found"));
            }
            let (a, b) = (r.below(20_000), r.below(20_000));
            let (lo, hi) = (format!("k{:08}", a.min(b)), format!("k{:08}", a.max(b)));
            for reverse in [false, true] {
                let range = exact_store_api::Range {
                    lo: Bound::Included(lo.as_bytes()),
                    hi: Bound::Excluded(hi.as_bytes()),
                    limit: 1 + r.below(200) as usize,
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
            // independent reader reads it.
            if h.layout_counts().merging || h.layout_counts().emptied > emptied {
                midway += 1;
                let exact_store_reader::Outcome::Store(s) = reference(root.path()) else {
                    return Err(format!(
                        "batch {batch}: the reader refused a merge in progress"
                    ));
                };
                let rows: Vec<_> = map.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                if s.rows != rows {
                    return Err(format!("batch {batch}: the reader read other rows midway"));
                }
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
    }
    while h.maintain().map_err(|e| format!("{e:?}"))? {}
    let counts = h.layout_counts();
    let (runs, referenced) = (run_bytes(root.path()), counts.files[1]);
    let reading = format!(
        "{checks} checks of {} rows, {midway} of them read midway by the reader; jobs {:?}, {} publications of jobs and cleaning, {} parts narrowed; {} cleaning publications emptied {} files, {} merges began beside a cleaning; run files {runs} B at rest over {referenced} B referenced",
        map.len(),
        counts.jobs,
        counts.slices,
        counts.narrowed,
        counts.cleanings,
        counts.emptied,
        counts.beside,
    );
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
fn seeded_cleaning_that_leaves_a_table_naming_its_retired_file_is_refused() {
    let seed = exact_store_web::native::runs::Seed::PartsOnly;
    let refusal = agrees(seed).unwrap_err();
    assert!(refusal.contains("the reader refused"), "{refusal}");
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
        let host = NativeDirectory::new(7, Default::default()).with_seed(seed);
        let h = std::cell::RefCell::new(host.create(root.path(), 11, 1).unwrap());
        run(
            &mut |b| {
                let mut h = h.borrow_mut();
                h.commit(b, Durability::Strict).unwrap();
                while h.maintain().unwrap() {}
                LARGEST.with(|l| l.set(l.get().max(h.layout_counts().largest)));
                REFERENCED.with(|r| r.set(h.layout_counts().files[1]));
                h.take_io().write_bytes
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
#[ignore = "bare fills at 64,000 and 512,000 rows, hourly"]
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

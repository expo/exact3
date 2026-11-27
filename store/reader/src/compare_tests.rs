use super::{read, read_seeded, Outcome, Rule, Seed, Store as Recovered};
use exact_store_api::{
    validate_key, Batch, Bound, Durability, Operation, Range, Refusal, Store, StoreDirectory,
};
use exact_store_faults::{
    explore, Crash, Durability as CrashDurability, Edit, Files, Image, Limits, OpenError, Rows,
    Subject,
};
use exact_store_files::{FileRequests, Refusal as FileRefusal};
use host_tests::{dir, Handles, Rig};
use std::{println, string::ToString, time::Instant, vec, vec::Vec};

#[allow(dead_code)]
#[path = "../../web/tests/checks/crash_schedules.rs"]
mod crash_schedules;
#[allow(dead_code)]
#[path = "../../web/tests/checks/full_schedule.rs"]
mod full_schedule;
mod host_tests;
mod pool_tests;
mod scenarios_tests;
#[allow(dead_code)]
#[path = "../../web/tests/checks/upgrade_fixture.rs"]
mod upgrade_fixture;
mod upgrade_tests;

const ALL: Range<'static> = Range {
    lo: Bound::Unbounded,
    hi: Bound::Unbounded,
    limit: usize::MAX,
    reverse: false,
};

fn rows(store: &impl Store) -> Result<Rows, Refusal> {
    let mut found = Vec::new();
    store.range(ALL, &mut |key, value| {
        found.push((key.to_vec(), value.to_vec()));
        true
    })?;
    Ok(found)
}

#[derive(Debug, Eq, PartialEq)]
enum Observed {
    Open(Outcome),
    /// The open succeeded and the range over every row was refused by this rule: a block
    /// that fails its rule, or a page below the root that fails the page rule.
    RunReadRefused(Rule),
}

impl Observed {
    fn agrees(&self, outcome: &Outcome) -> bool {
        match (self, outcome) {
            (Self::RunReadRefused(rule), Outcome::CannotRecover(reader)) => rule == reader,
            (_, Outcome::CannotRecover(Rule::RunBlock)) => false,
            (Self::Open(expected), actual) => expected == actual,
            _ => false,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
#[allow(
    clippy::large_enum_variant,
    reason = "Recovery checks match the two inline observations directly."
)]
enum Difference {
    ReaderInput,
    StoreInput,
    Recovery {
        reader: Outcome,
        store: Observed,
    },
    /// A point read of `key` did not answer what the reader's rows say, by `get_many`
    /// when `many`. The range agreed.
    Point {
        key: Vec<u8>,
        many: bool,
    },
    /// The range refused a block, and no block of the run fails the text's block rule.
    NoRefusedBlock,
}

/// A reader's value above this is counted apart: its point read verifies a block of its
/// own, and the census holds a floor under how many were read.
const LARGE: usize = 64 * 1024;

/// What the point reads of one test's comparisons covered.
#[derive(Clone, Copy, Debug, Default)]
struct Census {
    images: usize,
    present: usize,
    absent: usize,
    /// Values above `LARGE` read by `get` and by `get_many`, on every image that holds one.
    large: usize,
    /// Batched reads of two or more keys, each asked out of key order.
    unordered: usize,
    refused_blocks: usize,
    unprobed_blocks: usize,
}

/// A point read that is wrong in one way while the range stays right.
#[derive(Clone, Copy, Eq, PartialEq)]
enum PointSeed {
    Sound,
    GetMissesTheLastKey,
    ManyAnswersInKeyOrder,
    /// `get` of a value above `LARGE` answers it with its last byte changed.
    GetCorruptsALargeValue,
}

std::thread_local! {
    static POINTS: core::cell::Cell<Census> = const { core::cell::Cell::new(Census {
        images: 0,
        present: 0,
        absent: 0,
        large: 0,
        unordered: 0,
        refused_blocks: 0,
        unprobed_blocks: 0,
    }) };
    static POINT_SEED: core::cell::Cell<PointSeed> =
        const { core::cell::Cell::new(PointSeed::Sound) };
}

/// `get` and `get_many` of every key the reader returned, and of keys it holds no row
/// for: one before the first where a key can be, and the key just after each. The answers
/// are judged by the reader's rows, never by the store's range.
fn points(store: &impl Store, wanted: &Rows) -> Option<Difference> {
    let seed = POINT_SEED.get();
    let mut census = POINTS.get();
    census.images += 1;
    let mut absent = Vec::new();
    match wanted.first() {
        Some((first, _)) if first.len() > 1 => absent.push(first[..first.len() - 1].to_vec()),
        Some((first, _)) if first[0] > 0 => absent.push(vec![first[0] - 1]),
        Some(_) => {}
        None => absent.push(b"m".to_vec()),
    }
    let mut probes: Vec<(Vec<u8>, Option<&[u8]>)> = Vec::new();
    for (key, value) in wanted {
        probes.push((key.clone(), Some(value)));
        census.present += 1;
        census.large += usize::from(value.len() > LARGE);
        let mut after = key.clone();
        after.push(0);
        absent.push(after);
    }
    for key in absent {
        let held = wanted.binary_search_by(|(held, _)| held.cmp(&key)).is_ok();
        if validate_key(&key).is_ok() && !held {
            probes.push((key, None));
            census.absent += 1;
        }
    }
    probes.sort_unstable();
    // Ask the batch out of key order: backwards, or from the second key round to the first.
    let mut asked: Vec<usize> = (0..probes.len()).collect();
    if wanted.len() % 2 == 1 {
        asked.reverse();
    } else {
        asked.rotate_left(1);
    }
    census.unordered += usize::from(probes.len() >= 2);
    POINTS.set(census);

    for (key, want) in &probes {
        let mut answer = store.get(key);
        let last = wanted.last().is_some_and(|(last, _)| last == key);
        if seed == PointSeed::GetMissesTheLastKey && last {
            answer = Ok(None);
        }
        if let (PointSeed::GetCorruptsALargeValue, Ok(Some(value))) = (seed, &mut answer) {
            if value.len() > LARGE {
                *value.last_mut().unwrap() ^= 1;
            }
        }
        if answer.as_ref().map(Option::as_deref) != Ok(*want) {
            return Some(Difference::Point {
                key: key.clone(),
                many: false,
            });
        }
    }
    let keys: Vec<&[u8]> = asked.iter().map(|&at| probes[at].0.as_slice()).collect();
    let mut answers = store.get_many(&keys).unwrap_or_default();
    if seed == PointSeed::ManyAnswersInKeyOrder {
        let mut sorted: Vec<_> = keys.iter().zip(answers).collect();
        sorted.sort_unstable_by(|a, b| a.0.cmp(b.0));
        answers = sorted.into_iter().map(|(_, answer)| answer).collect();
    }
    if answers.len() != keys.len() {
        return Some(Difference::Point {
            key: Vec::new(),
            many: true,
        });
    }
    asked.iter().zip(answers).find_map(|(&at, answer)| {
        (answer.as_deref() != probes[at].1).then(|| Difference::Point {
            key: probes[at].0.clone(),
            many: true,
        })
    })
}

/// LLP 1172.026.004.000 §7, "The filter": the 128 bits a block's keys set.
fn filter_of<'a>(keys: impl Iterator<Item = &'a [u8]>) -> [u8; 16] {
    let mut filter = [0; 16];
    for key in keys {
        let hash = crate::crc(key);
        for probe in 0..6 {
            let bit = ((hash & 0xFFFF) + probe * (hash >> 16 | 1)) as usize % 128;
            filter[bit / 8] |= 1 << (bit % 8);
        }
    }
    filter
}

/// LLP 1172.026.004.000 §7, "What reading a block verifies", judged from the text over
/// one block with the reader's decoders. `shape` is the run's maximum key length and
/// whether its footer counts a delete.
fn block_is_refused(
    (first, filter): (&[u8], &[u8]),
    next: Option<&[u8]>,
    (max_key, deletes): (usize, bool),
    block: &[u8],
) -> bool {
    let Some(entries) = crate::sealed(block).and_then(crate::entries) else {
        return true;
    };
    entries.first().is_none_or(|(key, _)| *key != first)
        || (!deletes && entries.iter().any(|(_, value)| value.is_none()))
        || entries.windows(2).any(|pair| pair[0].0 >= pair[1].0)
        || next.is_some_and(|next| entries.iter().any(|(key, _)| *key >= next))
        || entries.iter().any(|(key, _)| key.len() > max_key)
        || (block.len() > 4096 && entries.len() > 1)
        || filter_of(entries.iter().map(|(key, _)| *key)) != filter
}

/// Where the range refused a block: a point read of a key in each block the text refuses
/// is refused too. A read reaches a block by a key its filter admits that nothing above
/// the block's run names, from its first key up to the next block's when the block is at
/// most 4,096 bytes and by its first key alone when it is larger. The probe is the key
/// just after the first when the filter admits it and the first key otherwise. `above`
/// arrives as the keys the logs name.
fn refused_block_reads(
    store: &impl Store,
    image: &Image,
    runs: &[u32],
    mut above: std::collections::BTreeSet<Vec<u8>>,
) -> Option<Difference> {
    let mut census = POINTS.get();
    let mut refused = 0;
    let mut difference = None;
    for (place, number) in runs.iter().enumerate() {
        let run = &image[number];
        let stated = crate::u32_at(run, run.len() - 4).unwrap();
        // The open verified each footer, and the range every page it read.
        let Some((fields, deletes, _)) = crate::footer(run, stated, place + 1 == runs.len()) else {
            return Some(Difference::NoRefusedBlock);
        };
        let max_key = (fields.4 >> 48) as usize;
        let Ok(named) = crate::index(run, fields, false, Seed::Sound) else {
            return Some(Difference::NoRefusedBlock);
        };
        let blocks: Vec<(&[u8], &[u8], &[u8])> = named
            .iter()
            .map(|&(first, at, length, filter)| (first.unwrap(), filter, &run[at..at + length]))
            .collect();
        for (at, &(first, filter, block)) in blocks.iter().enumerate() {
            let next = blocks.get(at + 1).map(|(next, ..)| *next);
            if !block_is_refused((first, filter), next, (max_key, deletes != 0), block) {
                continue;
            }
            refused += 1;
            let after = [first, &[0]].concat();
            let reached = |key: &&Vec<u8>| {
                validate_key(key).is_ok()
                    && next.is_none_or(|next| key.as_slice() < next)
                    && !above.contains(*key)
                    && filter_of([key.as_slice()].into_iter())
                        .iter()
                        .zip(filter)
                        .all(|(key, block)| key & !block == 0)
            };
            let first = first.to_vec();
            let probes = [(block.len() <= 4096).then_some(&after), Some(&first)];
            let Some(key) = probes.into_iter().flatten().find(reached).cloned() else {
                census.unprobed_blocks += 1;
                continue;
            };
            census.refused_blocks += 1;
            let block_refusal = |error| refusal(error) == Outcome::CannotRecover(Rule::RunBlock);
            if !store.get(&key).is_err_and(block_refusal) {
                difference = Some(Difference::Point { key, many: false });
            } else if !store.get_many(&[&key]).is_err_and(block_refusal) {
                difference = Some(Difference::Point { key, many: true });
            }
            if difference.is_some() {
                break;
            }
        }
        // What this run names hides the same keys of the runs listed after it.
        for &(_, _, block) in &blocks {
            let entries = crate::sealed(block).and_then(crate::entries);
            above.extend(entries.into_iter().flatten().map(|(key, _)| key.to_vec()));
        }
    }
    POINTS.set(census);
    difference.or((refused == 0).then_some(Difference::NoRefusedBlock))
}

/// The keys the logs of an opened image name, by the reader's own log rule.
fn log_keys(image: &Image, logs: &[u32], reserved: bool) -> std::collections::BTreeSet<Vec<u8>> {
    let mut rows = crate::Rows::new();
    for (index, number) in logs.iter().enumerate() {
        let bytes = &image[number];
        let first = crate::u64_at(bytes, 24).unwrap_or(0);
        let frozen = index + 1 < logs.len();
        let _ = crate::log(bytes, first, reserved, frozen, &mut rows, Seed::Sound);
    }
    rows.into_keys().collect()
}

fn refusal(refused: Refusal) -> Outcome {
    let rule = match refused {
        Refusal::NotAByteStore => return Outcome::NotAByteStore,
        Refusal::UnsupportedFormat { version } => {
            return Outcome::Unsupported {
                format: version.try_into().unwrap(),
            };
        }
        Refusal::CannotRecover(reason) => match reason.as_str() {
            "neither manifest identifies the files" => Rule::NoManifest,
            "manifest generations are tied" => Rule::Manifest,
            "required file bytes are missing" | "missing frozen log" => Rule::Missing,
            "incomplete file header"
            | "file header checksum failed"
            | "invalid file kind or tear unit"
            | "manifest names a file with a damaged run header"
            | "manifest names a file that is not a run" => Rule::Header,
            "invalid first log unit" => Rule::FirstUnit,
            "a surviving record proves that flushed log data is missing" => Rule::LostFlushed,
            "complete log record has invalid entries or continuation" => Rule::Entries,
            "complete log record does not follow its predecessor"
            | "frozen log starts at the wrong commit"
            | "live log starts at the wrong commit"
            | "frozen log has a rejected suffix" => Rule::Sequence,
            "run footer failed validation"
            | "run length differs from its manifest"
            | "run footer is missing"
            | "run footer counts more deletes than rows"
            | "the oldest run holds deletes"
            | "run footer disagrees with its manifest's first commit"
            | "run maximum key length is invalid" => Rule::RunFooter,
            "runs are out of order" => Rule::Sequence,
            "run index page checksum failed" | "run index page failed validation" => Rule::RunIndex,
            "run block checksum failed"
            | "run block has an invalid entry"
            | "run block entries are out of bounds"
            | "run block is empty or its filter is not its keys'" => Rule::RunBlock,
            _ => panic!("unmapped store damage: {reason}"),
        },
        other => panic!("unexpected store refusal for an image: {other:?}"),
    };
    Outcome::CannotRecover(rule)
}

#[allow(
    clippy::result_large_err,
    reason = "Uses the comparison's inline difference."
)]
fn observe(original: &Image, image: &Image) -> Result<Observed, Difference> {
    observe_points(original, image, None).map(|(observed, _)| observed)
}

/// The store's recovery of an image, and the first point read that differs from `wanted`,
/// the reader's rows.
#[allow(
    clippy::result_large_err,
    reason = "Uses the comparison's inline difference."
)]
fn observe_points(
    original: &Image,
    image: &Image,
    wanted: Option<&Rows>,
) -> Result<(Observed, Option<Difference>), Difference> {
    // Start at zero. Each refusal exposes the epoch the store found before repair.
    let mut epoch = 0;
    loop {
        let rig = Rig::new(Files::from_image(image.clone()));
        if rig.image() != *original {
            return Err(Difference::StoreInput);
        }
        let directory = rig.directory();
        let reserved = rig.prepare().ok().flatten();
        let before = rig.disk.crash();
        let mut store = match directory.open(dir(), epoch) {
            Ok(store) => store,
            Err(Refusal::Superseded { recorded, .. }) => {
                assert_eq!(rig.disk.crash(), before, "a fenced open changed the files");
                assert!(recorded > epoch);
                epoch = recorded;
                continue;
            }
            Err(error) => {
                assert_eq!(
                    rig.disk.crash(),
                    before,
                    "a format refusal changed the files"
                );
                return Ok((Observed::Open(refusal(error)), None));
            }
        };
        let (runs, logs, new): (Vec<u32>, Vec<u32>, bool) = {
            let trace = rig.trace.borrow();
            let kind = |&(file, kind): &(u32, u8)| (kind == 3).then_some(file);
            let runs = trace.heads.iter().filter_map(kind).collect();
            let logs = trace
                .heads
                .iter()
                .filter_map(|&(file, kind)| (kind == 2 && reserved.is_none()).then_some(file))
                .collect();
            (runs, logs, trace.manifests.first() == Some(&1))
        };
        let mut debris = store.finished().to_vec();
        debris.sort_unstable();
        let before_range = rig.disk.crash();
        let rows = match rows(&store) {
            Ok(rows) => rows,
            Err(error) => {
                let rule = match refusal(error) {
                    Outcome::CannotRecover(rule @ (Rule::RunBlock | Rule::RunIndex)) => rule,
                    other => panic!("a range was refused by {other:?}"),
                };
                let point = (rule == Rule::RunBlock)
                    .then(|| {
                        let named: Vec<u32> = logs.iter().copied().chain(reserved).collect();
                        let above = log_keys(image, &named, reserved.is_some());
                        refused_block_reads(&store, image, &runs, above)
                    })
                    .flatten();
                assert_eq!(rig.disk.crash(), before_range);
                return Ok((Observed::RunReadRefused(rule), point));
            }
        };
        let point = wanted.and_then(|wanted| points(&store, wanted));
        assert_eq!(rig.disk.crash(), before_range, "a read changed the files");
        store.commit(&Batch::default(), Durability::Strict).unwrap();
        let last_commit = rig.trace.borrow().append.unwrap().number - 1;
        let observed = Observed::Open(if new {
            let empty_debris: Vec<_> = original.keys().copied().filter(|&file| file > 2).collect();
            assert_eq!(debris, empty_debris);
            assert_eq!(
                (epoch, last_commit, runs, logs, rows),
                (0, 0, vec![], vec![], vec![])
            );
            Outcome::New
        } else {
            Outcome::Store(Recovered {
                rows,
                epoch,
                last_commit,
                runs,
                logs,
                reserved,
                debris,
            })
        });
        return Ok((observed, point));
    }
}

fn reader_files(image: &Image) -> crate::Files {
    image
        .iter()
        .map(|(&file, bytes)| (file, bytes.as_ref().clone()))
        .collect()
}

#[allow(
    clippy::result_large_err,
    reason = "Seeded comparisons inspect both recovery observations inline."
)]
fn compare_inputs(
    original: &Image,
    reader_image: &Image,
    store_image: &Image,
    read: impl FnOnce(&crate::Files) -> Outcome,
) -> Result<(), Difference> {
    let reader_files = reader_files(reader_image);
    if reader_files.len() != original.len()
        || original
            .iter()
            .any(|(number, bytes)| reader_files.get(number) != Some(bytes.as_ref()))
    {
        return Err(Difference::ReaderInput);
    }
    let reader = read(&reader_files);
    let none = Vec::new();
    let wanted = match &reader {
        Outcome::Store(store) => Some(&store.rows),
        Outcome::New => Some(&none),
        _ => None,
    };
    let (store, point) = observe_points(original, store_image, wanted)?;
    if !store.agrees(&reader) {
        return Err(Difference::Recovery { reader, store });
    }
    point.map_or(Ok(()), Err)
}

#[allow(
    clippy::result_large_err,
    reason = "Propagates the comparison's inline difference on failure."
)]
fn compare(image: &Image) -> Result<(), Difference> {
    if std::env::var_os("EXACT_STORE_COUNT_COMPARISONS").is_some() {
        println!("compared image");
    }
    // A writer of this build states at most six runs and two logs (§6), so no image it
    // leaves, at any crash, holds a slot that states a reserved count.
    for number in [0, 1] {
        let bytes = image.get(&number).map_or(&[][..], |bytes| bytes.as_slice());
        let reserved = Outcome::Unsupported { format: 1 };
        assert!(
            !matches!(crate::slot(bytes, Seed::Sound), crate::Slot::Refused(by) if by == reserved),
            "a writer of this build left a slot that states a reserved count"
        );
    }
    compare_inputs(image, image, image, read)
}

std::thread_local! {
    /// Opens on a full disk that returned a stopped handle and were compared.
    static STOPPED_OPENS: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

struct SubjectStore(exact_store_web::WebStore<Handles>);

impl Subject for SubjectStore {
    fn open(files: Files, epoch: u64) -> Result<Self, OpenError> {
        let rig = Rig::new(files);
        let image = rig.image();
        if let Err(difference) = compare(&image) {
            std::eprintln!(
                "reader comparison for files {:?}: {difference:?}",
                image.keys()
            );
            return Err(OpenError::File(FileRefusal::Host(
                "reader comparison failed".into(),
            )));
        }
        let _ = rig.prepare();
        let result = rig
            .directory()
            .open_checked(dir(), epoch)
            .and_then(|mut store| {
                if !rig.trace.borrow().no_space_during_mutation {
                    return Ok(store);
                }
                // The explorer models writer admission. A stopped open must still
                // return the reader's prefix and leave the writer epoch unpublished.
                let Outcome::Store(expected) = read(&reader_files(&image)) else {
                    panic!("the stopped store has no readable prefix");
                };
                assert_eq!(rows(&store), Ok(expected.rows));
                assert!(rig.trace.borrow().manifests.is_empty());
                assert!(store.needed().is_empty() && store.finished().is_empty());
                let before = rig.disk.crash();
                assert_eq!(store.maintain(), Err(Refusal::Full));
                assert_eq!(
                    store.commit(&Batch::default(), Durability::Strict),
                    Err(Refusal::Full)
                );
                assert_eq!(rig.disk.crash(), before);
                STOPPED_OPENS.with(|count| count.set(count.get() + 1));
                Err(exact_store_web::OpenFailure {
                    refusal: Refusal::Full,
                    during_repair: true,
                })
            });
        result
            .map(|store| {
                rig.remove_finished(&store);
                Self(store)
            })
            .map_err(|failure| {
                let error = match failure.refusal {
                    Refusal::CannotRecover(_) => return OpenError::CannotRecover,
                    Refusal::Full => FileRefusal::NoSpace,
                    Refusal::HostFailure(reason) => FileRefusal::Host(reason),
                    error => FileRefusal::Host(error.to_string()),
                };
                if failure.during_repair {
                    OpenError::Repair(error)
                } else {
                    OpenError::File(error)
                }
            })
    }

    fn commit(&mut self, durability: CrashDurability, edits: &[Edit]) -> Result<(), FileRefusal> {
        let batch = Batch::new(edits.iter().map(|edit| match edit {
            Edit::Put(key, value) => Operation::Put(key.clone(), value.clone()),
            Edit::Delete(key) => Operation::Delete(key.clone()),
        }))
        .unwrap();
        self.0
            .commit(
                &batch,
                match durability {
                    CrashDurability::Relaxed => Durability::Relaxed,
                    CrashDurability::Strict => Durability::Strict,
                },
            )
            .map_err(|error| match error {
                Refusal::Full => FileRefusal::NoSpace,
                Refusal::HostFailure(reason) if reason.starts_with("host ran out of space") => {
                    FileRefusal::NoSpace
                }
                Refusal::HostFailure(reason) => FileRefusal::Host(reason),
                error => FileRefusal::Host(error.to_string()),
            })
    }

    fn entries(&self) -> Rows {
        rows(&self.0).unwrap()
    }
}

fn log_scripts(seeds: u64, limits: Limits) {
    let start = Instant::now();
    let mut images = 0;
    for (seed, script) in crash_schedules::log_scripts(seeds) {
        let report = explore::<SubjectStore>(seed, &script, limits).unwrap();
        assert!(
            report.script.exhaustive.1 + report.script.sampled.1 > 0,
            "{seed}: no script images"
        );
        assert!(
            report.recovery.exhaustive.1 + report.recovery.sampled.1 > 0,
            "{seed}: no recovery images"
        );
        images += report.exhaustive_states + report.sampled_states;
    }
    let stopped = STOPPED_OPENS.get();
    assert!(stopped >= 100, "{stopped} stopped opens compared");
    println!(
        "explorer: {} scripts, {images} generated images, {stopped} stopped opens, {:?} wall",
        seeds + 2,
        start.elapsed()
    );
}

/// The point reads of this test's comparisons, with a floor under each kind.
fn point_census() {
    let census = POINTS.get();
    assert!(
        census.images >= 10_000
            && census.present >= 20_000
            && census.absent >= 20_000
            && census.large >= 40
            && census.unordered >= 10_000
            && census.refused_blocks >= 2,
        "{census:?}"
    );
    println!(
        "point reads: {} images, {} keys the reader holds and {} it does not, by get and by get_many; {} batches asked out of key order; {} values above {LARGE} bytes among the keys held; {} refused blocks read by a key, {} without a key to probe",
        census.images,
        census.present,
        census.absent,
        census.unordered,
        census.large,
        census.refused_blocks,
        census.unprobed_blocks
    );
}

#[test]
fn recovered_images_agree() {
    log_scripts(
        2,
        Limits {
            exhaustive: 16,
            samples: 4,
        },
    );
    scenarios_tests::compare_scenarios();
    point_census();
}

#[test]
#[ignore = "longer crash search"]
fn hourly_recovered_images_agree() {
    log_scripts(
        64,
        Limits {
            exhaustive: 1024,
            samples: 64,
        },
    );
    scenarios_tests::compare_scenarios();
    point_census();
}

use crash_schedules::write;

fn put(key: u8, size: usize) -> Operation {
    Operation::Put(vec![key], vec![key; size])
}

fn probe(crash: &Crash, exhaustive: usize, samples: usize) -> usize {
    let images = crash.states(17, exhaustive, samples).images;
    for (image, choices) in &images {
        compare(image).unwrap_or_else(|difference| panic!("crash {choices}: {difference:?}"));
    }
    images.len()
}

#[test]
fn format_cases_agree_except_where_the_store_accepts_an_invalid_run() {
    use crate::cases_tests::cases;

    // Only a count of every row can check the footer's totals, and only a reading of every
    // page can find bytes that no page holds between two levels below the root.
    // A count of deletes that is not zero and not the run's deletes is the row count's kind.
    let row = |key: &[u8], value: &[u8]| (key.to_vec(), value.to_vec());
    let (one, two) = (vec![3], vec![4, 3]);
    let mut exceptions = [
        (
            "a run that holds a row count that is not its rows",
            Rule::RunFooter,
            (vec![row(b"a", b"1")], one.clone(), 5),
            false,
        ),
        (
            "a run of depth 3 that holds bytes between its two lowest levels",
            Rule::RunIndex,
            (crate::cases_tests::deep(), one, 5),
            false,
        ),
        (
            "a list whose newer run counts two deletes and holds one",
            Rule::RunFooter,
            (
                vec![row(b"a", b"1"), row(b"c", b"3"), row(b"d", b"4")],
                two.clone(),
                8,
            ),
            false,
        ),
        (
            "a list whose newer run counts one delete and holds two",
            Rule::RunFooter,
            (vec![row(b"c", b"3"), row(b"d", b"4")], two, 8),
            false,
        ),
    ];
    let exception_count = exceptions.len();
    let mut failures = Vec::new();
    let mut block_refusals = 0;
    let mut page_refusals = 0;
    let mut oversized_refused_on_read = false;
    for case in cases() {
        let image: Image = case
            .files()
            .into_iter()
            .map(|(number, bytes)| (number, bytes.into()))
            .collect();
        let result = compare_inputs(&image, &image, &image, read);
        if matches!(
            case.name.as_str(),
            "a run that holds two entries in a block above 4,096 bytes"
                | "a run that holds a maximum key length that is shorter than a key in the block"
        ) {
            // Both refuse it: the reader by the block rule, the store when it reads the
            // block, by range and by a point read of a key the block covers.
            assert_eq!(case.want, Outcome::CannotRecover(Rule::RunBlock));
            assert_eq!(
                observe(&image, &image),
                Ok(Observed::RunReadRefused(Rule::RunBlock))
            );
            block_refusals += 1;
            if case.name.contains("above 4,096") {
                // The one listed point-read difference. The reader refuses the block that
                // holds `a` and `b`. The store refuses a range and a point read of `a`, the
                // block's first key, and answers `b` as absent from the index alone: it takes
                // a block above 4,096 bytes to hold one key (LLP 1172.026.004.000 §7, "What a
                // miss beside an oversized block trusts").
                let rig = Rig::new(Files::from_image(image.clone()));
                let _ = rig.prepare();
                let store = rig.directory().open(dir(), 7).unwrap();
                let refused = Outcome::CannotRecover(Rule::RunBlock);
                assert_eq!(rows(&store).map_err(refusal), Err(refused.clone()));
                assert_eq!(store.get(b"a").map_err(refusal), Err(refused.clone()));
                assert_eq!(store.get_many(&[b"a"]).map_err(refusal), Err(refused));
                assert_eq!(store.get(b"b"), Ok(None));
                assert_eq!(store.get_many(&[b"b"]), Ok(vec![None]));
                let run = &image[&3];
                let footer = run.len() - 40;
                let index_at = footer - crate::u32_at(run, footer).unwrap() as usize;
                let held = crate::entries(&run[16..index_at - 4]).unwrap();
                assert_eq!(held[1], (&b"b"[..], Some(&b"2"[..])));
                oversized_refused_on_read = true;
            }
        }
        if let Some(reads) = &case.reads {
            // A page below the root fails the page rule. The reader refuses the run. The
            // store opens it, answers the row whose read passes beside the page, by `get`
            // and by `get_many`, before and after it refuses the row whose read reaches the
            // page, and refuses a range across the page. Each refusal is the index's.
            assert_eq!(case.want, Outcome::CannotRecover(Rule::RunIndex));
            let refused = Observed::RunReadRefused(Rule::RunIndex);
            assert_eq!(observe(&image, &image), Ok(refused), "{}", case.name);
            let rig = Rig::new(Files::from_image(image.clone()));
            let _ = rig.prepare();
            let store = rig.directory().open(dir(), 7).unwrap();
            let refused = Outcome::CannotRecover(Rule::RunIndex);
            let (beside, value) = (reads.beside.0.as_slice(), &reads.beside.1);
            let reaches = reads.reaches.as_slice();
            for _ in 0..2 {
                let answer = store.get(beside);
                assert_eq!(answer.as_ref().map(Option::as_deref), Ok(Some(&value[..])));
                let answers = store.get_many(&[beside]).unwrap();
                assert_eq!(answers[0].as_deref(), Some(&value[..]), "{}", case.name);
                let answer = store.get(reaches).map_err(refusal);
                assert_eq!(answer, Err(refused.clone()), "{}", case.name);
                let answers = store.get_many(&[beside, reaches]).map_err(refusal);
                assert_eq!(answers, Err(refused.clone()), "{}", case.name);
                assert_eq!(rows(&store).map_err(refusal), Err(refused.clone()));
            }
            page_refusals += 1;
        }
        if let Some((_, rule, (rows, runs, log), found)) =
            exceptions.iter_mut().find(|(name, ..)| *name == case.name)
        {
            let want = Outcome::Store(Recovered {
                rows: rows.clone(),
                last_commit: 9,
                runs: runs.clone(),
                logs: vec![*log],
                reserved: None,
                epoch: 7,
                debris: vec![],
            });
            *found = matches!(result, Err(Difference::Recovery {
                reader: Outcome::CannotRecover(actual),
                store: Observed::Open(store),
            }) if actual == *rule && store == want);
        } else if let Err(difference) = result {
            failures.push(std::format!("{}: {difference:?}", case.name));
        }
    }
    for (name, _, _, found) in exceptions {
        if !found {
            failures.push(std::format!(
                "listed difference changed or was not reached: {name}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(block_refusals, 2);
    // The six pages below the root of the run of depth 3, each with a bit flipped at
    // every 251st offset and at its last, and two pages built with right checksums.
    assert!(page_refusals >= 70, "{page_refusals} damaged pages");
    assert!(
        oversized_refused_on_read,
        "the oversized block case is gone"
    );
    let census = POINTS.get();
    assert!(
        census.images >= 100 && census.absent >= 100 && census.refused_blocks >= 20,
        "{census:?}"
    );
    println!(
        "format cases: {} agreements, {exception_count} listed differences and one listed point read; {page_refusals} damaged pages refused where a read reaches them and not beside them; {census:?}",
        cases().len() - exception_count
    );
}

/// The range of these stores is right and one point read is not, so the comparison's
/// range and commit accept them and only its point reads can refuse them.
#[test]
fn seeded_point_reads_that_differ_from_the_range_are_refused() {
    let image = actual_log(|_, store| {
        write(
            store,
            [put(1, 1), put(2, LARGE + 1), put(4, 2)],
            Durability::Strict,
        );
    })
    .image();
    let before = POINTS.get().large;
    compare(&image).unwrap();
    assert_eq!(POINTS.get().large, before + 1);
    for (seed, many, name) in [
        (PointSeed::GetMissesTheLastKey, false, "get misses a key"),
        (
            PointSeed::GetCorruptsALargeValue,
            false,
            "get corrupts a large value",
        ),
        (
            PointSeed::ManyAnswersInKeyOrder,
            true,
            "get_many answers in key order",
        ),
    ] {
        POINT_SEED.set(seed);
        let found = compare(&image);
        POINT_SEED.set(PointSeed::Sound);
        let Err(Difference::Point { key, many: by_many }) = found else {
            panic!("{name}: {found:?}");
        };
        assert_eq!(by_many, many, "{name}");
        let large = seed == PointSeed::GetCorruptsALargeValue;
        assert_eq!(key == [2], large, "{name}: the key refused");
        println!("{name}: point read of {key:?} differs, by get_many: {by_many}");
    }
}

/// §5 and §7: the reader gives each 4 MiB bound the text's outcome and the store agrees.
#[test]
fn entries_are_bounded_at_4_mib_with_their_headers() {
    let bounds = crate::cases_tests::bounds();
    for case in &bounds {
        let files = case.files();
        let image: Image = files
            .into_iter()
            .map(|(number, bytes)| (number, bytes.into()))
            .collect();
        let store = observe(&image, &image);
        assert!(
            store.as_ref().is_ok_and(|store| store.agrees(&case.want)),
            "the store: {}",
            case.name
        );
        assert!(
            read(&reader_files(&image)) == case.want,
            "the reader: {}",
            case.name
        );
    }
    assert_eq!(bounds.len(), 5);
    println!("4 MiB bounds: {} cases agree", bounds.len());
}

fn actual_log(write_log: impl FnOnce(&Rig, &mut exact_store_web::WebStore<Handles>)) -> Rig {
    let rig = Rig::new(Files::default());
    let _ = rig.prepare();
    let mut store = rig.directory().open(dir(), 1).unwrap();
    write_log(&rig, &mut store);
    rig
}

fn first_commit_image(key: u8) -> Image {
    actual_log(|_, store| write(store, [put(key, 1)], Durability::Strict)).image()
}

fn seed_finding(seed: Seed, image: &Image) -> Difference {
    let cases = crate::cases_tests::cases();
    for case in cases {
        assert_eq!(
            read_seeded(&case.files(), seed),
            case.want,
            "{seed:?}: {}",
            case.name
        );
    }
    println!("{seed:?} passes the {} format cases", cases.len());
    compare_inputs(image, image, image, read).unwrap();
    compare_inputs(image, image, image, |files| read_seeded(files, seed))
        .expect_err("crash comparison accepted the seeded reader")
}

/// The cases of the reserved count of runs, seven, on which the store and the reader
/// agree: alone, beside an older, a newer and a foreign slot, and with four logs.
fn reserved_cases() -> Vec<&'static crate::cases_tests::Case> {
    let cases = crate::cases_tests::cases().iter();
    let reserved = |case: &&crate::cases_tests::Case| {
        case.want == Outcome::Unsupported { format: 1 }
            && case.name.starts_with("a slot that names seven runs")
    };
    let cases: Vec<_> = cases.filter(reserved).collect();
    assert_eq!(cases.len(), 5);
    cases
}

fn case_image(case: &crate::cases_tests::Case) -> Image {
    let files = case.files().into_iter();
    files
        .map(|(number, bytes)| (number, bytes.into()))
        .collect()
}

#[test]
fn seeded_reader_that_reads_a_reserved_count_of_runs_as_torn_differs_from_the_store() {
    for case in reserved_cases() {
        let image = case_image(case);
        compare_inputs(&image, &image, &image, read).unwrap();
        let seeded = |files: &crate::Files| read_seeded(files, Seed::ReservedRunsTorn);
        let difference = compare_inputs(&image, &image, &image, seeded);
        let refused = Observed::Open(Outcome::Unsupported { format: 1 });
        assert!(
            matches!(&difference, Err(Difference::Recovery { reader, store })
                if *store == refused && *reader != Outcome::Unsupported { format: 1 }),
            "{}: {difference:?}",
            case.name
        );
    }
    println!("reserved runs seed: the comparison refuses the seeded reader on 5 slots");
}

#[test]
#[should_panic(expected = "a writer of this build left a slot that states a reserved count")]
fn seeded_writer_that_states_a_reserved_count_of_runs_is_refused() {
    let _ = compare(&case_image(reserved_cases()[0]));
}

#[test]
fn seeded_manifest_checksum_omits_the_header() {
    let image = first_commit_image(1);
    let difference = seed_finding(Seed::ManifestChecksumAfterHeader, &image);
    assert!(matches!(difference, Difference::Recovery {
        reader: Outcome::Store(reader),
        store: Observed::Open(Outcome::Store(store)),
    } if reader.reserved == Some(2) && reader.epoch == 0
        && store.logs == [2] && store.epoch == 1 && reader.rows == store.rows));
    println!("manifest span seed selects the reservation instead of the live publication");
}

#[test]
fn seeded_first_commit_is_numbered_zero() {
    let image = first_commit_image(1);
    let difference = seed_finding(Seed::FirstCommitZero, &image);
    assert!(matches!(difference, Difference::Recovery {
        reader: Outcome::CannotRecover(Rule::Sequence),
        store: Observed::Open(Outcome::Store(store)),
    } if store.rows == [(vec![1], vec![1])] && store.last_commit == 1));
    println!("commit number seed loses the first acknowledged row");
}

#[test]
fn seeded_boundary_search_starts_one_unit_late() {
    let mut packed = None;
    let rig = actual_log(|rig, store| {
        write(
            store,
            [put(1, 4 * exact_store_faults::UNIT)],
            Durability::Relaxed,
        );
        write(store, [put(2, 1)], Durability::Strict);
        packed = rig.trace.borrow().append;
        write(store, [put(3, 1)], Durability::Strict);
    });
    let packed = packed.unwrap();
    let witness = rig.trace.borrow().append.unwrap();
    assert_eq!((packed.number, witness.number), (2, 3));
    assert_eq!(
        packed.at.next_multiple_of(exact_store_faults::UNIT as u64),
        witness.at
    );
    let image = rig
        .disk
        .crash()
        .flipped(packed.file, packed.at + 39, 0)
        .unwrap()
        .resolve("-")
        .unwrap();
    let difference = seed_finding(Seed::BoundaryAfterLongReplay, &image);
    assert!(matches!(difference, Difference::Recovery {
        reader: Outcome::Store(reader),
        store: Observed::Open(Outcome::CannotRecover(Rule::LostFlushed)),
    } if reader.last_commit == 1 && reader.rows.len() == 1));
    println!("boundary seed misses commit 3's evidence that the flush covered commit 2");
}

#[test]
fn seeded_image_producer_supplies_another_crash_to_both_sides() {
    let original = first_commit_image(1);
    let switched = first_commit_image(2);
    for image in [&original, &switched] {
        compare_inputs(image, image, image, read).unwrap();
    }
    assert_eq!(
        compare_inputs(&original, &switched, &switched, read),
        Err(Difference::ReaderInput)
    );
    assert_eq!(
        compare_inputs(&original, &original, &switched, read),
        Err(Difference::StoreInput)
    );
    println!("substituting an agreeing pair of inputs fails crash image identity");
}

/// A file the host has removed is absent from the image. Each file of a live store is
/// removed in turn: the reader and the store must agree on what is left.
#[test]
fn an_image_without_each_file_agrees() {
    let image = first_commit_image(1);
    let mut outcomes = Vec::new();
    for &file in image.keys() {
        let mut removed = image.clone();
        removed.remove(&file);
        compare(&removed).unwrap_or_else(|difference| panic!("without {file}: {difference:?}"));
        outcomes.push(match read(&reader_files(&removed)) {
            Outcome::Store(store) => std::format!("{file}: store, {} rows", store.rows.len()),
            outcome => std::format!("{file}: {outcome:?}"),
        });
    }
    println!("removed files: {outcomes:?}");
    assert_eq!(outcomes.len(), 3, "two slots and one log");
    assert_eq!(
        outcomes[2],
        std::format!("2: {:?}", Outcome::CannotRecover(Rule::Missing))
    );
}

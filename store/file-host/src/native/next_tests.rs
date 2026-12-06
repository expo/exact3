use super::super::clean_tests::{count, take, Count};
use super::super::cuts_tests::{partition, selected, Base};
use super::super::explore_tests::{all_rows, digest, materialize, Defect, Rows};
use super::super::*;
use exact_store_conformance::next::{files, two_call_next, write_row};
use exact_store_faults::NativeOp;
use exact_store_reader::{read_native, read_native_synced, Outcome};
use std::{collections::BTreeSet, os::unix::fs::MetadataExt, process::Command};

const OLD: Epoch = 7;
const STOP_DIR: &str = "EXACT_NEXT_STOP_DIR";
const STOP_AT: &str = "EXACT_NEXT_STOP_AT";

fn host() -> NativeDirectory {
    NativeDirectory::new(7, Default::default())
}

fn prepare(host: &NativeDirectory, path: &Path, epoch: Epoch, close: bool, rows: usize) -> Rows {
    let mut store = host.create(path, 0, epoch).unwrap();
    let rows: Rows = (1..=rows)
        .map(|n| (vec![n as u8], vec![0, n as u8, 7]))
        .collect();
    let ops = rows
        .iter()
        .cloned()
        .map(|(key, value)| exact_store_api::Operation::Put(key, value));
    store
        .commit(&Batch::new(ops).unwrap(), Durability::Strict)
        .unwrap();
    if close {
        host.close(store).unwrap();
    } else {
        drop(store);
    }
    take(host);
    rows
}

#[derive(Default)]
struct Cuts {
    visits: usize,
    checked: usize,
    absent: usize,
    synced_epoch_lag: usize,
    masked: usize,
    sampled_searches: usize,
}

fn judge(
    image: &BTreeMap<String, Vec<u8>>,
    existing: bool,
    returned: bool,
    rows: &Rows,
) -> Result<(bool, bool), String> {
    let candidate = partition(image);
    let expected = if existing { OLD + 1 } else { 1 };
    let floor = if returned || !existing { expected } else { OLD };
    let copy = materialize(image);
    let path = copy.path().join("p");
    let host = host();
    if !candidate.contains_key("selector") {
        let open = host.open(&path, expected).map(drop);
        if existing || returned || open.is_ok() {
            return Err(format!("published store is absent: {open:?}"));
        }
        return Ok((true, false));
    }
    let (selector, files) = selected(&candidate).ok_or("malformed selector")?;
    let offline = read_native(7, &selector, &files);
    let Outcome::Store(store) = offline else {
        return Err(format!("published store is unreadable: {offline:?}"));
    };
    if !(floor..=expected).contains(&store.epoch) || &store.rows != rows {
        return Err(format!(
            "epoch {} outside {floor}..={expected}, or rows changed: {:?}",
            store.epoch, store.rows
        ));
    }
    let synced = read_native_synced(7, &selector, &files);
    let Outcome::Store(synced) = synced else {
        return Err(format!("head reader refused: {synced:?}"));
    };
    if &synced.rows != rows || !(floor..=store.epoch).contains(&synced.epoch) {
        return Err(format!(
            "head reader at {}: {:?}",
            synced.epoch, synced.rows
        ));
    }
    let lower = host.open(&path, store.epoch - 1).map(drop);
    let wanted = Err(Refusal::Superseded {
        requested: store.epoch - 1,
        recorded: store.epoch,
    });
    if lower != wanted {
        return Err(format!(
            "writer disagrees with reader at epoch {}: {lower:?}",
            store.epoch
        ));
    }
    let handle = host
        .open(&path, store.epoch)
        .map_err(|error| error.to_string())?;
    if all_rows(&handle).map_err(|error| error.to_string())? != *rows {
        return Err("writer reopened with different rows".into());
    }
    Ok((false, synced.epoch < store.epoch))
}

fn power_cuts(base: &Base, ops: &[NativeOp], existing: bool, rows: &Rows) -> Result<Cuts, String> {
    let mut counts = Cuts::default();
    let mut model = base.model();
    let mut seen = BTreeSet::new();
    for (cut, op) in ops.iter().map(Some).chain([None]).enumerate() {
        let returned = op.is_none();
        let mut failure = None;
        model.images(&base.root, |image| {
            counts.visits += 1;
            if failure.is_some() || !seen.insert((returned, digest(&image))) {
                return;
            }
            counts.checked += 1;
            match judge(&image, existing, returned, rows) {
                Ok((absent, lag)) => {
                    counts.absent += usize::from(absent);
                    counts.synced_epoch_lag += usize::from(lag);
                }
                Err(error) => failure = Some(format!("cut {cut}: {error}")),
            }
        });
        if let Some(failure) = failure {
            return Err(failure);
        }
        if let Some(op) = op {
            model.step(op);
        }
    }
    counts.masked = model.masked();
    counts.sampled_searches = model.sampled();
    Ok(counts)
}

#[test]
fn next_writer_power_cuts_and_return_floor() {
    for (label, closed) in [
        ("fresh", None),
        ("clean", Some(true)),
        ("unclean", Some(false)),
    ] {
        let existing = closed.is_some();
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("p");
        let host = host();
        let rows = if let Some(closed) = closed {
            prepare(&host, &path, OLD, closed, 8)
        } else {
            Rows::new()
        };
        let base = Base::take(root.path().to_owned());
        let (handle, epoch) = host.open_next(&path).unwrap();
        assert_eq!(epoch, if existing { OLD + 1 } else { 1 });
        assert_eq!(all_rows(&handle).unwrap(), rows);
        let ops = take(&host);
        drop(handle);
        let cuts = power_cuts(&base, &ops, existing, &rows).unwrap();
        assert!(cuts.visits > ops.len() && cuts.checked > 1);
        println!(
            "{label}: {} operations, {} power-cut visits ({} sector masks, {} sampled searches), {} distinct images by reply state, {} absent, {} head-reader epoch lags before return",
            ops.len(), cuts.visits, cuts.masked, cuts.sampled_searches, cuts.checked, cuts.absent, cuts.synced_epoch_lag
        );
    }
}

#[test]
fn split_creation_publishes_zero_and_unsynced_next_readmits_the_old_epoch() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("p");
    let host = host();
    let base = Base::take(root.path().to_owned());
    let probe = host.create(&path, 0, 0).unwrap();
    host.close(probe).unwrap();
    let probe_ops = take(&host);
    host.close(host.open(&path, 1).unwrap()).unwrap();
    let mut split = probe_ops;
    split.extend(take(&host));
    let refused = power_cuts(&base, &split, false, &Vec::new()).err().unwrap();
    assert!(refused.contains("epoch 0 outside 1..=1"), "{refused}");
    println!("split creation: {refused}");

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("p");
    let rows = prepare(&host, &path, OLD, true, 1);
    let base = Base::take(root.path().to_owned());
    host.medium.borrow_mut().defect = Defect::UnsyncedCertification;
    let (handle, epoch) = host.open_next(&path).unwrap();
    assert_eq!(epoch, OLD + 1);
    drop(handle);
    let refused = power_cuts(&base, &take(&host), true, &rows).err().unwrap();
    assert!(refused.contains("epoch 7 outside 8..=8"), "{refused}");
    println!("unsynced certification: {refused}");
}

#[test]
fn native_open_next_stop_child() {
    let Some(path) = std::env::var_os(STOP_DIR) else {
        return;
    };
    let at: usize = std::env::var(STOP_AT).unwrap().parse().unwrap();
    let host = host();
    let mut seen = 0;
    *host.fault.borrow_mut() = Some(Box::new(move |_| {
        if seen == at {
            std::process::exit(42);
        }
        seen += 1;
        None
    }));
    let (handle, _) = host.open_next(Path::new(&path)).unwrap();
    std::hint::black_box(&handle);
    std::process::exit(43);
}

#[test]
fn next_writer_process_stops_at_each_operation() {
    for (label, closed) in [
        ("fresh", None),
        ("clean", Some(true)),
        ("unclean", Some(false)),
    ] {
        let existing = closed.is_some();
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("p");
        let host = host();
        let rows = if let Some(closed) = closed {
            prepare(&host, &path, OLD, closed, 8)
        } else {
            Rows::new()
        };
        let before = super::super::explore_tests::Tree::take(root.path()).image();
        drop(host.open_next(&path).unwrap());
        let points = take(&host).len();
        assert!(points > 0);
        for at in 0..=points {
            let copy = materialize(&before);
            let result = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "native::opens_tests::next_tests::native_open_next_stop_child",
                ])
                .env(STOP_DIR, copy.path().join("p"))
                .env(STOP_AT, at.to_string())
                .env("RUST_TEST_THREADS", "1")
                .output()
                .unwrap();
            assert_eq!(
                result.status.code(),
                Some(if at == points { 43 } else { 42 }),
                "stop {at}/{points}: {}",
                String::from_utf8_lossy(&result.stdout)
            );
            let image = super::super::explore_tests::Tree::take(copy.path()).image();
            judge(&image, existing, at == points, &rows).unwrap();
        }
        println!("{label}: {points} process stops and one stop after return");
    }
}

fn open_cost(rows: usize, closed: bool, which: &str) -> Count {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("p");
    let host = host();
    prepare(&host, &path, 0, closed, rows);
    let handle = match which {
        "next" => host.open_next(&path).unwrap().0,
        "raised" => host.open(&path, 1).unwrap(),
        "split" => two_call_next(&host, &path, |_| {}).unwrap().0,
        _ => unreachable!(),
    };
    assert_eq!(all_rows(&handle).unwrap().len(), rows);
    count(&take(&host))
}

#[test]
fn next_writer_uses_the_raised_open_sync_budget() {
    for rows in [1, 8] {
        for closed in [true, false] {
            let raised = open_cost(rows, closed, "raised");
            let next = open_cost(rows, closed, "next");
            let split = open_cost(rows, closed, "split");
            assert_eq!(
                (next.barriers, next.directories),
                (raised.barriers, raised.directories)
            );
            if !closed {
                assert!(split.barriers + split.directories > next.barriers + next.directories);
            }
            println!(
                "{rows} rows closed {closed}: raised {}/{}, next {}/{}, split {}/{} (file/dir)",
                raised.barriers,
                raised.directories,
                next.barriers,
                next.directories,
                split.barriers,
                split.directories
            );
        }
    }
}

#[test]
fn next_writer_refuses_before_publishing_the_reserved_native_epoch() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("p");
    let host = host();
    let mut store = host.create(&path, 0, Epoch::MAX - 1).unwrap();
    write_row(&mut store);
    host.close(store).unwrap();
    let before = files(root.path());
    assert_eq!(
        host.open_next(&path).err(),
        Some(damage("the epoch cannot advance"))
    );
    assert_eq!(files(root.path()), before);
    let store = host.open(&path, Epoch::MAX - 1).unwrap();
    exact_store_conformance::next::read_row(&store);
}

#[test]
fn full_initialization_batch_cannot_publish_the_next_epoch() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("p");
    let host = host();
    host.close(host.create(&path, 0, OLD).unwrap()).unwrap();
    let before = files(root.path());
    host.medium.borrow_mut().free = Some(0);
    let mut admitted = false;
    assert_eq!(
        host.open_next_when(&path, &mut |store| {
            assert_eq!(store.read(b"layout"), Ok(None));
            admitted = true;
            OpenDecision::Commit(
                Batch::new([exact_store_api::Operation::Put(
                    b"layout".to_vec(),
                    vec![0; 1_100_000],
                )])
                .unwrap(),
            )
        })
        .err(),
        Some(Refusal::Full),
    );
    assert!(admitted);
    assert_eq!(files(root.path()), before);
    host.medium.borrow_mut().free = None;
    let store = host.open(&path, OLD).unwrap();
    assert_eq!(store.get(b"layout"), Ok(None));
    host.close(store).unwrap();
    let (store, next) = host
        .open_next_when(&path, &mut |_| {
            OpenDecision::Commit(
                Batch::new([exact_store_api::Operation::Put(b"layout".to_vec(), vec![2])]).unwrap(),
            )
        })
        .unwrap()
        .unwrap();
    assert_eq!(next, OLD + 1);
    assert_eq!(store.get(b"layout"), Ok(Some(vec![2])));
}

#[test]
fn next_writer_keeps_the_lease_at_the_first_root_read() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("p");
    let host = host();
    prepare(&host, &path, OLD, true, 1);
    let slots = host.active(&path).unwrap().join("0");
    let contender = NativeDirectory::new(7, Default::default());
    let (candidate, current) = (path.clone(), slots);
    let seen = Rc::new(std::cell::Cell::new(0));
    let reached = seen.clone();
    *host.fault.borrow_mut() = Some(Box::new(move |op| {
        if reached.get() != 0 || matches!(op, NativeOp::Read(path) if path == &current) {
            reached.set(reached.get() + 1);
            assert_eq!(
                contender.open(&candidate, OLD + 1).err(),
                Some(Refusal::Busy)
            );
            assert_eq!(contender.open_next(&candidate).err(), Some(Refusal::Busy));
            assert!(take(&contender)
                .iter()
                .all(|op| matches!(op, NativeOp::Claim(_))));
        }
        None
    }));
    let (handle, epoch) = host.open_next(&path).unwrap();
    assert!(seen.get() > 1);
    assert_eq!(epoch, OLD + 1);
    host.fault.borrow_mut().take();
    host.close(handle).unwrap();
    let (second, next) = host.open_next(&path).unwrap();
    assert_eq!(next, epoch + 1);
    host.close(second).unwrap();
    println!(
        "native open_next held the lease at {} operations",
        seen.get()
    );
}

#[test]
fn numbered_files_next_matches_the_raised_open_sync_count() {
    let count = |rows, next| {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("legacy");
        let host = Directory::default();
        let mut store = host.open(&path, 7).unwrap();
        let batch =
            Batch::new((1..=rows).map(|key| exact_store_api::Operation::Put(vec![key], vec![9])))
                .unwrap();
        store.commit(&batch, Durability::Strict).unwrap();
        host.close(store).unwrap();
        let store = if next {
            host.open_next(&path).unwrap().0
        } else {
            host.open(&path, 8).unwrap()
        };
        let io = store.take_io();
        (io.sync_calls, io.directory_syncs)
    };
    for rows in [1, 8] {
        let raised = count(rows, false);
        let next = count(rows, true);
        assert!(raised.0 > 0);
        assert_eq!(next, raised);
        println!("numbered files, {rows} rows: raised {raised:?}, next {next:?} (file, dir)");
    }
}

#[test]
fn next_writer_excludes_openers_before_the_partition_name_is_published() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("p");
    let staged = staging(&path).unwrap();
    let host = host();
    let contender = NativeDirectory::new(7, Default::default());
    let candidate = path.clone();
    let reached = Rc::new(std::cell::Cell::new(false));
    let seen = reached.clone();
    *host.fault.borrow_mut() = Some(Box::new(move |op| {
        if matches!(op, NativeOp::Claim(path) if path == &staged) {
            seen.set(true);
            assert!(!candidate.exists());
            assert_eq!(contender.open(&candidate, 1).err(), Some(Refusal::Busy));
            assert_eq!(contender.open_next(&candidate).err(), Some(Refusal::Busy));
            assert!(take(&contender).is_empty());
        }
        None
    }));
    let (handle, epoch) = host.open_next(&path).unwrap();
    assert!(reached.get());
    assert_eq!(epoch, 1);
    host.close(handle).unwrap();
}

#[test]
fn next_writer_refuses_an_unnamed_partition_before_waiting_on_its_parent() {
    let host = host();
    assert_eq!(
        host.open_next(Path::new(".")).err(),
        Some(damage("a partition directory needs a name"))
    );
}

/// The two slots barriers protect different images. Before the root's barrier a
/// surviving head can outrun its root. After return the head must carry the grant.
#[test]
fn the_successor_needs_both_slots_barriers() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("p");
    let host = host();
    let rows = prepare(&host, &path, OLD, false, 2);
    let base = Base::take(root.path().to_owned());
    drop(host.open_next(&path).unwrap());
    let ops = take(&host);
    let slots = fs::metadata(host.active(&path).unwrap().join("0"))
        .unwrap()
        .ino();
    let syncs: Vec<_> = ops
        .iter()
        .enumerate()
        .filter_map(|(i, op)| matches!(op, NativeOp::Sync(id) if *id == slots).then_some(i))
        .collect();
    assert_eq!(syncs.len(), 2);
    for skipped in syncs {
        let mut shortened = ops.clone();
        shortened.remove(skipped);
        let failure = power_cuts(&base, &shortened, true, &rows)
            .err()
            .expect("one slots barrier lost a promise");
        println!("omitting operation {skipped}: {failure}");
    }
}

/// A reader can inspect the published head while the writer holds its lease.
#[test]
fn successor_head_reader_child() {
    let Some(path) = std::env::var_os("EXACT_SUCCESSOR_READ") else {
        return;
    };
    let expected: Vec<u64> = std::env::var("EXACT_SUCCESSOR_VIEW")
        .unwrap()
        .split(',')
        .map(|s| s.parse().unwrap())
        .collect();
    let path = Path::new(&path);
    let image = super::super::explore_tests::Tree::take(path).image();
    let (selector, files) = selected(&image).unwrap();
    let Outcome::Store(view) = read_native_synced(7, &selector, &files) else {
        panic!("no published head");
    };
    assert_eq!(
        (view.epoch, view.rows.len() as u64),
        (expected[0], expected[1])
    );
    for (key, value) in view.rows {
        assert_eq!(value, vec![key[0]; 50]);
    }
    assert_eq!(host().open(path, OLD).err(), Some(Refusal::Busy));
    std::process::exit(41);
}

#[test]
fn successive_read_only_starts_fence_the_old_writer_and_reserve_the_first_floor() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("p");
    let host = host();
    let mut store = host.create(&path, 0, OLD).unwrap();
    store
        .commit(&super::put(1, 50), Durability::Strict)
        .unwrap();
    drop(store);
    let reader = |epoch, rows| {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "native::opens_tests::next_tests::successor_head_reader_child",
            ])
            .env("EXACT_SUCCESSOR_READ", &path)
            .env("EXACT_SUCCESSOR_VIEW", format!("{epoch},{rows}"))
            .output()
            .unwrap();
        assert!(
            output.status.code() == Some(41),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    };
    for epoch in OLD + 1..=OLD + 3 {
        take(&host);
        let (mut h, grant) = host.open_next(&path).unwrap();
        assert_eq!(grant, epoch);
        let cost = count(&take(&host));
        assert_eq!((cost.writes, cost.barriers, cost.directories), (3, 2, 0));
        assert_eq!(h.get(&[1]).unwrap(), Some(vec![1; 50]));
        reader(grant, 1);
        if grant == OLD + 3 {
            host.medium.borrow_mut().free = Some(0);
            take(&host);
            assert_eq!(
                h.commit(&super::put(2, 1_100_000), Durability::Strict),
                Err(Refusal::Full)
            );
            assert_eq!(count(&take(&host)), Count::default());
            reader(grant, 1);
            h.commit(&super::put(2, 50), Durability::Relaxed).unwrap();
            assert_eq!(count(&take(&host)).barriers, 0);
            reader(grant, 1);
            h.commit(&super::put(3, 50), Durability::Strict).unwrap();
            assert_eq!(count(&take(&host)).barriers, 1);
            reader(grant, 3);
        }
        drop(h);
        assert_eq!(
            host.open(&path, epoch - 1).err(),
            Some(Refusal::Superseded {
                requested: epoch - 1,
                recorded: epoch
            })
        );
    }
}

#[test]
fn acknowledged_nested_creation_survives_a_cut_at_each_ancestor_link() {
    let temp = tempfile::tempdir().unwrap();
    let existing = temp.path();
    let path = existing.join("a/b/partition");
    let base = Base::take(existing.to_owned());
    let host = host();
    let (mut store, epoch) = host
        .open_next_when(&path, &mut |_| exact_store_api::OpenDecision::Accept)
        .unwrap()
        .unwrap();
    exact_store_conformance::next::write_row(&mut store);
    host.close(store).unwrap();
    let operations = take(&host);
    let parents = [
        existing.to_owned(),
        existing.join("a"),
        existing.join("a/b"),
    ];
    for parent in &parents {
        assert!(
            operations
                .iter()
                .any(|op| matches!(op, NativeOp::Directory(dir) if dir == parent)),
            "new directory entry was not synced into {parent:?}"
        );
    }

    let check = |omit: Option<&Path>| {
        let mut cut = base.model();
        for operation in &operations {
            if !matches!(operation, NativeOp::Directory(dir) if Some(dir.as_path()) == omit) {
                cut.step(operation);
            }
        }
        let mut images = 0;
        let mut missing = false;
        cut.images(existing, |image| {
            images += 1;
            if !image.contains_key("a/b/partition/") {
                missing = true;
            } else {
                let recovered = materialize(&image);
                let store = host
                    .open(&recovered.path().join("a/b/partition"), epoch)
                    .unwrap();
                exact_store_conformance::next::read_row(&store);
            }
        });
        assert!(images > 0);
        println!(
            "nested creation: {images} cut images, omitted sync {omit:?}, lost link {missing}"
        );
        missing
    };
    assert!(!check(None), "a completed open lost an ancestor link");
    for parent in parents {
        assert!(
            check(Some(&parent)),
            "omitting the sync of {parent:?} lost no link"
        );
    }
}

fn initialization() -> Batch {
    let put = exact_store_api::Operation::Put(b"layout".to_vec(), vec![1, 2, 3]);
    Batch::new([put]).unwrap()
}

/// No root in the image records epoch 0, whether a selector names it or not.
fn no_epoch_zero_root(candidate: &BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    for (name, bytes) in candidate {
        let Some(dir) = name.strip_suffix("/0") else {
            continue;
        };
        let Ok(store) = u128::from_str_radix(dir.strip_suffix(".stage").unwrap_or(dir), 16) else {
            continue;
        };
        if let Ok(slots) = read_slots(bytes, store) {
            if slots.root.epoch == 0 {
                return Err(format!("{name} records a root at epoch 0"));
            }
        }
    }
    Ok(())
}

/// A cut of a fresh checked creation has no selector, and a checked open resumes it to
/// the batch at epoch 1, or it selects the batch at epoch 1. Answers whether it was absent.
fn judge_initialization(image: &BTreeMap<String, Vec<u8>>, returned: bool) -> Result<bool, String> {
    let candidate = partition(image);
    no_epoch_zero_root(&candidate)?;
    let rows = vec![(b"layout".to_vec(), vec![1, 2, 3])];
    let copy = materialize(image);
    let path = copy.path().join("p");
    let host = host();
    let Some((selector, files)) = selected(&candidate) else {
        if returned {
            return Err("the returned creation has no selector".into());
        }
        let mut empty = 0;
        let resumed = host.open_next_when(&path, &mut |store| {
            empty += usize::from(store.read(b"layout") == Ok(None));
            OpenDecision::Commit(initialization())
        });
        let Ok(Some((handle, 1))) = resumed else {
            let epoch = resumed.map(|opened| opened.map(|(_, epoch)| epoch));
            return Err(format!("creation cannot resume: {epoch:?}"));
        };
        if empty != 1 || all_rows(&handle).map_err(|error| error.to_string())? != rows {
            return Err("the resumed creation did not apply its batch to an empty store".into());
        }
        return Ok(true);
    };
    let Outcome::Store(store) = read_native(7, &selector, &files) else {
        return Err("published store is unreadable".into());
    };
    if store.epoch != 1 || store.rows != rows {
        return Err(format!(
            "published epoch {} with rows {:?}",
            store.epoch, store.rows
        ));
    }
    let handle = host.open(&path, 1).map_err(|error| error.to_string())?;
    if all_rows(&handle).map_err(|error| error.to_string())? != rows {
        return Err("writer reopened without the batch".into());
    }
    Ok(false)
}

/// `lost`: the operation that failed as a sync of this directory fails, its writeback lost.
fn initialization_cuts(
    base: &Base,
    ops: &[NativeOp],
    lost: Option<(usize, &Path)>,
) -> Result<(usize, usize), String> {
    let (mut model, mut seen) = (base.model(), BTreeSet::new());
    let (mut checked, mut absent) = (0, 0);
    for (cut, op) in ops.iter().map(Some).chain([None]).enumerate() {
        let mut failure = None;
        model.images(&base.root, |image| {
            if failure.is_some() || !seen.insert((op.is_none(), digest(&image))) {
                return;
            }
            checked += 1;
            match judge_initialization(&image, op.is_none()) {
                Ok(was) => absent += usize::from(was),
                Err(error) => failure = Some(format!("cut {cut}: {error}")),
            }
        });
        if let Some(failure) = failure {
            return Err(failure);
        }
        match (op, lost) {
            (Some(_), Some((at, dir))) if at == cut => model.lose_directory(dir),
            (Some(op), _) => model.step(op),
            (None, _) => {}
        }
    }
    Ok((checked, absent))
}

#[test]
fn fresh_initialization_batch_publishes_only_its_epoch_one_root() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("p");
    let host = host();
    let base = Base::take(root.path().to_owned());
    let (handle, epoch) = host
        .open_next_when(&path, &mut |_| OpenDecision::Commit(initialization()))
        .unwrap()
        .unwrap();
    assert_eq!(epoch, 1);
    drop(handle);
    let ops = take(&host);
    let (checked, absent) = initialization_cuts(&base, &ops, None).unwrap();
    assert!(checked > ops.len() / 2 && absent > 1 && absent < checked);
    println!(
        "checked creation: {} operations, {checked} distinct images, {absent} resumed",
        ops.len()
    );

    // Seeded: the creation published at epoch 0 and installed the batch at epoch 1.
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("p");
    let base = Base::take(root.path().to_owned());
    drop(host.create(&path, 0, 0).unwrap());
    let (handle, _) = host
        .open_next_when(&path, &mut |_| OpenDecision::Commit(initialization()))
        .unwrap()
        .unwrap();
    drop(handle);
    let refused = initialization_cuts(&base, &take(&host), None)
        .err()
        .unwrap();
    assert!(refused.contains("at epoch 0"), "{refused}");
    println!("split checked creation: {refused}");
}

#[test]
fn full_fresh_initialization_batch_leaves_no_selector_or_incarnation() {
    let probe = tempfile::tempdir().unwrap();
    let host = host();
    host.medium.borrow_mut().free = Some(1 << 40);
    let accepted = host.open_next_when(&probe.path().join("p"), &mut |_| OpenDecision::Accept);
    drop(accepted.unwrap().unwrap());
    let creation = (1 << 40) - host.medium.borrow().free.unwrap();

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("p");
    host.medium.borrow_mut().free = Some(creation + UNIT as u64);
    let mut admitted = 0;
    let refused = host.open_next_when(&path, &mut |store| {
        assert_eq!(store.read(b"layout"), Ok(None));
        admitted += 1;
        let put = exact_store_api::Operation::Put(b"layout".to_vec(), vec![0; 1_100_000]);
        OpenDecision::Commit(Batch::new([put]).unwrap())
    });
    assert_eq!(refused.err(), Some(Refusal::Full));
    assert_eq!(admitted, 1);
    assert_eq!(
        files(root.path()).into_keys().collect::<Vec<_>>(),
        [path.clone()],
        "a refused initialization left a selector or an incarnation"
    );
    host.medium.borrow_mut().free = None;
    assert!(host.open(&path, 1).is_err());
    let (handle, epoch) = host
        .open_next_when(&path, &mut |_| OpenDecision::Commit(initialization()))
        .unwrap()
        .unwrap();
    assert_eq!(epoch, 1);
    assert_eq!(handle.get(b"layout"), Ok(Some(vec![1, 2, 3])));
}

#[test]
fn checked_open_rechecks_a_store_created_while_its_parent_was_absent() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("missing/support/p");
    let (checked, competitor) = (host(), host());
    let mut seen = Vec::new();
    let (handle, epoch) = checked
        .open_next_when(&path, &mut |store| {
            seen.push(store.read(b"layout").unwrap());
            if seen.len() > 1 {
                return OpenDecision::Accept;
            }
            assert!(!path.parent().unwrap().exists());
            let (owner, epoch) = competitor
                .open_next_when(&path, &mut |_| OpenDecision::Commit(initialization()))
                .unwrap()
                .unwrap();
            assert_eq!(epoch, 1);
            competitor.close(owner).unwrap();
            OpenDecision::Reject
        })
        .unwrap()
        .expect("the competitor's store is admitted");
    assert_eq!(seen, [None, Some(vec![1, 2, 3])]);
    assert_eq!(epoch, 2);
    assert_eq!(handle.get(b"layout"), Ok(Some(vec![1, 2, 3])));
}

/// A checked first creation whose selector cannot be published: the incarnation holds the
/// batch under a root without `selected`, and no selector names it.
fn stranded_creation(host: &NativeDirectory, path: &Path) -> PathBuf {
    *host.fault.borrow_mut() = Some(Box::new(|op| match op {
        NativeOp::Create(_, made) if made.ends_with("selector.stage") => Some(io::ErrorKind::Other),
        _ => None,
    }));
    let refused = host.open_next_when(path, &mut |_| OpenDecision::Commit(initialization()));
    assert!(matches!(refused, Err(Refusal::HostFailure(_))));
    take(host);
    let mut incarnations = fs::read_dir(path).unwrap().filter_map(|e| {
        let e = e.unwrap();
        incarnation_name(e.file_name().to_str()?).then(|| e.path())
    });
    let incarnation = incarnations.next().expect("the stranded incarnation");
    assert!(incarnations.next().is_none() && incarnation.join("l2").exists());
    incarnation
}

#[test]
fn a_cut_while_resumption_removes_an_incarnation_leaves_it_resumable() {
    for ending in [None, Some(Ending::Restart), Some(Ending::Failed)] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("p");
        let host = host();
        let incarnation = stranded_creation(&host, &path);
        let base = Base::take(root.path().to_owned());
        let mut ops = Vec::new();
        let mut lost = None;
        if let Some(ending) = ending {
            let failed = end_after_the_last_log(&host, &incarnation, ending);
            let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                host.open_next_when(&path, &mut |_| OpenDecision::Commit(initialization()))
            }));
            match ending {
                Ending::Restart => assert!(ended.is_err()),
                Ending::Failed => assert!(matches!(ended, Ok(Err(Refusal::HostFailure(_))))),
            }
            host.fault.borrow_mut().take();
            ops = take(&host);
            if ending == Ending::Failed {
                let at = failed
                    .get()
                    .expect("the operation after the last log failed");
                assert!(ops[at].changes());
                lost = Some((at, incarnation.as_path()));
            }
            let logs = fs::read_dir(&incarnation).unwrap().filter(|e| {
                let name = e.as_ref().unwrap().file_name();
                name.to_string_lossy().starts_with('l')
            });
            assert_eq!(logs.count(), 0, "every log is unlinked");
        }
        let (handle, epoch) = host
            .open_next_when(&path, &mut |_| OpenDecision::Commit(initialization()))
            .unwrap()
            .unwrap();
        assert_eq!(epoch, 1);
        drop(handle);
        ops.extend(take(&host));
        let (checked, absent) = initialization_cuts(&base, &ops, lost).unwrap();
        assert!(absent > 1, "{checked} {absent}");
        println!(
            "resumed creation, ended {ending:?}: {} operations, {checked} images, {absent} resumed",
            ops.len()
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ending {
    /// The process ends.
    Restart,
    /// The operation fails as a sync of the incarnation's directory does: its unlinks stay
    /// in the cache, no longer marked for writeback.
    Failed,
}

/// Ends the next removal at its first operation on the incarnation after its last log is
/// unlinked. Answers the failed operation's index among those recorded from now.
fn end_after_the_last_log(
    host: &NativeDirectory,
    incarnation: &Path,
    ending: Ending,
) -> Rc<std::cell::Cell<Option<usize>>> {
    let logs = fs::read_dir(incarnation).unwrap().filter(|e| {
        let name = e.as_ref().unwrap().file_name();
        name.to_string_lossy().starts_with('l')
    });
    let (mut logs, mut at) = (logs.count(), 0);
    assert!(logs > 0);
    let failed = Rc::new(std::cell::Cell::new(None));
    let (dir, answer) = (incarnation.to_owned(), failed.clone());
    *host.fault.borrow_mut() = Some(Box::new(move |op| {
        at += 1;
        let inside = match op {
            NativeOp::Directory(d) | NativeOp::Rmdir(d) => *d == dir,
            NativeOp::Unlink(file) => file.parent() == Some(dir.as_path()),
            _ => false,
        };
        if !inside || answer.get().is_some() {
            return None;
        }
        if logs > 0 {
            let NativeOp::Unlink(file) = op else {
                return None;
            };
            logs -= usize::from(file.file_name().unwrap().to_string_lossy().starts_with('l'));
            return None;
        }
        if ending == Ending::Restart {
            panic!("restart");
        }
        answer.set(Some(at - 1));
        Some(io::ErrorKind::Other)
    }));
    failed
}

/// A creation whose selector was lost after it completed: every unit of its slots file
/// but its first root, which lacks `selected`, moved to another version. A reader of this
/// version alone would find that older root and take the incarnation for unfinished.
fn selected_then_lost(host: &NativeDirectory, path: &Path) -> PathBuf {
    let (handle, _) = host
        .open_next_when(path, &mut |_| OpenDecision::Commit(initialization()))
        .unwrap()
        .unwrap();
    drop(handle);
    let slots = host.active(path).unwrap().join("0");
    fs::remove_file(path.join("selector")).unwrap();
    let mut bytes = fs::read(&slots).unwrap();
    let store = u128::from_str_radix(
        &slots
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy(),
        16,
    );
    let first = read_slots(&bytes, store.unwrap()).unwrap().roots[0].unwrap();
    assert_eq!(first.flags & SELECTED, 0);
    for unit in bytes.chunks_mut(UNIT).skip(1) {
        let _ = change_header(unit, VERSION, VERSION + 1);
    }
    fs::write(&slots, bytes).unwrap();
    slots.parent().unwrap().to_owned()
}

#[test]
fn resumption_refuses_an_incarnation_of_another_version_and_removes_nothing() {
    let (creations, mut deleted) = ([stranded_creation, selected_then_lost], 0);
    for (case, leave) in creations.into_iter().enumerate() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("p");
        let host = host();
        let slots = leave(&host, &path).join("0");
        if case == 0 {
            let mut bytes = fs::read(&slots).unwrap();
            let head = &mut bytes[HEADS * UNIT..(HEADS + 1) * UNIT];
            change_header(head, VERSION, VERSION + 1).unwrap();
            fs::write(&slots, bytes).unwrap();
        }
        let before = files(root.path());
        let refused = host.open_next_when(&path, &mut |_| OpenDecision::Commit(initialization()));
        deleted += usize::from(!slots.exists());
        let version = u32::from(VERSION) + 1;
        assert_eq!(
            refused.err(),
            Some(Refusal::UnsupportedFormat { version }),
            "case {case}"
        );
        assert_eq!(files(root.path()), before, "case {case}");
    }
    assert_eq!(deleted, 0);
}

#[test]
fn resumption_refuses_the_old_six_unit_slots_layout_and_removes_nothing() {
    let mut removed = 0;
    for written in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("p");
        let host = host();
        let incarnation = stranded_creation(&host, &path);
        let shorten = |file: &Path, units: usize| {
            let file = File::options().write(true).open(file).unwrap();
            file.set_len((units * UNIT) as u64).unwrap();
        };
        let slots = incarnation.join("0");
        shorten(&slots, SLOTS - 1);
        if !written {
            // A log with nothing past its first unit, as an unfinished creation leaves it.
            shorten(&incarnation.join("l2"), 1);
        }
        let before = files(root.path());
        let refused = host.open_next_when(&path, &mut |_| OpenDecision::Commit(initialization()));
        removed += usize::from(!slots.exists());
        let version = VERSION.into();
        assert_eq!(
            refused.err(),
            Some(Refusal::UnsupportedFormat { version }),
            "written {written}"
        );
        assert_eq!(files(root.path()), before, "written {written}");
    }
    assert_eq!(removed, 0);
}

/// The tree under `dir`, symlinks unfollowed: each name with its kind, link count and bytes.
fn tree(dir: &Path) -> BTreeMap<PathBuf, (bool, u64, Vec<u8>)> {
    let mut tree = BTreeMap::new();
    for e in fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        let meta = fs::symlink_metadata(&path).unwrap();
        if meta.is_dir() {
            tree.extend(self::tree(&path));
        } else {
            let bytes = match meta.is_symlink() {
                true => fs::read_link(&path)
                    .unwrap()
                    .into_os_string()
                    .into_encoded_bytes(),
                false => fs::read(&path).unwrap(),
            };
            tree.insert(path, (meta.is_symlink(), meta.nlink(), bytes));
        }
    }
    tree
}

#[test]
fn resumption_refuses_a_log_linked_to_another_file_and_changes_no_byte() {
    // Seen to fail, each leg alone: without the judgment in `unfinished`, resumption removes
    // the staged selector before the removal refuses; opening the log with `write(true)`
    // alone in `remove_unfinished` empties `outside` through the symlink or second name.
    for (symlink, judged) in [(true, true), (false, true), (true, false), (false, false)] {
        let case = format!("symlink {symlink}, judged {judged}");
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("p");
        let host = host();
        let incarnation = stranded_creation(&host, &path);
        let log = incarnation.join("l2");
        let outside = root.path().join("outside");
        let bytes: Vec<u8> = (0..3 * UNIT).map(|i| (i % 251) as u8 + 1).collect();
        fs::write(&outside, &bytes).unwrap();
        fs::remove_file(&log).unwrap();
        match symlink {
            true => std::os::unix::fs::symlink(&outside, &log).unwrap(),
            false => fs::hard_link(&outside, &log).unwrap(),
        }
        let before = tree(root.path());
        let refused = match judged {
            true => host
                .open_next_when(&path, &mut |_| OpenDecision::Commit(initialization()))
                .err(),
            false => remove_unfinished(&incarnation, &mut host.names())
                .err()
                .map(host_error),
        };
        let refused = format!("{refused:?}");
        assert!(
            refused.contains("not its own regular file"),
            "{case}: {refused}"
        );
        assert_eq!(fs::read(&outside).unwrap(), bytes, "{case}");
        assert_eq!(tree(root.path()), before, "{case}");
    }
}

#[test]
fn resumption_reads_no_more_of_a_slots_file_than_the_format_holds() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("p");
    let host = host();
    let slots = stranded_creation(&host, &path).join("0");
    // Damaged and sparse: far longer than the seven units a slots file holds.
    File::options()
        .write(true)
        .open(&slots)
        .unwrap()
        .set_len(256 << 20)
        .unwrap();
    let before = files(root.path());
    NativeDirectory::take_work();
    let refused = host.open_next_when(&path, &mut |_| OpenDecision::Commit(initialization()));
    let read = NativeDirectory::take_work().by[2].read_bytes;
    assert!(matches!(refused, Err(Refusal::CannotRecover(_))));
    assert!(
        read <= (SLOTS * UNIT) as u64,
        "resumption read {read} bytes of slots"
    );
    assert_eq!(files(root.path()), before);
}

#[test]
fn a_full_root_barrier_after_the_selector_is_of_unknown_outcome() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("p");
    let host = host();
    let mut named = false;
    *host.fault.borrow_mut() = Some(Box::new(move |op| match op {
        NativeOp::Rename(_, _, to) if to.ends_with("selector") => {
            named = true;
            None
        }
        NativeOp::Sync(_) if named => Some(io::ErrorKind::StorageFull),
        _ => None,
    }));
    let refused = host.open_next_when(&path, &mut |_| OpenDecision::Commit(initialization()));
    let Err(Refusal::HostFailure(reason)) = refused else {
        panic!("a published creation answered {:?}", refused.map(|_| ()));
    };
    assert!(reason.contains("may be found on reopen"), "{reason}");
    let mut seen = Vec::new();
    let (handle, epoch) = host
        .open_next_when(&path, &mut |store| {
            seen.push(store.read(b"layout").unwrap());
            OpenDecision::Accept
        })
        .unwrap()
        .unwrap();
    assert_eq!((seen, epoch), (vec![Some(vec![1, 2, 3])], 2));
    assert_eq!(handle.get(b"layout"), Ok(Some(vec![1, 2, 3])));
}

#[test]
fn a_checked_open_recovers_an_ancestor_whose_sync_and_rollback_failed() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (ancestor, staged) = (root.join("a"), root.join("a.stage"));
    let child = ancestor.join("b");
    let path = child.join("partition");
    let base = Base::take(root.clone());
    let host = host();
    let (parent, made, unstaged) = (root.clone(), child.clone(), staged.clone());
    host.names().inject_failures(2, move |op| match op {
        NativeOp::Directory(dir) if *dir == parent => {
            // Another process makes a child in the new ancestor before its parent's sync fails.
            fs::create_dir(&made).unwrap();
            Some(io::ErrorKind::Other)
        }
        NativeOp::Rename(_, _, to) if *to == unstaged => Some(io::ErrorKind::Other),
        _ => None,
    });
    let failed = host.open_next_when(&path, &mut |_| OpenDecision::Accept);
    assert!(matches!(failed, Err(Refusal::HostFailure(_))));
    assert!(ancestor.join(publication::ANCESTOR_PENDING).is_file() && child.is_dir());
    let interrupted = take(&host);
    let (mut store, epoch) = host
        .open_next_when(&path, &mut |_| OpenDecision::Accept)
        .unwrap()
        .unwrap();
    write_row(&mut store);
    host.close(store).unwrap();
    let retry = take(&host);
    let mut cut = base.model();
    for op in &interrupted {
        match op {
            NativeOp::Directory(dir) if *dir == root => cut.step(&NativeOp::Mkdir(child.clone())),
            NativeOp::Rename(_, from, to) if *from == ancestor && *to == staged => {}
            op => cut.step(op),
        }
    }
    // The failed sync promises nothing of the parent's entries, and leaves them unmarked.
    cut.lose_directory(&root);
    for op in &retry {
        cut.step(op);
    }
    let (mut images, mut lost) = (0, 0);
    cut.images(&root, |image| {
        images += 1;
        if !image.contains_key("a/b/partition/") {
            lost += 1;
            return;
        }
        let recovered = materialize(&image);
        let store = host
            .open(&recovered.path().join("a/b/partition"), epoch)
            .unwrap();
        exact_store_conformance::next::read_row(&store);
    });
    assert!(images > 0);
    assert_eq!(
        lost, 0,
        "a cut after the acknowledged write lost an ancestor"
    );
}

#[test]
fn a_full_selector_stage_is_a_definite_refusal() {
    let full = |host: &NativeDirectory| {
        *host.fault.borrow_mut() = Some(Box::new(|op| match op {
            NativeOp::Create(_, made) if made.ends_with("selector.stage") => {
                Some(io::ErrorKind::StorageFull)
            }
            _ => None,
        }));
    };
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("p");
    let host = host();
    full(&host);
    let refused = host.open_next_when(&path, &mut |_| OpenDecision::Commit(initialization()));
    assert_eq!(refused.err(), Some(Refusal::Full));
    assert!(
        host.open(&path, 1).is_err(),
        "a refused creation left a store"
    );
    // Destroy finds the old selector in place: its refusal is as definite.
    let (handle, epoch) = host
        .open_next_when(&path, &mut |_| OpenDecision::Commit(initialization()))
        .unwrap()
        .unwrap();
    host.close(handle).unwrap();
    full(&host);
    assert_eq!(host.destroy(&path).err(), Some(Refusal::Full));
    let store = host.open(&path, epoch).unwrap();
    assert_eq!(store.get(b"layout"), Ok(Some(vec![1, 2, 3])));
}

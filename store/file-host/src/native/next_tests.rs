use super::super::clean_tests::{count, take, Count};
use super::super::cuts_tests::{partition, selected, Base};
use super::super::explore_tests::{all_rows, digest, materialize, Defect, Rows};
use super::super::*;
use exact_store_conformance::next::{files, two_call_next, write_row};
use exact_store_faults::NativeOp;
use exact_store_reader::{read_native, read_native_synced, Outcome};
use std::{collections::BTreeSet, process::Command};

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

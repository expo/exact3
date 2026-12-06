//! A native hold is a refusal before the log, even with a strict floor pending.
use super::*;
use exact_store_api::{OpenDecision, Operation, StoreRead};
use std::{collections::BTreeMap, fs, path::PathBuf};

fn row(key: u8, bytes: usize) -> Batch {
    Batch::new([Operation::Put(vec![key], vec![key; bytes])]).unwrap()
}

fn image(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            (path.clone(), fs::read(path).unwrap())
        })
        .collect()
}

#[derive(Clone, Copy)]
enum Seed {
    Sound,
    Append,
    NoNeed,
}

/// A bulk page that fits only into empty logs, refused beside a log below the freeze
/// watermark: each refusal leaves the partition as it was and runs no maintenance, and
/// the worker's slices for its recorded need admit it within a freeze and a flush.
fn held(seed: Seed) -> Result<(), &'static str> {
    let root = tempfile::tempdir().unwrap();
    let directory = NativeDirectory::new(1, Options::default());
    let mut writer = directory.create(root.path(), 1, 1).unwrap();
    while writer.maintain().unwrap() {}
    if matches!(seed, Seed::NoNeed) {
        writer.seed_service(ServiceSeed::NoNeed);
    }
    let small = 900_000;
    writer.commit(&row(1, small), Durability::Strict).unwrap();
    while writer.maintain().unwrap() {}
    let active = directory.active(root.path()).unwrap();
    let next = row(2, 3_300_000);
    let before = image(&active);
    let start = writer.store.written().maintained;
    writer.take_io();
    for attempt in 0..128 {
        let reply = writer.commit(&next, Durability::Relaxed);
        if writer.store.written().maintained != start || writer.slices.get() != 0 {
            return Err("a commit ran maintenance");
        }
        if reply != Err(Refusal::Busy) {
            return Err("a page beside a nonempty log was admitted");
        }
        if attempt == 0 {
            if matches!(seed, Seed::Append) {
                writer
                    .store
                    .commit(&row(2, 4_083), Durability::Relaxed)
                    .unwrap();
            }
            if image(&active) != before {
                return Err("a held commit changed the partition bytes");
            }
        }
        assert!(writer.commit_held(3_300_013, 1));
    }
    assert_eq!(image(&active), before);
    assert_eq!(writer.get(&[2]).unwrap(), None);
    // A freeze, the flush of a small log in parts and its publication.
    let bound = 2 * (small + 4096).div_ceil(Options::default().slice_bytes) as u64 + 8;
    let mut calls = 0;
    while writer.commit_held(3_300_013, 1) {
        calls += 1;
        if calls > bound {
            return Err("held bulk exceeded its slice bound");
        }
        writer.maintain().unwrap();
    }
    writer.commit(&next, Durability::Relaxed).unwrap();
    assert_eq!(writer.get(&[2]).unwrap(), Some(vec![2; 3_300_000]));
    Ok(())
}

#[test]
fn native_commit_yields_with_the_partition_unchanged() {
    held(Seed::Sound).unwrap();
}

#[test]
fn native_hold_refuses_each_mutation() {
    for (seed, reason) in [
        (Seed::Append, "a held commit changed the partition bytes"),
        (Seed::NoNeed, "held bulk exceeded its slice bound"),
    ] {
        assert_eq!(held(seed), Err(reason));
        println!("{reason}");
    }
}

#[test]
fn replay_refusal_does_not_seal_the_preceding_strict_group() {
    let root = tempfile::tempdir().unwrap();
    let directory = NativeDirectory::new(1, Options::default());
    let mut writer = directory.create(root.path(), 1, 1).unwrap();
    while writer.maintain().unwrap() {}
    writer
        .commit(&row(1, 128 << 10), Durability::Strict)
        .unwrap();
    let active = directory.active(root.path()).unwrap();
    let before = image(&active);
    let batch = row(2, 4_050_000);
    writer.take_io();
    assert_eq!(
        writer.commit(&batch, Durability::Relaxed),
        Err(Refusal::Busy)
    );
    assert_eq!(writer.take_io().maintenance_slices, 0);
    assert_eq!(image(&active), before);
    assert_eq!(writer.get(&[2]).unwrap(), None);
}

#[test]
fn native_light_edit_passes_bulk_without_a_slice() {
    for bytes in [128 << 10, 1 << 20] {
        let root = tempfile::tempdir().unwrap();
        let directory = NativeDirectory::new(1, Options::default());
        let mut writer = directory.create(root.path(), 1, 1).unwrap();
        writer.commit(&row(1, bytes), Durability::Relaxed).unwrap();
        let page = row(2, 4_050_000);
        assert_eq!(
            writer.commit(&page, Durability::Relaxed),
            Err(Refusal::Busy)
        );
        writer.take_io();
        assert!(!writer.commit_held(65_536, 32));
        assert_eq!(
            writer.commit(&row(1, 16_384), Durability::Strict),
            Ok(()),
            "16 KiB edit waited behind the held bulk page"
        );
        let io = writer.take_io();
        assert_eq!(
            (
                io.maintenance_slices,
                io.sync_calls,
                io.renames,
                io.directory_syncs
            ),
            (0, 1, 0, 0)
        );
    }
}

#[test]
fn a_light_request_is_32_entries_and_65_536_request_bytes() {
    let light = |bytes, entries| debt::Request { bytes, entries }.light();
    assert!(light(65_536, 32));
    assert!(!light(65_537, 32));
    assert!(!light(65_536, 33));
}

#[test]
fn checked_numbered_open_reads_restored_manifests_without_writer_file() {
    use exact_store_api::{OpenDecision, Operation};

    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let dir = Directory::default();
    let (mut store, epoch) = dir.open_next(path).unwrap();
    store
        .commit(
            &Batch::new([Operation::Put(b"k".to_vec(), vec![7])]).unwrap(),
            Durability::Strict,
        )
        .unwrap();
    dir.close(store).unwrap();
    std::fs::remove_file(path.join(".writer")).unwrap();
    let before = image(path);

    let mut seen = Vec::new();
    let rejected = dir
        .open_next_when(path, &mut |store| {
            seen.push(store.read(b"k").unwrap());
            OpenDecision::Reject
        })
        .unwrap();
    assert!(rejected.is_none());
    assert_eq!(seen, [Some(vec![7])]);
    assert_eq!(image(path), before);

    let aborted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = dir.open_next_when(path, &mut |store| {
            assert_eq!(store.read(b"k"), Ok(Some(vec![7])));
            std::panic::panic_any("abort restored store admission");
        });
    }))
    .unwrap_err();
    assert_eq!(
        aborted.downcast_ref::<&str>(),
        Some(&"abort restored store admission")
    );
    assert_eq!(image(path), before);

    let (store, next) = dir
        .open_next_when(path, &mut |store| {
            if store.read(b"k") == Ok(Some(vec![7])) {
                OpenDecision::Accept
            } else {
                OpenDecision::Reject
            }
        })
        .unwrap()
        .unwrap();
    assert_eq!(next, epoch + 1);
    assert_eq!(store.get(b"k"), Ok(Some(vec![7])));
}

#[test]
fn checked_numbered_open_rechecks_competing_first_creation() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("competing");
    let dir = Directory::default();
    let competitor = Directory::default();
    let mut seen = Vec::new();
    let mut created = None;
    let rejected = dir
        .open_next_when(&path, &mut |store| {
            seen.push(store.read(&[1]).unwrap());
            if seen.len() == 1 {
                assert!(!path.exists());
                let (mut owner, epoch) = competitor.open_next(&path).unwrap();
                assert_eq!(epoch, 1);
                owner.commit(&row(1, 1), Durability::Strict).unwrap();
                competitor.close(owner).unwrap();
                created = Some(image(&path));
                OpenDecision::Commit(row(2, 1))
            } else {
                OpenDecision::Reject
            }
        })
        .unwrap();
    assert_eq!(seen, [None, Some(vec![1])]);
    assert!(rejected.is_none());
    assert_eq!(image(&path), created.unwrap());
    let store = dir.open(&path, 1).unwrap();
    assert_eq!(store.get(&[1]), Ok(Some(vec![1])));
    assert_eq!(store.get(&[2]), Ok(None));
}

/// A first checked store at epoch 1 holding `row(1, 1)`, copied once for each of its two
/// manifest slots with `cut` applied to that slot: one copy keeps the reservation newest.
fn first_store_cut(root: &Path, cut: impl Fn(&Path)) -> Vec<PathBuf> {
    let path = root.join("first");
    let dir = Directory::default();
    let (store, epoch) = dir
        .open_next_when(&path, &mut |_| OpenDecision::Commit(row(1, 1)))
        .unwrap()
        .unwrap();
    assert_eq!(epoch, 1);
    dir.close(store).unwrap();
    ["0", "1"]
        .into_iter()
        .map(|slot| {
            let copy = root.join(format!("cut{slot}"));
            fs::create_dir(&copy).unwrap();
            for (from, bytes) in image(&path) {
                fs::write(copy.join(from.file_name().unwrap()), bytes).unwrap();
            }
            cut(&copy.join(slot));
            copy
        })
        .collect()
}

/// Admits only an absent store, initializing it; a recovered store is accepted as it is.
fn initialize_when_absent(
    seen: &mut Vec<Option<Vec<u8>>>,
) -> impl FnMut(&dyn StoreRead) -> OpenDecision + '_ {
    |store| {
        let found = store.read(&[1]).unwrap();
        seen.push(found.clone());
        match found {
            Some(_) => OpenDecision::Accept,
            None => OpenDecision::Commit(row(1, 2)),
        }
    }
}

#[test]
fn checked_numbered_open_admits_the_batch_a_reservation_recovers() {
    // A cut after the batch is flushed and before the manifest naming its log is written.
    let root = tempfile::tempdir().unwrap();
    let cuts = first_store_cut(root.path(), |slot| {
        let torn = vec![0; fs::metadata(slot).unwrap().len() as usize];
        fs::write(slot, torn).unwrap();
    });
    let dir = Directory::default();
    for path in cuts {
        let mut seen = Vec::new();
        let (store, next) = dir
            .open_next_when(&path, &mut initialize_when_absent(&mut seen))
            .unwrap()
            .unwrap();
        assert_eq!(seen, [Some(vec![1])], "{path:?}");
        assert_eq!((next, store.get(&[1])), (2, Ok(Some(vec![1]))));
    }
}

#[test]
fn checked_numbered_open_admits_a_store_with_one_surviving_manifest() {
    let root = tempfile::tempdir().unwrap();
    let cuts = first_store_cut(root.path(), |slot| fs::remove_file(slot).unwrap());
    let dir = Directory::default();
    for path in cuts {
        let before = image(&path);
        let mut seen = Vec::new();
        let rejected = dir.open_next_when(&path, &mut |store| {
            seen.push(store.read(&[1]).unwrap());
            OpenDecision::Reject
        });
        assert!(matches!(rejected, Ok(None)), "{path:?}");
        assert_eq!(image(&path), before, "a rejected admission left a file");
        let aborted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = dir.open_next_when(&path, &mut |_| std::panic::panic_any("abort"));
        }));
        assert!(aborted.is_err());
        assert_eq!(image(&path), before, "an aborted admission left a file");
        let (store, next) = dir
            .open_next_when(&path, &mut initialize_when_absent(&mut seen))
            .unwrap()
            .unwrap();
        assert_eq!(seen, [Some(vec![1]), Some(vec![1])]);
        assert_eq!((next, store.get(&[1])), (2, Ok(Some(vec![1]))));
        dir.close(store).unwrap();
        assert!(path.join("0").exists() && path.join("1").exists());
        let store = dir.open(&path, 2).unwrap();
        assert_eq!(store.get(&[1]), Ok(Some(vec![1])));
    }
}

#[test]
fn a_slot_an_exited_check_made_is_named_before_the_retry_is_acknowledged() {
    const ROOT: &str = "EXACT_NUMBERED_EXIT_ROOT";
    const EXITED: i32 = 74;
    if let Some(path) = std::env::var_os(ROOT).map(PathBuf::from) {
        // The missing slot is made for the read; the process ends inside the check.
        let _ = Directory::default().open_next_when(&path, &mut |_| std::process::exit(EXITED));
        panic!("the process should have exited in its check");
    }
    let root = tempfile::tempdir().unwrap();
    let dir = Directory::default();
    // Each cut is retried once by a checked open and once by `open_next`.
    let retries = [true, false].into_iter().flat_map(|checked| {
        let root = root
            .path()
            .join(if checked { "checked" } else { "unchecked" });
        fs::create_dir(&root).unwrap();
        let cuts = first_store_cut(&root, |slot| fs::remove_file(slot).unwrap());
        cuts.into_iter().map(move |path| (checked, path))
    });
    for (checked, path) in retries {
        let lost = ["0", "1"].map(|slot| path.join(slot));
        let lost = lost.into_iter().find(|slot| !slot.exists()).unwrap();
        // The writer file an earlier unchecked open left: its name needs no sync of its own.
        fs::write(path.join(".writer"), []).unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "held_tests::a_slot_an_exited_check_made_is_named_before_the_retry_is_acknowledged",
            ])
            .env(ROOT, &path)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(EXITED));
        assert_eq!(fs::metadata(&lost).unwrap().len(), 0);
        // The same boot's retry finds the slot present, empty and never named durably.
        let (store, epoch) = if checked {
            let mut seen = Vec::new();
            let opened = dir.open_next_when(&path, &mut initialize_when_absent(&mut seen));
            assert_eq!(seen, [Some(vec![1])]);
            opened.unwrap().unwrap()
        } else {
            dir.open_next(&path).unwrap()
        };
        assert_eq!(epoch, 2, "{path:?}");
        let named = store.take_io().directory_syncs > 0;
        dir.close(store).unwrap();
        // A cut after the acknowledged epoch keeps the slot's name only if a directory
        // sync followed its making.
        let cut = path.with_extension("cut");
        fs::create_dir(&cut).unwrap();
        for (from, bytes) in image(&path) {
            if named || from != lost {
                fs::write(cut.join(from.file_name().unwrap()), bytes).unwrap();
            }
        }
        let (store, next) = dir.open_next(&cut).unwrap();
        assert!(
            next > epoch,
            "a cut after acknowledging epoch {epoch} reissued it (checked {checked}): {path:?}"
        );
        assert_eq!(store.get(&[1]), Ok(Some(vec![1])));
    }
}

#[test]
fn checked_numbered_open_refuses_a_final_epoch_before_its_check() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("last");
    let dir = Directory::default();
    let mut store = dir.open(&path, Epoch::MAX).unwrap();
    store.commit(&row(1, 1), Durability::Strict).unwrap();
    dir.close(store).unwrap();
    // Slot 0 holds the epoch 0 reservation the first open wrote, slot 1 the final epoch.
    for lost in [None, Some("0")] {
        let copy = root.path().join(format!("{lost:?}"));
        fs::create_dir(&copy).unwrap();
        for (from, bytes) in image(&path) {
            let name = from.file_name().unwrap();
            if lost.is_none_or(|lost| name != lost) {
                fs::write(copy.join(name), bytes).unwrap();
            }
        }
        let before = image(&copy);
        let mut calls = 0;
        let refused = dir.open_next_when(&copy, &mut |_| {
            calls += 1;
            OpenDecision::Commit(row(2, 1))
        });
        assert_eq!(
            refused.err(),
            Some(Refusal::CannotRecover("the epoch cannot advance".into())),
            "{lost:?}"
        );
        assert_eq!(calls, 0);
        assert_eq!(image(&copy), before, "{lost:?}");
    }
}

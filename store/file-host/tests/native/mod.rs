use exact_store_api::{Batch, Durability, Operation, Refusal, Store, StoreDirectory};
use exact_store_file_host::{Directory, NativeDirectory};
use std::{collections::BTreeMap, fs, path::Path};

fn row(key: &str, size: usize) -> Batch {
    Batch::new([Operation::Put(key.as_bytes().to_vec(), vec![0x61; size])]).unwrap()
}

fn image(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            for (name, bytes) in image(&entry.path()) {
                files.insert(
                    format!("{}/{name}", entry.file_name().to_string_lossy()),
                    bytes,
                );
            }
        } else {
            files.insert(
                entry.file_name().into_string().unwrap(),
                fs::read(entry.path()).unwrap(),
            );
        }
    }
    files
}

#[test]
fn a_refused_epoch_leaves_a_closed_store_readable() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let host = NativeDirectory::new(7, Default::default());
    let keys = ["first", "second", "third"];
    let mut writer = host.create(path, 11, 6).unwrap();
    for key in keys {
        writer.commit(&row(key, 5), Durability::Strict).unwrap();
    }
    host.close(writer).unwrap();
    let before = image(path);

    let refusal = match host.open(path, u64::MAX) {
        Err(refusal) => Some(refusal),
        Ok(writer) => {
            for key in keys {
                assert_eq!(writer.get(key.as_bytes()).unwrap(), Some(vec![0x61; 5]));
            }
            host.close(writer).unwrap();
            None
        }
    };
    let after = host.open(path, 6).map(|writer| {
        for key in keys {
            assert_eq!(writer.get(key.as_bytes()).unwrap(), Some(vec![0x61; 5]));
        }
    });
    assert_eq!(
        (refusal, after),
        (
            Some(Refusal::CannotRecover("the epoch cannot advance".into())),
            Ok(())
        )
    );
    assert!(image(path) == before);
}

#[test]
fn final_strict_group_is_required() {
    for copy in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let host = NativeDirectory::new(7, Default::default());
        let mut writer = host
            .create(root.path(), 11, 1)
            .expect("explicit creation publishes a durable selector");
        writer
            .commit(&row("relaxed", 20), Durability::Relaxed)
            .unwrap();
        writer
            .commit(&row("strict", 20), Durability::Strict)
            .unwrap();
        drop(writer);
        let log = live_log(root.path());
        let mut bytes = fs::read(&log).unwrap();
        let markers: Vec<_> = bytes
            .windows(6)
            .enumerate()
            .filter(|(_, b)| *b == b"strict")
            .map(|(i, _)| i)
            .collect();
        assert_eq!(
            markers.len(),
            2,
            "strict group needs its copy before the reply"
        );
        bytes[markers[usize::from(copy)]] ^= 1;
        fs::write(&log, bytes).unwrap();
        let exact_store_reader::Outcome::Store(r) = reference(root.path()) else {
            panic!("reader refused one damaged copy")
        };
        assert_eq!((r.last_commit, r.rows.len()), (2, 2));
        let reopened = host.open(root.path(), 2).unwrap();
        for key in ["relaxed", "strict"] {
            assert_eq!(
                reopened.get(key.as_bytes()).unwrap(),
                Some(vec![0x61; 20]),
                "damaged final group lost {key}"
            );
        }
    }
}

#[test]
fn formats_refuse_before_mutation() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let native = NativeDirectory::new(7, Default::default());
    let legacy = Directory::default();
    drop(legacy.open(path, 1).unwrap());
    let original = image(path);
    for refusal in [
        native.open(path, 2).err(),
        native.destroy(path).err(),
        native.create(path, 11, 2).err(),
    ] {
        assert_eq!(
            refusal,
            Some(Refusal::DifferentStoreKind {
                found: exact_store_api::StoreKind::NumberedFiles,
            }),
            "format 2 must identify format 1"
        );
        assert_eq!(image(path), original);
    }
    let root = tempfile::tempdir().unwrap();
    drop(native.create(root.path(), 11, 1).unwrap());
    for path in [root.path().to_owned(), native.active(root.path()).unwrap()] {
        let original = image(&path);
        for refusal in [legacy.open(&path, 2).err(), legacy.destroy(&path).err()] {
            assert_eq!(
                refusal,
                Some(Refusal::DifferentStoreKind {
                    found: exact_store_api::StoreKind::NativeFileDirectory,
                })
            );
            assert_eq!(image(&path), original);
        }
    }
}

#[test]
fn missing_files_never_create_a_partition() {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Default::default());
    assert!(host.open(root.path(), 1).is_err());
    assert!(image(root.path()).is_empty());
    drop(
        host.create(root.path(), 11, 1)
            .expect("create installs selector and slots"),
    );
    let active = host.active(root.path()).unwrap();
    let slots = active.join("0");
    let original = fs::read(&slots).unwrap();
    assert_eq!(original.len(), 7 * 4096);
    fs::remove_file(&slots).unwrap();
    let damaged = image(root.path());
    assert!(
        host.open(root.path(), 2).is_err(),
        "missing slots opened empty"
    );
    assert_eq!(image(root.path()), damaged);
    fs::write(slots, original).unwrap();
    fs::remove_file(root.path().join("selector")).unwrap();
    let damaged = image(root.path());
    assert!(
        host.open(root.path(), 2).is_err(),
        "missing selector opened empty"
    );
    assert_eq!(image(root.path()), damaged);
    let legacy = Directory::default();
    assert!(
        legacy.open(root.path(), 2).is_err(),
        "format 1 created an empty partition over a missing selector"
    );
    assert!(legacy.destroy(root.path()).is_err());
    assert_eq!(image(root.path()), damaged);
}

#[test]
fn fixed_records_detect_torn_fields() {
    use exact_store_web::native::*;
    let selector = Selector {
        partition: 7,
        store: 11,
    };
    let bytes = selector_bytes(selector);
    assert_eq!(
        read_selector(&bytes),
        Ok(selector),
        "selector must carry its identity under checksum"
    );
    let root = Slot {
        store: 11,
        generation: 2,
        epoch: 3,
        next: 7,
        logs: [0, 2],
        files: [0, 2],
        ids: [0, 9],
        frames: [0, UNIT as u64],
        firsts: [0, 2],
        epochs: [0, 3],
        commit: 1,
        ..Slot::default()
    };
    for head in [false, true] {
        let slot = match head {
            false => root,
            true => Slot {
                root: 2,
                ends: [0, 8192],
                ..root
            },
        };
        let mut bytes = slot_bytes(slot, head);
        assert_eq!(
            bytes.len(),
            UNIT,
            "each slot occupies exactly one tear unit"
        );
        assert_eq!(read_slot(&bytes, head), Some(slot));
        for at in [0, 12, 20, 60, UNIT - 1] {
            bytes[at] ^= 1;
            assert_eq!(read_slot(&bytes, head), None);
            bytes[at] ^= 1;
        }
    }
}

#[cfg(feature = "observe")]
#[test]
fn barriers_count_only_the_changed_group() {
    use std::time::Instant;
    for retained in [8, 64] {
        let root = tempfile::tempdir().unwrap();
        let host = NativeDirectory::new(7, Default::default());
        let mut store = host
            .create(root.path(), 11, 1)
            .expect("open for barrier counts");
        store
            .commit(
                &Batch::new(
                    (0..retained).map(|i| Operation::Put(format!("base{i}").into(), vec![1])),
                )
                .unwrap(),
                Durability::Strict,
            )
            .unwrap();
        let mut prior = 0;
        for (count, mode, syncs) in [
            (1, Durability::Relaxed, 0),
            (1, Durability::Strict, 1),
            (100, Durability::Strict, 1),
        ] {
            let batch = Batch::new(
                (0..count).map(|i| Operation::Put(format!("row{i}").into(), vec![3; 128])),
            )
            .unwrap();
            store.take_io();
            let start = Instant::now();
            store.commit(&batch, mode).unwrap();
            let time = start.elapsed();
            let io = store.take_io();
            let entries = batch
                .entries()
                .map(|(k, v)| 6 + k.len() + v.map_or(0, |v| v.len()))
                .sum::<usize>();
            // A 64-byte frame header and the engine's 32 bytes of record framing; the inner
            // and outer frames each add an eight-byte word per unit crossed.
            let frame = (96 + entries + 16 * (1 + entries / 4000)) as u64;
            let bound = 4096 + frame + syncs * (frame + prior);
            let accepts = |io: exact_store_file_host::Io| {
                // A strict commit writes its group, its copy and a head; a relaxed one its
                // records alone.
                io.read_calls <= 2
                    && io.read_bytes <= 368
                    && io.write_calls == 1 + 2 * syncs
                    && io.write_bytes <= bound
                    && (io.sync_calls, io.renames, io.directory_syncs) == (syncs, 0, 0)
            };
            assert!(accepts(io), "reply exceeds one group and one head: {io:?}");
            prior = if syncs == 0 { prior + frame } else { 0 };
            if count == 100 {
                for _ in 0..2 {
                    store.commit(&batch, mode).unwrap();
                }
                assert!(
                    !accepts(store.take_io()),
                    "a repeated strict append escaped the work bound"
                );
            }
            println!(
                "{retained} retained {count} changed {mode:?} {io:?} {:?}",
                time
            );
        }
    }
}

fn reference(path: &Path) -> exact_store_reader::Outcome {
    let files = image(path);
    let selector = &files["selector"];
    let name = exact_store_reader::native_directory(7, selector).unwrap() + "/";
    let active = files
        .iter()
        .filter_map(|(p, b)| Some((p.strip_prefix(&name)?.to_string(), b.clone())))
        .collect();
    exact_store_reader::read_native(7, selector, &active)
}
fn agree(path: &Path, store: &impl Store, commit: u64) {
    let s = match reference(path) {
        exact_store_reader::Outcome::Store(s) => s,
        other => panic!(
            "independent reader refused {commit}: {other:?} in {:?}",
            image(path).keys().collect::<Vec<_>>()
        ),
    };
    assert_eq!(s.last_commit, commit);
    let mut rows = Vec::new();
    store
        .range(
            exact_store_api::Range {
                lo: exact_store_api::Bound::Unbounded,
                hi: exact_store_api::Bound::Unbounded,
                reverse: false,
                limit: usize::MAX,
            },
            &mut |k, v| {
                rows.push((k.to_vec(), v.to_vec()));
                true
            },
        )
        .unwrap();
    assert_eq!(rows, s.rows);
}

#[test]
fn strict_after_relaxed_flushes_and_compacts() {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(
        7,
        exact_store_web::Options {
            freeze_bytes: 1,
            slice_bytes: 4096,
            ..Default::default()
        },
    );
    let mut store = host.create(root.path(), 11, 1).unwrap();
    agree(root.path(), &store, 0);
    let mut most = 0;
    let mut compacted = false;
    for n in 1..=15 {
        store
            .commit(
                &row(&format!("key{n}"), 128),
                if n == 1 {
                    Durability::Relaxed
                } else {
                    Durability::Strict
                },
            )
            .unwrap();
        agree(root.path(), &store, n);
        if n == 1 {
            continue;
        }
        if n == 2 {
            drop(store);
            store = host.open(root.path(), 2).unwrap();
            agree(root.path(), &store, n);
        }
        for _ in 0..80 {
            let more = store.maintain().unwrap();
            agree(root.path(), &store, n);
            let exact_store_reader::Outcome::Store(r) = reference(root.path()) else {
                unreachable!()
            };
            compacted |= r.runs.len() < most;
            most = most.max(r.runs.len());
            if !more {
                break;
            }
        }
        if compacted {
            break;
        }
    }
    assert!(
        most >= 2 && compacted,
        "expected a flush and a compaction, reached {most} runs"
    );
}

#[test]
fn witnessed_damage_preserves_files_and_large_groups_seal() {
    for large in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let host = NativeDirectory::new(7, Default::default());
        let mut store = host.create(root.path(), 11, 1).unwrap();
        store
            .commit(
                &row("older", if large { 70000 } else { 30 }),
                Durability::Strict,
            )
            .unwrap();
        agree(root.path(), &store, 1);
        if large {
            // The worker at idle writes the witness the uncopied group owes.
            while store.maintain().unwrap() {}
        } else {
            store.commit(&row("newer", 30), Durability::Strict).unwrap();
        }
        drop(store);
        let path = host.active(root.path()).unwrap();
        let log = fs::read_dir(path)
            .unwrap()
            .map(Result::unwrap)
            .find(|e| e.file_name().to_string_lossy().starts_with('l'))
            .unwrap();
        let mut b = fs::read(log.path()).unwrap();
        let at = b.windows(5).position(|w| w == b"older").unwrap();
        b[at] ^= 1;
        fs::write(log.path(), b).unwrap();
        let original = image(root.path());
        assert!(
            matches!(
                reference(root.path()),
                exact_store_reader::Outcome::CannotRecover(_)
            ),
            "reader dropped a witnessed group"
        );
        assert!(
            matches!(host.open(root.path(), 2), Err(Refusal::CannotRecover(_))),
            "writer dropped a witnessed group"
        );
        assert_eq!(image(root.path()), original);
    }
}

#[test]
fn newest_root_requires_its_predecessors_files_at_fallback() {
    use exact_store_web::native::{read_slot, UNIT};
    let dir = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Default::default());
    let mut h = host.create(dir.path(), 11, 1).unwrap();
    h.commit(&row("row", 8), Durability::Strict).unwrap();
    drop(h);
    drop(host.open(dir.path(), 2).unwrap());
    let p = host.active(dir.path()).unwrap().join("0");
    let mut b = fs::read(&p).unwrap();
    let (i, _) = b[..3 * UNIT]
        .chunks_exact(UNIT)
        .enumerate()
        .filter_map(|(i, b)| Some((i, read_slot(b, false)?.generation)))
        .max_by_key(|(_, g)| *g)
        .unwrap();
    b[i * UNIT + 40] ^= 1;
    fs::write(p, b).unwrap();
    let before = image(dir.path());
    assert!(matches!(
        reference(dir.path()),
        exact_store_reader::Outcome::CannotRecover(_)
    ));
    assert!(matches!(
        host.open(dir.path(), 2),
        Err(Refusal::CannotRecover(_))
    ));
    assert_eq!(image(dir.path()), before);
}

#[test]
fn selector_must_match_the_incarnation_and_account() {
    let dir = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Default::default());
    drop(host.create(dir.path(), 11, 1).unwrap());
    let before = image(dir.path());
    assert!(NativeDirectory::new(8, Default::default())
        .open(dir.path(), 1)
        .is_err());
    assert_eq!(before, image(dir.path()));
    let active = host.active(dir.path()).unwrap();
    let other = tempfile::tempdir().unwrap();
    drop(host.create(other.path(), 12, 1).unwrap());
    let selector = fs::read(other.path().join("selector")).unwrap();
    fs::write(dir.path().join("selector"), &selector).unwrap();
    fs::rename(
        active,
        dir.path()
            .join(exact_store_reader::native_directory(7, &selector).unwrap()),
    )
    .unwrap();
    let before = image(dir.path());
    assert!(matches!(
        reference(dir.path()),
        exact_store_reader::Outcome::CannotRecover(_)
    ));
    assert!(matches!(
        host.open(dir.path(), 1),
        Err(Refusal::CannotRecover(_))
    ));
    assert_eq!(before, image(dir.path()));
}

#[test]
fn unsealed_large_group_has_the_trailing_floor() {
    let dir = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Default::default());
    let mut h = host.create(dir.path(), 11, 1).unwrap();
    let mut v = vec![0; 80_000];
    v[30_000] = 1;
    h.commit(
        &Batch::new([Operation::Put(b"large".to_vec(), v)]).unwrap(),
        Durability::Strict,
    )
    .unwrap();
    agree(dir.path(), &h, 1);
    // Simulate power loss before the worker runs its post-reply seal.
    drop(h);
    let active = host.active(dir.path()).unwrap();
    let log = fs::read_dir(active)
        .unwrap()
        .map(Result::unwrap)
        .find(|e| e.file_name().to_string_lossy().starts_with('l'))
        .unwrap()
        .path();
    let bytes = fs::read(&log).unwrap();
    let sector = bytes
        .chunks_exact(512)
        .enumerate()
        .skip(40)
        .find(|(_, s)| s.iter().filter(|&&v| v != 0).count() == 1 && s.contains(&1))
        .unwrap()
        .0
        * 512;
    let mut post = bytes.clone();
    let pos = post[sector..sector + 512]
        .iter()
        .position(|&x| x == 1)
        .unwrap();
    post[sector + pos] ^= 1;
    let mut pre = bytes;
    pre[sector..sector + 512].fill(0);
    assert_eq!(
        pre, post,
        "one lost sector before the barrier equals one flipped bit before the seal"
    );
    fs::write(log, &pre).unwrap();
    let h = host.open(dir.path(), 1).unwrap();
    agree(dir.path(), &h, 0);
}

#[test]
fn complete_head_names_the_synced_end_and_recovery_ignores_torn_heads() {
    use exact_store_web::native::UNIT;
    let dir = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Default::default());
    let mut h = host.create(dir.path(), 11, 1).unwrap();
    let selector = fs::read(dir.path().join("selector")).unwrap();
    let p = host.active(dir.path()).unwrap().join("0");
    let head = || exact_store_reader::native_head(&selector, &fs::read(&p).unwrap()).unwrap();
    let synced = head().ends[1];
    // A relaxed commit issues no barrier, so no head names its record.
    h.commit(&row("0", 10), Durability::Relaxed).unwrap();
    assert_eq!(head().ends[1], synced);
    h.commit(&row("1", 10), Durability::Strict).unwrap();
    let after = head();
    assert!(after.ends[1] > synced);
    let names = fs::read_dir(p.parent().unwrap()).unwrap();
    let manifest = |n: String| {
        n.strip_prefix('m')
            .is_some_and(|d| d.parse::<u32>().is_ok())
    };
    let names: Vec<String> = names
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(!names.into_iter().any(manifest), "no manifest file exists");
    assert!(
        after.next > after.logs[1],
        "the root carries the next file number"
    );
    let log = live_log(dir.path());
    assert_eq!(
        fs::metadata(&log).unwrap().len() % (1 << 20),
        0,
        "a log is allocated in steps"
    );
    let b = fs::read(&log).unwrap();
    assert!(b[after.ends[1] as usize..].iter().all(|&x| x == 0));
    drop(h);
    let mut b = fs::read(&p).unwrap();
    b[3 * UNIT..].fill(0);
    fs::write(p, b).unwrap();
    let reopened = host.open(dir.path(), 2).unwrap();
    agree(dir.path(), &reopened, 2);
}

/// The identities a log's frames carry: its store and file, and its first frame's session.
fn log_ids(log: &[u8]) -> exact_store_web::native::Ids {
    const UNIT: usize = 4096;
    exact_store_web::native::Ids {
        store: u128::from_le_bytes(log[36..52].try_into().unwrap()),
        file: u64::from_le_bytes(log[52..60].try_into().unwrap()),
        session: u64::from_le_bytes(log[UNIT + 32..UNIT + 40].try_into().unwrap()),
    }
}

#[cfg(feature = "observe")]
fn copied_fixture() -> BTreeMap<String, Vec<u8>> {
    include_str!("../fixtures/format-2/strict.txt")
        .split("\n@")
        .map(|part| {
            let (name, bytes) = part.trim_start_matches('@').split_once('\n').unwrap();
            (name.to_string(), super::fixture::decode(bytes))
        })
        .collect()
}

// `with_draws` exists only under `observe`.
#[cfg(feature = "observe")]
#[test]
fn both_decoders_read_the_frozen_format_two_bytes() {
    let dir = tempfile::tempdir().unwrap();
    // Identities from a stated sequence, so the bytes repeat.
    let host = NativeDirectory::new(7, Default::default()).with_draws(0x5eed);
    let mut h = host.create(dir.path(), 11, 1).unwrap();
    h.commit(&row("relaxed", 20), Durability::Relaxed).unwrap();
    h.commit(&row("strict", 20), Durability::Strict).unwrap();
    drop(h);
    let actual = image(dir.path());
    if std::env::var_os("FORMAT_WRITE_FIXTURE").is_some() {
        let encoded: String = actual
            .iter()
            .map(|(name, bytes)| format!("@{name}\n{}", super::fixture::encode(bytes)))
            .collect();
        fs::write("tests/fixtures/format-2/strict.txt", encoded).unwrap();
    }
    let expected = copied_fixture();
    assert!(actual == expected, "the format 2 image changed");
    let dir = tempfile::tempdir().unwrap();
    for (name, b) in expected {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b).unwrap();
    }
    assert!(
        matches!(reference(dir.path()),exact_store_reader::Outcome::Store(s) if s.last_commit==2 && s.rows.len()==2)
    );
    let h = host.open(dir.path(), 2).unwrap();
    agree(dir.path(), &h, 2);
}

#[test]
fn surviving_records_can_come_from_different_copies() {
    let dir = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Default::default());
    let mut h = host.create(dir.path(), 11, 1).unwrap();
    for (name, mode) in [
        ("first", Durability::Relaxed),
        ("middle", Durability::Relaxed),
        ("last", Durability::Strict),
    ] {
        h.commit(&row(name, 10), mode).unwrap();
    }
    drop(h);
    let active = host.active(dir.path()).unwrap();
    let log = fs::read_dir(active)
        .unwrap()
        .map(Result::unwrap)
        .find(|e| e.file_name().to_string_lossy().starts_with('l'))
        .unwrap()
        .path();
    let mut b = fs::read(&log).unwrap();
    let middle = b.windows(6).position(|k| k == b"middle").unwrap();
    let last = b.windows(4).rposition(|k| k == b"last").unwrap();
    b[middle] ^= 1;
    b[last] ^= 1;
    fs::write(log, b).unwrap();
    assert!(
        matches!(reference(dir.path()),exact_store_reader::Outcome::Store(s) if s.last_commit==3),
        "reader discarded a record whole in the other copy"
    );
    let h = host.open(dir.path(), 2).unwrap();
    agree(dir.path(), &h, 3);
}

#[test]
fn rejected_tail_is_replaced_without_truncating_its_open_inode() {
    use std::fs::{File, OpenOptions};
    use std::io::{Read, Write};
    let dir = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Default::default());
    let mut h = host.create(dir.path(), 11, 1).unwrap();
    h.commit(&row("covered", 300), Durability::Strict).unwrap();
    let active = host.active(dir.path()).unwrap();
    let logical_disk = image(dir.path())
        .values()
        .map(|b| b.len() as u64)
        .sum::<u64>();
    assert_eq!(h.space().unwrap().disk, logical_disk);
    drop(h);
    let log = fs::read_dir(active)
        .unwrap()
        .map(Result::unwrap)
        .find(|e| e.file_name().to_string_lossy().starts_with('l'))
        .unwrap()
        .path();
    OpenOptions::new()
        .append(true)
        .open(&log)
        .unwrap()
        .write_all(b"unacknowledged tail")
        .unwrap();
    let original = fs::read(&log).unwrap();
    let mut pin = File::open(&log).unwrap();
    let h = host.open(dir.path(), 2).unwrap();
    agree(dir.path(), &h, 1);
    assert!(!log.exists());
    let mut held = Vec::new();
    pin.read_to_end(&mut held).unwrap();
    assert_eq!(
        held, original,
        "recovery truncated an already published file"
    );
}

fn live_log(root: &Path) -> std::path::PathBuf {
    let active = NativeDirectory::new(7, Default::default())
        .active(root)
        .unwrap();
    fs::read_dir(active)
        .unwrap()
        .map(Result::unwrap)
        .find(|e| e.file_name().to_string_lossy().starts_with('l'))
        .unwrap()
        .path()
}

/// A store whose second strict group holds `key` with `size` bytes of `fill`.
fn two_groups(incarnation: u128, size: usize, fill: u8) -> (tempfile::TempDir, Vec<u8>) {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Default::default());
    let mut h = host.create(root.path(), incarnation, 1).unwrap();
    h.commit(&row("first", 20), Durability::Strict).unwrap();
    let batch = Batch::new([Operation::Put(b"key".to_vec(), vec![fill; size])]).unwrap();
    h.commit(&batch, Durability::Strict).unwrap();
    drop(h);
    let log = fs::read(live_log(root.path())).unwrap();
    (root, log)
}

#[test]
fn stale_frame_at_the_copy_place_is_never_a_group() {
    const UNIT: usize = 4096;
    // Header, segment pair, first small group with its shadow and record copy.
    let (origin, copy) = (7 * UNIT, 8 * UNIT);
    let mut failures = Vec::new();
    for (name, incarnation, size) in [
        ("another file's frame", 12, 20),
        ("a frame whose length does not place it there", 11, 5000),
    ] {
        let (root, mut log) = two_groups(11, 20, b'y');
        let (_other, stale) = two_groups(incarnation, size, b'x');
        assert_eq!(&log[origin..origin + 8], b"ExGroup2", "{name}");
        // A cut before the second group's barrier: neither side reached the medium,
        // and the copy's unit was allocated over bytes another log once held there.
        log.truncate(origin);
        log.resize(copy, 0);
        log.extend(&stale[origin..]);
        fs::write(live_log(root.path()), &log).unwrap();
        let outcome = reference(root.path());
        if !matches!(&outcome, exact_store_reader::Outcome::Store(s)
            if s.last_commit == 1 && s.rows.len() == 1)
        {
            failures.push(format!(
                "{name}: reader accepted a stale frame: {outcome:?}"
            ));
        }
        let host = NativeDirectory::new(7, Default::default());
        match host.open(root.path(), 2) {
            Ok(h) if h.get(b"key").unwrap().is_none() => agree(root.path(), &h, 1),
            Ok(_) => failures.push(format!("{name}: writer took a stale frame")),
            Err(e) => failures.push(format!("{name}: writer refused: {e:?}")),
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn format_one_never_touches_a_format_two_directory() {
    let legacy = Directory::default();
    let native = NativeDirectory::new(7, Default::default());
    let mut failures = Vec::new();
    for case in [
        "first root slot torn",
        "slots file missing",
        "creation cut before selector",
    ] {
        let root = tempfile::tempdir().unwrap();
        let mut h = native.create(root.path(), 11, 1).unwrap();
        if case != "creation cut before selector" {
            h.commit(&row("kept", 20), Durability::Strict).unwrap();
        }
        drop(h);
        let active = native.active(root.path()).unwrap();
        fs::remove_file(root.path().join("selector")).unwrap();
        let slots = active.join("0");
        match case {
            "first root slot torn" => {
                let mut b = fs::read(&slots).unwrap();
                b[..4096].fill(0);
                fs::write(&slots, b).unwrap();
            }
            "slots file missing" => fs::remove_file(&slots).unwrap(),
            _ => {}
        }
        let before = image(root.path());
        for (call, refusal) in [
            ("open", legacy.open(&active, 1).err()),
            ("destroy", legacy.destroy(&active).err()),
        ] {
            if refusal
                != Some(Refusal::DifferentStoreKind {
                    found: exact_store_api::StoreKind::NativeFileDirectory,
                })
            {
                failures.push(format!("{case}: format 1 {call} answered {refusal:?}"));
            }
            if image(root.path()) != before {
                failures.push(format!("{case}: format 1 {call} changed the directory"));
                break;
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn format_one_reads_its_version_only_under_the_checksum() {
    let legacy = Directory::default();
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store");
    let mut h = legacy.open(&path, 1).unwrap();
    h.commit(&row("kept", 20), Durability::Strict).unwrap();
    drop(h);
    let mut h = legacy.open(&path, 2).unwrap();
    h.commit(&row("later", 20), Durability::Strict).unwrap();
    drop(h);
    // A torn slot whose version byte reads 2 under a checksum that does not hold.
    for slot in ["0", "1"] {
        let mut b = fs::read(path.join(slot)).unwrap();
        b[8] = 2;
        let copy = root.path().join(format!("torn{slot}"));
        fs::create_dir(&copy).unwrap();
        for (name, bytes) in image(&path) {
            fs::write(copy.join(&name), if name == slot { &b } else { &bytes }).unwrap();
        }
        let opened = legacy.open(&copy, 3);
        assert!(
            opened
                .as_ref()
                .is_ok_and(|h| h.get(b"kept").unwrap().is_some()),
            "format 1 did not recover from the other slot: {:?}",
            opened.err()
        );
        drop(opened);
        assert_eq!(legacy.destroy(&copy), Ok(()));
    }
}

#[test]
fn creation_cut_before_its_selector_can_be_created_again() {
    let native = NativeDirectory::new(7, Default::default());
    for leave in ["the whole incarnation", "the staged incarnation"] {
        let root = tempfile::tempdir().unwrap();
        drop(native.create(root.path(), 11, 1).unwrap());
        let active = native.active(root.path()).unwrap();
        fs::remove_file(root.path().join("selector")).unwrap();
        if leave == "the staged incarnation" {
            fs::rename(&active, active.with_extension("stage")).unwrap();
        }
        let before = image(root.path());
        assert!(native.open(root.path(), 1).is_err());
        assert!(native.destroy(root.path()).is_err());
        assert_eq!(
            image(root.path()),
            before,
            "{leave}: a refusal changed files"
        );
        let mut h = native
            .create(root.path(), 12, 1)
            .unwrap_or_else(|e| panic!("{leave}: creation cannot resume: {e:?}"));
        h.commit(&row("new", 20), Durability::Strict).unwrap();
        drop(h);
        let names: Vec<_> = image(root.path()).into_keys().collect();
        assert!(
            names
                .iter()
                .all(|n| !n.starts_with(&format!("{:032x}", 11))),
            "{leave}: the interrupted incarnation remains: {names:?}"
        );
        agree(root.path(), &native.open(root.path(), 2).unwrap(), 1);
    }
    // An incarnation that holds a record is not an interrupted creation.
    let root = tempfile::tempdir().unwrap();
    let mut h = native.create(root.path(), 11, 1).unwrap();
    h.commit(&row("kept", 20), Durability::Strict).unwrap();
    drop(h);
    fs::remove_file(root.path().join("selector")).unwrap();
    let before = image(root.path());
    assert!(native.create(root.path(), 12, 1).is_err());
    assert_eq!(image(root.path()), before, "creation discarded a record");
}

/// The original segment pair at the head of a group that tests mutate.
fn initial_group(log: &[u8]) -> exact_store_web::native::Group {
    use exact_store_web::native::{Group, FRAME, HOST, UNIT};
    let mut g = Group::new(log_ids(log));
    let start = UNIT + FRAME;
    g.host(log[start..start + HOST].to_vec());
    g
}

/// Replaces the last of `count` relaxed records with one whose frame holds but whose
/// format 1 record does not, and returns the store's root.
fn rejected_tail(count: u8) -> tempfile::TempDir {
    use exact_store_web::native::UNIT;
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Default::default());
    let mut h = host.create(root.path(), 11, 1).unwrap();
    for n in 1..=count {
        h.commit(&row(&format!("key{n}"), 40), Durability::Relaxed)
            .unwrap();
    }
    drop(h);
    let path = live_log(root.path());
    let mut log = fs::read(&path).unwrap();
    let mut g = initial_group(&log);
    let (mut at, mut logical, mut frame) = (3 * UNIT, UNIT as u64, (0, Vec::new()));
    for i in 1..=count {
        let len = u32::from_le_bytes(log[at + 56..at + 60].try_into().unwrap()) as usize;
        let mut data = log[at + 64..at + 64 + len].to_vec();
        if i == count {
            // The record's own checksum no longer holds; the commit number still reads.
            *data.last_mut().unwrap() ^= 1;
        }
        frame = g.append(logical, &data);
        (at, logical) = (at + 64 + len, logical + len as u64);
    }
    log[frame.0 as usize..frame.0 as usize + frame.1.len()].copy_from_slice(&frame.1);
    fs::write(&path, log).unwrap();
    root
}

#[test]
fn a_rejected_record_never_returns_in_a_rewrite() {
    let host = NativeDirectory::new(7, Default::default());
    let mut failures = Vec::new();
    for count in [1, 2] {
        let root = rejected_tail(count);
        let kept = u64::from(count - 1);
        match host.open(root.path(), 2) {
            Ok(mut h) => {
                let selector = fs::read(root.path().join("selector")).unwrap();
                let slots = fs::read(host.active(root.path()).unwrap().join("0")).unwrap();
                // The recovery's root is certified by its first head.
                let head = exact_store_reader::native_head(&selector, &slots).unwrap();
                if head.logs[1] == 0 || head.ends[1] == 0 {
                    failures.push(format!("{count}: the head names no live log: {head:?}"));
                }
                h.commit(&row("after", 40), Durability::Strict).unwrap();
            }
            Err(e) => failures.push(format!("{count}: open refused: {e:?}")),
        }
        match host.open(root.path(), 3) {
            Ok(h) if h.get(b"after").unwrap().is_some() => agree(root.path(), &h, kept + 1),
            Ok(_) => failures.push(format!("{count}: a commit after the rewrite was lost")),
            Err(e) => failures.push(format!("{count}: second open refused: {e:?}")),
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// What a decoder recovers from an image: its rows, or a refusal.
fn decoders(
    root: &Path,
) -> (
    Option<Vec<(Vec<u8>, Vec<u8>)>>,
    Option<Vec<(Vec<u8>, Vec<u8>)>>,
) {
    let read = match reference(root) {
        exact_store_reader::Outcome::Store(s) => Some(s.rows),
        _ => None,
    };
    let host = NativeDirectory::new(7, Default::default());
    let written = host.open(root, 9).ok().map(|h| {
        let mut rows = Vec::new();
        let all = exact_store_api::Range {
            lo: exact_store_api::Bound::Unbounded,
            hi: exact_store_api::Bound::Unbounded,
            reverse: false,
            limit: usize::MAX,
        };
        h.range(all, &mut |k, v| {
            rows.push((k.to_vec(), v.to_vec()));
            true
        })
        .unwrap();
        rows
    });
    (read, written)
}

#[test]
fn writer_and_reader_judge_each_slot_and_frame_alike() {
    use exact_store_web::native::{read_slot, slot_bytes, UNIT};
    let host = NativeDirectory::new(7, Default::default());
    let mut failures = Vec::new();
    for case in [
        "a root whose next file number is its live log's",
        "a root whose log list has a zero entry",
        "a root whose commit is at maximum",
        "a final frame under 16 bytes",
        "the newest root in another slot",
    ] {
        let root = tempfile::tempdir().unwrap();
        let mut h = host.create(root.path(), 11, 1).unwrap();
        h.commit(&row("kept", 20), Durability::Relaxed).unwrap();
        drop(h);
        let slots = host.active(root.path()).unwrap().join("0");
        let mut b = fs::read(&slots).unwrap();
        let roots: Vec<_> = (0..3)
            .filter_map(|i| Some((i, read_slot(&b[i * UNIT..(i + 1) * UNIT], false)?)))
            .collect();
        let (i, newest) = *roots.iter().max_by_key(|(_, s)| s.generation).unwrap();
        // A slot holding no valid root: never the anchor.
        let free = (0..3).find(|j| roots.iter().all(|r| r.0 != *j)).unwrap();
        let other = free * UNIT..(free + 1) * UNIT;
        let place = other.clone();
        let later = |s| slot_bytes(s, false);
        match case {
            "a root whose next file number is its live log's" => {
                b[place].copy_from_slice(&later(exact_store_web::native::Slot {
                    generation: newest.generation + 1,
                    next: newest.logs[1],
                    ..newest
                }))
            }
            "a root whose log list has a zero entry" => {
                b[place].copy_from_slice(&later(exact_store_web::native::Slot {
                    generation: newest.generation + 1,
                    logs: [newest.logs[1], 0],
                    ids: [newest.ids[1], 0],
                    ..newest
                }))
            }
            "a root whose commit is at maximum" => {
                b[place].copy_from_slice(&later(exact_store_web::native::Slot {
                    generation: newest.generation + 1,
                    commit: u64::MAX,
                    ..newest
                }))
            }
            "the newest root in another slot" => {
                b.copy_within(i * UNIT..(i + 1) * UNIT, place.start);
                b[i * UNIT..(i + 1) * UNIT].fill(0);
            }
            _ => {
                let path = live_log(root.path());
                let mut log = fs::read(&path).unwrap();
                let mut g = initial_group(&log);
                let first = 3 * UNIT;
                let len = u32::from_le_bytes(log[first + 56..first + 60].try_into().unwrap());
                let data = log[first + 64..first + 64 + len as usize].to_vec();
                g.append(UNIT as u64, &data);
                let (at, frame) = g.append((UNIT + data.len()) as u64, &[0x55; 10]);
                let end = at as usize + frame.len();
                log[at as usize..end].copy_from_slice(&frame);
                log[end..].fill(0);
                fs::write(&path, log).unwrap();
            }
        }
        fs::write(&slots, &b).unwrap();
        let before = image(root.path());
        let (read, written) = decoders(root.path());
        if read != written {
            failures.push(format!("{case}: reader {read:?}, writer {written:?}"));
        }
        if case == "a root whose commit is at maximum" && (read.is_some() || written.is_some()) {
            failures.push(format!("{case}: both decoders must refuse"));
        }
        if read.is_none() && image(root.path()) != before {
            failures.push(format!("{case}: a refused open changed files"));
        }
        let only = case == "the newest root in another slot";
        if only && written.is_some() && fs::read(&slots).unwrap()[other.clone()] != b[other] {
            failures.push(format!(
                "{case}: a publication overwrote the only valid root"
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A frame whose later sectors still hold an earlier log's record that differs only there:
/// the record's own checksum holds, so only the frame's checksum can refuse it.
#[test]
fn a_frame_never_takes_another_logs_record_under_its_header() {
    const UNIT: usize = 4096;
    const SECTOR: usize = 512;
    let (root, mut log) = two_groups(11, 2000, b'y');
    let earlier = {
        let root = tempfile::tempdir().unwrap();
        let host = NativeDirectory::new(7, Default::default());
        let mut h = host.create(root.path(), 12, 1).unwrap();
        h.commit(&row("first", 20), Durability::Strict).unwrap();
        let mut value = vec![b'y'; 2000];
        value[SECTOR..].fill(b'x');
        let batch = Batch::new([Operation::Put(b"key".to_vec(), value)]).unwrap();
        h.commit(&batch, Durability::Strict).unwrap();
        drop(h);
        fs::read(live_log(root.path())).unwrap()
    };
    for at in [7 * UNIT, 8 * UNIT] {
        assert_eq!(&log[at..at + 8], b"ExGroup2");
        let end = (at + UNIT).min(log.len());
        log[at + SECTOR..end].copy_from_slice(&earlier[at + SECTOR..end]);
    }
    fs::write(live_log(root.path()), &log).unwrap();
    let foreign = |rows: &Option<Vec<(Vec<u8>, Vec<u8>)>>| {
        rows.iter().flatten().any(|(_, v)| v.contains(&b'x'))
    };
    let (read, written) = decoders(root.path());
    let mut failures = Vec::new();
    if foreign(&read) {
        failures.push("the reader took an earlier log's record under a new frame header");
    }
    if foreign(&written) {
        failures.push("the writer took an earlier log's record under a new frame header");
    }
    assert!(failures.is_empty(), "{failures:#?}");
    assert!(read.is_some() && read == written, "{read:?} {written:?}");
}

#[cfg(feature = "observe")]
mod parts;

#[cfg(feature = "observe")]
mod slices;

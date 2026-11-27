//! Counters (LLP 1172.026.004.002.001 §6, O7): the epoch, the last commit, the manifest
//! number and the next file number each refuse at open with `CannotRecover` naming the
//! counter when they cannot advance.
use super::explore_tests::Defect;
use super::*;
use exact_store_api::Operation;
use exact_store_web::native::{crc32, read_root};

/// A closed store with one row; its partition and its incarnation directory.
fn store() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(7, Default::default());
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let batch = Batch::new([Operation::Put(vec![1], vec![1; 20])]).unwrap();
    h.commit(&batch, Durability::Strict).unwrap();
    host.close(h).unwrap();
    let active = host.active(root.path()).unwrap();
    (root, active)
}

/// Sets `counter` of the selected root, or of its manifest, to its maximum, resealed.
fn at_maximum(active: &Path, counter: &str) {
    let path = active.join("0");
    let mut slots = fs::read(&path).unwrap();
    let unit = |s: &[u8], i: usize| read_root(&s[i * UNIT..(i + 1) * UNIT]);
    let selected = (0..3)
        .max_by_key(|&i| unit(&slots, i).map(|r| r.generation))
        .unwrap();
    let root = unit(&slots, selected).unwrap();
    let (at, bytes) = match counter {
        "epoch" => (40, u64::MAX.to_le_bytes().to_vec()),
        "last commit" => (88, u64::MAX.to_le_bytes().to_vec()),
        "manifest number" => (32, u64::from(u32::MAX).to_le_bytes().to_vec()),
        _ => {
            let name = active.join(format!("m{}", root.manifest));
            let file = fs::read(&name).unwrap();
            let slot = manifest_slot(&file, root.store, root.manifest_id).unwrap();
            let (_, _, logs, first) = manifest_files(&slot).unwrap();
            let epoch = u64::from_le_bytes(slot[24..32].try_into().unwrap());
            let slot = manifest_with(&slot, logs, first, epoch, u32::MAX).unwrap();
            fs::write(name, manifest_file(&slot, root.store, root.manifest_id)).unwrap();
            return;
        }
    };
    let unit = &mut slots[selected * UNIT..(selected + 1) * UNIT];
    unit[at..at + bytes.len()].copy_from_slice(&bytes);
    let sum = crc32(&[&unit[..UNIT - 4]]);
    unit[UNIT - 4..].copy_from_slice(&sum.to_le_bytes());
    fs::write(path, slots).unwrap();
}

/// What an open answers with each counter at its maximum, under `defect`.
fn opens(defect: Defect) -> Vec<(&'static str, Result<(), Refusal>)> {
    let counters = [
        "epoch",
        "last commit",
        "manifest number",
        "next file number",
    ];
    let mut out = Vec::new();
    for counter in counters {
        let (root, active) = store();
        at_maximum(&active, counter);
        let host = NativeDirectory::new(7, Default::default());
        host.medium.borrow_mut().defect = defect;
        // The epoch at its maximum is asked for by an open at that epoch, which nothing
        // else refuses.
        let epoch = if counter == "epoch" { u64::MAX } else { 2 };
        out.push((counter, host.open(root.path(), epoch).map(drop)));
    }
    out
}

/// What the independent reader answers with each counter at its maximum.
fn reads() -> Vec<(&'static str, exact_store_reader::Outcome)> {
    let counters = [
        "epoch",
        "last commit",
        "manifest number",
        "next file number",
    ];
    let mut out = Vec::new();
    for counter in counters {
        let (root, active) = store();
        at_maximum(&active, counter);
        let selector = fs::read(root.path().join("selector")).unwrap();
        let files = fs::read_dir(&active)
            .unwrap()
            .map(|e| e.unwrap())
            .map(|e| {
                (
                    e.file_name().into_string().unwrap(),
                    fs::read(e.path()).unwrap(),
                )
            })
            .collect();
        let read = exact_store_reader::read_native(7, &selector, &files);
        out.push((counter, read));
    }
    out
}

#[test]
fn a_counter_at_its_maximum_is_refused_at_open() {
    for (counter, answer) in opens(Defect::None) {
        let named = format!("the {counter} cannot advance");
        assert_eq!(answer, Err(Refusal::CannotRecover(named)), "{counter}");
    }
    // Both decoders alike (§7, O7).
    for (counter, read) in reads() {
        let refused = matches!(read, exact_store_reader::Outcome::CannotRecover(_));
        assert!(
            refused,
            "the reader with the {counter} at its maximum: {read:?}"
        );
    }
    let seeded = opens(Defect::CountersUnchecked);
    println!("seed: an open that does not check its counters answered {seeded:?}");
    // Unchecked, three counters open and the last commit is refused later, by the runs,
    // without naming the counter as §6 asks.
    for (counter, answer) in seeded {
        let named = format!("the {counter} cannot advance");
        assert_ne!(answer, Err(Refusal::CannotRecover(named)), "{counter}");
    }
}

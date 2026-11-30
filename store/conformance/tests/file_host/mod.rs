#![cfg(unix)]

#[path = "../../src/generate.rs"]
mod generate;

use exact_store_api::{Batch, Durability, Range, Refusal, Store, StoreDirectory, Value};
use exact_store_conformance::{drive, named_answers, same_epoch_answers};
use exact_store_file_host::Directory;
use exact_store_memory::Directories;
use generate::{Generator, Step};
use std::path::Path;

#[test]
fn named_and_same_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let host = Directory::default();
    named_answers(&host, &dir.path().join("named"));
    same_epoch_answers(&host, &dir.path().join("same-epoch")).unwrap();
}

#[test]
fn unmodified_driver_requires_live_takeover() {
    let dir = tempfile::tempdir().unwrap();
    let host = Directory::default();
    let mut reached = 0;
    for seed in 0..200 {
        let difference = drive(&host, &dir.path().join(seed.to_string()), seed, 400).unwrap_err();
        assert_eq!(
            (difference.step, difference.operation),
            (63, "new writer"),
            "{difference}"
        );
        assert!(
            difference.detail.contains(&Refusal::Busy.to_string()),
            "{difference}"
        );
        reached += difference.step;
    }
    println!(
        "Unmodified driver: {reached} steps before live-takeover refusal on all 200 schedules"
    );
}

type Probe = (Vec<u8>, Value, Vec<Option<Value>>);

fn read(store: &impl Store, range: Range<'_>, limit: usize) -> Vec<Probe> {
    let mut keys: Vec<Vec<u8>> = Vec::new();
    let mut probes = Vec::new();
    store
        .range(range, &mut |key, value| {
            keys.push(key.to_vec());
            let keys: Vec<_> = keys.iter().map(Vec::as_slice).collect();
            probes.push((key.to_vec(), value.to_vec(), store.get_many(&keys).unwrap()));
            probes.len() < limit
        })
        .unwrap();
    probes
}

fn drain(store: &mut impl Store) {
    for _ in 0..256 {
        if !store.maintain().unwrap() {
            return;
        }
    }
    panic!("maintenance exceeded 256 slices");
}

fn exclusive_schedule(dir: &Directory, path: &Path, seed: u64) -> usize {
    let reference = Directories::default();
    let mut epoch = 42;
    let mut model = reference.open(path, epoch).unwrap();
    let mut real = dir.open(path, epoch).unwrap();
    let mut input = Generator::new(seed);
    let mut changes = 0;
    for index in 0..400 {
        match input.next(index) {
            Step::Commit(ops, mode) => {
                let batch = Batch::new(ops).unwrap();
                model.commit(&batch, mode).unwrap();
                real.commit(&batch, mode).unwrap();
            }
            Step::Get(key) => assert_eq!(model.get(key), real.get(key), "{seed}:{index}"),
            Step::Many(keys) => assert_eq!(
                model.get_many(&keys),
                real.get_many(&keys),
                "{seed}:{index}"
            ),
            Step::Range(range, limit) => {
                assert_eq!(
                    read(&model, range, limit),
                    read(&real, range, limit),
                    "{seed}:{index}"
                );
            }
            Step::Space => {
                let space = real.space().unwrap();
                assert!(space.reclaimable <= space.disk, "{seed}:{index}");
            }
            Step::Maintain => drain(&mut real),
            Step::Takeover(ops) => {
                assert!(matches!(dir.open(path, epoch + 1), Err(Refusal::Busy)));
                let before = Batch::new(ops).unwrap();
                let keys: Vec<_> = before.entries().map(|(key, _)| key).collect();
                assert_eq!(
                    model.get_many(&keys),
                    real.get_many(&keys),
                    "{seed}:{index}"
                );
                dir.close(real).unwrap();
                reference.close(model).unwrap();
                epoch += 1;
                real = dir.open(path, epoch).unwrap();
                model = reference.open(path, epoch).unwrap();
                real.commit(&before, Durability::Strict).unwrap();
                model.commit(&before, Durability::Strict).unwrap();
                assert_eq!(
                    model.get_many(&keys),
                    real.get_many(&keys),
                    "{seed}:{index}"
                );
                changes += 1;
            }
        }
    }
    dir.close(real).unwrap();
    let real = dir.open(path, epoch + 1).unwrap();
    let all = Range {
        lo: exact_store_api::Bound::Unbounded,
        hi: exact_store_api::Bound::Unbounded,
        limit: usize::MAX,
        reverse: false,
    };
    let rows = |store: &dyn Store| {
        let mut result = Vec::new();
        store
            .range(all, &mut |key, value| {
                result.push((key.to_vec(), value.to_vec()));
                true
            })
            .unwrap();
        result
    };
    assert_eq!(rows(&real), rows(&model), "{seed}: final reopen");
    changes
}

#[test]
fn generated_schedules_with_exclusive_handover() {
    let root = tempfile::tempdir().unwrap();
    let directory = Directory::default();
    let handovers: usize = (0..200)
        .map(|seed| exclusive_schedule(&directory, &root.path().join(seed.to_string()), seed))
        .sum();
    assert_eq!(handovers, 1_200);
    println!("Exclusive handover: 200 schedules, 80,000 generated steps and {handovers} handovers");
}

#[test]
fn file_host_next_answers() {
    use exact_store_conformance::next::*;
    let temp = tempfile::tempdir().unwrap();
    let path = |name| temp.path().join(name);
    let host = Directory::default();
    next_starts_at_one(&host, &path("fresh"));
    let fence = tempfile::tempdir().unwrap();
    next_fences_lower_open(&host, &fence.path().join("partition"), || {
        files(fence.path())
    });
    let live = tempfile::tempdir().unwrap();
    next_is_exclusive(
        &host,
        &live.path().join("partition"),
        || files(live.path()),
        true,
    );
    next_follows_ordinary_open(&host, &path("epochs"));
}

#[test]
fn seeded_file_host_split_exposes_epoch_zero() {
    let temp = tempfile::tempdir().unwrap();
    exact_store_conformance::next::split_creates_at_zero(
        &Directory::default(),
        &temp.path().join("split"),
    );
}

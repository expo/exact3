use std::path::Path;

use exact_store_api::{Batch, Bound, Durability, Operation, Range, Refusal, Store, StoreDirectory};
use exact_store_memory::Directories;
use exact_store_sqlite::SqliteDirectory;

#[path = "../../src/generate.rs"]
mod generate;
use generate::{Generator, Step};

pub(super) fn drive(dir: &Path, seed: u64, exclusive: bool) {
    let open = |epoch| {
        if exclusive {
            SqliteDirectory::open_exclusive(dir, epoch)
        } else {
            SqliteDirectory::open_shared(dir, epoch)
        }
    };
    let memory = Directories::default();
    let mut epoch = 42;
    let mut expected = memory.open(dir, epoch).unwrap();
    let mut actual = open(epoch).unwrap();
    let mut generator = Generator::new(seed);
    // Rewrite the same 24-byte keys with 974- and 975-byte values on alternating passes.
    let probes = [vec![0x31; 24], vec![0x32; 24]];
    let keys = [&probes[1][..], &probes[0], &probes[1]];
    let mut probe_rewrites = 0;
    for index in 0..400 {
        let context = (seed, exclusive, index);
        match generator.next(index) {
            Step::Commit(ops, durability) => {
                let ops = ops.into_iter().map(|op| match op {
                    Operation::Put(key, mut value) if index != 0 && index % 3 == 0 => {
                        value.resize(1024 + index % 32, index as u8);
                        Operation::Put(key, value)
                    }
                    op => op,
                });
                let batch = Batch::new(ops).unwrap();
                actual.commit(&batch, durability).unwrap();
                expected.commit(&batch, durability).unwrap();
            }
            Step::Get(key) => assert_eq!(actual.get(key), expected.get(key), "{context:?}"),
            Step::Many(keys) => {
                assert_eq!(
                    actual.get_many(&keys),
                    expected.get_many(&keys),
                    "{context:?}"
                );
            }
            Step::Range(range, limit) => {
                assert_eq!(
                    rows(&actual, range, limit),
                    rows(&expected, range, limit),
                    "{context:?}"
                );
            }
            Step::Space => assert!(actual.space().unwrap().disk > 0),
            Step::Maintain => assert!(!actual.maintain().unwrap()),
            Step::Takeover(ops) => {
                if exclusive {
                    assert_eq!(open(epoch + 1).err(), Some(Refusal::Busy));
                    SqliteDirectory.close(actual).unwrap();
                    actual = open(epoch + 1).unwrap();
                } else {
                    let next = open(epoch + 1).unwrap();
                    assert_eq!(
                        actual.commit(&Batch::new(ops).unwrap(), Durability::Strict),
                        Err(Refusal::Superseded {
                            requested: epoch,
                            recorded: epoch + 1
                        })
                    );
                    SqliteDirectory.close(actual).unwrap();
                    actual = next;
                }
                memory.close(expected).unwrap();
                epoch += 1;
                expected = memory.open(dir, epoch).unwrap();
            }
        }
        if index % 64 == 0 {
            let parity = (index / 64) % 2;
            let batch = Batch::new(probes.iter().enumerate().map(|(i, key)| {
                Operation::Put(key.clone(), vec![index as u8; 974 + (i ^ parity)])
            }))
            .unwrap();
            actual.commit(&batch, Durability::Strict).unwrap();
            expected.commit(&batch, Durability::Strict).unwrap();
            assert_eq!(
                actual.get_many(&keys),
                expected.get_many(&keys),
                "{context:?}"
            );
            for reverse in [false, true] {
                let range = Range {
                    lo: Bound::Included(&probes[0]),
                    hi: Bound::Included(&probes[1]),
                    limit: 2,
                    reverse,
                };
                let wanted = rows(&expected, range, usize::MAX).unwrap();
                assert_eq!(wanted.len(), 2);
                assert_eq!(
                    rows(&actual, range, usize::MAX).unwrap(),
                    wanted,
                    "{context:?}"
                );
            }
            probe_rewrites += usize::from(index != 0);
        }
    }
    assert_eq!(probe_rewrites, 6);
    SqliteDirectory.close(actual).unwrap();
}

fn rows(
    store: &impl Store,
    range: Range<'_>,
    limit: usize,
) -> Result<Vec<(Vec<u8>, Vec<u8>)>, Refusal> {
    let mut rows = Vec::new();
    store.range(range, &mut |key, value| {
        rows.push((key.to_vec(), value.to_vec()));
        rows.len() < limit
    })?;
    Ok(rows)
}

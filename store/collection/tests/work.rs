#[allow(dead_code)]
#[path = "model/counted.rs"]
mod counted;

use counted::{Counted, Counts};
use exact_collection_api::{Changes, Cut, Descriptor, Edge, EdgeState, Holding, Receipt};
use exact_store_api::{Batch, Bound, Durability, Operation, Range, Store, StoreDirectory};
use exact_store_memory::Directories;
use std::{path::Path, time::Instant};

fn check_sample(n: u32, scan_instead_of_get: bool) -> Result<(), &'static str> {
    let directories = Directories::default();
    let mut memory = directories.open(Path::new("counts"), 1).unwrap();
    let seed =
        Batch::new((0..n).map(|n| Operation::Put(n.to_be_bytes().into(), vec![1, 2, 3]))).unwrap();
    memory.commit(&seed, Durability::Relaxed).unwrap();
    let mut store = Counted::new(memory);
    let first = 0u32.to_be_bytes();
    let second = 1u32.to_be_bytes();
    let missing = n.to_be_bytes();

    let descriptor = Descriptor {
        sources: &[],
        collections: &[exact_collection_api::Collection {
            id: 1,
            holding: Holding::Windowed,
            shape: 1,
            version: 1,
            fields: &[exact_collection_api::Field {
                number: 1,
                scalar: exact_collection_api::Scalar::Unsigned,
                nullable: false,
                apart: None,
            }],
            primary: &[1],
            order: &[],
            prefix_len: 0,
        }],
    };
    let receipt = Receipt {
        grant: 1,
        lease: 1,
        generation: 1,
        base: 0,
        next: 1,
        head: 0,
        collection: 1,
        prefix: vec![],
        anchor: None,
        low: Edge {
            state: EdgeState::End,
            cut: Cut::Low,
        },
        high: Edge {
            state: EdgeState::End,
            cut: Cut::High,
        },
        changes: Changes::Reset(vec![]),
    };
    let encoded = exact_collection_api::encode(&descriptor, &receipt).unwrap();
    assert_eq!(encoded.len(), 68);

    // The fixed operation requests one key, a two-key gather, and a range with two entries.
    // Changing the number of retained keys must leave each count and byte charge fixed.
    let start = Instant::now();
    let value = if scan_instead_of_get {
        let mut found = None;
        let all = Range {
            lo: Bound::Unbounded,
            hi: Bound::Unbounded,
            limit: usize::MAX,
            reverse: false,
        };
        store
            .range(all, &mut |key, value| {
                if key == first {
                    found = Some(value.to_vec());
                }
                true
            })
            .unwrap();
        found
    } else {
        store.get(&first).unwrap()
    };
    assert_eq!(value, Some(vec![1, 2, 3]));
    assert_eq!(
        store.get_many(&[&first, &missing]).unwrap(),
        [Some(vec![1, 2, 3]), None]
    );
    let mut found = Vec::new();
    store
        .range(
            Range {
                lo: Bound::Included(&first),
                hi: Bound::Included(&second),
                limit: 10,
                reverse: true,
            },
            &mut |key, _| {
                found.push(key.to_vec());
                true
            },
        )
        .unwrap();
    assert_eq!(found, [second, first]);
    let batch = Batch::new([
        Operation::Put(first.into(), vec![9; 5]),
        Operation::Delete(second.into()),
    ])
    .unwrap();
    store.commit(&batch, Durability::Relaxed).unwrap();
    store.commit(&Batch::default(), Durability::Strict).unwrap();
    assert!(!store.maintain().unwrap());
    store.space().unwrap();
    store.publication_attempt();
    store.publication_attempt();
    store.receipt(&encoded);
    let counts = store.counts();
    println!("{n} retained rows in {:?}: {counts:?}", start.elapsed());
    if counts.returned > 4 {
        return Err("returned entries exceed fixed-work bound 4");
    }
    assert_eq!(
        counts,
        Counts {
            gets: 1,
            ranges: 1,
            seeks: 4,
            returned: 4,
            submitted: 2,
            order_submitted: 0,
            seek_bytes: 20,
            returned_bytes: 28,
            submitted_bytes: 25,
            commits: 2,
            strict_commits: 1,
            barriers: 1,
            maintenance: 1,
            space: 1,
            publication_attempts: 2,
            receipts: 1,
            receipt_bytes: 68,
            gathers: 1,
            ..Counts::default()
        }
    );
    Ok(())
}

#[test]
fn counts_known_store_sequence_at_two_sizes() {
    for n in [1_000, 8_000] {
        check_sample(n, false).unwrap();
    }
}

#[test]
fn seeded_scan_exceeds_fixed_work_bound() {
    for n in [1_000, 8_000] {
        let error = check_sample(n, true).unwrap_err();
        assert_eq!(error, "returned entries exceed fixed-work bound 4");
        println!("{error}");
    }
}

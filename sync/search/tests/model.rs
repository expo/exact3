#[path = "support/record_history.rs"]
mod record_history;

use exact_sync_api::{Batch, Commit, Edit, Head, Port};
use exact_sync_search::store::{Fate, ModelPort};

#[test]
fn equal_contents_can_have_different_power_cut_futures() {
    let mut port = ModelPort::default();
    let batch = Batch {
        strict: true,
        head: Some(Head {
            incarnation: 1,
            installation: [1; 16],
            last_saved: 0,
            frontier: 0,
            strict_frontier: 0,
            frontier_chain: [2; 32],
        }),
        ..Batch::default()
    };
    assert_eq!(port.commit(&batch), Commit::Applied);
    let mut tentative = port.clone();
    let edit = Batch {
        strict: true,
        device_only: vec![Edit {
            key: b"draft".to_vec(),
            value: Some(b"one".to_vec()),
        }],
        ..Batch::default()
    };
    assert_eq!(port.commit(&edit), Commit::Applied);
    tentative.choose_fate(Fate::AppliedLost);
    assert_eq!(tentative.commit(&edit), Commit::Unknown);
    assert_eq!(port.contents(), tentative.contents());
    assert_eq!(port.cut_points(), 1);
    assert_eq!(tentative.cut_points(), 2);
    assert!(port.load().unwrap().1);
    assert!(!tentative.load().unwrap().1);
    assert!(tentative.power_cut(0));
    assert!(port.power_cut(0));
    assert_ne!(port.contents(), tentative.contents());
}

#[test]
fn reloading_records_preserves_the_explicit_head() {
    use exact_sync_api::{decode_head, encode_head};

    let mut port = ModelPort::default();
    let head = Head {
        incarnation: 1,
        installation: [1; 16],
        last_saved: 1,
        frontier: 1,
        strict_frontier: 0,
        frontier_chain: [2; 32],
    };
    let batch = Batch {
        head: Some(head.clone()),
        position: Some((0, 1)),
        ..Batch::default()
    };
    assert_eq!(port.commit(&batch), Commit::Applied);
    // Applying records is independent of admission, even for a malformed batch.
    let missing_head = Batch {
        strict: true,
        ..Batch::default()
    };
    assert_eq!(
        port.contents()
            .stored
            .admit(&missing_head, exact_sync_search::world::LIMITS),
        Err(exact_sync_api::Inadmissible::StrictFrontier)
    );
    let reloaded = decode_head(&encode_head(&head)).unwrap();
    assert_eq!(
        port.contents().stored.apply(&missing_head).head,
        Some(reloaded)
    );
}

#[test]
fn edit_byte_bound_counts_keys_values_and_each_ordered_edit() {
    let mut port = ModelPort::new(exact_sync_search::world::LIMITS, 5);
    let initialize = Batch {
        head: Some(Head {
            incarnation: 1,
            installation: [1; 16],
            last_saved: 0,
            frontier: 0,
            strict_frontier: 0,
            frontier_chain: [0; 32],
        }),
        ..Batch::default()
    };
    assert_eq!(port.commit(&initialize), Commit::Applied);
    let mut batch = Batch {
        strict: true,
        device_only: vec![
            Edit {
                key: b"a".to_vec(),
                value: Some(b"xyz".to_vec()),
            },
            Edit {
                key: b"a".to_vec(),
                value: Some(b"x".to_vec()),
            },
        ],
        ..Batch::default()
    };
    let before = port.contents().clone();
    for fate in exact_sync_search::store::FATES {
        port.choose_fate(fate);
        assert_eq!(port.commit(&batch), Commit::Refused);
        assert_eq!(port.contents(), &before);
        assert_eq!(port.cut_points(), 2);
        assert!(!port.durable());
    }
    batch.device_only[1].value = None;
    assert_eq!(port.commit(&batch), Commit::Applied);
    assert_eq!(port.contents(), &before);
    assert_eq!(port.cut_points(), 1);
    assert!(port.durable());
}

#[test]
fn fork_isolates_fate_and_store_contents() {
    use exact_sync_api::Fork;

    let mut port = ModelPort::default();
    let initial = Batch {
        strict: true,
        head: Some(Head {
            incarnation: 1,
            installation: [1; 16],
            last_saved: 0,
            frontier: 0,
            strict_frontier: 0,
            frontier_chain: [2; 32],
        }),
        ..Batch::default()
    };
    assert_eq!(port.commit(&initial), Commit::Applied);
    port.choose_fate(Fate::AppliedLost);
    let mut branch = port.fork();
    branch.choose_fate(Fate::Failed);

    let edit = Batch {
        strict: true,
        device_only: vec![Edit {
            key: b"draft".to_vec(),
            value: Some(vec![65, 0, 66]),
        }],
        ..Batch::default()
    };
    assert_eq!(
        branch.commit(&edit),
        Commit::Failed(exact_sync_search::store::StoreFailure::Injected)
    );
    assert_eq!(port.commit(&edit), Commit::Unknown);
    assert!(branch.load().unwrap().1);
    assert!(branch.contents().device_only.is_empty());
    assert_eq!(
        port.contents().device_only[b"draft".as_slice()],
        [65, 0, 66]
    );
    assert!(port.power_cut(0));
    assert_eq!(branch.contents(), port.contents());
}

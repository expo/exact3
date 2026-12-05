use super::*;

#[test]
fn independent_groups_do_not_head_of_line_block_each_other() {
    let mut outbox = OutboxGroups::new(1);
    outbox
        .enqueue(1, "attachments", LogicalOpId(10), b"big".to_vec())
        .unwrap();
    outbox
        .enqueue(1, "notes", LogicalOpId(20), b"title".to_vec())
        .unwrap();
    outbox
        .enqueue(1, "notes", LogicalOpId(21), b"body".to_vec())
        .unwrap();
    outbox.mark_in_flight(1, LogicalOpId(10)).unwrap();
    assert_eq!(outbox.dispatchable(1).unwrap(), vec![LogicalOpId(20)]);
    outbox.mark_in_flight(1, LogicalOpId(20)).unwrap();
    assert!(outbox.dispatchable(1).unwrap().is_empty());
    assert_eq!(
        outbox
            .reconcile_by_logical_id(1, LogicalOpId(20), true)
            .unwrap(),
        OutboxState::Settled
    );
    assert_eq!(outbox.dispatchable(1).unwrap(), vec![LogicalOpId(21)]);
}

#[test]
fn seeded_unknown_entry_never_blind_retries_without_reconciliation() {
    let mut outbox = OutboxGroups::new(1);
    outbox
        .enqueue(1, "notes", LogicalOpId(1), b"edit".to_vec())
        .unwrap();
    outbox.mark_in_flight(1, LogicalOpId(1)).unwrap();
    outbox.mark_unknown(1, LogicalOpId(1)).unwrap();
    assert!(outbox.dispatchable(1).unwrap().is_empty());
    assert_eq!(
        outbox.mark_in_flight(1, LogicalOpId(1)),
        Err(OutboxError::InvalidTransition(OutboxState::Unknown))
    );
    assert_eq!(
        outbox
            .reconcile_by_logical_id(1, LogicalOpId(1), false)
            .unwrap(),
        OutboxState::Pending
    );
    assert_eq!(outbox.dispatchable(1).unwrap(), vec![LogicalOpId(1)]);
}

#[test]
fn sign_out_retains_isolated_partition_by_default_and_fences_retired_epoch() {
    let mut outbox = OutboxGroups::new(1);
    outbox
        .enqueue(1, "notes", LogicalOpId(1), b"offline".to_vec())
        .unwrap();
    outbox.mark_in_flight(1, LogicalOpId(1)).unwrap();
    let summary = outbox.sign_out(2, false);
    assert_eq!(summary.pending_count, 1);
    assert_eq!(summary.retained_groups, vec!["notes".to_string()]);
    assert_eq!(
        outbox.dispatchable(1),
        Err(OutboxError::StaleAccountEpoch { active: 2, got: 1 })
    );
    assert!(outbox.dispatchable(2).unwrap().is_empty());
    assert_eq!(outbox.sign_out_summary(1).unknown_count, 1);
    outbox
        .enqueue(2, "notes", LogicalOpId(2), b"b".to_vec())
        .unwrap();
    outbox.sign_out(3, true);
    assert_eq!(outbox.sign_out_summary(2).pending_count, 0);
}

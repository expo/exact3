//! Hostless explorer for LLP 1192 D1 stateful data-actor invariants (S1).
use exact_data_actor_api::*;

fn sample_grant(stream_id: u64, epoch: u64) -> PassthroughGrant {
    PassthroughGrant {
        correlation: 100 + stream_id,
        grant_id: 200 + stream_id,
        account_partition_id: "acct-1".into(),
        account_partition_epoch: epoch,
        carrier_generation: 7,
        permitted_shape_id: 42,
        stream_id,
    }
}

fn sample_delta(stream_id: u64, seq: u64, epoch: u64, payload: &[u8]) -> StreamDelta {
    StreamDelta {
        version: WIRE_VERSION_V2,
        correlation: 100 + stream_id,
        grant_id: 200 + stream_id,
        stream_id,
        seq,
        ordering_key: "room-a".into(),
        shape_id: 42,
        account_partition_epoch: epoch,
        payload: payload.to_vec(),
    }
}

fn accept_nonempty_utf8(payload: &[u8], budget: &DecodeBudget) -> Result<(), ActorError> {
    budget.check_bytes(payload.len())?;
    if payload.is_empty() || std::str::from_utf8(payload).is_err() {
        return Err(ActorError::InvalidPayload(
            "payload must be non-empty UTF-8",
        ));
    }
    Ok(())
}

#[test]
fn seeded_two_stage_strict_issuance_and_reconciliation() {
    let op = DurableOpId(1);
    let s0 = StrictState::begin(op);
    assert!(!s0.can_send_request_bytes());
    let s0 = s0.prepare_preconnect().unwrap();
    assert!(!s0.can_send_request_bytes());

    // Authorizing external send before strict commit is refused.
    assert!(s0.clone().authorize_external_attempt().is_err());

    // Definite refusal reverts cleanly without sending bytes.
    let rev = s0.clone().on_store_definite_refusal().unwrap();
    assert_eq!(rev, StrictState::RevertedDefiniteRefusal { op_id: op });

    // Indeterminate store failure enters UnknownStoreCommit:
    // CANNOT jump directly to Settled (zero bytes were sent); reconciles to StrictCommitted or Reverted!
    let unk = s0.clone().on_store_indeterminate_failure().unwrap();
    assert_eq!(unk, StrictState::UnknownStoreCommit { op_id: op });
    assert!(unk.clone().reconcile_settled().is_err());
    assert_eq!(
        unk.clone().reconcile_store_committed(2).unwrap(),
        StrictState::StrictCommitted {
            op_id: op,
            attempt_id: 2
        }
    );
    assert_eq!(
        unk.reconcile_reverted().unwrap(),
        StrictState::RevertedDefiniteRefusal { op_id: op }
    );

    // Only strict commit -> authorize_external_attempt unlocks request bytes.
    let committed = s0.on_store_commit_ok(1).unwrap();
    assert!(!committed.can_send_request_bytes());
    let auth = committed.authorize_external_attempt().unwrap();
    assert!(auth.can_send_request_bytes());
    let lost = auth.clone().on_external_ack_lost().unwrap();
    assert_eq!(
        lost,
        StrictState::UnknownExternalAttempt {
            op_id: op,
            attempt_id: 1
        }
    );
    assert_eq!(
        lost.clone().reconcile_retry_committed(2).unwrap(),
        StrictState::StrictCommitted {
            op_id: op,
            attempt_id: 2
        }
    );
    assert_eq!(
        lost.reconcile_settled().unwrap(),
        StrictState::Settled { op_id: op }
    );
    let settled = auth.on_external_settled().unwrap();
    assert_eq!(settled, StrictState::Settled { op_id: op });
}

#[test]
fn seeded_paused_resume_preserves_payloads_on_failure_and_fences_sign_out() {
    let mut door = ActorDoor::new("acct-1", 1, 7, DecodeBudget::default());
    door.register_stream(sample_grant(1, 1), 8, 1024).unwrap();

    // Duplicate registration, wrong partition, and wrong generation are refused.
    assert_eq!(
        door.register_stream(sample_grant(1, 1), 1, 64),
        Err(ActorError::DuplicateStream { stream_id: 1 })
    );
    let mut bad_part = sample_grant(2, 1);
    bad_part.account_partition_id = "acct-other".into();
    assert!(matches!(
        door.register_stream(bad_part, 1, 64),
        Err(ActorError::WrongPartition { .. })
    ));

    // Pause stream, queue frames 1..=3. Direct set_owner_life(Active/HiddenKept) MUST refuse while queued!
    door.set_owner_life(1, OwnerLife::HiddenPaused).unwrap();
    for (seq, bytes) in [(1, b"one".as_slice()), (2, b"two"), (3, b"three")] {
        assert_eq!(
            door.admit_delta(
                sample_delta(1, seq, 1, bytes),
                accept_nonempty_utf8,
                |_| unreachable!("paused frames do not deliver actively")
            ),
            Ok(DeliveryVerdict::HeldPaused)
        );
    }
    assert_eq!(door.queued_count(1), Some(3));
    assert!(door.set_owner_life(1, OwnerLife::Active).is_err());
    assert!(door.set_owner_life(1, OwnerLife::HiddenKept).is_err());

    // Simulate delivery failure on frame 2: frame 1 is committed, frames 2 & 3 STAY queued intact!
    let mut received = Vec::new();
    let partial = door
        .resume_stream(1, OwnerLife::HiddenKept, |d| {
            if d.seq == 2 {
                return Err(ActorError::InvalidPayload("transient sink error"));
            }
            received.push(d.payload.clone());
            Ok(())
        })
        .unwrap();
    assert_eq!(partial.delivered.len(), 1);
    assert_eq!(partial.remaining, 2);
    assert!(partial.error.is_some());
    assert_eq!(door.committed_count(1), Some(1));
    assert_eq!(door.queued_count(1), Some(2));

    // Retrying resume_stream delivers frames 2 & 3 in exact order and transitions to Active!
    let finished = door
        .resume_stream(1, OwnerLife::Active, |d| {
            received.push(d.payload.clone());
            Ok(())
        })
        .unwrap();
    assert_eq!(finished.delivered.len(), 2);
    assert_eq!(finished.remaining, 0);
    assert!(finished.error.is_none());
    assert_eq!(
        received,
        vec![b"one".to_vec(), b"two".to_vec(), b"three".to_vec()]
    );
    assert_eq!(door.committed_count(1), Some(3));
    assert_eq!(door.queued_count(1), Some(0));

    // Replay of seq=1 remains duplicate after resume.
    assert_eq!(
        door.admit_delta(sample_delta(1, 1, 1, b"one"), accept_nonempty_utf8, |_| Ok(
            ()
        )),
        Ok(DeliveryVerdict::DuplicateDropped)
    );

    // Pause, queue seq=4, sign out, then attempt resume -> fenced (StaleAccountEpoch), NOT committed!
    door.set_owner_life(1, OwnerLife::HiddenPaused).unwrap();
    assert_eq!(
        door.admit_delta(
            sample_delta(1, 4, 1, b"stale"),
            accept_nonempty_utf8,
            |_| unreachable!()
        ),
        Ok(DeliveryVerdict::HeldPaused)
    );
    let new_epoch = door.sign_out();
    assert_eq!(new_epoch, 2);
    assert_eq!(door.queued_count(1), Some(0));
    assert!(matches!(
        door.resume_stream(1, OwnerLife::Active, |_| Ok(())),
        Err(ActorError::StaleAccountEpoch {
            expected: 2,
            got: 1
        })
    ));
    assert_eq!(door.committed_count(1), Some(3));
}

#[test]
fn seeded_active_delivery_error_payload_validation_credits_version_isolation_and_retirement() {
    let mut door = ActorDoor::new("acct-1", 1, 7, DecodeBudget::default());
    // 1 item credit and 32 bytes (charging payload + ordering_key).
    door.register_stream(sample_grant(1, 1), 1, 32).unwrap();

    // Invalid payload is refused BEFORE advancing last_seq or consuming credit.
    assert_eq!(
        door.admit_delta(
            sample_delta(1, 1, 1, &[0xff, 0xfe]),
            accept_nonempty_utf8,
            |_| unreachable!()
        ),
        Err(ActorError::InvalidPayload(
            "payload must be non-empty UTF-8"
        ))
    );
    assert_eq!(door.last_seq(1), Some(0));
    assert_eq!(door.remaining_credits(1), Some((1, 32)));

    // Active delivery failure leaves last_seq, credits, and committed_deltas untouched so retry works!
    assert!(door
        .admit_delta(sample_delta(1, 1, 1, b"ok"), accept_nonempty_utf8, |_| Err(
            ActorError::InvalidPayload("sink full")
        ))
        .is_err());
    assert_eq!(door.last_seq(1), Some(0));
    assert_eq!(door.remaining_credits(1), Some((1, 32)));
    assert_eq!(door.committed_count(1), Some(0));

    // Unauthenticated version mismatch refuses that frame ONLY — does NOT retire carrier!
    let mut v1 = sample_delta(1, 1, 1, b"ok");
    v1.version = 1;
    assert_eq!(
        door.admit_delta(v1, accept_nonempty_utf8, |_| Ok(())),
        Err(ActorError::VersionDisagreement {
            expected: 2,
            got: 1
        })
    );
    assert!(!door.retired);

    // Legitimate active delta seq=1 delivers its payload and consumes the 1 item credit.
    let mut active_seen = Vec::new();
    assert!(matches!(
        door.admit_delta(sample_delta(1, 1, 1, b"ok"), accept_nonempty_utf8, |d| {
            active_seen.push(d.payload.clone());
            Ok(())
        }),
        Ok(DeliveryVerdict::Accepted { lookups: 1 })
    ));
    assert_eq!(active_seen, vec![b"ok".to_vec()]);
    assert_eq!(
        door.remaining_credits(1),
        Some((0, 32 - 2 - "room-a".len()))
    );

    // Second active delta is refused due to exhausted item credit until replenished!
    assert!(matches!(
        door.admit_delta(sample_delta(1, 2, 1, b"ok"), accept_nonempty_utf8, |_| Ok(
            ()
        )),
        Err(ActorError::CreditExhausted { .. })
    ));
    door.grant_credit(1, 1, 32).unwrap();
    assert!(door
        .admit_delta(sample_delta(1, 2, 1, b"ok"), accept_nonempty_utf8, |_| Ok(
            ()
        ))
        .is_ok());

    // Inactive cancels queued work and permanently fences the pre-inactivation grant;
    // reactivating via either set_owner_life or resume_stream keeps old-grant deltas
    // and replays fenced, while newly issued authority delivers cleanly.
    door.grant_credit(1, 3, 128).unwrap();
    door.set_owner_life(1, OwnerLife::HiddenPaused).unwrap();
    assert_eq!(
        door.admit_delta(
            sample_delta(1, 3, 1, b"held"),
            accept_nonempty_utf8,
            |_| unreachable!()
        ),
        Ok(DeliveryVerdict::HeldPaused)
    );
    assert_eq!(door.queued_count(1), Some(1));
    door.set_owner_life(1, OwnerLife::Inactive).unwrap();
    assert_eq!(door.queued_count(1), Some(0));
    // All seqs on the cancelled grant (replay of cleared held seq 3, next seq 4, and gapped seq 5)
    // consistently return DroppedOwnerEnded without advancing last_seq.
    let seq_before = door.last_seq(1);
    for seq in [3u64, 4, 5] {
        assert_eq!(
            door.admit_delta(
                sample_delta(1, seq, 1, b"while-inactive"),
                accept_nonempty_utf8,
                |_| unreachable!()
            ),
            Ok(DeliveryVerdict::DroppedOwnerEnded),
            "inactive seq {seq} must return DroppedOwnerEnded"
        );
        assert_eq!(door.last_seq(1), seq_before);
    }
    // Reactivate via set_owner_life(HiddenKept) and set_owner_life(Active): pre-inactivation
    // grant stays fenced across replays and gapped seqs.
    door.set_owner_life(1, OwnerLife::HiddenKept).unwrap();
    assert_eq!(
        door.admit_delta(
            sample_delta(1, 4, 1, b"kept-old"),
            accept_nonempty_utf8,
            |_| unreachable!()
        ),
        Ok(DeliveryVerdict::DroppedOwnerEnded)
    );
    door.set_owner_life(1, OwnerLife::Active).unwrap();
    assert_eq!(door.queued_count(1), Some(0));
    for seq in [3u64, 4, 5] {
        assert_eq!(
            door.admit_delta(
                sample_delta(1, seq, 1, b"while-inactive"),
                accept_nonempty_utf8,
                |_| unreachable!("pre-inactivation grant must stay fenced after set_owner_life")
            ),
            Ok(DeliveryVerdict::DroppedOwnerEnded)
        );
        assert_eq!(door.last_seq(1), seq_before);
    }
    door.set_owner_life(1, OwnerLife::Inactive).unwrap();
    let resumed = door
        .resume_stream(1, OwnerLife::Active, |_| {
            unreachable!("cancelled queue stays empty")
        })
        .unwrap();
    assert!(resumed.delivered.is_empty());
    assert_eq!(
        door.admit_delta(
            sample_delta(1, 4, 1, b"delayed-old"),
            accept_nonempty_utf8,
            |_| unreachable!("pre-inactivation grant must stay fenced after resume_stream")
        ),
        Ok(DeliveryVerdict::DroppedOwnerEnded)
    );
    // Reissuing with reused grant_id OR reused correlation is refused.
    assert!(matches!(
        door.reissue_grant(1, sample_grant(1, 1), 2, 128),
        Err(ActorError::InvalidTransition(_))
    ));
    let mut reused_corr = sample_grant(1, 1);
    reused_corr.grant_id = 9099;
    assert!(matches!(
        door.reissue_grant(1, reused_corr, 2, 128),
        Err(ActorError::InvalidTransition(_))
    ));
    let mut fresh_grant = sample_grant(1, 1);
    fresh_grant.grant_id = 9001;
    fresh_grant.correlation = 9101;
    door.reissue_grant(1, fresh_grant, 2, 128).unwrap();
    assert!(matches!(
        door.admit_delta(
            sample_delta(1, 1, 1, b"stale-grant"),
            accept_nonempty_utf8,
            |_| unreachable!()
        ),
        Err(ActorError::UnknownGrant { grant_id: 201 })
    ));
    let mut fresh_delta = sample_delta(1, 1, 1, b"fresh-auth");
    fresh_delta.grant_id = 9001;
    fresh_delta.correlation = 9101;
    let mut after_reactivate = Vec::new();
    assert!(matches!(
        door.admit_delta(fresh_delta, accept_nonempty_utf8, |d| {
            after_reactivate.push(d.payload.clone());
            Ok(())
        }),
        Ok(DeliveryVerdict::Accepted { lookups: 1 })
    ));
    assert_eq!(after_reactivate, vec![b"fresh-auth".to_vec()]);
    // Reissue while HiddenPaused with queued frames is refused so queued frames are never dropped silently.
    door.set_owner_life(1, OwnerLife::HiddenPaused).unwrap();
    let mut held_fresh = sample_delta(1, 2, 1, b"paused-fresh");
    held_fresh.grant_id = 9001;
    held_fresh.correlation = 9101;
    assert_eq!(
        door.admit_delta(held_fresh, accept_nonempty_utf8, |_| unreachable!()),
        Ok(DeliveryVerdict::HeldPaused)
    );
    let mut third_grant = sample_grant(1, 1);
    third_grant.grant_id = 9003;
    third_grant.correlation = 9103;
    assert!(matches!(
        door.reissue_grant(1, third_grant, 2, 128),
        Err(ActorError::InvalidTransition(_))
    ));

    // Retired is terminal: drops queued frames and refuses revival or reissue.
    door.set_owner_life(1, OwnerLife::Retired).unwrap();
    assert!(matches!(
        door.set_owner_life(1, OwnerLife::Active),
        Err(ActorError::InvalidTransition(_))
    ));
    assert!(matches!(
        door.resume_stream(1, OwnerLife::Active, |_| Ok(())),
        Err(ActorError::InvalidTransition(_))
    ));
    let mut retired_grant = sample_grant(1, 1);
    retired_grant.grant_id = 9002;
    retired_grant.correlation = 9102;
    assert!(matches!(
        door.reissue_grant(1, retired_grant, 2, 128),
        Err(ActorError::InvalidTransition(_))
    ));

    // Explicit carrier retirement closes all open handles and rejects late handles.
    assert!(door.finish_open_handle(11));
    assert!(door.finish_open_handle(12));
    assert_eq!(door.retire_carrier(), vec![11, 12]);
    assert!(!door.finish_open_handle(13));
    assert_eq!(door.open_handle_count(), 0);
}

#[test]
fn w10_admit_delta_is_o1_across_10_and_1000_open_streams() {
    let run = |n: u64| {
        let mut door = ActorDoor::new("acct-1", 1, 7, DecodeBudget::default());
        for s in 1..=n {
            door.register_stream(sample_grant(s, 1), 8, 4096).unwrap();
        }
        let verdict = door
            .admit_delta(
                sample_delta(n, 1, 1, b"x"),
                accept_nonempty_utf8,
                |_| Ok(()),
            )
            .unwrap();
        match verdict {
            DeliveryVerdict::Accepted { lookups } => lookups,
            other => panic!("unexpected verdict: {other:?}"),
        }
    };
    let at_10 = run(10);
    let at_1000 = run(1000);
    assert_eq!(at_10, 1);
    assert_eq!(at_1000, 1);
}

#[test]
fn seeded_sign_out_clears_ordering_cursors_and_fences_at_u64_max() {
    let mut door = ActorDoor::new("acct-1", 1, 7, DecodeBudget::default());
    door.max_ordering_cursors = 2;
    door.register_stream(sample_grant(1, 1), 8, 4096).unwrap();

    let mut d1 = sample_delta(1, 1, 1, b"a");
    d1.ordering_key = "k1".into();
    door.admit_delta(d1, accept_nonempty_utf8, |_| Ok(()))
        .unwrap();
    let mut d2 = sample_delta(1, 2, 1, b"b");
    d2.ordering_key = "k2".into();
    door.admit_delta(d2, accept_nonempty_utf8, |_| Ok(()))
        .unwrap();

    // Sign out clears ordering_cursors so the next account has the full cursor budget.
    let epoch2 = door.sign_out();
    assert_eq!(epoch2, 2);
    door.register_stream(sample_grant(2, epoch2), 8, 4096)
        .unwrap();
    let mut d3 = sample_delta(2, 1, epoch2, b"c");
    d3.ordering_key = "k3".into();
    door.admit_delta(d3, accept_nonempty_utf8, |_| Ok(()))
        .expect("fresh ordering key after sign_out must not hit prior account's cursor budget");

    // Sign out at u64::MAX must still drain queued frames and fence existing streams.
    let mut max_door = ActorDoor::new("acct-1", u64::MAX, 7, DecodeBudget::default());
    max_door
        .register_stream(sample_grant(10, u64::MAX), 8, 4096)
        .unwrap();
    max_door
        .set_owner_life(10, OwnerLife::HiddenPaused)
        .unwrap();
    let held = max_door
        .admit_delta(
            sample_delta(10, 1, u64::MAX, b"queued"),
            accept_nonempty_utf8,
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(held, DeliveryVerdict::HeldPaused);
    assert_eq!(max_door.queued_count(10), Some(1));

    let same_epoch = max_door.sign_out();
    assert_eq!(same_epoch, u64::MAX);
    assert_eq!(max_door.queued_count(10), Some(0));
    let after_sign_out = max_door
        .admit_delta(
            sample_delta(10, 2, u64::MAX, b"late"),
            accept_nonempty_utf8,
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(after_sign_out, DeliveryVerdict::DroppedOwnerEnded);
}

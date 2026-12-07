use exact_core::{
    style_ir::{Selector, StyleIr, StyleOperand, StylePropId, StyleRule, StyleValue},
    sub_arena::{
        SubArenaId, SubArenaProfile, SubArenaQuota, SubArenaTable, SANDBOXED_AGGREGATE_MAX_SLOTS,
    },
    CoreFault, CoreSession, CoreVerdict, RefusalCause,
};

#[test]
fn seeded_sandboxed_slot_quota_and_rollback_hold() {
    let mut session = CoreSession::new(1);
    let mut table = SubArenaTable::default();
    let w1 = SubArenaId(1);
    table
        .register(
            w1,
            SubArenaProfile::Sandboxed,
            SubArenaQuota {
                max_slots: 2,
                max_bytes: 1_024,
            },
        )
        .unwrap();

    // A turn exceeding the quota refuses and rolls back both session and quotas.
    let err = table
        .run_turn(&mut session, w1, SubArenaProfile::Sandboxed, |t| {
            t.create_text("one")?;
            t.create_text("two")?;
            t.create_text("three")?;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(
        err,
        CoreVerdict::Refused(RefusalCause::Fault(CoreFault::BudgetExceeded))
    );
    assert_eq!(table.live_slots(w1), 0);
    assert_eq!(table.bytes_used(w1), 0);
    assert_eq!(table.aggregate_sandboxed_slots(), 0);
    assert_eq!(session.reader().len(), 0);
}

#[test]
fn seeded_cross_sub_arena_and_profile_mismatch_refused() {
    let mut session = CoreSession::new(2);
    let mut table = SubArenaTable::default();
    let w1 = SubArenaId(1);
    let w2 = SubArenaId(2);
    table
        .register(
            w1,
            SubArenaProfile::Sandboxed,
            SubArenaQuota::SANDBOXED_DEFAULT,
        )
        .unwrap();
    table
        .register(
            w2,
            SubArenaProfile::FirstParty,
            SubArenaQuota::FIRST_PARTY_DEFAULT,
        )
        .unwrap();

    let s1 = table
        .run_turn(&mut session, w1, SubArenaProfile::Sandboxed, |t| {
            t.create_text("hello")
        })
        .unwrap();

    // Profile mismatch fails closed (`X3RS` cannot enter a `Sandboxed` sub-arena).
    assert_eq!(
        table.run_turn(&mut session, w1, SubArenaProfile::FirstParty, |_| Ok(())),
        Err(CoreVerdict::Refused(RefusalCause::Fault(
            CoreFault::StaleScope
        )))
    );

    // Cross-sub-arena write fails closed.
    assert_eq!(
        table.run_turn(&mut session, w2, SubArenaProfile::FirstParty, |t| {
            t.set_text(s1, "hijack")
        }),
        Err(CoreVerdict::Refused(RefusalCause::Fault(
            CoreFault::StaleScope
        )))
    );
}

#[test]
fn seeded_aggregate_sandboxed_quota_counts_quarantined_until_ack() {
    let mut session = CoreSession::new(3);
    let mut table = SubArenaTable::default();
    // 16 widgets x 512 = 8,192 aggregate sandboxed slots.
    for i in 1..=16u32 {
        let id = SubArenaId(i);
        table
            .register(
                id,
                SubArenaProfile::Sandboxed,
                SubArenaQuota::SANDBOXED_DEFAULT,
            )
            .unwrap();
        table
            .run_turn(&mut session, id, SubArenaProfile::Sandboxed, |t| {
                for _ in 0..512 {
                    t.create_text("x")?;
                }
                Ok(())
            })
            .unwrap();
    }
    assert_eq!(
        table.aggregate_sandboxed_slots(),
        SANDBOXED_AGGREGATE_MAX_SLOTS
    );

    // Publish and ack the initial 16 widgets so they are visible to the host,
    // then evict widget 1 and publish the removal revision WITHOUT acking rev2 yet.
    let rev = session.take_revision().unwrap();
    session.acknowledge(rev.epoch).unwrap();
    table.advance_ack(rev.epoch);
    table.evict(&mut session, SubArenaId(1)).unwrap();
    let rev2 = session.take_revision().unwrap();
    assert!(rev2.epoch > rev.epoch);

    // Quarantined slots still count against the 8,192 aggregate cap before rev2 is acked.
    let w17 = SubArenaId(17);
    table
        .register(
            w17,
            SubArenaProfile::Sandboxed,
            SubArenaQuota::SANDBOXED_DEFAULT,
        )
        .unwrap();
    assert_eq!(
        table.run_turn(&mut session, w17, SubArenaProfile::Sandboxed, |t| {
            t.create_text("over-cap")
        }),
        Err(CoreVerdict::Refused(RefusalCause::Fault(
            CoreFault::BudgetExceeded
        )))
    );

    // Once rev2 is acknowledged, quarantined slots release cleanly and allocation succeeds.
    session.acknowledge(rev2.epoch).unwrap();
    table.advance_ack(rev2.epoch);
    assert_eq!(
        table.aggregate_sandboxed_slots(),
        SANDBOXED_AGGREGATE_MAX_SLOTS - 512
    );
    table
        .run_turn(&mut session, w17, SubArenaProfile::Sandboxed, |t| {
            t.create_text("ok-now")
        })
        .unwrap();
}

#[test]
fn seeded_write_ahead_poison_pill_quarantines_after_two_unblessed_boots() {
    let mut table = SubArenaTable::default();
    // First boot crashes before bless.
    let s1 = table.begin_widget_attempt(42, 0xdead_beef).unwrap();
    assert_eq!(s1.unblessed_attempts, 1);
    assert!(!table.is_quarantined(42, 0xdead_beef));

    // Second boot also crashes before bless -> now quarantined on reopen.
    let s2 = table.begin_widget_attempt(42, 0xdead_beef).unwrap();
    assert_eq!(s2.unblessed_attempts, 2);
    assert!(table.is_quarantined(42, 0xdead_beef));
    assert_eq!(
        table.begin_widget_attempt(42, 0xdead_beef),
        Err(CoreFault::StaleScope)
    );

    // A healthy widget blessed after frame ack resets its streak.
    table.begin_widget_attempt(43, 0xcafe).unwrap();
    table.bless_widget(43, 0xcafe);
    assert!(!table.is_quarantined(43, 0xcafe));
    let s = table.begin_widget_attempt(43, 0xcafe).unwrap();
    assert_eq!(s.unblessed_attempts, 1);
}

#[test]
fn seeded_style_ir_decode_bounded_refuses_oversized_rules_and_bytes() {
    let rules: Vec<StyleRule> = (0..65u32)
        .map(|order| StyleRule {
            selector: Selector::default(),
            specificity: 0,
            order,
            property: StylePropId::WIDTH,
            operand: StyleOperand::Value(StyleValue::Length(64)),
        })
        .collect();
    let encoded = StyleIr::compile(&rules).unwrap().encode().unwrap();
    assert_eq!(
        StyleIr::decode_sandboxed(&encoded),
        Err(CoreFault::BudgetExceeded)
    );

    let small = StyleIr::compile(&rules[..2]).unwrap().encode().unwrap();
    assert!(StyleIr::decode_sandboxed(&small).is_ok());
    assert_eq!(
        StyleIr::decode_bounded(&small, small.len() - 1, 64),
        Err(CoreFault::BudgetExceeded)
    );
}

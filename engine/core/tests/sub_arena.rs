use exact_core::{
    style_ir::{Selector, StyleIr, StyleOperand, StylePropId, StyleRule, StyleValue},
    sub_arena::{
        PoisonLedger, PoisonState, SubArenaId, SubArenaProfile, SubArenaQuota, SubArenaTable,
        SANDBOXED_AGGREGATE_MAX_SLOTS,
    },
    CoreFault, CoreSession, CoreVerdict, RefusalCause,
};
use std::cell::RefCell;
use std::rc::Rc;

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

#[test]
fn seeded_live_byte_refund_and_rollback_survive_10000_updates() {
    use exact_core::scene_delta::StringProperty;

    let mut session = CoreSession::new(4);
    let mut table = SubArenaTable::default();
    let w = SubArenaId(10);
    table
        .register(
            w,
            SubArenaProfile::Sandboxed,
            SubArenaQuota {
                max_slots: 8,
                max_bytes: 256,
            },
        )
        .unwrap();

    let slot = table
        .run_turn(&mut session, w, SubArenaProfile::Sandboxed, |t| {
            let s = t.create_text("Monthly payment: $1,234")?;
            t.set_string_property(s, StringProperty::Label, "Payment")?;
            t.set_string_property(s, StringProperty::Value, "$1,234")?;
            Ok(s)
        })
        .unwrap();
    let baseline = table.bytes_used(w);
    assert_eq!(
        baseline,
        "Monthly payment: $1,234".len() + "Payment".len() + "$1,234".len()
    );

    // 10,000 alternating overwrites against a tiny 256-byte cap must never exhaust quota.
    for i in 0..10_000u32 {
        let text = if i % 2 == 0 {
            "Monthly payment: $2,345"
        } else {
            "Monthly payment: $1,234"
        };
        table
            .run_turn(&mut session, w, SubArenaProfile::Sandboxed, |t| {
                t.set_text(slot, text)?;
                t.set_string_property(slot, StringProperty::Value, "$2,345")?;
                Ok(())
            })
            .unwrap();
    }
    assert_eq!(table.bytes_used(w), baseline);

    // Clear property refunds bytes; failing later in the same turn rolls back create->overwrite->clear->remove.
    let err = table
        .run_turn(&mut session, w, SubArenaProfile::Sandboxed, |t| {
            let extra = t.create_text("extra")?;
            t.set_text(slot, "shorter")?;
            t.clear_string_property(slot, StringProperty::Value)?;
            t.remove(extra)?;
            t.set_string_property(slot, StringProperty::Placeholder, &"x".repeat(300))?;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(
        err,
        CoreVerdict::Refused(RefusalCause::Fault(CoreFault::BudgetExceeded))
    );
    assert_eq!(table.bytes_used(w), baseline);
    assert_eq!(table.live_slots(w), 1);

    // Removal refunds all live bytes for the slot.
    table
        .run_turn(&mut session, w, SubArenaProfile::Sandboxed, |t| {
            t.remove(slot)
        })
        .unwrap();
    assert_eq!(table.bytes_used(w), 0);
    assert_eq!(table.live_slots(w), 0);
}

#[test]
fn seeded_evict_checked_refuses_cross_profile_and_unregister_preserves_quarantine_debit() {
    let mut session = CoreSession::new(5);
    let mut table = SubArenaTable::default();
    let fp = SubArenaId(20);
    let sb = SubArenaId(21);
    table
        .register(
            fp,
            SubArenaProfile::FirstParty,
            SubArenaQuota::FIRST_PARTY_DEFAULT,
        )
        .unwrap();
    table
        .register(
            sb,
            SubArenaProfile::Sandboxed,
            SubArenaQuota::SANDBOXED_DEFAULT,
        )
        .unwrap();

    table
        .run_turn(&mut session, fp, SubArenaProfile::FirstParty, |t| {
            t.create_text("first-party-live")
        })
        .unwrap();
    table
        .run_turn(&mut session, sb, SubArenaProfile::Sandboxed, |t| {
            t.create_text("sandboxed-live")
        })
        .unwrap();

    // Sandboxed eviction against FirstParty arena fails closed leaving it intact.
    assert_eq!(
        table.evict_checked(&mut session, fp, SubArenaProfile::Sandboxed),
        Err(CoreVerdict::Refused(RefusalCause::Fault(
            CoreFault::StaleScope
        )))
    );
    assert_eq!(table.live_slots(fp), 1);

    // Publish + ack initial slot so removal creates a quarantine debit.
    let rev1 = session.take_revision().unwrap();
    session.acknowledge(rev1.epoch).unwrap();
    table.advance_ack(rev1.epoch);
    assert_eq!(table.aggregate_sandboxed_slots(), 1);

    // Evict and immediately unregister BEFORE acking rev2, then reuse the same SubArenaId!
    table
        .evict_checked(&mut session, sb, SubArenaProfile::Sandboxed)
        .unwrap();
    let rev2 = session.take_revision().unwrap();
    table.unregister(sb).unwrap();
    assert_eq!(table.aggregate_sandboxed_slots(), 1);

    // Re-registering `sb` immediately must not lose the pending quarantine debit.
    table
        .register(
            sb,
            SubArenaProfile::Sandboxed,
            SubArenaQuota::SANDBOXED_DEFAULT,
        )
        .unwrap();
    session.acknowledge(rev2.epoch).unwrap();
    table.advance_ack(rev2.epoch);
    assert_eq!(table.aggregate_sandboxed_slots(), 0);
}

#[test]
fn seeded_unpublished_slot_remove_and_quota_tighten_and_poison_bound_hold() {
    let mut session = CoreSession::new(42);
    let mut table = SubArenaTable::default();
    let sb = SubArenaId(77);
    table
        .register(
            sb,
            SubArenaProfile::Sandboxed,
            SubArenaQuota {
                max_slots: 16,
                max_bytes: 1_024,
            },
        )
        .unwrap();

    // 1. Create a slot in turn 1 and remove it in turn 2 BEFORE take_revision()!
    // CoreSession recycles unpublished slots without emitting a revision; SubArenaTable must
    // release aggregate_sandboxed_slots immediately instead of leaking a ghost quarantine debit.
    for _ in 0..100 {
        let s = table
            .run_turn(&mut session, sb, SubArenaProfile::Sandboxed, |t| {
                t.create_text("ephemeral-before-publish")
            })
            .unwrap();
        table
            .run_turn(&mut session, sb, SubArenaProfile::Sandboxed, |t| {
                t.remove(s)
            })
            .unwrap();
    }
    assert_eq!(table.live_slots(sb), 0);
    assert_eq!(table.bytes_used(sb), 0);
    assert_eq!(
        table.aggregate_sandboxed_slots(),
        0,
        "unpublished create+remove must never leak aggregate_sandboxed_slots"
    );

    // 2. Atomic SubArenaTurn::set_quota refuses tightening below live usage and rolls back cleanly.
    let s1 = table
        .run_turn(&mut session, sb, SubArenaProfile::Sandboxed, |t| {
            t.create_text("keep-me")
        })
        .unwrap();
    let s2 = table
        .run_turn(&mut session, sb, SubArenaProfile::Sandboxed, |t| {
            t.create_text("keep-me-too")
        })
        .unwrap();
    let tighten_fail = table.run_turn(&mut session, sb, SubArenaProfile::Sandboxed, |t| {
        t.set_quota(SubArenaQuota {
            max_slots: 1,
            max_bytes: 1_024,
        })
    });
    assert!(tighten_fail.is_err());
    // Removing s2 first then tightening to max_slots=1 succeeds, and a subsequent create fails.
    table
        .run_turn(&mut session, sb, SubArenaProfile::Sandboxed, |t| {
            t.remove(s2)?;
            t.set_quota(SubArenaQuota {
                max_slots: 1,
                max_bytes: 1_024,
            })
        })
        .unwrap();
    assert_eq!(table.live_slots(sb), 1);
    let _ = s1;
    let over_tight = table.run_turn(&mut session, sb, SubArenaProfile::Sandboxed, |t| {
        t.create_text("overflow")
    });
    assert!(over_tight.is_err());

    // 3. Poison map stays bounded while retaining quarantined identities.
    table.quarantine_widget(999_999, 0xDEAD);
    for id in 1..=(exact_core::sub_arena::MAX_POISON_ENTRIES as u64 + 64) {
        table.begin_widget_attempt(id, id ^ 0x55).unwrap();
        table.bless_widget(id, id ^ 0x55);
    }
    assert!(
        table.is_quarantined(999_999, 0xDEAD),
        "active quarantined identity must survive blessed-entry pruning"
    );
}

#[derive(Clone, Default)]
struct SharedMemoryLedger(Rc<RefCell<Vec<((u64, u64), PoisonState)>>>);

impl PoisonLedger for SharedMemoryLedger {
    fn load(&self) -> Vec<((u64, u64), PoisonState)> {
        self.0.borrow().clone()
    }

    fn save(&mut self, entries: &[((u64, u64), PoisonState)]) -> Result<(), CoreFault> {
        *self.0.borrow_mut() = entries.to_vec();
        Ok(())
    }
}

#[test]
fn seeded_poison_ledger_persists_across_restarted_tables_and_clears_on_bless() {
    let store = SharedMemoryLedger::default();

    // Restart 1: attempt recorded before crash (unblessed).
    let mut table1 = SubArenaTable::with_poison_ledger(Box::new(store.clone()));
    let s1 = table1.begin_widget_attempt(700, 0xBEEF).unwrap();
    assert_eq!(s1.unblessed_attempts, 1);
    assert!(!table1.is_quarantined(700, 0xBEEF));
    drop(table1);

    // Restart 2: second unblessed attempt reaches threshold.
    let mut table2 = SubArenaTable::with_poison_ledger(Box::new(store.clone()));
    assert!(!table2.is_quarantined(700, 0xBEEF));
    let s2 = table2.begin_widget_attempt(700, 0xBEEF).unwrap();
    assert_eq!(s2.unblessed_attempts, 2);
    assert!(table2.is_quarantined(700, 0xBEEF));
    drop(table2);

    // Restart 3: third independent table sees quarantine immediately before any attempt/decode.
    let mut table3 = SubArenaTable::with_poison_ledger(Box::new(store.clone()));
    assert!(table3.is_quarantined(700, 0xBEEF));
    assert_eq!(
        table3.begin_widget_attempt(700, 0xBEEF),
        Err(CoreFault::StaleScope)
    );

    // A healthy widget blessed before restart clears its persisted mark cleanly.
    table3.begin_widget_attempt(701, 0xCAFE).unwrap();
    table3.bless_widget(701, 0xCAFE);
    drop(table3);

    let mut table4 = SubArenaTable::with_poison_ledger(Box::new(store.clone()));
    assert!(!table4.is_quarantined(701, 0xCAFE));
    let next = table4.begin_widget_attempt(701, 0xCAFE).unwrap();
    assert_eq!(next.unblessed_attempts, 1);
    assert!(table4.is_quarantined(700, 0xBEEF));
}

#[test]
fn seeded_large_bulk_eviction_and_refused_removal_preserve_ownership() {
    let mut session = CoreSession::new(505);
    let mut table = SubArenaTable::default();
    let fp = SubArenaId(1);
    let other = SubArenaId(2);
    table
        .register(
            fp,
            SubArenaProfile::FirstParty,
            SubArenaQuota::FIRST_PARTY_DEFAULT,
        )
        .unwrap();
    table
        .register(
            other,
            SubArenaProfile::Sandboxed,
            SubArenaQuota::SANDBOXED_DEFAULT,
        )
        .unwrap();

    let mut fp_slots = Vec::with_capacity(2_048);
    let mut other_slots = Vec::with_capacity(256);
    table
        .run_turn(&mut session, fp, SubArenaProfile::FirstParty, |t| {
            for i in 0..2_048usize {
                fp_slots.push(t.create_text(if i % 2 == 0 { "even" } else { "odd" })?);
            }
            Ok(())
        })
        .unwrap();
    table
        .run_turn(&mut session, other, SubArenaProfile::Sandboxed, |t| {
            for _ in 0..256usize {
                other_slots.push(t.create_text("sb")?);
            }
            Ok(())
        })
        .unwrap();

    // Remove scattered slots then refuse the turn -> rollback must preserve ownership and counts.
    let bytes_before = table.bytes_used(fp);
    let err = table
        .run_turn(&mut session, fp, SubArenaProfile::FirstParty, |t| {
            t.remove(fp_slots[0])?;
            t.remove(fp_slots[127])?;
            t.remove(fp_slots[1_024])?;
            t.remove(fp_slots[2_047])?;
            Err::<(), _>(CoreFault::BudgetExceeded)
        })
        .unwrap_err();
    assert_eq!(
        err,
        CoreVerdict::Refused(RefusalCause::Fault(CoreFault::BudgetExceeded))
    );
    assert_eq!(table.live_slots(fp), 2_048);
    assert_eq!(table.bytes_used(fp), bytes_before);
    for &slot in &fp_slots {
        assert_eq!(table.owner_of(slot), Some(fp));
    }

    // Bulk eviction removes all 2,048 first-party slots cleanly while leaving `other` intact.
    table
        .evict_checked(&mut session, fp, SubArenaProfile::FirstParty)
        .unwrap();
    assert_eq!(table.live_slots(fp), 0);
    assert_eq!(table.bytes_used(fp), 0);
    for &slot in &fp_slots {
        assert_eq!(table.owner_of(slot), None);
    }
    assert_eq!(table.live_slots(other), 256);
    for &slot in &other_slots {
        assert_eq!(table.owner_of(slot), Some(other));
    }
}

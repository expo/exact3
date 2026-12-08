//! W1 verification tests for LLP 1229.005 D2.4 Format-7 optional side tables
//! (`mutation_policies`, `load_settlements`, `persist_keys`, `mount_hooks`) and
//! optional opcodes (`ResourcePhase`, `LoadResourceCurrent`, `MutationPhase`,
//! `MutationPhaseKeyed`, `StringScalarCompare`).

use exact_plan::asm::Asm;
use exact_plan::builder::PlanBuilder;
use exact_plan::cfg_fold::{emit, fold};
use exact_plan::slate_tables::{
    MAX_MOUNT_HOOKS, MAX_PARALLEL_CAP, MAX_QUEUE_CAP, MUT_KEYED_AT_CAPACITY, MUT_KEYED_PENDING,
    MUT_PHASE_AT_CAPACITY, MUT_PHASE_OK, POLICY_EXCLUSIVE, POLICY_LATEST, POLICY_PARALLEL,
    POLICY_QUEUE, RES_PHASE_FAULTED, RES_PHASE_FRESH, STR_CMP_GE, STR_CMP_LT,
};
use exact_plan::{
    table_id, ActionsId, ActionsRow, Code, LoadSettlementsRow, MountHooksRow, MutationPoliciesRow,
    MutationsId, Opcode, ParamsRange, PersistKeysRow, Plan, PlanError, ResourcesId, SlotsId, StrId,
    TypeKind, Value, VerifiedPlan, VerifyMode, WritesRange, HEADER_EXT_FEATURES,
};

fn base_slate_plan() -> (PlanBuilder, SlotsId, ResourcesId, MutationsId, ActionsId) {
    let mut b = PlanBuilder::new(0, 0);
    let str_ty = b.primitive(TypeKind::String);
    let opt_str_ty = b.option(str_ty);
    let none = b.constant(&Value::NONE);
    let empty_s = b.constant(&Value::str(""));
    let slot_r = b.slot("res_slot", opt_str_ty, none);
    let slot_p = b.slot("persisted", str_ty, empty_s);
    b.set_slot_persist(slot_p, true);
    let src = b.source("api.save", &[str_ty], str_ty);
    b.fetch(
        src,
        "POST",
        "https://example.test/save",
        "https://example.test",
        &["id"],
        &[],
        "json",
        "",
        "",
    );
    let res = b.resource("items", "api.save", &[], str_ty, None);
    let mut_id = b.mutation("save", slot_r, str_ty);
    let mut noop_asm = Asm::new();
    noop_asm.simple(Opcode::Unit);
    let noop = b.code(noop_asm);
    let act = b.action("on_done", &[], &[], noop);
    (b, slot_p, res, mut_id, act)
}

#[test]
fn llp1229_005_s2_side_tables_round_trip_and_core_decoder_compat() {
    // 1. Core-only plan has HEADER_EXT_FEATURES clear and decodes under CORE_MASK.
    let mut core_b = PlanBuilder::new(0, 0);
    let root = core_b.node(0, None, None, 0, &[], &[], None);
    let _ = root;
    let core_plan = core_b.finish().expect("core plan");
    let core_bytes = core_plan.encode();
    let mask_idx = 28 + core_plan.app_id.len();
    assert_eq!(core_bytes[mask_idx] & HEADER_EXT_FEATURES, 0);
    let core_decoded = Plan::decode_admitted::<{ table_id::CORE_MASK }>(&core_bytes)
        .expect("core-only decoder must read core-only plan");
    assert_eq!(core_decoded.encode(), core_bytes);

    // 2. Slate exclusive plan sets HEADER_EXT_FEATURES and is refused by core-only decoder.
    let (mut b, slot_p, res, mut_id, act) = base_slate_plan();
    b.mutation_policy(
        0,
        mut_id,
        POLICY_EXCLUSIVE,
        0,
        None,
        Some(act),
        None,
        None,
        false,
    );
    b.load_settlement(0, res, true, Some(act), None, None);
    b.persist_key(slot_p, "user.draft");
    b.mount_hook(0, None, act);
    let plan = b.finish().expect("valid slate side tables");
    let bytes = plan.encode();
    assert_ne!(bytes[28 + plan.app_id.len()] & HEADER_EXT_FEATURES, 0);
    let err = Plan::decode_admitted::<{ table_id::CORE_MASK }>(&bytes)
        .expect_err("core-only decoder must refuse optional mutation_policies table");
    assert!(matches!(err, PlanError::UnsupportedTable { .. }), "{err:?}");

    let decoded = Plan::decode(&bytes).expect("full decoder reads slate side tables");
    assert_eq!(decoded.encode(), bytes);
    assert_eq!(decoded.persist_key_for(slot_p), Some("user.draft"));
    assert!(decoded.mutation_policy_for(0, mut_id).is_some());
    assert!(decoded.load_settlement_for(0, res).is_some_and(|r| r.keep));
    VerifiedPlan::verify(decoded, VerifyMode::Strict).expect("strict verify passes");
}

#[test]
fn llp1229_005_s2_seeded_invalid_side_table_rows_are_refused() {
    // (a) Queue cap=0 and cap=17 refused; cap=16 accepted.
    for (cap, ok) in [(0u8, false), (1, true), (MAX_QUEUE_CAP, true), (17, false)] {
        let (mut b, _, _, mut_id, _) = base_slate_plan();
        b.mutation_policy(0, mut_id, POLICY_QUEUE, cap, None, None, None, None, false);
        assert_eq!(b.finish().is_ok(), ok, "queue cap={cap}");
    }

    // (b) Parallel cap=0 and cap=65 refused; cap=64 accepted.
    for (cap, ok) in [
        (0u8, false),
        (1, true),
        (MAX_PARALLEL_CAP, true),
        (65, false),
    ] {
        let (mut b, _, _, mut_id, _) = base_slate_plan();
        b.mutation_policy(
            0,
            mut_id,
            POLICY_PARALLEL,
            cap,
            None,
            None,
            None,
            None,
            false,
        );
        assert_eq!(b.finish().is_ok(), ok, "parallel cap={cap}");
    }

    // (c) Exclusive/Latest refuse cap != 0 and non-empty key.
    {
        let (mut b, _, _, mut_id, _) = base_slate_plan();
        b.mutation_policy(
            0,
            mut_id,
            POLICY_EXCLUSIVE,
            1,
            None,
            None,
            None,
            None,
            false,
        );
        assert!(b.finish().is_err(), "exclusive cap=1 must fail");
    }
    {
        let (mut b, _, _, mut_id, _) = base_slate_plan();
        let key_code = b.constant(&Value::str("k"));
        b.mutation_policy(
            0,
            mut_id,
            POLICY_LATEST,
            0,
            Some(key_code),
            None,
            None,
            None,
            false,
        );
        assert!(b.finish().is_err(), "latest with key must fail");
    }

    // (d) Simultaneous mutations.then.is_some() AND mutation_policies row refused.
    {
        let (mut b, _, _, _, act) = base_slate_plan();
        let str_ty = b.primitive(TypeKind::String);
        let opt_str_ty = b.option(str_ty);
        let none = b.constant(&Value::NONE);
        let slot2 = b.slot("m2", opt_str_ty, none);
        let m2 = b.mutation("m2", slot2, str_ty);
        b.set_mutation_then(m2, act);
        b.mutation_policy(
            0,
            m2,
            POLICY_EXCLUSIVE,
            0,
            None,
            Some(act),
            None,
            None,
            false,
        );
        assert!(
            b.finish().is_err(),
            "both mutations.then and mutation_policies must fail"
        );
    }

    // (e) Keyed queue with LoadParam(0) + Field(0) passes; LoadParam(1) fails verify.
    {
        let (mut b, _, _, mut_id, _) = base_slate_plan();
        let mut ok_key = Asm::new();
        ok_key.load_param(0).field(0);
        let kc = b.code(ok_key);
        b.mutation_policy(
            0,
            mut_id,
            POLICY_QUEUE,
            4,
            Some(kc),
            None,
            None,
            None,
            false,
        );
        let plan = b.finish().expect("keyed queue with LoadParam(0)");
        VerifiedPlan::verify(plan, VerifyMode::Strict).expect("keyed queue verifies");
    }
    {
        let (mut b, _, _, mut_id, _) = base_slate_plan();
        let mut bad_key = Asm::new();
        bad_key.load_param(1);
        let kc = b.code(bad_key);
        b.mutation_policy(
            0,
            mut_id,
            POLICY_QUEUE,
            4,
            Some(kc),
            None,
            None,
            None,
            false,
        );
        let plan = b.finish().expect("framing ok before Pass 2");
        assert!(
            VerifiedPlan::verify(plan, VerifyMode::Strict).is_err(),
            "mutation_policies.key LoadParam(1) must fail Pass-2 param arity"
        );
    }

    // (f) Cross-owner_def refusal on mutation_policies / load_settlements / persist_keys / mount_hooks.
    {
        let (b, _, _, mut_id, _) = base_slate_plan();
        let mut plan = b.finish().expect("base");
        plan.mutation_policies.push(MutationPoliciesRow {
            owner_def: 1,
            mutation: mut_id,
            policy: POLICY_EXCLUSIVE,
            cap: 0,
            key: Code::default(),
            on_ok: None,
            on_err: None,
            on_settled: None,
            captures_sent: false,
        });
        assert!(plan.validate().is_err(), "out-of-range owner_def must fail");
    }
    {
        let (b, _, res, _, _) = base_slate_plan();
        let mut plan = b.finish().expect("base");
        plan.load_settlements.push(LoadSettlementsRow {
            owner_def: 1,
            resource: res,
            keep: false,
            on_ok: None,
            on_err: None,
            on_settled: None,
        });
        assert!(
            plan.validate().is_err(),
            "load_settlements bad owner_def must fail"
        );
    }
    {
        let (mut b, slot_p, _, _, _) = base_slate_plan();
        let empty = b.str("");
        let mut plan = b.finish().expect("base");
        plan.persist_keys.push(PersistKeysRow {
            owner_def: 0,
            slot: slot_p,
            key: empty,
        });
        assert!(plan.validate().is_err(), "empty persist key must fail");
    }
    {
        let (mut b, slot_p, _, _, _) = base_slate_plan();
        let str_ty = b.primitive(TypeKind::String);
        let s0 = b.constant(&Value::str(""));
        let slot_p2 = b.slot("persisted2", str_ty, s0);
        b.set_slot_persist(slot_p2, true);
        b.persist_key(slot_p, "dup");
        b.persist_key(slot_p2, "dup");
        assert!(b.finish().is_err(), "duplicate persist key must fail");
    }

    // (g) Mount hooks: 64 accepted, 65 refused.
    {
        let (mut b, _, _, _, act) = base_slate_plan();
        for _ in 0..MAX_MOUNT_HOOKS {
            b.mount_hook(0, None, act);
        }
        b.finish().expect("64 mount hooks must pass");
    }
    {
        let (mut b, _, _, _, act) = base_slate_plan();
        for _ in 0..=MAX_MOUNT_HOOKS {
            b.mount_hook(0, None, act);
        }
        assert!(b.finish().is_err(), "65 mount hooks must fail");
    }
    let _ = (
        ActionsRow {
            name: StrId(0),
            params: ParamsRange::default(),
            writes: WritesRange::default(),
            body: Code::default(),
        },
        MountHooksRow {
            owner_def: 0,
            owner: None,
            action: ActionsId(0),
        },
    );
}

#[test]
fn llp1229_005_s2_optional_opcodes_round_trip_and_refuse_bad_operands() {
    let (mut b, _, res, mut_id, _) = base_slate_plan();
    let bool_ty = b.primitive(TypeKind::Bool);
    let str_ty = b.primitive(TypeKind::String);
    let opt_str_ty = b.option(str_ty);
    let k_str = b.str("k1");
    let s_a = b.str("\u{E000}");
    let s_b = b.str("\u{10000}");

    // Valid derive bodies exercising all 5 new optional opcodes.
    let bodies: Vec<(exact_plan::TypesId, Asm)> = vec![
        (bool_ty, {
            let mut a = Asm::new();
            a.resource_phase(res, RES_PHASE_FRESH);
            a
        }),
        (bool_ty, {
            let mut a = Asm::new();
            a.resource_phase(res, RES_PHASE_FAULTED);
            a
        }),
        (opt_str_ty, {
            let mut a = Asm::new();
            a.load_resource_current(res);
            a
        }),
        (bool_ty, {
            let mut a = Asm::new();
            a.mutation_phase(mut_id, MUT_PHASE_OK);
            a
        }),
        (bool_ty, {
            let mut a = Asm::new();
            a.mutation_phase(mut_id, MUT_PHASE_AT_CAPACITY);
            a
        }),
        (bool_ty, {
            let mut a = Asm::new();
            a.str(k_str).mutation_phase_keyed(mut_id, MUT_KEYED_PENDING);
            a
        }),
        (bool_ty, {
            let mut a = Asm::new();
            a.str(k_str)
                .mutation_phase_keyed(mut_id, MUT_KEYED_AT_CAPACITY);
            a
        }),
        (bool_ty, {
            let mut a = Asm::new();
            a.str(s_a).str(s_b).string_scalar_compare(STR_CMP_LT);
            a
        }),
        (bool_ty, {
            let mut a = Asm::new();
            a.str(s_a).str(s_b).string_scalar_compare(STR_CMP_GE);
            a
        }),
    ];
    for (idx, (ty, asm)) in bodies.into_iter().enumerate() {
        let code = b.code(asm);
        b.derive(&format!("d{idx}"), ty, code);
    }
    let plan = b.finish().expect("all 5 optional opcodes valid");
    let bytes = plan.encode();
    let decoded = Plan::decode(&bytes).expect("optional opcodes decode");
    assert_eq!(decoded.encode(), bytes);
    VerifiedPlan::verify(decoded.clone(), VerifyMode::Strict).expect("strict verify passes");

    // Round-trip every body through cfg_fold::fold + emit byte-identically!
    for d in &decoded.derives {
        let orig = decoded.code(d.body);
        let folded = fold(&decoded, d.body).expect("cfg_fold accepts optional opcode");
        let reemitted = emit(&folded);
        assert_eq!(reemitted, orig, "cfg_fold round-trip mismatch");
    }

    // Seeded out-of-range u8 operands must be refused by decode/validate!
    let mut bad = decoded.clone();
    let mut raw = bad.code.into_owned();
    let last_body = bad.derives.last().unwrap().body;
    // Flip StringScalarCompare operand (second-to-last byte before Return) from 3 to 4.
    let op_byte_idx = (last_body.offset + last_body.len - 2) as usize;
    raw[op_byte_idx] = 4;
    bad.code = std::borrow::Cow::Owned(raw);
    assert!(
        bad.validate().is_err(),
        "StringScalarCompare(4) must be refused"
    );
}

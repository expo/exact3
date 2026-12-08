//! W1 tests for the generated `format.json` body contract and `#![no_std]`
//! `plan::verify` (`VerifiedPlan`, `LLP 1228.000` S2 / D2 / D3.2).

use exact_plan::asm::Asm;
use exact_plan::builder::PlanBuilder;
use exact_plan::verify::{verify_site, VerifiedPlan, VerifyError, VerifyMode};
use exact_plan::{
    BindingKind, BindingsRow, BodyKind, CodeSite, Opcode, Plan, ResultArity, TypeKind, Value,
};

fn base_action_and_binding_plan() -> Plan {
    let mut b = PlanBuilder::new(0, 0);
    let num = b.primitive(TypeKind::Number);
    let str_ty = b.primitive(TypeKind::String);
    let zero = b.constant(&Value::Number(0.0));
    let s0 = b.slot("s0", num, zero);
    let mut init1 = Asm::new();
    init1.load_slot(s0).number(1.0).simple(Opcode::Add);
    let init1 = b.code(init1);
    let _s1 = b.slot("s1", num, init1);

    let mut d_body = Asm::new();
    d_body.load_slot(s0).number(2.0).simple(Opcode::Mul);
    let d_body = b.code(d_body);
    let d0 = b.derive("d0", num, d_body);

    let _res = b.resource("items", "fetch_items", &[], str_ty, None);
    let mut_opt = b.option(str_ty);
    let none_val = b.constant(&Value::Option(None));
    let mut_slot = b.slot("save_res", mut_opt, none_val);
    let _m0 = b.mutation("save", mut_slot, str_ty);

    let mut act = Asm::new();
    act.load_slot(s0)
        .number(1.0)
        .simple(Opcode::Add)
        .store_slot(s0);
    let act_code = b.code(act);
    let _a0 = b.action("inc", &[], &[s0], act_code);

    let mut expr = Asm::new();
    expr.load_derive(d0);
    let expr_code = b.code(expr);
    let _ = b.node(
        1,
        None,
        None,
        0,
        &[BindingsRow {
            kind: BindingKind::Prop,
            id: 0,
            expr: expr_code,
            written: true,
        }],
        &[],
        None,
    );
    b.finish().expect("valid plan")
}

/// W1(a): Referencing a `Turn` `Code` blob from a `bindings.expr` (`Expr` site)
/// MUST fail `plan::verify` even though the exact same byte slice is valid at
/// `actions[0].body` (catching reference-context deduplication bypass).
#[test]
fn reference_context_bypass_from_turn_body_into_expr_binding_fails() {
    let valid = base_action_and_binding_plan();
    let verified = VerifiedPlan::verify(valid.clone(), VerifyMode::Strict)
        .expect("baseline plan passes strict verification");
    assert!(!verified.sites().is_empty());

    // Point bindings[0].expr directly at actions[0].body (which executes StoreSlot).
    let mut hijacked = valid;
    hijacked.bindings.to_mut()[0].expr = hijacked.actions[0].body;
    let err = VerifiedPlan::verify(hijacked, VerifyMode::Strict).unwrap_err();
    assert!(
        matches!(
            err,
            VerifyError::DisallowedOpcode {
                table: "bindings",
                row: 0,
                field: "expr",
                op: Opcode::StoreSlot,
                kind: BodyKind::Expr,
                ..
            }
        ),
        "expected DisallowedOpcode on bindings.expr, got {err:?}"
    );
}

/// W1(b): Effect opcodes (`StoreSlot`, `Send`, `Command`, `Refresh`) are refused
/// in `Expr`, `Optimistic`, and `Init`, and `Init` refuses `LoadSlot(j >= self)`
/// and `LoadDerive`/`LoadResource`.
#[test]
fn effect_opcodes_and_init_slot_order_are_enforced() {
    let plan = base_action_and_binding_plan();

    // 1. Send, Command, Refresh, StoreSlot all refused in Expr, Optimistic, and Init.
    let mut b = PlanBuilder::from_plan(plan.clone());
    let src_name = b.str("save");
    let cmd_name = b.str("haptic");

    let mut asm_store = Asm::new();
    asm_store.number(1.0).store_slot(exact_plan::SlotsId(0));
    let c_store = b.code(asm_store);

    let mut asm_send = Asm::new();
    asm_send.send(exact_plan::MutationsId(0), src_name, 0);
    let c_send = b.code(asm_send);

    let mut asm_cmd = Asm::new();
    asm_cmd.command(cmd_name, 0);
    let c_cmd = b.code(asm_cmd);

    let mut asm_refresh = Asm::new();
    asm_refresh.refresh(exact_plan::ResourcesId(0));
    let c_refresh = b.code(asm_refresh);

    let extended = b.finish().unwrap();

    for (code, expected_op) in [
        (c_store, Opcode::StoreSlot),
        (c_send, Opcode::Send),
        (c_cmd, Opcode::Command),
        (c_refresh, Opcode::Refresh),
    ] {
        for kind in [BodyKind::Expr, BodyKind::Optimistic, BodyKind::Init] {
            let site = CodeSite {
                code,
                kind,
                param_arity: 0,
                result_arity: ResultArity::One,
                table: "test",
                row: 0,
                field: "expr",
                owner_slot: (kind == BodyKind::Init).then_some(1),
                writes: None,
            };
            let err = verify_site(&extended, site, VerifyMode::Strict).unwrap_err();
            assert!(
                matches!(
                    err,
                    VerifyError::DisallowedOpcode { op, kind: k, .. }
                        if op == expected_op && k == kind
                ),
                "expected DisallowedOpcode({expected_op:?}, {kind:?}), got {err:?}"
            );
        }
    }

    // 2. Init refuses LoadSlot(j == self) and LoadSlot(j > self), while allowing j < self.
    let mut b = PlanBuilder::from_plan(plan.clone());
    let mut self_read = Asm::new();
    self_read.load_slot(exact_plan::SlotsId(1));
    let c_self = b.code(self_read);

    let mut fwd_read = Asm::new();
    fwd_read.load_slot(exact_plan::SlotsId(2));
    let c_fwd = b.code(fwd_read);

    let mut derive_read = Asm::new();
    derive_read.load_derive(exact_plan::DerivesId(0));
    let c_derive = b.code(derive_read);

    let mut p = b.finish().unwrap();
    p.slots[1].init = c_self;
    assert!(matches!(
        VerifiedPlan::verify(p.clone(), VerifyMode::Strict),
        Err(VerifyError::InitForwardSlot {
            slot: 1,
            read: 1,
            ..
        })
    ));

    p.slots[1].init = c_fwd;
    assert!(matches!(
        VerifiedPlan::verify(p.clone(), VerifyMode::Strict),
        Err(VerifyError::InitForwardSlot {
            slot: 1,
            read: 2,
            ..
        })
    ));

    p.slots[1].init = c_derive;
    assert!(matches!(
        VerifiedPlan::verify(p, VerifyMode::Strict),
        Err(VerifyError::DisallowedOpcode {
            table: "slots",
            row: 1,
            op: Opcode::LoadDerive,
            kind: BodyKind::Init,
            ..
        })
    ));
}

#[test]
fn callback_purity_write_footprint_param_arity_and_stack_join_are_enforced() {
    let mut b = PlanBuilder::new(0, 0);
    let num = b.primitive(TypeKind::Number);
    let zero = b.constant(&Value::Number(0.0));
    let s0 = b.slot("s0", num, zero);
    let _s1 = b.slot("s1", num, zero);

    // 1. Effect inside Map callback is refused even inside a Turn action.
    let mut cb_effect = Asm::new();
    let end = cb_effect.label();
    cb_effect
        .list(0)
        .each_item(Opcode::Map, end)
        .number(1.0)
        .store_slot(s0)
        .number(2.0)
        .place(end)
        .simple(Opcode::Pop);
    let c_cb = b.code(cb_effect);
    let a_cb = b.action("bad_cb", &[], &[s0], c_cb);
    let plan = b.finish().unwrap();
    assert!(matches!(
        VerifiedPlan::verify(plan.clone(), VerifyMode::LegacyScnfExempt),
        Err(VerifyError::EffectInCallback {
            table: "actions",
            row,
            op: Opcode::StoreSlot,
            ..
        }) if row == a_cb.0
    ));

    // 2. Undeclared write target in Turn action is refused.
    let mut b = PlanBuilder::new(0, 0);
    let num = b.primitive(TypeKind::Number);
    let zero = b.constant(&Value::Number(0.0));
    let s0 = b.slot("s0", num, zero);
    let s1 = b.slot("s1", num, zero);
    let mut undecl = Asm::new();
    undecl.number(7.0).store_slot(s1);
    let c_undecl = b.code(undecl);
    let _ = b.action("write_s1_without_decl", &[], &[s0], c_undecl);
    let plan = b.finish().unwrap();
    assert!(matches!(
        VerifiedPlan::verify(plan, VerifyMode::Strict),
        Err(VerifyError::UndeclaredWrite {
            table: "actions",
            slot,
            ..
        }) if slot == s1.0
    ));

    // 3. Out-of-bounds LoadParam is refused.
    let mut b = PlanBuilder::new(0, 0);
    let num = b.primitive(TypeKind::Number);
    let zero = b.constant(&Value::Number(0.0));
    let s0 = b.slot("s0", num, zero);
    let mut bad_param = Asm::new();
    bad_param.load_param(1).store_slot(s0);
    let c_param = b.code(bad_param);
    let _ = b.action("one_param", &[("x", num)], &[s0], c_param);
    let plan = b.finish().unwrap();
    assert!(matches!(
        VerifiedPlan::verify(plan, VerifyMode::Strict),
        Err(VerifyError::BadParamIndex {
            index: 1,
            arity: 1,
            ..
        })
    ));

    // 4. Unbalanced stack join is refused.
    let mut b = PlanBuilder::new(0, 0);
    let num = b.primitive(TypeKind::Number);
    let mut bad_join = Asm::new();
    let skip = bad_join.label();
    bad_join
        .bool(true)
        .jump_if_false(skip)
        .number(1.0)
        .place(skip)
        .number(2.0);
    let c_join = b.code(bad_join);
    let _ = b.derive("bad_join", num, c_join);
    let plan = b.finish().unwrap();
    assert!(matches!(
        VerifiedPlan::verify(plan, VerifyMode::LegacyScnfExempt),
        Err(VerifyError::JoinMismatch { .. })
    ));

    let _ = s0;
}

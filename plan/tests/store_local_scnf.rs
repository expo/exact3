//! W1 tests for `StoreLocal(u16)`, `AbortTurn`, and prefix-preserving SCNF
//! enforcement in `plan::verify` (`LLP 1228.001` S2 / D1 / D3.2).

use exact_plan::asm::Asm;
use exact_plan::builder::PlanBuilder;
use exact_plan::scnf::ScnfError;
use exact_plan::verify::{verify_site, VerifiedPlan, VerifyError, VerifyMode};
use exact_plan::{
    BindingKind, BindingsRow, BodyKind, CodeSite, Opcode, Plan, ResultArity, TypeKind, Value,
};

fn base_plan() -> (
    Plan,
    exact_plan::SlotsId,
    exact_plan::SlotsId,
    exact_plan::SlotsId,
) {
    let mut b = PlanBuilder::new(0, 0);
    let num = b.primitive(TypeKind::Number);
    let bool_ty = b.primitive(TypeKind::Bool);
    let str_ty = b.primitive(TypeKind::String);
    let opt_str = b.option(str_ty);
    let zero = b.constant(&Value::Number(0.0));
    let f = b.constant(&Value::Bool(false));
    let none_s = b.constant(&Value::Option(None));
    let x = b.slot("x", num, zero);
    let flag = b.slot("flag", bool_ty, f);
    let opt = b.slot("opt", opt_str, none_s);
    let mut act = Asm::new();
    act.load_slot(x).store_slot(x);
    let act_code = b.code(act);
    let _ = b.action("noop", &[], &[x], act_code);
    let mut expr = Asm::new();
    expr.load_slot(x);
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
    (b.finish().expect("base plan"), x, flag, opt)
}

/// W1(a): Seeded stack-prefix violation (`1` on stack, `if p { Pop; Push(2) }`)
/// MUST fail `plan::verify(..., VerifyMode::Strict)` even though the branch arms
/// balance their net stack heights.
#[test]
fn seeded_stack_prefix_violation_fails_strict_scnf() {
    let (plan, x, flag, _) = base_plan();
    let mut b = PlanBuilder::from_plan(plan);
    let mut asm = Asm::new();
    let else_lbl = asm.label();
    let join_lbl = asm.label();
    // Push 1 onto the stack, then inside `if flag` pop that pre-existing 1 and push 2!
    asm.number(1.0)
        .load_slot(flag)
        .jump_if_false(else_lbl)
        .simple(Opcode::Pop)
        .number(2.0)
        .jump(join_lbl)
        .place(else_lbl)
        .simple(Opcode::Pop)
        .number(3.0)
        .place(join_lbl)
        .store_slot(x);
    let bad = b.code(asm);
    let mut p = b.finish().expect("finish");
    p.actions[0].body = bad;

    let err = VerifiedPlan::verify(p, VerifyMode::Strict).unwrap_err();
    assert!(
        matches!(
            err,
            VerifyError::NonScnf {
                table: "actions",
                row: 0,
                field: "body",
                error: ScnfError::StackPrefixViolation { .. },
            }
        ),
        "expected StackPrefixViolation, got {err:?}"
    );
}

/// W1(b): `StoreLocal` and `AbortTurn` are forbidden inside `Map`/`Filter` callbacks,
/// inside `Expr`/`Optimistic`/`Init`, with out-of-range local indices, or with
/// unreachable trailing instructions / non-zero entry stack.
#[test]
fn seeded_store_local_and_abort_turn_violations_fail_verify() {
    let (plan, x, flag, _) = base_plan();
    let mut b = PlanBuilder::from_plan(plan);

    // 1. StoreLocal inside Map callback (even inside a Turn body).
    let mut cb_store = Asm::new();
    let cb_end = cb_store.label();
    cb_store
        .number(0.0)
        .bind_local()
        .number(1.0)
        .list(1)
        .each_item(Opcode::Map, cb_end)
        .number(9.0)
        .store_local(0)
        .load_local(1)
        .place(cb_end)
        .simple(Opcode::Pop)
        .drop_local();
    let c_cb_store = b.code(cb_store);

    // 2. AbortTurn inside Map callback.
    let mut cb_abort = Asm::new();
    let cb_abort_end = cb_abort.label();
    cb_abort
        .number(1.0)
        .list(1)
        .each_item(Opcode::Map, cb_abort_end)
        .abort_turn()
        .place(cb_abort_end)
        .simple(Opcode::Pop);
    let c_cb_abort = b.code(cb_abort);

    // 3. Valid Turn body using StoreLocal, checked at Expr, Optimistic, and Init sites.
    let mut expr_store = Asm::new();
    expr_store
        .number(1.0)
        .bind_local()
        .number(2.0)
        .store_local(0)
        .load_local(0)
        .drop_local();
    let c_expr_store = b.code(expr_store);

    // 4. Valid Turn body using AbortTurn, checked at Expr, Optimistic, and Init sites.
    let mut expr_abort = Asm::new();
    let skip = expr_abort.label();
    expr_abort
        .load_slot(flag)
        .jump_if_false(skip)
        .abort_turn()
        .place(skip)
        .number(0.0);
    let c_expr_abort = b.code(expr_abort);

    // 5. StoreLocal with out-of-range local index.
    let mut bad_idx = Asm::new();
    bad_idx
        .number(1.0)
        .bind_local()
        .number(2.0)
        .store_local(1)
        .drop_local();
    let c_bad_idx = b.code(bad_idx);

    // 6. AbortTurn followed by unreachable trailing instruction in the same arm.
    let mut tail_abort = Asm::new();
    let skip_tail = tail_abort.label();
    tail_abort
        .load_slot(flag)
        .jump_if_false(skip_tail)
        .abort_turn()
        .number(1.0)
        .store_slot(x)
        .place(skip_tail);
    let c_tail_abort = b.code(tail_abort);

    // 7. AbortTurn at non-zero stack depth.
    let mut stack_abort = Asm::new();
    let skip_stack = stack_abort.label();
    stack_abort
        .number(1.0)
        .load_slot(flag)
        .jump_if_false(skip_stack)
        .abort_turn()
        .place(skip_stack)
        .store_slot(x);
    let c_stack_abort = b.code(stack_abort);

    let p = b.finish().expect("finish");

    let turn_site = |code| CodeSite {
        table: "actions",
        row: 0,
        field: "body",
        code,
        kind: BodyKind::Turn,
        result_arity: ResultArity::Zero,
        param_arity: 0,
        writes: Some(p.actions[0].writes),
        owner_slot: None,
    };

    assert!(matches!(
        verify_site(&p, turn_site(c_cb_store), VerifyMode::Strict),
        Err(VerifyError::EffectInCallback {
            op: Opcode::StoreLocal,
            ..
        })
    ));
    assert!(matches!(
        verify_site(&p, turn_site(c_cb_abort), VerifyMode::Strict),
        Err(VerifyError::EffectInCallback {
            op: Opcode::AbortTurn,
            ..
        })
    ));

    for kind in [BodyKind::Expr, BodyKind::Optimistic, BodyKind::Init] {
        let non_turn = |code| CodeSite {
            table: "bindings",
            row: 0,
            field: "expr",
            code,
            kind,
            result_arity: ResultArity::One,
            param_arity: 0,
            writes: None,
            owner_slot: None,
        };
        assert!(matches!(
            verify_site(&p, non_turn(c_expr_store), VerifyMode::Strict),
            Err(VerifyError::DisallowedOpcode {
                op: Opcode::StoreLocal,
                ..
            })
        ));
        assert!(matches!(
            verify_site(&p, non_turn(c_expr_abort), VerifyMode::Strict),
            Err(VerifyError::DisallowedOpcode {
                op: Opcode::AbortTurn,
                ..
            })
        ));
    }

    assert!(matches!(
        verify_site(&p, turn_site(c_bad_idx), VerifyMode::Strict),
        Err(VerifyError::BadLocal {
            index: 1,
            depth: 1,
            ..
        })
    ));

    assert!(matches!(
        verify_site(&p, turn_site(c_tail_abort), VerifyMode::Strict),
        Err(VerifyError::NonScnf {
            error: ScnfError::UnreachableTail { .. },
            ..
        })
    ));

    assert!(matches!(
        verify_site(&p, turn_site(c_stack_abort), VerifyMode::Strict),
        Err(VerifyError::NonScnf {
            error: ScnfError::StatementBranchNonZeroEntry { .. },
            ..
        })
    ));
}

/// W1(c): Valid SCNF turns using `StoreLocal`, structured `returned: bool` early
/// return, `if !guard { AbortTurn }`, `IfSomeUnwrap`, and `IfSomeDiscard` all pass
/// `VerifiedPlan::verify(..., VerifyMode::Strict)` and Format-7 encode/decode.
#[test]
fn valid_store_local_abort_turn_and_if_some_pass_strict_scnf() {
    let (plan, x, flag, opt) = base_plan();
    let mut b = PlanBuilder::from_plan(plan);

    // 1. Overlapping two-if with BindLocal + StoreLocal + canonical StoreSlot epilogue.
    let mut two_if = Asm::new();
    let after_a = two_if.label();
    let after_b = two_if.label();
    let skip_store = two_if.label();
    two_if
        // local 0 = val_x, local 1 = wrote_x
        .load_slot(x)
        .bind_local()
        .bool(false)
        .bind_local()
        // if flag { val_x = 1; wrote_x = true }
        .load_slot(flag)
        .jump_if_false(after_a)
        .number(1.0)
        .store_local(0)
        .bool(true)
        .store_local(1)
        .place(after_a)
        // if flag { val_x = val_x + 1; wrote_x = true }
        .load_slot(flag)
        .jump_if_false(after_b)
        .load_local(0)
        .number(1.0)
        .simple(Opcode::Add)
        .store_local(0)
        .bool(true)
        .store_local(1)
        .place(after_b)
        // Epilogue: if wrote_x { StoreSlot(x, val_x) }
        .load_local(1)
        .jump_if_false(skip_store)
        .load_local(0)
        .store_slot(x)
        .place(skip_store)
        .drop_local()
        .drop_local();
    let c_two_if = b.code(two_if);

    // 2. Structured `returned: bool` early return + `if !guard { AbortTurn }`.
    let mut ret_and_abort = Asm::new();
    let guard_ok = ret_and_abort.label();
    let after_ret = ret_and_abort.label();
    let after_body = ret_and_abort.label();
    ret_and_abort
        // local 0 = returned
        .bool(false)
        .bind_local()
        // if !flag { AbortTurn }
        .load_slot(flag)
        .simple(Opcode::Not)
        .jump_if_false(guard_ok)
        .abort_turn()
        .place(guard_ok)
        // if flag { returned = true }
        .load_slot(flag)
        .jump_if_false(after_ret)
        .bool(true)
        .store_local(0)
        .place(after_ret)
        // if !returned { StoreSlot(x, 42) }
        .load_local(0)
        .simple(Opcode::Not)
        .jump_if_false(after_body)
        .number(42.0)
        .store_slot(x)
        .place(after_body)
        .drop_local();
    let c_ret_abort = b.code(ret_and_abort);

    // 3. IfSomeUnwrap (binding unwrapped value) + IfSomeDiscard in an expression.
    let mut if_some = Asm::new();
    let none_a = if_some.label();
    let join_a = if_some.label();
    let none_b = if_some.label();
    let join_b = if_some.label();
    if_some
        .load_slot(opt)
        .jump_if_none(none_a)
        .simple(Opcode::Unwrap)
        .bind_local()
        .load_local(0)
        .simple(Opcode::Pop)
        .number(1.0)
        .drop_local()
        .jump(join_a)
        .place(none_a)
        .simple(Opcode::Pop)
        .number(0.0)
        .place(join_a)
        .load_slot(opt)
        .jump_if_none(none_b)
        .simple(Opcode::Pop)
        .number(10.0)
        .jump(join_b)
        .place(none_b)
        .simple(Opcode::Pop)
        .number(20.0)
        .place(join_b)
        .simple(Opcode::Add);
    let c_if_some = b.code(if_some);

    let _ = b.action("two_if", &[], &[x], c_two_if);
    let _ = b.action("ret_and_abort", &[], &[x], c_ret_abort);
    let mut p = b.finish().expect("finish");
    p.bindings.to_mut()[0].expr = c_if_some;

    let bytes = p.encode();
    let decoded = Plan::decode(&bytes).expect("Format-7 decode");
    let verified = VerifiedPlan::verify(decoded, VerifyMode::Strict)
        .expect("all valid SCNF forms pass strict verification");
    assert!(verified.sites().iter().all(|s| s.summary.is_scnf));
}

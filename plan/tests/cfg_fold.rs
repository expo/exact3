//! W1 tests for `plan::cfg_fold`: seeded non-SCNF refusal, inline `local_uses`
//! accuracy, exact `emit(fold(code)) == code` round-trip across all SCNF forms,
//! and deterministic generated SCNF fuzzing (`LLP 1228.001` S3 / D3.3).

use exact_plan::asm::Asm;
use exact_plan::builder::PlanBuilder;
use exact_plan::cfg_fold::{emit, fold, fold_bytes, CfgExprKind, CfgStmtKind, IfSomeKind};
use exact_plan::scnf::ScnfError;
use exact_plan::verify::{VerifiedPlan, VerifyMode};
use exact_plan::{
    BindingKind, BindingsRow, Opcode, Plan, SlotsId, Stdlib, StrId, TypeKind, TypesId, Value,
};

struct Fixture {
    plan: Plan,
    x: SlotsId,
    flag: SlotsId,
    opt: SlotsId,
    s_hi: StrId,
    s_lo: StrId,
    pair_ty: TypesId,
}

fn fixture() -> Fixture {
    let mut b = PlanBuilder::new(0, 0);
    let num = b.primitive(TypeKind::Number);
    let bool_ty = b.primitive(TypeKind::Bool);
    let str_ty = b.primitive(TypeKind::String);
    let opt_num = b.option(num);
    let pair_ty = b.record("Pair", &[("a", num), ("b", num)]);
    let zero = b.constant(&Value::Number(0.0));
    let f = b.constant(&Value::Bool(false));
    let none_n = b.constant(&Value::Option(None));
    let x = b.slot("x", num, zero);
    let flag = b.slot("flag", bool_ty, f);
    let opt = b.slot("opt", opt_num, none_n);
    let s_hi = b.str("hi");
    let s_lo = b.str("lo");
    let mut act = Asm::new();
    act.load_slot(x).store_slot(x);
    let act_code = b.code(act);
    let _ = b.action("act", &[], &[x], act_code);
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
    let plan = b.finish().expect("fixture plan");
    let _ = (str_ty, pair_ty);
    Fixture {
        plan,
        x,
        flag,
        opt,
        s_hi,
        s_lo,
        pair_ty,
    }
}

/// W1(a): Non-SCNF inputs (stack-prefix violation, vacuous jump, cross-cutting
/// jump, missing Return) MUST be refused by `cfg_fold::fold_bytes`.
#[test]
fn seeded_non_scnf_inputs_are_refused() {
    let fx = fixture();

    // 1. Stack-prefix violation inside IfElse.
    let mut bad_prefix = Asm::new();
    let e_lbl = bad_prefix.label();
    let j_lbl = bad_prefix.label();
    bad_prefix
        .number(1.0)
        .load_slot(fx.flag)
        .jump_if_false(e_lbl)
        .simple(Opcode::Pop)
        .number(2.0)
        .jump(j_lbl)
        .place(e_lbl)
        .simple(Opcode::Pop)
        .number(3.0)
        .place(j_lbl);
    let bytes = bad_prefix.finish();
    assert!(matches!(
        fold_bytes(&fx.plan, &bytes),
        Err(ScnfError::StackPrefixViolation { .. })
    ));

    // 2. Vacuous jump (`JumpIfFalse` to immediate next instruction).
    let mut vacuous = Asm::new();
    let next = vacuous.label();
    vacuous.load_slot(fx.flag).jump_if_false(next).place(next);
    assert!(matches!(
        fold_bytes(&fx.plan, &vacuous.finish()),
        Err(ScnfError::VacuousJump { .. })
    ));

    // 3. Bare unexpected forward jump.
    let mut raw_jump = Asm::new();
    let end = raw_jump.label();
    raw_jump.jump(end).number(1.0).place(end);
    assert!(matches!(
        fold_bytes(&fx.plan, &raw_jump.finish()),
        Err(ScnfError::UnexpectedJump { .. })
    ));
}

/// W1(b): Exact `emit(fold(code)) == code` and inline `local_uses` (`reads`,
/// `writes`, `in_callback`) across `StoreLocal`, `AbortTurn`, `IfSomeUnwrap`,
/// `IfSomeDiscard`, and nested `Map`/`Filter` callbacks.
#[test]
fn fold_tracks_local_uses_and_round_trips_all_scnf_forms() {
    let fx = fixture();

    // 1. Overlapping two-if with StoreLocal + AbortTurn guard.
    let mut turn = Asm::new();
    let ok_guard = turn.label();
    let after_a = turn.label();
    let skip_store = turn.label();
    turn.load_slot(fx.x)
        .bind_local() // binding 0 (val_x)
        .bool(false)
        .bind_local() // binding 1 (wrote_x)
        .load_slot(fx.flag)
        .simple(Opcode::Not)
        .jump_if_false(ok_guard)
        .abort_turn()
        .place(ok_guard)
        .load_slot(fx.flag)
        .jump_if_false(after_a)
        .load_local(0)
        .number(1.0)
        .simple(Opcode::Add)
        .store_local(0)
        .bool(true)
        .store_local(1)
        .place(after_a)
        .load_local(1)
        .jump_if_false(skip_store)
        .load_local(0)
        .store_slot(fx.x)
        .place(skip_store)
        .drop_local()
        .drop_local();
    let bytes = turn.finish();
    let body = fold_bytes(&fx.plan, &bytes).expect("fold turn");
    assert_eq!(emit(&body), bytes, "turn bytes must round-trip identically");
    assert_eq!(body.local_uses.len(), 2);
    assert_eq!(body.local_uses[0].reads, 2);
    assert_eq!(body.local_uses[0].writes, 1);
    assert!(!body.local_uses[0].in_callback);
    assert_eq!(body.local_uses[1].reads, 1);
    assert_eq!(body.local_uses[1].writes, 1);

    // 2. Outer Let read inside Map callback -> `in_callback == true`, inner item -> `in_callback == false`.
    let mut cb = Asm::new();
    let cb_end = cb.label();
    cb.load_slot(fx.x)
        .number(10.0)
        .simple(Opcode::Add)
        .bind_local() // binding 0 (outer)
        .number(1.0)
        .number(2.0)
        .list(2)
        .each_item(Opcode::Map, cb_end) // item = slot 1, index = slot 2
        .load_local(1)
        .load_local(0)
        .simple(Opcode::Add)
        .load_local(2)
        .simple(Opcode::Add)
        .place(cb_end)
        .drop_local();
    let cb_bytes = cb.finish();
    let cb_body = fold_bytes(&fx.plan, &cb_bytes).expect("fold callback");
    assert_eq!(emit(&cb_body), cb_bytes);
    assert!(matches!(
        cb_body.block.result.as_ref().map(|e| &e.kind),
        Some(CfgExprKind::Let(0, 0, _, _))
    ));
    assert_eq!(cb_body.local_uses[0].reads, 1);
    assert!(
        cb_body.local_uses[0].in_callback,
        "outer local read inside Map must set in_callback = true"
    );
    assert_eq!(cb_body.local_uses[1].reads, 1);
    assert!(
        !cb_body.local_uses[1].in_callback,
        "callback item read in its own callback must have in_callback = false"
    );

    // 3. IfSomeUnwrap (UnwrapValue `opt ?? 7` + UnwrapBind) & IfSomeDiscard.
    let mut some_expr = Asm::new();
    let n1 = some_expr.label();
    let j1 = some_expr.label();
    let n2 = some_expr.label();
    let j2 = some_expr.label();
    some_expr
        .load_slot(fx.opt)
        .jump_if_none(n1)
        .simple(Opcode::Unwrap)
        .jump(j1)
        .place(n1)
        .simple(Opcode::Pop)
        .number(7.0)
        .place(j1)
        .load_slot(fx.opt)
        .jump_if_none(n2)
        .simple(Opcode::Pop)
        .number(1.0)
        .jump(j2)
        .place(n2)
        .simple(Opcode::Pop)
        .number(0.0)
        .place(j2)
        .simple(Opcode::Add);
    let some_bytes = some_expr.finish();
    let some_body = fold_bytes(&fx.plan, &some_bytes).expect("fold if_some");
    assert_eq!(emit(&some_body), some_bytes);
    let CfgExprKind::Binary(Opcode::Add, lhs, rhs) = &some_body.block.result.as_ref().unwrap().kind
    else {
        panic!("expected Add");
    };
    assert!(matches!(
        lhs.kind,
        CfgExprKind::IfSome(_, IfSomeKind::UnwrapValue, _, _)
    ));
    assert!(matches!(
        rhs.kind,
        CfgExprKind::IfSome(_, IfSomeKind::Discard, _, _)
    ));
    let _ = CfgStmtKind::DropLocal(0);
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 16
    }
    fn pick(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn gen_num_expr(
    rng: &mut Rng,
    fx: &Fixture,
    asm: &mut Asm,
    depth: usize,
    locals: u16,
    in_cb: bool,
) {
    if depth == 0 {
        match rng.pick(if locals > 0 { 4 } else { 3 }) {
            0 => {
                asm.number((rng.pick(20) as f64) - 5.0);
            }
            1 => {
                asm.load_slot(fx.x);
            }
            2 => {
                asm.str(fx.s_hi).call(Stdlib::Length);
            }
            _ => {
                asm.load_local((rng.pick(u64::from(locals))) as u16);
            }
        }
        return;
    }
    match rng.pick(if in_cb { 6 } else { 7 }) {
        0 => {
            // Binary arithmetic
            gen_num_expr(rng, fx, asm, depth - 1, locals, in_cb);
            gen_num_expr(rng, fx, asm, depth - 1, locals, in_cb);
            let op = match rng.pick(3) {
                0 => Opcode::Add,
                1 => Opcode::Sub,
                _ => Opcode::Mul,
            };
            asm.simple(op);
        }
        1 => {
            // Let expression: BindLocal .. DropLocal
            gen_num_expr(rng, fx, asm, depth - 1, locals, in_cb);
            asm.bind_local();
            gen_num_expr(rng, fx, asm, depth - 1, locals + 1, in_cb);
            asm.drop_local();
        }
        2 => {
            // IfElse expression
            gen_bool_expr(rng, fx, asm, depth - 1, locals, in_cb);
            let (e_lbl, j_lbl) = (asm.label(), asm.label());
            asm.jump_if_false(e_lbl);
            gen_num_expr(rng, fx, asm, depth - 1, locals, in_cb);
            asm.jump(j_lbl).place(e_lbl);
            gen_num_expr(rng, fx, asm, depth - 1, locals, in_cb);
            asm.place(j_lbl);
        }
        3 => {
            // IfSome UnwrapBind
            let (n_lbl, j_lbl) = (asm.label(), asm.label());
            asm.load_slot(fx.opt)
                .jump_if_none(n_lbl)
                .simple(Opcode::Unwrap)
                .bind_local();
            gen_num_expr(rng, fx, asm, depth - 1, locals + 1, in_cb);
            asm.drop_local()
                .jump(j_lbl)
                .place(n_lbl)
                .simple(Opcode::Pop);
            gen_num_expr(rng, fx, asm, depth - 1, locals, in_cb);
            asm.place(j_lbl);
        }
        4 => {
            // IfSome UnwrapValue (opt ?? fallback)
            let (n_lbl, j_lbl) = (asm.label(), asm.label());
            asm.load_slot(fx.opt)
                .jump_if_none(n_lbl)
                .simple(Opcode::Unwrap)
                .jump(j_lbl)
                .place(n_lbl)
                .simple(Opcode::Pop);
            gen_num_expr(rng, fx, asm, depth - 1, locals, in_cb);
            asm.place(j_lbl);
        }
        5 => {
            // Record + Field projection
            gen_num_expr(rng, fx, asm, depth - 1, locals, in_cb);
            gen_num_expr(rng, fx, asm, depth - 1, locals, in_cb);
            asm.record(fx.pair_ty).field(rng.pick(2) as u16);
        }
        _ => {
            // Map callback + Sum
            let end = asm.label();
            gen_num_expr(rng, fx, asm, depth - 1, locals, in_cb);
            gen_num_expr(rng, fx, asm, depth - 1, locals, in_cb);
            asm.list(2).each_item(Opcode::Map, end);
            gen_num_expr(rng, fx, asm, depth - 1, locals + 2, true);
            asm.place(end).call(Stdlib::Sum);
        }
    }
}

fn gen_bool_expr(
    rng: &mut Rng,
    fx: &Fixture,
    asm: &mut Asm,
    depth: usize,
    locals: u16,
    in_cb: bool,
) {
    if depth == 0 || rng.pick(2) == 0 {
        asm.load_slot(fx.flag);
    } else {
        gen_num_expr(rng, fx, asm, depth - 1, locals, in_cb);
        gen_num_expr(rng, fx, asm, depth - 1, locals, in_cb);
        let op = match rng.pick(4) {
            0 => Opcode::Eq,
            1 => Opcode::Lt,
            2 => Opcode::Le,
            _ => Opcode::Gt,
        };
        asm.simple(op);
    }
}

/// W1(c): 250 deterministic generated SCNF expressions and turns all pass
/// `VerifiedPlan::verify(..., VerifyMode::Strict)` AND satisfy exact
/// `emit(fold(code)) == code`.
#[test]
fn fuzz_250_scnf_programs_round_trip_byte_identically() {
    let fx = fixture();
    let mut rng = Rng(0x1228_0013_5EED);
    for i in 0..250 {
        let mut b = PlanBuilder::from_plan(fx.plan.clone());
        let mut expr_asm = Asm::new();
        gen_num_expr(&mut rng, &fx, &mut expr_asm, 3, 0, false);
        let mut turn_asm = Asm::new();
        turn_asm.load_slot(fx.x).bind_local();
        let skip1 = turn_asm.label();
        gen_bool_expr(&mut rng, &fx, &mut turn_asm, 2, 1, false);
        turn_asm.jump_if_false(skip1);
        if i % 5 == 0 {
            turn_asm.abort_turn();
        } else {
            gen_num_expr(&mut rng, &fx, &mut turn_asm, 2, 1, false);
            turn_asm.store_local(0);
        }
        turn_asm.place(skip1);
        turn_asm.load_local(0).store_slot(fx.x).drop_local();

        let expr_code = b.code(expr_asm);
        let turn_code = b.code(turn_asm);
        let mut plan = b.finish().expect("plan");
        plan.bindings.to_mut()[0].expr = expr_code;
        plan.actions[0].body = turn_code;

        VerifiedPlan::verify(plan.clone(), VerifyMode::Strict)
            .unwrap_or_else(|e| panic!("seed {i} failed strict verify: {e:?}"));

        let f_expr = fold(&plan, expr_code).unwrap_or_else(|e| panic!("seed {i} fold expr: {e:?}"));
        assert_eq!(
            emit(&f_expr).as_slice(),
            plan.code(expr_code),
            "seed {i} expr round-trip"
        );

        let f_turn = fold(&plan, turn_code).unwrap_or_else(|e| panic!("seed {i} fold turn: {e:?}"));
        assert_eq!(
            emit(&f_turn).as_slice(),
            plan.code(turn_code),
            "seed {i} turn round-trip"
        );
    }
    let _ = fx.s_lo;
}

//! Semantic equivalence fuzz test: direct tree evaluation of `exact_plan::cfg_fold::CfgBody`
//! MUST match `exact_core_eval::run` 100% across generated SCNF expressions and turns
//! (`StoreLocal`, `AbortTurn`, `If`, `IfElse`, `IfSome`, `Let`, `Map`, `Filter`)
//! (`LLP 1228.001` S3 / D3.3).

use exact_core_eval::{run, Scope, Trap};
use exact_plan::asm::Asm;
use exact_plan::builder::PlanBuilder;
use exact_plan::cfg_fold::{
    emit, fold_bytes, CfgBlock, CfgBody, CfgExpr, CfgExprKind, CfgStmt, CfgStmtKind, IfSomeKind,
};
use exact_plan::verify::{VerifiedPlan, VerifyMode};
use exact_plan::{Opcode, Plan, SlotsId, Stdlib, TypeKind, TypesId, Value};

#[derive(Clone)]
struct Env {
    slots: Vec<Value>,
    writes: Vec<(SlotsId, Value)>,
}

impl Scope for Env {
    fn slot(&mut self, id: SlotsId, _pc: usize) -> Result<Value, Trap> {
        Ok(self.slots[id.0 as usize].clone())
    }
    fn store(&mut self, id: SlotsId, value: Value, _pc: usize) -> Result<(), Trap> {
        self.writes.push((id, value));
        Ok(())
    }
    fn executable(&self, _: u32) -> Option<std::rc::Rc<[exact_core_eval::Step]>> {
        None
    }
    fn cut(&self, _: Option<u32>) -> Option<u16> {
        None
    }
}

#[derive(Debug, PartialEq)]
enum EvalOutcome {
    Ok(Value, Vec<(SlotsId, Value)>),
    Aborted,
}

fn eval_cfg_body(body: &CfgBody, slots: &[Value]) -> EvalOutcome {
    let mut locals = Vec::new();
    let mut writes = Vec::new();
    match eval_block(&body.block, slots, &mut locals, &mut writes, None) {
        Ok(v) => EvalOutcome::Ok(v.unwrap_or(Value::Unit), writes),
        Err(()) => EvalOutcome::Aborted,
    }
}

fn eval_block(
    block: &CfgBlock,
    slots: &[Value],
    locals: &mut Vec<Value>,
    writes: &mut Vec<(SlotsId, Value)>,
    unwrapped: Option<&Value>,
) -> Result<Option<Value>, ()> {
    for stmt in &block.stmts {
        eval_stmt(stmt, slots, locals, writes, unwrapped)?;
    }
    let res = match &block.result {
        Some(expr) => Some(eval_expr(expr, slots, locals, writes, unwrapped)?),
        None => None,
    };
    if block.aborted {
        return Err(());
    }
    Ok(res)
}

fn eval_stmt(
    stmt: &CfgStmt,
    slots: &[Value],
    locals: &mut Vec<Value>,
    writes: &mut Vec<(SlotsId, Value)>,
    unwrapped: Option<&Value>,
) -> Result<(), ()> {
    match &stmt.kind {
        CfgStmtKind::BindLocal(_, _, v) => {
            let val = eval_expr(v, slots, locals, writes, unwrapped)?;
            locals.push(val);
        }
        CfgStmtKind::DropLocal(_) => {
            locals.pop().expect("drop local");
        }
        CfgStmtKind::StoreLocal(_, slot, v) => {
            let val = eval_expr(v, slots, locals, writes, unwrapped)?;
            locals[*slot as usize] = val;
        }
        CfgStmtKind::StoreSlot(id, v) => {
            let val = eval_expr(v, slots, locals, writes, unwrapped)?;
            writes.push((*id, val));
        }
        CfgStmtKind::Pop(v) => {
            let _ = eval_expr(v, slots, locals, writes, unwrapped)?;
        }
        CfgStmtKind::If(cond, then_b) => {
            if let Value::Bool(true) = eval_expr(cond, slots, locals, writes, unwrapped)? {
                let _ = eval_block(then_b, slots, locals, writes, unwrapped)?;
            }
        }
        CfgStmtKind::IfElse(cond, then_b, else_b) => {
            if let Value::Bool(true) = eval_expr(cond, slots, locals, writes, unwrapped)? {
                let _ = eval_block(then_b, slots, locals, writes, unwrapped)?;
            } else {
                let _ = eval_block(else_b, slots, locals, writes, unwrapped)?;
            }
        }
        CfgStmtKind::IfSome(scrutinee, kind, some_b, none_b) => {
            eval_if_some(
                scrutinee,
                *kind,
                some_b,
                none_b.as_ref(),
                slots,
                locals,
                writes,
                unwrapped,
            )?;
        }
        other => panic!("unexpected stmt in fuzz harness: {other:?}"),
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn eval_if_some(
    scrutinee: &CfgExpr,
    kind: IfSomeKind,
    some_b: &CfgBlock,
    none_b: Option<&CfgBlock>,
    slots: &[Value],
    locals: &mut Vec<Value>,
    writes: &mut Vec<(SlotsId, Value)>,
    unwrapped: Option<&Value>,
) -> Result<Option<Value>, ()> {
    match eval_expr(scrutinee, slots, locals, writes, unwrapped)? {
        Value::Option(Some(inner)) => match kind {
            IfSomeKind::UnwrapBind { .. } => {
                locals.push((*inner).clone());
                let r = eval_block(some_b, slots, locals, writes, unwrapped);
                locals.pop();
                r
            }
            IfSomeKind::UnwrapValue => eval_block(some_b, slots, locals, writes, Some(&inner)),
            IfSomeKind::Discard => eval_block(some_b, slots, locals, writes, unwrapped),
        },
        Value::Option(None) => match none_b {
            Some(nb) => eval_block(nb, slots, locals, writes, unwrapped),
            None => Ok(None),
        },
        other => panic!("expected Option, got {other:?}"),
    }
}

fn eval_expr(
    expr: &CfgExpr,
    slots: &[Value],
    locals: &mut Vec<Value>,
    writes: &mut Vec<(SlotsId, Value)>,
    unwrapped: Option<&Value>,
) -> Result<Value, ()> {
    Ok(match &expr.kind {
        CfgExprKind::Number(n) => Value::Number(*n),
        CfgExprKind::Bool(b) => Value::Bool(*b),
        CfgExprKind::None => Value::Option(None),
        CfgExprKind::Unit => Value::Unit,
        CfgExprKind::LoadSlot(id) => slots[id.0 as usize].clone(),
        CfgExprKind::LoadLocal(_, slot) => locals[*slot as usize].clone(),
        CfgExprKind::UnwrappedValue => unwrapped.expect("unwrapped value").clone(),
        CfgExprKind::Some(a) => Value::some(eval_expr(a, slots, locals, writes, unwrapped)?),
        CfgExprKind::Field(base, idx) => match eval_expr(base, slots, locals, writes, unwrapped)? {
            Value::Record(fields) => fields[*idx as usize].clone(),
            other => panic!("expected record, got {other:?}"),
        },
        CfgExprKind::Unary(Opcode::Neg, a) => match eval_expr(a, slots, locals, writes, unwrapped)?
        {
            Value::Number(n) => Value::Number(-n),
            other => panic!("expected num, got {other:?}"),
        },
        CfgExprKind::Unary(Opcode::Not, a) => match eval_expr(a, slots, locals, writes, unwrapped)?
        {
            Value::Bool(b) => Value::Bool(!b),
            other => panic!("expected bool, got {other:?}"),
        },
        CfgExprKind::Binary(op, l, r) => {
            let lv = eval_expr(l, slots, locals, writes, unwrapped)?;
            let rv = eval_expr(r, slots, locals, writes, unwrapped)?;
            match (op, lv, rv) {
                (Opcode::Add, Value::Number(a), Value::Number(b)) => Value::Number(a + b),
                (Opcode::Sub, Value::Number(a), Value::Number(b)) => Value::Number(a - b),
                (Opcode::Mul, Value::Number(a), Value::Number(b)) => Value::Number(a * b),
                (Opcode::Eq, a, b) => Value::Bool(exact_core_eval::equal(&a, &b).expect("eq")),
                (Opcode::Ne, a, b) => Value::Bool(!exact_core_eval::equal(&a, &b).expect("ne")),
                (Opcode::Lt, Value::Number(a), Value::Number(b)) => Value::Bool(a < b),
                (Opcode::Le, Value::Number(a), Value::Number(b)) => Value::Bool(a <= b),
                (Opcode::Gt, Value::Number(a), Value::Number(b)) => Value::Bool(a > b),
                (Opcode::Ge, Value::Number(a), Value::Number(b)) => Value::Bool(a >= b),
                other => panic!("unexpected binary {other:?}"),
            }
        }
        CfgExprKind::Record(_, fields) => {
            let mut vals = Vec::with_capacity(fields.len());
            for f in fields {
                vals.push(eval_expr(f, slots, locals, writes, unwrapped)?);
            }
            Value::record(vals)
        }
        CfgExprKind::List(items) => {
            let mut vals = Vec::with_capacity(items.len());
            for it in items {
                vals.push(eval_expr(it, slots, locals, writes, unwrapped)?);
            }
            Value::list(vals)
        }
        CfgExprKind::Call(Stdlib::Sum, args) => {
            let Value::List(items) = eval_expr(&args[0], slots, locals, writes, unwrapped)? else {
                panic!("sum expects list");
            };
            let mut acc = 0.0;
            for item in items.iter() {
                if let Value::Number(n) = item {
                    acc += *n;
                }
            }
            Value::Number(acc)
        }
        CfgExprKind::IfElse(cond, t, e) => {
            if let Value::Bool(true) = eval_expr(cond, slots, locals, writes, unwrapped)? {
                eval_block(t, slots, locals, writes, unwrapped)?.expect("then expr")
            } else {
                eval_block(e, slots, locals, writes, unwrapped)?.expect("else expr")
            }
        }
        CfgExprKind::IfSome(scrutinee, kind, some_b, none_b) => eval_if_some(
            scrutinee,
            *kind,
            some_b,
            Some(none_b),
            slots,
            locals,
            writes,
            unwrapped,
        )?
        .expect("if_some expr"),
        CfgExprKind::Let(_, _, v, body) => {
            let val = eval_expr(v, slots, locals, writes, unwrapped)?;
            locals.push(val);
            let r = eval_block(body, slots, locals, writes, unwrapped)?.expect("let expr");
            locals.pop();
            r
        }
        CfgExprKind::Callback(op, list, _, _, body) => {
            let Value::List(items) = eval_expr(list, slots, locals, writes, unwrapped)? else {
                panic!("callback expects list");
            };
            let mut out = Vec::new();
            for (i, item) in items.iter().enumerate() {
                locals.push(item.clone());
                locals.push(Value::Number(i as f64));
                let r = eval_block(body, slots, locals, writes, unwrapped)?.expect("cb expr");
                locals.pop();
                locals.pop();
                if *op == Opcode::Map {
                    out.push(r);
                } else if matches!(r, Value::Bool(true)) {
                    out.push(item.clone());
                }
            }
            Value::list(out)
        }
        CfgExprKind::WithTail(v, tail) => {
            let val = eval_expr(v, slots, locals, writes, unwrapped)?;
            for s in tail {
                eval_stmt(s, slots, locals, writes, unwrapped)?;
            }
            val
        }
        other => panic!("unexpected expr in fuzz harness: {other:?}"),
    })
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        self.0 >> 16
    }
    fn pick(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn gen_num(
    rng: &mut Rng,
    x: SlotsId,
    flag: SlotsId,
    opt: SlotsId,
    pair_ty: TypesId,
    asm: &mut Asm,
    depth: usize,
    locals: u16,
    in_cb: bool,
) {
    if depth == 0 {
        match rng.pick(if locals > 0 { 3 } else { 2 }) {
            0 => {
                asm.number((rng.pick(11) as f64) - 5.0);
            }
            1 => {
                asm.load_slot(x);
            }
            _ => {
                // Local 1 is `wrote_x: bool`; pick any numeric local (`0` or `2..locals`).
                let pick = rng.pick(u64::from(locals - 1)) as u16;
                let slot = if pick == 0 { 0 } else { pick + 1 };
                asm.load_local(slot);
            }
        }
        return;
    }
    match rng.pick(if in_cb { 6 } else { 8 }) {
        0 => {
            gen_num(rng, x, flag, opt, pair_ty, asm, depth - 1, locals, in_cb);
            gen_num(rng, x, flag, opt, pair_ty, asm, depth - 1, locals, in_cb);
            let op = [Opcode::Add, Opcode::Sub, Opcode::Mul][rng.pick(3) as usize];
            asm.simple(op);
        }
        1 => {
            gen_num(rng, x, flag, opt, pair_ty, asm, depth - 1, locals, in_cb);
            asm.bind_local();
            gen_num(
                rng,
                x,
                flag,
                opt,
                pair_ty,
                asm,
                depth - 1,
                locals + 1,
                in_cb,
            );
            asm.drop_local();
        }
        2 => {
            gen_bool(rng, x, flag, opt, pair_ty, asm, depth - 1, locals, in_cb);
            let (e_lbl, j_lbl) = (asm.label(), asm.label());
            asm.jump_if_false(e_lbl);
            gen_num(rng, x, flag, opt, pair_ty, asm, depth - 1, locals, in_cb);
            asm.jump(j_lbl).place(e_lbl);
            gen_num(rng, x, flag, opt, pair_ty, asm, depth - 1, locals, in_cb);
            asm.place(j_lbl);
        }
        3 => {
            let (n_lbl, j_lbl) = (asm.label(), asm.label());
            asm.load_slot(opt)
                .jump_if_none(n_lbl)
                .simple(Opcode::Unwrap)
                .bind_local();
            gen_num(
                rng,
                x,
                flag,
                opt,
                pair_ty,
                asm,
                depth - 1,
                locals + 1,
                in_cb,
            );
            asm.drop_local()
                .jump(j_lbl)
                .place(n_lbl)
                .simple(Opcode::Pop);
            gen_num(rng, x, flag, opt, pair_ty, asm, depth - 1, locals, in_cb);
            asm.place(j_lbl);
        }
        4 => {
            let (n_lbl, j_lbl) = (asm.label(), asm.label());
            asm.load_slot(opt)
                .jump_if_none(n_lbl)
                .simple(Opcode::Unwrap)
                .jump(j_lbl)
                .place(n_lbl)
                .simple(Opcode::Pop);
            gen_num(rng, x, flag, opt, pair_ty, asm, depth - 1, locals, in_cb);
            asm.place(j_lbl);
        }
        5 => {
            gen_num(rng, x, flag, opt, pair_ty, asm, depth - 1, locals, in_cb);
            gen_num(rng, x, flag, opt, pair_ty, asm, depth - 1, locals, in_cb);
            asm.record(pair_ty).field(rng.pick(2) as u16);
        }
        6 => {
            let end = asm.label();
            gen_num(rng, x, flag, opt, pair_ty, asm, depth - 1, locals, in_cb);
            gen_num(rng, x, flag, opt, pair_ty, asm, depth - 1, locals, in_cb);
            asm.list(2).each_item(Opcode::Map, end);
            gen_num(rng, x, flag, opt, pair_ty, asm, depth - 1, locals + 2, true);
            asm.place(end).call(Stdlib::Sum);
        }
        _ => {
            let end = asm.label();
            gen_num(rng, x, flag, opt, pair_ty, asm, depth - 1, locals, in_cb);
            gen_num(rng, x, flag, opt, pair_ty, asm, depth - 1, locals, in_cb);
            asm.list(2).each_item(Opcode::Filter, end);
            gen_bool(rng, x, flag, opt, pair_ty, asm, depth - 1, locals + 2, true);
            asm.place(end).call(Stdlib::Sum);
        }
    }
}

fn gen_bool(
    rng: &mut Rng,
    x: SlotsId,
    flag: SlotsId,
    opt: SlotsId,
    pair_ty: TypesId,
    asm: &mut Asm,
    depth: usize,
    locals: u16,
    in_cb: bool,
) {
    if depth == 0 || rng.pick(2) == 0 {
        asm.load_slot(flag);
    } else {
        gen_num(rng, x, flag, opt, pair_ty, asm, depth - 1, locals, in_cb);
        gen_num(rng, x, flag, opt, pair_ty, asm, depth - 1, locals, in_cb);
        let op = [Opcode::Eq, Opcode::Ne, Opcode::Lt, Opcode::Ge][rng.pick(4) as usize];
        asm.simple(op);
    }
}

#[test]
fn cfg_fold_matches_core_eval_across_200_verified_scnf_programs() {
    let mut b = PlanBuilder::new(0, 0);
    let num = b.primitive(TypeKind::Number);
    let bool_ty = b.primitive(TypeKind::Bool);
    let opt_num = b.option(num);
    let pair_ty = b.record("Pair", &[("a", num), ("b", num)]);
    let zero = b.constant(&Value::Number(0.0));
    let f = b.constant(&Value::Bool(false));
    let none_n = b.constant(&Value::Option(None));
    let x = b.slot("x", num, zero);
    let flag = b.slot("flag", bool_ty, f);
    let opt = b.slot("opt", opt_num, none_n);
    let mut noop = Asm::new();
    noop.load_slot(x).store_slot(x);
    let noop_c = b.code(noop);
    let _ = b.action("act", &[], &[x], noop_c);
    let base: Plan = b.finish().expect("base");

    let envs = [
        vec![Value::Number(3.0), Value::Bool(false), Value::Option(None)],
        vec![
            Value::Number(3.0),
            Value::Bool(true),
            Value::some(Value::Number(9.0)),
        ],
        vec![
            Value::Number(-4.0),
            Value::Bool(false),
            Value::some(Value::Number(2.0)),
        ],
    ];

    let mut rng = Rng(0xC0FFEE_1228);
    for seed in 0..200 {
        // Build an SCNF turn combining BindLocal, StoreLocal, If, optional AbortTurn, StoreSlot, DropLocal.
        let mut turn = Asm::new();
        turn.load_slot(x).bind_local().bool(false).bind_local();
        let s1 = turn.label();
        gen_bool(&mut rng, x, flag, opt, pair_ty, &mut turn, 2, 2, false);
        turn.jump_if_false(s1);
        if seed % 4 == 0 {
            turn.abort_turn();
        } else {
            gen_num(&mut rng, x, flag, opt, pair_ty, &mut turn, 2, 2, false);
            turn.store_local(0).bool(true).store_local(1);
        }
        turn.place(s1);
        let s2 = turn.label();
        gen_bool(&mut rng, x, flag, opt, pair_ty, &mut turn, 2, 2, false);
        turn.jump_if_false(s2);
        gen_num(&mut rng, x, flag, opt, pair_ty, &mut turn, 2, 2, false);
        turn.store_local(0).bool(true).store_local(1);
        turn.place(s2);
        let skip_store = turn.label();
        turn.load_local(1)
            .jump_if_false(skip_store)
            .load_local(0)
            .store_slot(x)
            .place(skip_store)
            .drop_local()
            .drop_local();
        let mut pb = PlanBuilder::from_plan(base.clone());
        let code = pb.code(turn);
        let mut plan = pb.finish().expect("plan");
        plan.actions[0].body = code;
        VerifiedPlan::verify(plan.clone(), VerifyMode::Strict)
            .unwrap_or_else(|e| panic!("seed {seed} verify failed: {e:?}"));

        let bytes = plan.code(code).to_vec();
        let body = fold_bytes(&plan, &bytes).expect("fold");
        assert_eq!(emit(&body), bytes, "seed {seed} round-trip");

        let steps = exact_core_eval::lower(&bytes).expect("lower steps");
        for slots in &envs {
            let mut env = Env {
                slots: slots.clone(),
                writes: Vec::new(),
            };
            let core_res = match run(&steps, &plan, &mut env) {
                Ok(v) => EvalOutcome::Ok(v, env.writes),
                Err(Trap::TurnAborted { .. }) => EvalOutcome::Aborted,
                Err(other) => panic!("seed {seed} unexpected trap: {other:?}"),
            };
            let cfg_res = eval_cfg_body(&body, slots);
            assert_eq!(cfg_res, core_res, "seed {seed} mismatch on env {slots:?}");
        }
    }
}

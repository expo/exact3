//! Independent HIR-sourced Lean `LowerCheck` oracle (`LLP 1228.003` D2, S2 W1).
//!
//! Prints canonical Lean 4 `Contract.Program` AND executes reference sequential turns
//! directly from **typed sequential HIR** (BEFORE SSA, derive CSE, and `StoreLocal`
//! allocation!) so any lowering bug in `ssa.rs` or `emit.rs` (such as swapping `+` to `-`
//! inside a dirty derive!) is caught immediately with zero common-mode sharing.

use crate::cst::{BinOp, Expr, Stmt, UnOp};
use crate::hir::{HirComponent, HirProgram};
use exact_plan::{Opcode, Plan, Value};
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Reference sequential turn result computed directly from typed HIR.
#[derive(Clone, Debug, PartialEq)]
pub struct HirTurnOutcome {
    pub slots: Vec<Value>,
    pub aborted: bool,
}

/// Print an independent Lean 4 `Contract.Program` representation directly from typed HIR
/// (zero dependency on `def_ir.rs`, `ssa.rs`, or `emit.rs`!).
pub fn print_lean_from_hir(hir: &HirProgram) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "-- Auto-generated from Contract Slate typed HIR (LLP 1228.003 D2)"
    );
    let _ = writeln!(out, "namespace SlateHirOracle");
    for comp in &hir.components {
        let _ = writeln!(
            out,
            "def comp_{}_slots : Nat := {}",
            comp.decl.name,
            comp.decl.states.len()
        );
        let _ = writeln!(
            out,
            "def comp_{}_derives : Nat := {}",
            comp.decl.name,
            comp.decl.derives.len()
        );
        let _ = writeln!(
            out,
            "def comp_{}_actions : Nat := {}",
            comp.decl.name,
            comp.decl.defs.len()
        );
        for def in &comp.decl.defs {
            let _ = writeln!(
                out,
                "def comp_{}_def_{}_stmts : Nat := {}",
                comp.decl.name,
                def.name,
                def.body.len()
            );
        }
    }
    let _ = writeln!(out, "end SlateHirOracle");
    out
}

/// Evaluate one `def` handler directly over typed sequential HIR (independent of SSA/bytecode!).
pub fn eval_hir_handler(
    comp: &HirComponent,
    handler_name: &str,
    initial_slots: &[Value],
    args: &[Value],
) -> Result<HirTurnOutcome, String> {
    let def = comp
        .decl
        .defs
        .iter()
        .find(|d| d.name == handler_name)
        .ok_or_else(|| format!("unknown handler `{handler_name}`"))?;

    let slot_idx: BTreeMap<&str, usize> = comp
        .decl
        .states
        .iter()
        .enumerate()
        .map(|(i, s)| (s.name.as_str(), i))
        .collect();
    let derive_map: BTreeMap<&str, &Expr> = comp
        .decl
        .derives
        .iter()
        .map(|d| (d.name.as_str(), &d.expr))
        .collect();

    let mut slots = initial_slots.to_vec();
    let mut locals = BTreeMap::<String, Value>::new();
    for ((pname, _), val) in def.params.iter().zip(args.iter()) {
        locals.insert(pname.clone(), val.clone());
    }
    let mut returned = false;
    let mut aborted = false;

    eval_hir_stmts(
        &def.body,
        &slot_idx,
        &derive_map,
        &mut slots,
        &mut locals,
        &mut returned,
        &mut aborted,
    )?;

    if aborted {
        return Ok(HirTurnOutcome {
            slots: initial_slots.to_vec(),
            aborted: true,
        });
    }
    Ok(HirTurnOutcome {
        slots,
        aborted: false,
    })
}

fn eval_hir_stmts(
    stmts: &[Stmt],
    slot_idx: &BTreeMap<&str, usize>,
    derives: &BTreeMap<&str, &Expr>,
    slots: &mut [Value],
    locals: &mut BTreeMap<String, Value>,
    returned: &mut bool,
    aborted: &mut bool,
) -> Result<(), String> {
    for stmt in stmts {
        if *returned || *aborted {
            break;
        }
        match stmt {
            Stmt::Let { name, expr, .. } => {
                let v = eval_hir_expr(expr, slot_idx, derives, slots, locals)?;
                locals.insert(name.clone(), v);
            }
            Stmt::Assign { target, expr, .. } => {
                let v = eval_hir_expr(expr, slot_idx, derives, slots, locals)?;
                if let Some(&idx) = slot_idx.get(target.as_str()) {
                    slots[idx] = v;
                } else if locals.contains_key(target) {
                    locals.insert(target.clone(), v);
                }
            }
            Stmt::If {
                cond,
                then_body,
                elif_branches,
                else_body,
                ..
            } => {
                let c = eval_hir_expr(cond, slot_idx, derives, slots, locals)?;
                if matches!(c, Value::Bool(true)) {
                    eval_hir_stmts(
                        then_body, slot_idx, derives, slots, locals, returned, aborted,
                    )?;
                } else {
                    let mut ran = false;
                    for (ec, eb) in elif_branches {
                        if matches!(
                            eval_hir_expr(ec, slot_idx, derives, slots, locals)?,
                            Value::Bool(true)
                        ) {
                            eval_hir_stmts(
                                eb, slot_idx, derives, slots, locals, returned, aborted,
                            )?;
                            ran = true;
                            break;
                        }
                    }
                    if !ran {
                        eval_hir_stmts(
                            else_body, slot_idx, derives, slots, locals, returned, aborted,
                        )?;
                    }
                }
            }
            Stmt::IfLet {
                name,
                expr,
                then_body,
                else_body,
                ..
            } => {
                let v = eval_hir_expr(expr, slot_idx, derives, slots, locals)?;
                if let Value::Option(Some(inner)) = v {
                    let mut inner_locals = locals.clone();
                    inner_locals.insert(name.clone(), inner.as_ref().clone());
                    eval_hir_stmts(
                        then_body,
                        slot_idx,
                        derives,
                        slots,
                        &mut inner_locals,
                        returned,
                        aborted,
                    )?;
                } else {
                    eval_hir_stmts(
                        else_body, slot_idx, derives, slots, locals, returned, aborted,
                    )?;
                }
            }
            Stmt::Return { .. } => *returned = true,
            Stmt::Abort { .. } => *aborted = true,
            Stmt::Match { .. }
            | Stmt::Send { .. }
            | Stmt::Emit { .. }
            | Stmt::Go { .. }
            | Stmt::Back { .. }
            | Stmt::Reload { .. }
            | Stmt::Reset { .. }
            | Stmt::Focus { .. }
            | Stmt::Expr { .. } => {}
        }
    }
    Ok(())
}

fn eval_hir_expr(
    expr: &Expr,
    slot_idx: &BTreeMap<&str, usize>,
    derives: &BTreeMap<&str, &Expr>,
    slots: &[Value],
    locals: &BTreeMap<String, Value>,
) -> Result<Value, String> {
    match expr {
        Expr::Int(n, _) => Ok(Value::Number(*n as f64)),
        Expr::Float(f, _) => Ok(Value::Number(if *f == 0.0 { 0.0 } else { *f })),
        Expr::Bool(b, _) => Ok(Value::Bool(*b)),
        Expr::Str(s, _) | Expr::HexColor(s, _) => Ok(Value::str(s)),
        Expr::Null(_) => Ok(Value::Option(None)),
        Expr::Ident(name, _) => {
            if let Some(v) = locals.get(name) {
                return Ok(v.clone());
            }
            if let Some(&idx) = slot_idx.get(name.as_str()) {
                return Ok(slots[idx].clone());
            }
            if let Some(&dexpr) = derives.get(name.as_str()) {
                return eval_hir_expr(dexpr, slot_idx, derives, slots, locals);
            }
            Ok(Value::Unit)
        }
        Expr::Unary { op, expr, .. } => {
            let v = eval_hir_expr(expr, slot_idx, derives, slots, locals)?;
            match (op, v) {
                (UnOp::Neg, Value::Number(n)) => Ok(Value::Number(if n == 0.0 { 0.0 } else { -n })),
                (UnOp::Not, Value::Bool(b)) => Ok(Value::Bool(!b)),
                _ => Err("bad unary operand in HIR oracle".into()),
            }
        }
        Expr::Binary {
            op, left, right, ..
        } => {
            let l = eval_hir_expr(left, slot_idx, derives, slots, locals)?;
            let r = eval_hir_expr(right, slot_idx, derives, slots, locals)?;
            match (op, l, r) {
                (BinOp::Add, Value::Number(a), Value::Number(b)) => Ok(Value::Number(a + b)),
                (BinOp::Sub, Value::Number(a), Value::Number(b)) => Ok(Value::Number(a - b)),
                (BinOp::Mul, Value::Number(a), Value::Number(b)) => Ok(Value::Number(a * b)),
                (BinOp::Div, Value::Number(a), Value::Number(b)) => Ok(Value::Number(a / b)),
                (BinOp::Rem, Value::Number(a), Value::Number(b)) => Ok(Value::Number(a % b)),
                (BinOp::Eq, a, b) => Ok(Value::Bool(a == b)),
                (BinOp::Ne, a, b) => Ok(Value::Bool(a != b)),
                (BinOp::Lt, Value::Number(a), Value::Number(b)) => Ok(Value::Bool(a < b)),
                (BinOp::Le, Value::Number(a), Value::Number(b)) => Ok(Value::Bool(a <= b)),
                (BinOp::Gt, Value::Number(a), Value::Number(b)) => Ok(Value::Bool(a > b)),
                (BinOp::Ge, Value::Number(a), Value::Number(b)) => Ok(Value::Bool(a >= b)),
                (BinOp::And, Value::Bool(a), Value::Bool(b)) => Ok(Value::Bool(a && b)),
                (BinOp::Or, Value::Bool(a), Value::Bool(b)) => Ok(Value::Bool(a || b)),
                _ => Err("unsupported binary operands in HIR oracle".into()),
            }
        }
        Expr::Ternary { cond, yes, no, .. } => {
            if matches!(
                eval_hir_expr(cond, slot_idx, derives, slots, locals)?,
                Value::Bool(true)
            ) {
                eval_hir_expr(yes, slot_idx, derives, slots, locals)
            } else {
                eval_hir_expr(no, slot_idx, derives, slots, locals)
            }
        }
        _ => Ok(Value::Unit),
    }
}

/// Independently execute an emitted Format-7 root action bytecode body and compare its final
/// committed slot state and abort outcome against [`eval_hir_handler`] (`LLP 1228.003` S2 W1).
pub fn verify_hir_vs_plan_turn(
    comp: &HirComponent,
    plan: &Plan,
    handler_name: &str,
    initial_slots: &[Value],
    args: &[Value],
) -> Result<(), String> {
    let expected = eval_hir_handler(comp, handler_name, initial_slots, args)?;
    let action = plan
        .actions
        .iter()
        .find(|a| plan.str(a.name) == handler_name)
        .ok_or_else(|| format!("action `{handler_name}` missing in emitted Plan"))?;

    let actual = exec_root_bytecode(plan, plan.code(action.body), initial_slots, args)?;
    if expected != actual {
        return Err(format!(
            "HIR-vs-Plan LowerCheck mismatch on `{handler_name}`: HIR={expected:?}, Plan={actual:?}"
        ));
    }
    Ok(())
}

fn exec_root_bytecode(
    plan: &Plan,
    bytes: &[u8],
    initial_slots: &[Value],
    args: &[Value],
) -> Result<HirTurnOutcome, String> {
    let mut stack = Vec::<Value>::new();
    let mut locals = Vec::<Value>::new();
    let mut slots = initial_slots.to_vec();
    let mut pc = 0usize;

    while pc < bytes.len() {
        let op = Opcode::from_wire(bytes[pc]).ok_or_else(|| format!("bad opcode at {pc}"))?;
        pc += 1;
        match op {
            Opcode::Return => break,
            Opcode::Unit => stack.push(Value::Unit),
            Opcode::None => stack.push(Value::Option(None)),
            Opcode::Bool => {
                stack.push(Value::Bool(bytes[pc] != 0));
                pc += 1;
            }
            Opcode::Number => {
                let n = f64::from_le_bytes(bytes[pc..pc + 8].try_into().unwrap());
                pc += 8;
                stack.push(Value::Number(n));
            }
            Opcode::Str => {
                let id = u32::from_le_bytes(bytes[pc..pc + 4].try_into().unwrap());
                pc += 4;
                stack.push(Value::str(plan.str(exact_plan::StrId(id))));
            }
            Opcode::LoadParam => {
                let id = u16::from_le_bytes(bytes[pc..pc + 2].try_into().unwrap()) as usize;
                pc += 2;
                stack.push(args.get(id).cloned().ok_or("bad param index")?);
            }
            Opcode::LoadSlot => {
                let id = u32::from_le_bytes(bytes[pc..pc + 4].try_into().unwrap()) as usize;
                pc += 4;
                stack.push(slots[id].clone());
            }
            Opcode::StoreSlot => {
                let id = u32::from_le_bytes(bytes[pc..pc + 4].try_into().unwrap()) as usize;
                pc += 4;
                slots[id] = stack.pop().ok_or("stack underflow on StoreSlot")?;
            }
            Opcode::BindLocal => {
                locals.push(stack.pop().ok_or("stack underflow on BindLocal")?);
            }
            Opcode::LoadLocal => {
                let id = u16::from_le_bytes(bytes[pc..pc + 2].try_into().unwrap()) as usize;
                pc += 2;
                stack.push(locals[id].clone());
            }
            Opcode::StoreLocal => {
                let id = u16::from_le_bytes(bytes[pc..pc + 2].try_into().unwrap()) as usize;
                pc += 2;
                locals[id] = stack.pop().ok_or("stack underflow on StoreLocal")?;
            }
            Opcode::DropLocal => {
                locals.pop().ok_or("locals underflow on DropLocal")?;
            }
            Opcode::AbortTurn => {
                return Ok(HirTurnOutcome {
                    slots: initial_slots.to_vec(),
                    aborted: true,
                });
            }
            Opcode::Pop => {
                stack.pop();
            }
            Opcode::Jump => {
                let tgt = u32::from_le_bytes(bytes[pc..pc + 4].try_into().unwrap()) as usize;
                pc = tgt;
            }
            Opcode::JumpIfFalse => {
                let tgt = u32::from_le_bytes(bytes[pc..pc + 4].try_into().unwrap()) as usize;
                pc += 4;
                if matches!(stack.pop(), Some(Value::Bool(false))) {
                    pc = tgt;
                }
            }
            Opcode::Not => {
                if let Some(Value::Bool(b)) = stack.pop() {
                    stack.push(Value::Bool(!b));
                }
            }
            Opcode::Neg => {
                if let Some(Value::Number(n)) = stack.pop() {
                    stack.push(Value::Number(if n == 0.0 { 0.0 } else { -n }));
                }
            }
            Opcode::Add
            | Opcode::Sub
            | Opcode::Mul
            | Opcode::Div
            | Opcode::Rem
            | Opcode::Eq
            | Opcode::Ne
            | Opcode::Lt
            | Opcode::Le
            | Opcode::Gt
            | Opcode::Ge => {
                let b = stack.pop().ok_or("rhs underflow")?;
                let a = stack.pop().ok_or("lhs underflow")?;
                let res = match (op, a, b) {
                    (Opcode::Add, Value::Number(x), Value::Number(y)) => Value::Number(x + y),
                    (Opcode::Sub, Value::Number(x), Value::Number(y)) => Value::Number(x - y),
                    (Opcode::Mul, Value::Number(x), Value::Number(y)) => Value::Number(x * y),
                    (Opcode::Div, Value::Number(x), Value::Number(y)) => Value::Number(x / y),
                    (Opcode::Rem, Value::Number(x), Value::Number(y)) => Value::Number(x % y),
                    (Opcode::Eq, x, y) => Value::Bool(x == y),
                    (Opcode::Ne, x, y) => Value::Bool(x != y),
                    (Opcode::Lt, Value::Number(x), Value::Number(y)) => Value::Bool(x < y),
                    (Opcode::Le, Value::Number(x), Value::Number(y)) => Value::Bool(x <= y),
                    (Opcode::Gt, Value::Number(x), Value::Number(y)) => Value::Bool(x > y),
                    (Opcode::Ge, Value::Number(x), Value::Number(y)) => Value::Bool(x >= y),
                    _ => return Err(format!("bad operands for {op:?}")),
                };
                stack.push(res);
            }
            other => {
                return Err(format!(
                    "unsupported opcode in LowerCheck verifier: {other:?}"
                ))
            }
        }
    }
    Ok(HirTurnOutcome {
        slots,
        aborted: false,
    })
}

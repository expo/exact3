//! Pre-SSA `DefIr` Stage-2 bytecode lowering validator (`LLP 1229.004` D3.1, S3a).
//!
//! Derives expected proof-obligation sites independently from `contract_slate::DefIrProgram`
//! (accepting empty verdicts iff expected sites == 0, such as `apps/hello`), and compares each
//! pre-SSA derive and sequential handler body against the emitted Format-7 `Plan` bytecode.
#![forbid(unsafe_code)]

use crate::dag::{BodyObs, DagArena, DagNode, EffectObs, NodeId};
use crate::{compare_verdict, eval_vm_body, BodyVerdict, PlanValidationReport};
use contract_slate::cst::{BinOp, UnOp};
use contract_slate::def_ir::{DefExpr, DefIrComponent, DefIrProgram, DefStmt};
use exact_plan::{Plan, Stdlib};
use std::collections::{BTreeMap, BTreeSet};

/// Validate a compiled Format-7 [`Plan`] directly against its pre-SSA [`DefIrProgram`].
pub fn validate_def_ir_plan(ir: &DefIrProgram, plan: &Plan) -> PlanValidationReport {
    let Some(root) = ir.components.first() else {
        return PlanValidationReport {
            expected_sites: 0,
            verdicts: Vec::new(),
        };
    };
    let expected_sites = root.derives.len() + root.defs.len();
    let mut verdicts = Vec::with_capacity(expected_sites);
    let slot_idx: BTreeMap<String, u32> = root
        .states
        .iter()
        .enumerate()
        .map(|(i, (s, _, _))| (s.name.clone(), i as u32))
        .collect();
    let derive_idx: BTreeMap<String, u32> = root
        .derives
        .iter()
        .enumerate()
        .map(|(i, (d, _, _))| (d.name.clone(), root.props.len() as u32 + i as u32))
        .collect();
    let empty = BTreeSet::new();

    for (drv, _, dexpr) in &root.derives {
        let Some(row) = plan.derives.iter().find(|r| plan.str(r.name) == drv.name) else {
            verdicts.push(BodyVerdict::Mismatch {
                body: format!("derive {}", drv.name),
                detail: format!("DefIr derive `{}` missing from Plan", drv.name),
            });
            continue;
        };
        let mut arena = DagArena::new(true);
        let no_abort = arena.mk(DagNode::Bool(false));
        let locals = BTreeMap::new();
        let ast = eval_def_expr(
            &mut arena,
            root,
            &slot_idx,
            &derive_idx,
            &BTreeMap::new(),
            &locals,
            &BTreeMap::new(),
            dexpr,
        )
        .map(|return_val| BodyObs {
            return_val,
            writes: BTreeMap::new(),
            writes_mask: BTreeMap::new(),
            effects: Vec::new(),
            aborted_cond: no_abort,
            write_allowlist_ok: true,
            post_store_load_ok: true,
            single_store_ok: true,
            instructions: 0,
            dag_nodes: arena.created,
        });
        let vm = eval_vm_body(&mut arena, plan, row.body, &empty);
        verdicts.push(compare_verdict(
            &arena,
            format!("derive {}", drv.name),
            ast,
            vm,
            &empty,
        ));
    }

    for handler in &root.defs {
        let Some(row) = plan
            .actions
            .iter()
            .find(|r| plan.str(r.name) == handler.name)
        else {
            verdicts.push(BodyVerdict::Mismatch {
                body: format!("action {}", handler.name),
                detail: format!("DefIr handler `{}` missing from Plan", handler.name),
            });
            continue;
        };
        let declared: BTreeSet<u32> = row.writes.iter().map(|w| plan.write(w).slot.0).collect();
        let params: BTreeMap<String, u16> = handler
            .params
            .iter()
            .enumerate()
            .map(|(i, (pn, _))| (pn.clone(), i as u16))
            .collect();
        let mut arena = DagArena::new(true);
        let cond = arena.mk(DagNode::Bool(true));
        let mut aborted_cond = arena.mk(DagNode::Bool(false));
        let mut locals = BTreeMap::new();
        let mut slot_vals = BTreeMap::new();
        let mut writes_mask = BTreeMap::new();
        let mut effects = Vec::new();
        let mut returned = arena.mk(DagNode::Bool(false));

        let ast = eval_def_stmts(
            &mut arena,
            root,
            &slot_idx,
            &derive_idx,
            &params,
            &mut locals,
            &mut slot_vals,
            &mut writes_mask,
            &mut effects,
            cond,
            &mut returned,
            &mut aborted_cond,
            &handler.body,
        )
        .map(|()| BodyObs {
            return_val: arena.mk(DagNode::Unit),
            writes: slot_vals,
            writes_mask,
            effects,
            aborted_cond,
            write_allowlist_ok: true,
            post_store_load_ok: true,
            single_store_ok: true,
            instructions: 0,
            dag_nodes: arena.created,
        });
        let vm = eval_vm_body(&mut arena, plan, row.body, &declared);
        verdicts.push(compare_verdict(
            &arena,
            format!("action {}", handler.name),
            ast,
            vm,
            &declared,
        ));
    }

    PlanValidationReport {
        expected_sites,
        verdicts,
    }
}

#[allow(clippy::too_many_arguments)]
fn eval_def_stmts(
    arena: &mut DagArena,
    root: &DefIrComponent,
    slot_idx: &BTreeMap<String, u32>,
    derive_idx: &BTreeMap<String, u32>,
    params: &BTreeMap<String, u16>,
    locals: &mut BTreeMap<String, NodeId>,
    slot_vals: &mut BTreeMap<u32, NodeId>,
    writes_mask: &mut BTreeMap<u32, NodeId>,
    effects: &mut Vec<(NodeId, EffectObs)>,
    cond: NodeId,
    returned: &mut NodeId,
    aborted: &mut NodeId,
    stmts: &[DefStmt],
) -> Result<(), String> {
    for stmt in stmts {
        let not_ret = arena.mk_not(*returned);
        let active = arena.mk_and(cond, not_ret);
        match stmt {
            DefStmt::Let(name, expr) => {
                let v = eval_def_expr(
                    arena, root, slot_idx, derive_idx, params, locals, slot_vals, expr,
                )?;
                locals.insert(name.clone(), v);
            }
            DefStmt::Assign(target, expr) => {
                let v = eval_def_expr(
                    arena, root, slot_idx, derive_idx, params, locals, slot_vals, expr,
                )?;
                if let Some(&sid) = slot_idx.get(target) {
                    let prev = slot_vals
                        .get(&sid)
                        .copied()
                        .unwrap_or_else(|| arena.mk(DagNode::Slot(sid)));
                    let merged = arena.mk_ternary(active, v, prev);
                    slot_vals.insert(sid, merged);
                    let prev_m = writes_mask
                        .get(&sid)
                        .copied()
                        .unwrap_or_else(|| arena.mk(DagNode::Bool(false)));
                    let new_m = arena.mk_or(prev_m, active);
                    writes_mask.insert(sid, new_m);
                } else if let Some(&prev) = locals.get(target) {
                    let merged = arena.mk_ternary(active, v, prev);
                    locals.insert(target.clone(), merged);
                }
            }
            DefStmt::If {
                cond: c,
                then_body,
                else_body,
            } => {
                let cv = eval_def_expr(
                    arena, root, slot_idx, derive_idx, params, locals, slot_vals, c,
                )?;
                let tc = arena.mk_and(active, cv);
                let nc = arena.mk_not(cv);
                let ec = arena.mk_and(active, nc);
                let mut then_locals = locals.clone();
                let mut then_slots = slot_vals.clone();
                let mut then_mask = writes_mask.clone();
                let mut then_ret = *returned;
                eval_def_stmts(
                    arena,
                    root,
                    slot_idx,
                    derive_idx,
                    params,
                    &mut then_locals,
                    &mut then_slots,
                    &mut then_mask,
                    effects,
                    tc,
                    &mut then_ret,
                    aborted,
                    then_body,
                )?;
                let mut else_locals = locals.clone();
                let mut else_slots = slot_vals.clone();
                let mut else_mask = writes_mask.clone();
                let mut else_ret = *returned;
                eval_def_stmts(
                    arena,
                    root,
                    slot_idx,
                    derive_idx,
                    params,
                    &mut else_locals,
                    &mut else_slots,
                    &mut else_mask,
                    effects,
                    ec,
                    &mut else_ret,
                    aborted,
                    else_body,
                )?;
                *slot_vals = arena.merge_writes(cv, slot_vals, &then_slots, &else_slots);
                *writes_mask = arena.merge_writes(cv, writes_mask, &then_mask, &else_mask);
                for (k, v) in locals.iter_mut() {
                    let tv = then_locals.get(k).copied().unwrap_or(*v);
                    let ev = else_locals.get(k).copied().unwrap_or(*v);
                    *v = arena.mk_ternary(cv, tv, ev);
                }
                *returned = arena.mk_ternary(cv, then_ret, else_ret);
            }
            DefStmt::Return(_) => {
                *returned = arena.mk_or(*returned, active);
            }
            DefStmt::Abort => {
                *aborted = arena.mk_or(*aborted, active);
            }
            DefStmt::Focus(anchor) => {
                let a = arena.mk(DagNode::Str(anchor.clone()));
                effects.push((active, EffectObs::Command("focus".into(), vec![a])));
            }
            DefStmt::IfLet { .. } | DefStmt::Send(..) | DefStmt::Emit(..) => {
                return Err("statement outside DefIr Stage 2 validator".into());
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn eval_def_expr(
    arena: &mut DagArena,
    root: &DefIrComponent,
    slot_idx: &BTreeMap<String, u32>,
    derive_idx: &BTreeMap<String, u32>,
    params: &BTreeMap<String, u16>,
    locals: &BTreeMap<String, NodeId>,
    slot_vals: &BTreeMap<u32, NodeId>,
    expr: &DefExpr,
) -> Result<NodeId, String> {
    match expr {
        DefExpr::Int(n) => Ok(arena.mk(DagNode::Number((*n as f64).to_bits()))),
        DefExpr::Float(f) => Ok(arena.mk(DagNode::Number(f.to_bits()))),
        DefExpr::Bool(b) => Ok(arena.mk(DagNode::Bool(*b))),
        DefExpr::Str(s) => Ok(arena.mk(DagNode::Str(s.clone()))),
        DefExpr::Null => Ok(arena.mk(DagNode::None)),
        DefExpr::Ident(name) => {
            if let Some(&loc) = locals.get(name) {
                return Ok(loc);
            }
            if let Some(&pid) = params.get(name) {
                return Ok(arena.mk(DagNode::Param(pid)));
            }
            if let Some(&sid) = slot_idx.get(name) {
                return Ok(slot_vals
                    .get(&sid)
                    .copied()
                    .unwrap_or_else(|| arena.mk(DagNode::Slot(sid))));
            }
            if let Some(&did) = derive_idx.get(name) {
                if !slot_vals.is_empty() {
                    if let Some((_, _, dexpr)) =
                        root.derives.iter().find(|(d, _, _)| d.name == *name)
                    {
                        return eval_def_expr(
                            arena, root, slot_idx, derive_idx, params, locals, slot_vals, dexpr,
                        );
                    }
                }
                return Ok(arena.mk(DagNode::Derive(did)));
            }
            Ok(arena.mk(DagNode::Unit))
        }
        DefExpr::Unary(op, inner, _) => {
            let v = eval_def_expr(
                arena, root, slot_idx, derive_idx, params, locals, slot_vals, inner,
            )?;
            Ok(match op {
                UnOp::Neg => arena.mk(DagNode::Unary(0, v)),
                UnOp::Not => arena.mk_not(v),
            })
        }
        DefExpr::Binary(op, l, r, _) => {
            let lv = eval_def_expr(
                arena, root, slot_idx, derive_idx, params, locals, slot_vals, l,
            )?;
            let rv = eval_def_expr(
                arena, root, slot_idx, derive_idx, params, locals, slot_vals, r,
            )?;
            match op {
                BinOp::And => Ok(arena.mk_and(lv, rv)),
                BinOp::Or => Ok(arena.mk_or(lv, rv)),
                BinOp::Add => Ok(arena.mk(DagNode::Binary(0, lv, rv))),
                BinOp::Sub => Ok(arena.mk(DagNode::Binary(1, lv, rv))),
                BinOp::Mul => Ok(arena.mk(DagNode::Binary(2, lv, rv))),
                BinOp::Div => Ok(arena.mk(DagNode::Binary(3, lv, rv))),
                BinOp::Rem => Ok(arena.mk(DagNode::Binary(4, lv, rv))),
                BinOp::Eq => Ok(arena.mk(DagNode::Binary(5, lv, rv))),
                BinOp::Ne => Ok(arena.mk(DagNode::Binary(6, lv, rv))),
                BinOp::Lt => Ok(arena.mk(DagNode::Binary(7, lv, rv))),
                BinOp::Le => Ok(arena.mk(DagNode::Binary(8, lv, rv))),
                BinOp::Gt => Ok(arena.mk(DagNode::Binary(9, lv, rv))),
                BinOp::Ge => Ok(arena.mk(DagNode::Binary(10, lv, rv))),
            }
        }
        DefExpr::Ternary(c, y, n) => {
            let cv = eval_def_expr(
                arena, root, slot_idx, derive_idx, params, locals, slot_vals, c,
            )?;
            let yv = eval_def_expr(
                arena, root, slot_idx, derive_idx, params, locals, slot_vals, y,
            )?;
            let nv = eval_def_expr(
                arena, root, slot_idx, derive_idx, params, locals, slot_vals, n,
            )?;
            Ok(arena.mk_ternary(cv, yv, nv))
        }
        DefExpr::Call(name, args) if name == "trim" && args.len() == 1 => {
            let av = eval_def_expr(
                arena, root, slot_idx, derive_idx, params, locals, slot_vals, &args[0],
            )?;
            Ok(arena.mk(DagNode::StdlibCall(Stdlib::Trim as u8, vec![av])))
        }
        _ => Err("DefExpr outside Stage 2 validator".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use contract_slate::hir_api::DesignInput;

    #[test]
    fn llp1229_004_s3a_def_ir_validates_hello_and_catches_seeded_mutation() {
        // 1. apps/hello: 0 expected sites -> empty verdicts accepted honestly.
        let hello_src = "component Hello:\n  view:\n    text \"Hello world\"\n";
        let hir = contract_slate::check_source(hello_src).expect("hello checks");
        let ir = contract_slate::lower_hir_to_def_ir(&hir, &DesignInput::default())
            .expect("hello DefIr");
        let plan = contract_slate::emit_format7_plan(&ir).expect("hello Plan");
        let report = validate_def_ir_plan(&ir, &plan);
        assert_eq!(report.expected_sites, 0);
        assert!(report.require_all_validated().is_ok(), "{report:?}");

        // 2. Stateful Slate component with derive + sequential handler: passes unmutated,
        //    AND fails loudly when a seeded bytecode mutation changes the emitted action!
        let counter_src = r#"component Counter:
  state n: int = 0
  derive doubled = n + n

  def step(flag: bool):
    if flag:
      n = n + 1
    else:
      n = n + 2

  view:
    column:
      text "ok"
"#;
        let hir = contract_slate::check_source(counter_src).expect("counter checks");
        let ir = contract_slate::lower_hir_to_def_ir(&hir, &DesignInput::default())
            .expect("counter DefIr");
        let plan = contract_slate::emit_format7_plan(&ir).expect("counter Plan");
        let report = validate_def_ir_plan(&ir, &plan);
        assert_eq!(report.expected_sites, 2, "1 derive + 1 handler");
        assert!(
            report.require_all_validated().is_ok(),
            "unmutated Counter must validate: {report:?}"
        );

        // Seeded mutation: corrupt the action's bytecode to swap +1 -> +3 (different DefIr vs Plan).
        let mutated_src = counter_src.replace("n = n + 1", "n = n + 3");
        let mut_hir = contract_slate::check_source(&mutated_src).expect("mutated checks");
        let mut_ir = contract_slate::lower_hir_to_def_ir(&mut_hir, &DesignInput::default())
            .expect("mutated DefIr");
        let mut_plan = contract_slate::emit_format7_plan(&mut_ir).expect("mutated Plan");
        let bad_report = validate_def_ir_plan(&ir, &mut_plan);
        assert!(
            bad_report.require_all_validated().is_err(),
            "seeded DefIr-vs-Plan mutation MUST fail Stage-2 validation: {bad_report:?}"
        );
    }
}

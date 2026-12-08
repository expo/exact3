//! Static effect and flag analysis over structured SCNF CFG bodies
//! (`web/src/expr_cfg.rs`, `LLP 1229.004` D1.1).

use crate::plan::Plan;
use exact_plan::cfg_fold::{CfgBlock, CfgExpr, CfgExprKind, CfgStmt, CfgStmtKind};
use exact_plan::{Opcode, Stdlib};

#[derive(Default)]
pub(super) struct CfgFlags {
    pub(super) has_ordered: bool,
    pub(super) has_join: bool,
    pub(super) has_numeric_store: bool,
    pub(super) has_refusable: bool,
    pub(super) has_show_modal: bool,
    pub(super) has_mutable_locals: bool,
    pub(super) pure_noop_action: bool,
}

pub(super) fn stmt_mutates_or_effects(stmt: &CfgStmt) -> bool {
    match &stmt.kind {
        CfgStmtKind::BindLocal(_, _, v) => expr_may_have_effect(v),
        CfgStmtKind::DropLocal(_) => false,
        CfgStmtKind::StoreLocal(..)
        | CfgStmtKind::StoreSlot(..)
        | CfgStmtKind::StoreSessionSlot(..)
        | CfgStmtKind::Emit(..)
        | CfgStmtKind::Send(..)
        | CfgStmtKind::Command(..)
        | CfgStmtKind::Refresh(..) => true,
        CfgStmtKind::Pop(v) => expr_may_have_effect(v),
        CfgStmtKind::If(c, t) => expr_may_have_effect(c) || block_mutates_or_effects(t),
        CfgStmtKind::IfElse(c, t, e) => {
            expr_may_have_effect(c) || block_mutates_or_effects(t) || block_mutates_or_effects(e)
        }
        CfgStmtKind::IfSome(s, _, sb, nb) => {
            expr_may_have_effect(s)
                || block_mutates_or_effects(sb)
                || nb.as_ref().is_some_and(block_mutates_or_effects)
        }
    }
}

fn block_mutates_or_effects(block: &CfgBlock) -> bool {
    block.aborted
        || block.stmts.iter().any(stmt_mutates_or_effects)
        || block.result.as_ref().is_some_and(expr_may_have_effect)
}

pub(super) fn expr_may_have_effect(expr: &CfgExpr) -> bool {
    match &expr.kind {
        CfgExprKind::Number(_)
        | CfgExprKind::Int(_)
        | CfgExprKind::Bool(_)
        | CfgExprKind::Str(_)
        | CfgExprKind::None
        | CfgExprKind::Unit
        | CfgExprKind::LoadSlot(_)
        | CfgExprKind::LoadSessionSlot(_)
        | CfgExprKind::LoadResource(_)
        | CfgExprKind::LoadResourceCurrent(_)
        | CfgExprKind::LoadParam(_)
        | CfgExprKind::LoadItem(_)
        | CfgExprKind::LoadIndex(_)
        | CfgExprKind::LoadBound(_)
        | CfgExprKind::LoadLocal(..)
        | CfgExprKind::ResourceStatus(..)
        | CfgExprKind::ResourcePhase(..)
        | CfgExprKind::MutationStatus(..)
        | CfgExprKind::MutationPhase(..)
        | CfgExprKind::CollectionStatus(_)
        | CfgExprKind::LoadEnv(_)
        | CfgExprKind::UnwrappedValue => false,
        CfgExprKind::MutationPhaseKeyed(_, _, k) => expr_may_have_effect(k),
        CfgExprKind::StringScalarCompare(_, l, r) => {
            expr_may_have_effect(l) || expr_may_have_effect(r)
        }
        CfgExprKind::LoadDerive(_)
        | CfgExprKind::CollectionWrite(..)
        | CfgExprKind::Unwrap(_)
        | CfgExprKind::FloatToInt(..)
        | CfgExprKind::Call(..)
        | CfgExprKind::Callback(..)
        | CfgExprKind::WithTail(..) => true,
        CfgExprKind::Some(a) | CfgExprKind::Field(a, _) => expr_may_have_effect(a),
        CfgExprKind::Unary(op, a) => matches!(op, Opcode::I53Neg) || expr_may_have_effect(a),
        CfgExprKind::Binary(op, l, r) => {
            matches!(
                op,
                Opcode::Div
                    | Opcode::Rem
                    | Opcode::Concat
                    | Opcode::I53Add
                    | Opcode::I53Sub
                    | Opcode::I53Mul
                    | Opcode::I53Div
                    | Opcode::I53Rem
            ) || expr_may_have_effect(l)
                || expr_may_have_effect(r)
        }
        CfgExprKind::Record(_, items) | CfgExprKind::List(items) => {
            items.iter().any(expr_may_have_effect)
        }
        CfgExprKind::NativeProps(pairs) => pairs
            .iter()
            .any(|(k, v)| expr_may_have_effect(k) || expr_may_have_effect(v)),
        CfgExprKind::IfElse(c, t, e) => {
            expr_may_have_effect(c) || block_mutates_or_effects(t) || block_mutates_or_effects(e)
        }
        CfgExprKind::IfSome(s, _, sb, nb) => {
            expr_may_have_effect(s) || block_mutates_or_effects(sb) || block_mutates_or_effects(nb)
        }
        CfgExprKind::Let(_, _, v, b) => expr_may_have_effect(v) || block_mutates_or_effects(b),
    }
}

pub(super) fn is_simple_js(js: &str) -> bool {
    !js.is_empty()
        && js
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.[]".contains(c))
}

pub(super) fn scan_block(plan: &Plan, block: &CfgBlock, f: &mut CfgFlags) {
    if block.aborted {
        f.pure_noop_action = false;
        f.has_ordered = true;
        f.has_refusable = true;
    }
    for stmt in &block.stmts {
        scan_stmt(plan, stmt, f);
    }
    if let Some(expr) = &block.result {
        scan_expr(plan, expr, f);
    }
}

fn scan_stmt(plan: &Plan, stmt: &CfgStmt, f: &mut CfgFlags) {
    match &stmt.kind {
        CfgStmtKind::BindLocal(_, _, v) | CfgStmtKind::Pop(v) => scan_expr(plan, v, f),
        CfgStmtKind::DropLocal(_) => {}
        CfgStmtKind::StoreLocal(_, _, v) => {
            f.pure_noop_action = false;
            f.has_ordered = true;
            f.has_refusable = true;
            f.has_mutable_locals = true;
            scan_expr(plan, v, f);
        }
        CfgStmtKind::StoreSlot(id, v) => {
            f.pure_noop_action = false;
            if crate::active::numeric(plan, plan.slots[id.0 as usize].ty) {
                f.has_numeric_store = true;
            }
            scan_expr(plan, v, f);
        }
        CfgStmtKind::Send(_, _, args) => {
            f.pure_noop_action = false;
            args.iter().for_each(|a| scan_expr(plan, a, f));
        }
        CfgStmtKind::Command(name, args) => {
            f.pure_noop_action = false;
            if plan.str(*name) == "showModal" {
                f.has_show_modal = true;
            }
            args.iter().for_each(|a| scan_expr(plan, a, f));
        }
        CfgStmtKind::StoreSessionSlot(_, v) => {
            f.pure_noop_action = false;
            f.has_ordered = true;
            f.has_refusable = true;
            scan_expr(plan, v, f);
        }
        CfgStmtKind::Emit(_, args) => {
            f.pure_noop_action = false;
            f.has_ordered = true;
            f.has_refusable = true;
            args.iter().for_each(|a| scan_expr(plan, a, f));
        }
        CfgStmtKind::Refresh(_) => f.pure_noop_action = false,
        CfgStmtKind::If(c, t) => {
            f.pure_noop_action = false;
            scan_expr(plan, c, f);
            scan_block(plan, t, f);
        }
        CfgStmtKind::IfElse(c, t, e) => {
            f.pure_noop_action = false;
            scan_expr(plan, c, f);
            scan_block(plan, t, f);
            scan_block(plan, e, f);
        }
        CfgStmtKind::IfSome(s, _, sb, nb) => {
            f.pure_noop_action = false;
            f.has_ordered = true;
            f.has_refusable = true;
            scan_expr(plan, s, f);
            scan_block(plan, sb, f);
            if let Some(nb) = nb {
                scan_block(plan, nb, f);
            }
        }
    }
}

fn scan_expr(plan: &Plan, expr: &CfgExpr, f: &mut CfgFlags) {
    match &expr.kind {
        CfgExprKind::Number(_)
        | CfgExprKind::Int(_)
        | CfgExprKind::Bool(_)
        | CfgExprKind::Str(_)
        | CfgExprKind::Unit
        | CfgExprKind::LoadLocal(..) => {}
        CfgExprKind::None
        | CfgExprKind::LoadSlot(_)
        | CfgExprKind::LoadSessionSlot(_)
        | CfgExprKind::LoadResource(_)
        | CfgExprKind::LoadResourceCurrent(_)
        | CfgExprKind::LoadParam(_)
        | CfgExprKind::LoadItem(_)
        | CfgExprKind::LoadIndex(_)
        | CfgExprKind::LoadBound(_)
        | CfgExprKind::ResourceStatus(..)
        | CfgExprKind::ResourcePhase(..)
        | CfgExprKind::MutationStatus(..)
        | CfgExprKind::MutationPhase(..)
        | CfgExprKind::CollectionStatus(_)
        | CfgExprKind::LoadEnv(_)
        | CfgExprKind::UnwrappedValue => f.pure_noop_action = false,
        CfgExprKind::MutationPhaseKeyed(_, _, k) => {
            f.pure_noop_action = false;
            scan_expr(plan, k, f);
        }
        CfgExprKind::StringScalarCompare(_, l, r) => {
            f.pure_noop_action = false;
            scan_expr(plan, l, f);
            scan_expr(plan, r, f);
        }
        CfgExprKind::LoadDerive(id) => {
            f.pure_noop_action = false;
            if crate::derive::read_may_refuse(plan, id.0) {
                f.has_ordered = true;
                f.has_refusable = true;
            }
        }
        CfgExprKind::CollectionWrite(_, a) => {
            f.pure_noop_action = false;
            f.has_ordered = true;
            f.has_refusable = true;
            scan_expr(plan, a, f);
        }
        CfgExprKind::Some(a) | CfgExprKind::Field(a, _) => {
            f.pure_noop_action = false;
            scan_expr(plan, a, f);
        }
        CfgExprKind::Unwrap(a) => {
            f.pure_noop_action = false;
            f.has_ordered = true;
            f.has_refusable = true;
            scan_expr(plan, a, f);
        }
        CfgExprKind::Unary(op, a) => {
            f.pure_noop_action = false;
            if *op == Opcode::I53Neg {
                f.has_ordered = true;
                f.has_refusable = true;
            }
            scan_expr(plan, a, f);
        }
        CfgExprKind::FloatToInt(_, a) => {
            f.pure_noop_action = false;
            f.has_ordered = true;
            f.has_refusable = true;
            scan_expr(plan, a, f);
        }
        CfgExprKind::Binary(op, l, r) => {
            f.pure_noop_action = false;
            if matches!(op, Opcode::Div | Opcode::Rem) {
                f.has_ordered = true;
            } else if matches!(
                op,
                Opcode::Concat
                    | Opcode::I53Add
                    | Opcode::I53Sub
                    | Opcode::I53Mul
                    | Opcode::I53Div
                    | Opcode::I53Rem
            ) {
                f.has_ordered = true;
                f.has_refusable = true;
            }
            scan_expr(plan, l, f);
            scan_expr(plan, r, f);
        }
        CfgExprKind::Record(_, items) => {
            f.pure_noop_action = false;
            items.iter().for_each(|it| scan_expr(plan, it, f));
        }
        CfgExprKind::List(items) => {
            f.pure_noop_action = false;
            if items.len() > 1 {
                f.has_ordered = true;
                f.has_refusable = true;
            }
            items.iter().for_each(|it| scan_expr(plan, it, f));
        }
        CfgExprKind::NativeProps(pairs) => {
            f.pure_noop_action = false;
            for (k, v) in pairs {
                scan_expr(plan, k, f);
                scan_expr(plan, v, f);
            }
        }
        CfgExprKind::Call(func, args) => {
            f.pure_noop_action = false;
            if *func == Stdlib::Join {
                f.has_join = true;
            }
            if super::super::call_can_refuse(*func) {
                f.has_ordered = true;
                f.has_refusable = true;
            }
            args.iter().for_each(|a| scan_expr(plan, a, f));
        }
        CfgExprKind::IfElse(c, t, e) => {
            f.pure_noop_action = false;
            scan_expr(plan, c, f);
            scan_block(plan, t, f);
            scan_block(plan, e, f);
        }
        CfgExprKind::IfSome(s, _, sb, nb) => {
            f.pure_noop_action = false;
            f.has_ordered = true;
            f.has_refusable = true;
            scan_expr(plan, s, f);
            scan_block(plan, sb, f);
            scan_block(plan, nb, f);
        }
        CfgExprKind::Let(_, _, v, b) => {
            scan_expr(plan, v, f);
            scan_block(plan, b, f);
        }
        CfgExprKind::Callback(_, list, _, _, b) => {
            f.pure_noop_action = false;
            scan_expr(plan, list, f);
            scan_block(plan, b, f);
        }
        CfgExprKind::WithTail(v, tail) => {
            if tail.iter().any(stmt_mutates_or_effects) {
                f.pure_noop_action = false;
                f.has_ordered = true;
                f.has_refusable = true;
            }
            scan_expr(plan, v, f);
            tail.iter().for_each(|s| scan_stmt(plan, s, f));
        }
    }
}

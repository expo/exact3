//! Pass 3b: Sequential-to-SSA turn lowering using Format-7 `StoreLocal`, `AbortTurn`,
//! and structured `returned: bool` (`LLP 1226.001`, `LLP 1228.001` D1).
//!
//! - Every state slot written in a sequential `def` body gets one mutable local slot
//!   initialized from `LoadSlot(s)` at handler entry (`StoreLocal` on writes, single
//!   final `StoreSlot` commit per modified slot at turn exit).
//! - Any `derive` read after one of its referenced state slots has been written in the
//!   same handler is re-synthesized inline against the current SSA locals so sequential
//!   source-order reads always see earlier writes!
//! - Early `return` sets a structured `returned: bool` local so subsequent statements
//!   are guarded cleanly while preserving one single canonical commit tail.

use crate::cst::{BinOp, SlateDiag, UnOp};
use crate::def_ir::{BinOperandKind, DefExpr, DefStmt};
use contract_hir_api::{Span, Ty};
use exact_plan::asm::Asm;
use exact_plan::{DerivesId, Opcode, SlotsId, StrId, TypesId};
use std::collections::{BTreeMap, BTreeSet};

/// Symbol/import lookup seam shared between root-only (`def_id == 0`) and PIC (`def_id >= 1`)
/// bytecode emission.
pub trait CodeSymbols {
    fn intern_str(&mut self, s: &str) -> StrId;
    fn intern_ty(&mut self, ty: &Ty) -> TypesId;
    fn slot_index(&self, name: &str) -> Option<u32>;
    fn derive_index(&self, name: &str) -> Option<u32>;
    fn derive_expr(&self, name: &str) -> Option<&DefExpr>;
    fn prop_derive_index(&self, name: &str) -> Option<u32>;
    fn param_index(&self, name: &str) -> Option<u16>;
    fn event_index(&self, _name: &str) -> Option<u16> {
        None
    }
    fn item_depth(&self, _name: &str) -> Option<u16> {
        None
    }
    fn index_depth(&self, _name: &str) -> Option<u16> {
        None
    }
    fn send_index(&self, name: &str) -> Option<(u32, String)>;
    fn record_write(&mut self, slot: u32);
}

/// Emit a pure expression body (derive, binding, guard, slot init, argument) in `Asm`,
/// failing closed with `E003` on unresolved identifiers, fields, or calls (`LLP 1231.001` D1).
pub fn emit_pure_expr<S: CodeSymbols>(
    expr: &DefExpr,
    syms: &mut S,
    locals: &BTreeMap<String, u16>,
    dirty_slots: &BTreeMap<String, u16>,
    asm: &mut Asm,
) -> Result<(), SlateDiag> {
    match expr {
        DefExpr::Int(n) => {
            asm.int(*n);
        }
        DefExpr::Float(f) => {
            let clean = if *f == 0.0 { 0.0 } else { *f };
            asm.number(clean);
        }
        DefExpr::Bool(b) => {
            asm.bool(*b);
        }
        DefExpr::Str(s) => {
            let sid = syms.intern_str(s);
            asm.str(sid);
        }
        DefExpr::Null => {
            asm.simple(Opcode::None);
        }
        DefExpr::Ident(name) => {
            if let Some(&loc) = locals.get(name) {
                asm.load_local(loc);
            } else if let Some(&loc) = dirty_slots.get(name) {
                asm.load_local(loc);
            } else if let Some(pidx) = syms.param_index(name) {
                asm.load_param(pidx);
            } else if let Some(depth) = syms.item_depth(name) {
                asm.load_item(depth);
            } else if let Some(depth) = syms.index_depth(name) {
                asm.load_index(depth);
            } else if let Some(slot) = syms.slot_index(name) {
                asm.load_slot(SlotsId(slot));
            } else if let Some(prop_drv) = syms.prop_derive_index(name) {
                asm.load_derive(DerivesId(prop_drv));
            } else if let Some(drv) = syms.derive_index(name) {
                // If any state slot is dirty in this handler, re-synthesize the derive
                // expression inline against the SSA locals so source-order reads see writes!
                if !dirty_slots.is_empty() {
                    if let Some(dexpr) = syms.derive_expr(name).cloned() {
                        return emit_pure_expr(&dexpr, syms, locals, dirty_slots, asm);
                    }
                }
                asm.load_derive(DerivesId(drv));
            } else {
                return Err(SlateDiag::new(
                    "E003",
                    format!("unresolved identifier `{name}` reached direct-PIC SSA emission"),
                    Span::default(),
                ));
            }
        }
        DefExpr::Interpolated(parts) => {
            if parts.is_empty() {
                let sid = syms.intern_str("");
                asm.str(sid);
                return Ok(());
            }
            for (i, p) in parts.iter().enumerate() {
                emit_pure_expr(p, syms, locals, dirty_slots, asm)?;
                if !matches!(p, DefExpr::Str(_)) {
                    asm.call(exact_plan::Stdlib::ToString);
                }
                if i > 0 {
                    asm.simple(Opcode::Concat);
                }
            }
        }
        DefExpr::Unary(op, inner, is_int) => {
            emit_pure_expr(inner, syms, locals, dirty_slots, asm)?;
            match op {
                UnOp::Neg => {
                    if *is_int {
                        asm.simple(Opcode::I53Neg);
                    } else {
                        asm.simple(Opcode::Neg);
                    }
                }
                UnOp::Not => {
                    asm.simple(Opcode::Not);
                }
            }
        }
        DefExpr::Binary(op, left, right, kind) => match op {
            BinOp::And => {
                let end = asm.label();
                let fal = asm.label();
                emit_pure_expr(left, syms, locals, dirty_slots, asm)?;
                asm.jump_if_false(fal);
                emit_pure_expr(right, syms, locals, dirty_slots, asm)?;
                asm.jump(end);
                asm.place(fal);
                asm.bool(false);
                asm.place(end);
            }
            BinOp::Or => {
                let end = asm.label();
                let rhs = asm.label();
                emit_pure_expr(left, syms, locals, dirty_slots, asm)?;
                asm.jump_if_false(rhs);
                asm.bool(true);
                asm.jump(end);
                asm.place(rhs);
                emit_pure_expr(right, syms, locals, dirty_slots, asm)?;
                asm.place(end);
            }
            _ => {
                emit_pure_expr(left, syms, locals, dirty_slots, asm)?;
                emit_pure_expr(right, syms, locals, dirty_slots, asm)?;
                let is_str =
                    *kind == BinOperandKind::Str || is_string_expr(left) || is_string_expr(right);
                let is_int = *kind == BinOperandKind::Int;
                match op {
                    BinOp::Add => {
                        if is_str {
                            asm.simple(Opcode::Concat);
                        } else if is_int {
                            asm.simple(Opcode::I53Add);
                        } else {
                            asm.simple(Opcode::Add);
                        }
                    }
                    BinOp::Sub => {
                        asm.simple(if is_int { Opcode::I53Sub } else { Opcode::Sub });
                    }
                    BinOp::Mul => {
                        asm.simple(if is_int { Opcode::I53Mul } else { Opcode::Mul });
                    }
                    BinOp::Div => {
                        asm.simple(if is_int { Opcode::I53Div } else { Opcode::Div });
                    }
                    BinOp::Rem => {
                        asm.simple(if is_int { Opcode::I53Rem } else { Opcode::Rem });
                    }
                    BinOp::Eq => {
                        asm.simple(Opcode::Eq);
                    }
                    BinOp::Ne => {
                        asm.simple(Opcode::Ne);
                    }
                    BinOp::Lt => {
                        if is_str {
                            asm.string_scalar_compare(0);
                        } else {
                            asm.simple(Opcode::Lt);
                        }
                    }
                    BinOp::Le => {
                        if is_str {
                            asm.string_scalar_compare(1);
                        } else {
                            asm.simple(Opcode::Le);
                        }
                    }
                    BinOp::Gt => {
                        if is_str {
                            asm.string_scalar_compare(2);
                        } else {
                            asm.simple(Opcode::Gt);
                        }
                    }
                    BinOp::Ge => {
                        if is_str {
                            asm.string_scalar_compare(3);
                        } else {
                            asm.simple(Opcode::Ge);
                        }
                    }
                    BinOp::And | BinOp::Or => unreachable!(),
                }
            }
        },
        DefExpr::Ternary(cond, yes, no) => {
            let else_lbl = asm.label();
            let end_lbl = asm.label();
            emit_pure_expr(cond, syms, locals, dirty_slots, asm)?;
            asm.jump_if_false(else_lbl);
            emit_pure_expr(yes, syms, locals, dirty_slots, asm)?;
            asm.jump(end_lbl);
            asm.place(else_lbl);
            emit_pure_expr(no, syms, locals, dirty_slots, asm)?;
            asm.place(end_lbl);
        }
        DefExpr::Field(base, field, ordinal) => {
            emit_pure_expr(base, syms, locals, dirty_slots, asm)?;
            match field.as_str() {
                "length" => {
                    asm.call(exact_plan::Stdlib::ListLength);
                }
                "scalars" => {
                    asm.call(exact_plan::Stdlib::Scalars);
                }
                "utf16Length" => {
                    asm.call(exact_plan::Stdlib::Utf16Length);
                }
                "utf8Bytes" => {
                    asm.call(exact_plan::Stdlib::Utf8Bytes);
                }
                _ => {
                    if let Some(ord) = ordinal {
                        asm.field(*ord);
                    } else {
                        return Err(SlateDiag::new(
                            "E003",
                            format!("unresolved field `.{field}` reached direct-PIC SSA emission"),
                            Span::default(),
                        ));
                    }
                }
            }
        }
        DefExpr::Call(name, args) => {
            for a in args {
                emit_pure_expr(a, syms, locals, dirty_slots, asm)?;
            }
            match name.as_str() {
                "IntToFloat" => {
                    asm.simple(Opcode::IntToFloat);
                }
                "truncToInt" => {
                    asm.float_to_int(0);
                }
                "floorToInt" => {
                    asm.float_to_int(1);
                }
                "roundToInt" => {
                    asm.float_to_int(2);
                }
                other => {
                    if let Some(f) = exact_plan::Stdlib::from_name(other) {
                        asm.call(f);
                        if f == exact_plan::Stdlib::IndexOf {
                            asm.float_to_int(0);
                        }
                    } else {
                        return Err(SlateDiag::new(
                            "E003",
                            format!(
                                "unsupported call `{other}(...)` reached direct-PIC SSA emission"
                            ),
                            Span::default(),
                        ));
                    }
                }
            }
        }
        DefExpr::List(items) => {
            for it in items {
                emit_pure_expr(it, syms, locals, dirty_slots, asm)?;
            }
            asm.list(items.len() as u32);
        }
        DefExpr::Record(fields, ty) => {
            for (_, v) in fields {
                emit_pure_expr(v, syms, locals, dirty_slots, asm)?;
            }
            let ty_id = syms.intern_ty(ty);
            asm.record(ty_id);
        }
    }
    Ok(())
}

fn is_string_expr(e: &DefExpr) -> bool {
    matches!(e, DefExpr::Str(_) | DefExpr::Interpolated(_))
}

fn is_direct_store_body<S: CodeSymbols>(stmts: &[DefStmt], syms: &S) -> bool {
    let mut written = BTreeSet::<&str>::new();
    let mut lets = BTreeSet::<&str>::new();
    for s in stmts {
        match s {
            DefStmt::Let(name, expr) => {
                if !written.is_empty()
                    && expr_reads_written(expr, &written, &lets, syms, &mut BTreeSet::new())
                {
                    return false;
                }
                lets.insert(name.as_str());
            }
            DefStmt::Assign(target, expr) => {
                if written.contains(target.as_str()) || lets.contains(target.as_str()) {
                    return false;
                }
                if !written.is_empty()
                    && expr_reads_written(expr, &written, &lets, syms, &mut BTreeSet::new())
                {
                    return false;
                }
                written.insert(target.as_str());
            }
            _ => return false,
        }
    }
    true
}

fn expr_reads_written<S: CodeSymbols>(
    expr: &DefExpr,
    written: &BTreeSet<&str>,
    lets: &BTreeSet<&str>,
    syms: &S,
    visiting: &mut BTreeSet<String>,
) -> bool {
    match expr {
        DefExpr::Ident(name) => {
            if lets.contains(name.as_str()) {
                return false;
            }
            if written.contains(name.as_str()) {
                return true;
            }
            if let Some(dexpr) = syms.derive_expr(name) {
                if visiting.insert(name.clone()) {
                    let hit = expr_reads_written(dexpr, written, lets, syms, visiting);
                    visiting.remove(name);
                    return hit;
                }
                return true;
            }
            false
        }
        DefExpr::Interpolated(parts) | DefExpr::List(parts) => parts
            .iter()
            .any(|p| expr_reads_written(p, written, lets, syms, visiting)),
        DefExpr::Unary(_, e, _) | DefExpr::Field(e, _, _) => {
            expr_reads_written(e, written, lets, syms, visiting)
        }
        DefExpr::Binary(_, l, r, _) => {
            expr_reads_written(l, written, lets, syms, visiting)
                || expr_reads_written(r, written, lets, syms, visiting)
        }
        DefExpr::Ternary(c, y, n) => {
            expr_reads_written(c, written, lets, syms, visiting)
                || expr_reads_written(y, written, lets, syms, visiting)
                || expr_reads_written(n, written, lets, syms, visiting)
        }
        DefExpr::Call(_, args) => args
            .iter()
            .any(|a| expr_reads_written(a, written, lets, syms, visiting)),
        DefExpr::Record(fields, _) => fields
            .iter()
            .any(|(_, e)| expr_reads_written(e, written, lets, syms, visiting)),
        DefExpr::Int(_)
        | DefExpr::Float(_)
        | DefExpr::Bool(_)
        | DefExpr::Str(_)
        | DefExpr::Null => false,
    }
}

/// Emit a sequential `def` handler body using direct `StoreSlot` when statements
/// have no intra-turn data hazards, or SSA `StoreLocal` slots + structured
/// `returned: bool` + ONE final `StoreSlot` commit per modified slot (`LLP 1228.001` D1).
pub fn emit_handler_body<S: CodeSymbols>(
    stmts: &[DefStmt],
    syms: &mut S,
) -> Result<Asm, SlateDiag> {
    let mut asm = Asm::new();
    if is_direct_store_body(stmts, syms) {
        let empty = BTreeMap::new();
        let mut locals = BTreeMap::<String, u16>::new();
        let mut n_locals: u16 = 0;
        for stmt in stmts {
            match stmt {
                DefStmt::Let(name, expr) => {
                    emit_pure_expr(expr, syms, &locals, &empty, &mut asm)?;
                    asm.bind_local();
                    locals.insert(name.clone(), n_locals);
                    n_locals += 1;
                }
                DefStmt::Assign(target, expr) => {
                    emit_pure_expr(expr, syms, &locals, &empty, &mut asm)?;
                    if let Some(slot_id) = syms.slot_index(target) {
                        syms.record_write(slot_id);
                        asm.store_slot(SlotsId(slot_id));
                    } else {
                        return Err(SlateDiag::new(
                            "E003",
                            format!(
                                "assignment to unknown target `{target}` in direct-PIC handler"
                            ),
                            Span::default(),
                        ));
                    }
                }
                _ => unreachable!(),
            }
        }
        for _ in 0..n_locals {
            asm.drop_local();
        }
        asm.simple(Opcode::Unit);
        return Ok(asm);
    }

    let mut written_slots = BTreeSet::<String>::new();
    let mut has_return = false;
    collect_stmt_effects(stmts, &mut written_slots, &mut has_return);

    let mut next_local: u16 = 0;
    let mut slot_locals = BTreeMap::<String, u16>::new();
    let mut slot_order = Vec::<(String, u32, u16)>::new();

    // Step 1: Allocate one mutable SSA local per state slot written in this handler,
    // initialized from `LoadSlot(s)` at handler entry (`LLP 1228.001` D1).
    for sname in &written_slots {
        if let Some(slot_id) = syms.slot_index(sname) {
            asm.load_slot(SlotsId(slot_id));
            asm.bind_local();
            let loc = next_local;
            next_local += 1;
            slot_locals.insert(sname.clone(), loc);
            slot_order.push((sname.clone(), slot_id, loc));
            syms.record_write(slot_id);
        }
    }

    // Optional structured `returned: bool` local for early `return` (`LLP 1228.001` D1).
    let ret_local = if has_return {
        asm.bool(false);
        asm.bind_local();
        let loc = next_local;
        next_local += 1;
        Some(loc)
    } else {
        None
    };

    let mut user_locals = BTreeMap::<String, u16>::new();
    let mut dirty = BTreeMap::<String, u16>::new();
    let mut active_locals = next_local;

    emit_stmt_seq(
        stmts,
        syms,
        &slot_locals,
        ret_local,
        &mut user_locals,
        &mut dirty,
        &mut active_locals,
        &mut asm,
    )?;

    // Step 2: Single final atomic `StoreSlot` commit per modified slot (`LLP 1228.001` D1)!
    for (_, slot_id, loc) in &slot_order {
        asm.load_local(*loc);
        asm.store_slot(SlotsId(*slot_id));
    }

    // Pop all locals cleanly before `Return`.
    for _ in 0..active_locals {
        asm.drop_local();
    }
    asm.simple(Opcode::Unit);
    Ok(asm)
}

#[allow(clippy::too_many_arguments)]
fn emit_stmt_seq<S: CodeSymbols>(
    stmts: &[DefStmt],
    syms: &mut S,
    slot_locals: &BTreeMap<String, u16>,
    ret_local: Option<u16>,
    user_locals: &mut BTreeMap<String, u16>,
    dirty: &mut BTreeMap<String, u16>,
    active_locals: &mut u16,
    asm: &mut Asm,
) -> Result<(), SlateDiag> {
    for stmt in stmts {
        let skip_lbl = ret_local.map(|rl| {
            let lbl = asm.label();
            asm.load_local(rl);
            asm.simple(Opcode::Not);
            asm.jump_if_false(lbl);
            lbl
        });

        match stmt {
            DefStmt::Let(name, expr) => {
                emit_pure_expr(expr, syms, user_locals, dirty, asm)?;
                asm.bind_local();
                let loc = *active_locals;
                *active_locals += 1;
                user_locals.insert(name.clone(), loc);
            }
            DefStmt::Assign(target, expr) => {
                emit_pure_expr(expr, syms, user_locals, dirty, asm)?;
                if let Some(&loc) = slot_locals.get(target) {
                    asm.store_local(loc);
                    dirty.insert(target.clone(), loc);
                } else if let Some(&loc) = user_locals.get(target) {
                    asm.store_local(loc);
                } else {
                    return Err(SlateDiag::new(
                        "E003",
                        format!("assignment to unknown target `{target}` in direct-PIC handler"),
                        Span::default(),
                    ));
                }
            }
            DefStmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let else_lbl = asm.label();
                let end_lbl = asm.label();
                emit_pure_expr(cond, syms, user_locals, dirty, asm)?;
                asm.jump_if_false(else_lbl);

                let before_then = *active_locals;
                let mut then_locals = user_locals.clone();
                let mut then_dirty = dirty.clone();
                emit_stmt_seq(
                    then_body,
                    syms,
                    slot_locals,
                    ret_local,
                    &mut then_locals,
                    &mut then_dirty,
                    active_locals,
                    asm,
                )?;
                while *active_locals > before_then {
                    asm.drop_local();
                    *active_locals -= 1;
                }
                asm.jump(end_lbl);

                asm.place(else_lbl);
                let before_else = *active_locals;
                let mut else_locals = user_locals.clone();
                let mut else_dirty = dirty.clone();
                emit_stmt_seq(
                    else_body,
                    syms,
                    slot_locals,
                    ret_local,
                    &mut else_locals,
                    &mut else_dirty,
                    active_locals,
                    asm,
                )?;
                while *active_locals > before_else {
                    asm.drop_local();
                    *active_locals -= 1;
                }
                asm.place(end_lbl);

                // Merge dirty slot set across branches so post-join derive reads stay fresh!
                dirty.extend(then_dirty);
                dirty.extend(else_dirty);
            }
            DefStmt::IfLet {
                name,
                expr,
                then_body,
                else_body,
            } => {
                let else_lbl = asm.label();
                let end_lbl = asm.label();
                emit_pure_expr(expr, syms, user_locals, dirty, asm)?;
                asm.jump_if_none(else_lbl);
                asm.bind_local();
                let bound_loc = *active_locals;
                *active_locals += 1;

                let before_then = *active_locals;
                let mut then_locals = user_locals.clone();
                then_locals.insert(name.clone(), bound_loc);
                let mut then_dirty = dirty.clone();
                emit_stmt_seq(
                    then_body,
                    syms,
                    slot_locals,
                    ret_local,
                    &mut then_locals,
                    &mut then_dirty,
                    active_locals,
                    asm,
                )?;
                while *active_locals > before_then {
                    asm.drop_local();
                    *active_locals -= 1;
                }
                asm.drop_local();
                *active_locals -= 1;
                asm.jump(end_lbl);

                asm.place(else_lbl);
                let before_else = *active_locals;
                let mut else_locals = user_locals.clone();
                let mut else_dirty = dirty.clone();
                emit_stmt_seq(
                    else_body,
                    syms,
                    slot_locals,
                    ret_local,
                    &mut else_locals,
                    &mut else_dirty,
                    active_locals,
                    asm,
                )?;
                while *active_locals > before_else {
                    asm.drop_local();
                    *active_locals -= 1;
                }
                asm.place(end_lbl);
                dirty.extend(then_dirty);
                dirty.extend(else_dirty);
            }
            DefStmt::Return(_) => {
                if let Some(rl) = ret_local {
                    asm.bool(true);
                    asm.store_local(rl);
                }
            }
            DefStmt::Abort => {
                asm.abort_turn();
            }
            DefStmt::Send(slot, args) => {
                if let Some((mut_id, source)) = syms.send_index(slot) {
                    for a in args {
                        emit_pure_expr(a, syms, user_locals, dirty, asm)?;
                    }
                    let src_id = syms.intern_str(&source);
                    asm.send(exact_plan::MutationsId(mut_id), src_id, args.len() as u16);
                }
            }
            DefStmt::Focus(anchor) => {
                let arg = syms.intern_str(anchor);
                asm.str(arg);
                let cmd = syms.intern_str("focus");
                asm.command(cmd, 1);
            }
            DefStmt::Emit(event, args) => {
                if let Some(ev_idx) = syms.event_index(event) {
                    for a in args {
                        emit_pure_expr(a, syms, user_locals, dirty, asm)?;
                    }
                    asm.emit_event(ev_idx, args.len() as u8);
                }
            }
        }

        if let Some(lbl) = skip_lbl {
            asm.place(lbl);
        }
    }
    Ok(())
}

fn collect_stmt_effects(stmts: &[DefStmt], written: &mut BTreeSet<String>, has_return: &mut bool) {
    for s in stmts {
        match s {
            DefStmt::Assign(target, _) => {
                written.insert(target.clone());
            }
            DefStmt::If {
                then_body,
                else_body,
                ..
            }
            | DefStmt::IfLet {
                then_body,
                else_body,
                ..
            } => {
                collect_stmt_effects(then_body, written, has_return);
                collect_stmt_effects(else_body, written, has_return);
            }
            DefStmt::Return(_) => {
                *has_return = true;
            }
            DefStmt::Let(..)
            | DefStmt::Send(..)
            | DefStmt::Emit(..)
            | DefStmt::Focus(..)
            | DefStmt::Abort => {}
        }
    }
}

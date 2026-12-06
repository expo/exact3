//! Lowering for Contract vNext Slice 2B operations (`LLP 1217.000` D5):
//! `Opcode::Fold` (`.reduce`), `Opcode::ParseJson` (`parseJson<T>`), and
//! deterministic insertion-order finite `Map<K, V>` & `Set<T>`.

use crate::expr;
use crate::{err, next_local, LowerError, Lowerer};
use contract_syntax::{Expr, Span, TypeExpr};
use contract_types::{Ref, Scope, Ty};
use exact_plan::asm::Asm;
use exact_plan::{Opcode, Stdlib};

/// Lower `xs.reduce(init, (acc, x[, i]) => body)` to `Opcode::Fold`.
pub(crate) fn compile_reduce(
    l: &mut Lowerer<'_>,
    asm: &mut Asm,
    args: &[Expr],
    span: Span,
    scope: &Scope,
    locals: &mut u16,
) -> Result<Ty, LowerError> {
    let [list_expr, init_expr, cb_expr] = args else {
        return err(
            "lower-arity",
            "`reduce` takes (list, init, (acc, item[, index]) => body)",
            span,
        );
    };
    let Expr::Arrow {
        params,
        body,
        span: cb_span,
        ..
    } = cb_expr
    else {
        return err(
            "lower-arrow-position",
            "`reduce` callback must be an arrow function",
            cb_expr.span(),
        );
    };
    let list_ty = expr::compile(l, asm, list_expr, scope, locals)?;
    let item_ty = match list_ty {
        Ty::List(t) | Ty::BoundedList(t, _) => *t,
        _ => Ty::Unknown,
    };
    let init_ty = expr::compile(l, asm, init_expr, scope, locals)?;
    let end = asm.label();
    asm.each_item(Opcode::Fold, end);
    let acc_local = next_local(locals, *cb_span)?;
    let item_local = next_local(locals, *cb_span)?;
    let idx_local = next_local(locals, *cb_span)?;
    let mut inner = scope.clone();
    let mut frame = Vec::with_capacity(params.len());
    if let Some(p0) = params.first() {
        frame.push((
            p0.clone(),
            Ref::Local(u32::from(acc_local)),
            init_ty.clone(),
        ));
    }
    if let Some(p1) = params.get(1) {
        frame.push((p1.clone(), Ref::Local(u32::from(item_local)), item_ty));
    }
    if let Some(p2) = params.get(2) {
        frame.push((p2.clone(), Ref::Local(u32::from(idx_local)), Ty::Number));
    }
    inner.push(frame);
    let body_ty = expr::compile(l, asm, body, &inner, locals)?;
    let out_ty = init_ty.unify(&body_ty).unwrap_or(init_ty);
    crate::tagged_enums::coerce_id(asm, &body_ty, &out_ty);
    *locals -= 3;
    asm.place(end);
    Ok(out_ty)
}

/// Lower `parseJson<T>(text)` to `Opcode::ParseJson(TypesId)`.
pub(crate) fn compile_parse_json(
    l: &mut Lowerer<'_>,
    asm: &mut Asm,
    args: &[Expr],
    span: Span,
    scope: &Scope,
    locals: &mut u16,
) -> Result<Ty, LowerError> {
    let [text_expr, Expr::Typed(_, TypeExpr::Option(target_ast, _), _)] = args else {
        return err("lower-arity", "`parseJson<T>(text)` takes one string", span);
    };
    let _ = expr::compile(l, asm, text_expr, scope, locals)?;
    let target = l.types.shapes.resolve(target_ast).map_err(|e| LowerError {
        id: e.id,
        message: e.message,
        span: e.span,
    })?;
    let tid = l.ty_id(&target)?;
    asm.parse_json(tid);
    Ok(Ty::Option(Box::new(target)))
}

/// Lower `Map.empty()`, `Set.empty()`, `Map.from(entries)`, `Set.from(items)`.
pub(crate) fn compile_coll_ctor(
    l: &mut Lowerer<'_>,
    asm: &mut Asm,
    name: &str,
    args: &[Expr],
    span: Span,
    scope: &Scope,
    locals: &mut u16,
) -> Result<Ty, LowerError> {
    match name {
        contract_syntax::MAP_EMPTY_CALL => {
            asm.list(0);
            Ok(Ty::Map(Box::new(Ty::Unknown), Box::new(Ty::Unknown)))
        }
        contract_syntax::SET_EMPTY_CALL => {
            asm.list(0);
            Ok(Ty::Set(Box::new(Ty::Unknown)))
        }
        contract_syntax::SET_FROM_CALL => {
            let [list_expr] = args else {
                return err("lower-arity", "`Set.from(list)` takes one list", span);
            };
            let t = expr::compile(l, asm, list_expr, scope, locals)?;
            let elem = match t {
                Ty::List(e) | Ty::BoundedList(e, _) => *e,
                _ => Ty::Unknown,
            };
            // Deduplicate preserving first-seen insertion order via Fold.
            asm.list(0);
            let end = asm.label();
            asm.each_item(Opcode::Fold, end);
            let acc_l = next_local(locals, span)?;
            let item_l = next_local(locals, span)?;
            let _idx_l = next_local(locals, span)?;
            asm.load_local(acc_l);
            asm.load_local(item_l);
            asm.call(Stdlib::Includes);
            let add_lbl = asm.label();
            let done_lbl = asm.label();
            asm.jump_if_false(add_lbl);
            asm.load_local(acc_l);
            asm.jump(done_lbl);
            asm.place(add_lbl);
            asm.load_local(acc_l);
            asm.load_local(item_l);
            asm.list(1);
            asm.call(Stdlib::Concat);
            asm.place(done_lbl);
            *locals -= 3;
            asm.place(end);
            Ok(Ty::Set(Box::new(elem)))
        }
        contract_syntax::MAP_FROM_CALL => {
            let [list_expr] = args else {
                return err("lower-arity", "`Map.from(entries)` takes one list", span);
            };
            let t = expr::compile(l, asm, list_expr, scope, locals)?;
            let (kt, vt, key_idx, val_idx) = match t {
                Ty::List(e) | Ty::BoundedList(e, _) => match *e {
                    Ty::MapEntry(k, v) => (*k, *v, 0u16, 1u16),
                    Ty::Record(ref shape) => {
                        let (ki, k) = l
                            .types
                            .shapes
                            .field(shape, "key")
                            .expect("checked key field");
                        let (vi, v) = l
                            .types
                            .shapes
                            .field(shape, "value")
                            .expect("checked value field");
                        (k.clone(), v.clone(), ki as u16, vi as u16)
                    }
                    _ => (Ty::Unknown, Ty::Unknown, 0, 1),
                },
                _ => (Ty::Unknown, Ty::Unknown, 0, 1),
            };
            let entry_ty_id = l.ty_id(&Ty::MapEntry(Box::new(kt.clone()), Box::new(vt.clone())))?;
            // Fold entries into insertion-order map, updating in place on duplicate key.
            asm.list(0);
            let end = asm.label();
            asm.each_item(Opcode::Fold, end);
            let acc_l = next_local(locals, span)?;
            let item_l = next_local(locals, span)?;
            let _idx_l = next_local(locals, span)?;
            asm.load_local(item_l);
            asm.field(key_idx);
            asm.bind_local();
            let k_l = next_local(locals, span)?;
            asm.load_local(item_l);
            asm.field(val_idx);
            asm.bind_local();
            let v_l = next_local(locals, span)?;
            emit_map_set(asm, acc_l, k_l, v_l, entry_ty_id, span, locals)?;
            *locals -= 2;
            asm.drop_local();
            asm.drop_local();
            *locals -= 3;
            asm.place(end);
            Ok(Ty::Map(Box::new(kt), Box::new(vt)))
        }
        _ => unreachable!(),
    }
}

/// Emit `acc.set(k, v)` using already-bound locals `map_l`, `key_l`, `val_l`, leaving the
/// updated insertion-order entry list on the operand stack.
fn emit_map_set(
    asm: &mut Asm,
    map_l: u16,
    key_l: u16,
    val_l: u16,
    entry_ty_id: exact_plan::TypesId,
    span: Span,
    locals: &mut u16,
) -> Result<(), LowerError> {
    // Check if key exists in map_l using Fold(false, acc || item.key == k).
    asm.load_local(map_l);
    asm.bool(false);
    let has_end = asm.label();
    asm.each_item(Opcode::Fold, has_end);
    let h_acc = next_local(locals, span)?;
    let h_item = next_local(locals, span)?;
    let _h_idx = next_local(locals, span)?;
    let already_true = asm.label();
    let check_done = asm.label();
    asm.load_local(h_acc);
    asm.jump_if_false(already_true);
    asm.bool(true);
    asm.jump(check_done);
    asm.place(already_true);
    asm.load_local(h_item);
    asm.field(0);
    asm.load_local(key_l);
    asm.simple(Opcode::Eq);
    asm.place(check_done);
    *locals -= 3;
    asm.place(has_end);

    let append_lbl = asm.label();
    let set_done = asm.label();
    asm.jump_if_false(append_lbl);
    // Replace existing entry in-place via Map (preserves exact insertion order).
    asm.load_local(map_l);
    let map_end = asm.label();
    asm.each_item(Opcode::Map, map_end);
    let m_item = next_local(locals, span)?;
    let _m_idx = next_local(locals, span)?;
    asm.load_local(m_item);
    asm.field(0);
    asm.load_local(key_l);
    asm.simple(Opcode::Eq);
    let keep_old = asm.label();
    let item_done = asm.label();
    asm.jump_if_false(keep_old);
    asm.load_local(key_l);
    asm.load_local(val_l);
    asm.record(entry_ty_id);
    asm.jump(item_done);
    asm.place(keep_old);
    asm.load_local(m_item);
    asm.place(item_done);
    *locals -= 2;
    asm.place(map_end);
    asm.jump(set_done);

    // Key absent: append new entry at end.
    asm.place(append_lbl);
    asm.load_local(map_l);
    asm.load_local(key_l);
    asm.load_local(val_l);
    asm.record(entry_ty_id);
    asm.list(1);
    asm.call(Stdlib::Concat);
    asm.place(set_done);
    Ok(())
}

/// Lower `Map<K, V>` and `Set<T>` methods (`@coll.*`).
pub(crate) fn compile_coll_method(
    l: &mut Lowerer<'_>,
    asm: &mut Asm,
    method: &str,
    args: &[Expr],
    span: Span,
    scope: &Scope,
    locals: &mut u16,
) -> Result<Ty, LowerError> {
    let Some((recv, rest)) = args.split_first() else {
        return err(
            "lower-arity",
            format!("`.{method}()` needs a receiver"),
            span,
        );
    };
    let recv_ty = expr::compile(l, asm, recv, scope, locals)?;
    match (recv_ty, method) {
        (Ty::Map(k, v), "get") => {
            let kt = expr::compile(l, asm, &rest[0], scope, locals)?;
            crate::tagged_enums::coerce_id(asm, &kt, &k);
            asm.bind_local();
            let k_l = next_local(locals, span)?;
            // Fold over map starting with none: if item.0 == k { some(item.1) } else { acc }
            asm.simple(Opcode::None);
            let end = asm.label();
            asm.each_item(Opcode::Fold, end);
            let acc_l = next_local(locals, span)?;
            let item_l = next_local(locals, span)?;
            let _idx_l = next_local(locals, span)?;
            asm.load_local(item_l);
            asm.field(0);
            asm.load_local(k_l);
            asm.simple(Opcode::Eq);
            let miss = asm.label();
            let done = asm.label();
            asm.jump_if_false(miss);
            asm.load_local(item_l);
            asm.field(1);
            asm.simple(Opcode::Some);
            asm.jump(done);
            asm.place(miss);
            asm.load_local(acc_l);
            asm.place(done);
            *locals -= 3;
            asm.place(end);
            *locals -= 1;
            asm.drop_local();
            Ok(Ty::Option(v))
        }
        (Ty::Map(k, _), "has") => {
            let kt = expr::compile(l, asm, &rest[0], scope, locals)?;
            crate::tagged_enums::coerce_id(asm, &kt, &k);
            asm.bind_local();
            let k_l = next_local(locals, span)?;
            asm.bool(false);
            let end = asm.label();
            asm.each_item(Opcode::Fold, end);
            let acc_l = next_local(locals, span)?;
            let item_l = next_local(locals, span)?;
            let _idx_l = next_local(locals, span)?;
            let check = asm.label();
            let done = asm.label();
            asm.load_local(acc_l);
            asm.jump_if_false(check);
            asm.bool(true);
            asm.jump(done);
            asm.place(check);
            asm.load_local(item_l);
            asm.field(0);
            asm.load_local(k_l);
            asm.simple(Opcode::Eq);
            asm.place(done);
            *locals -= 3;
            asm.place(end);
            *locals -= 1;
            asm.drop_local();
            Ok(Ty::Bool)
        }
        (Ty::Map(k, v), "set") => {
            asm.bind_local();
            let map_l = next_local(locals, span)?;
            let kt = expr::compile(l, asm, &rest[0], scope, locals)?;
            let uk = k.unify(&kt).unwrap_or(*k);
            crate::tagged_enums::coerce_id(asm, &kt, &uk);
            asm.bind_local();
            let key_l = next_local(locals, span)?;
            let vt = expr::compile(l, asm, &rest[1], scope, locals)?;
            let uv = v.unify(&vt).unwrap_or(*v);
            crate::tagged_enums::coerce_id(asm, &vt, &uv);
            asm.bind_local();
            let val_l = next_local(locals, span)?;
            let entry_ty_id = l.ty_id(&Ty::MapEntry(Box::new(uk.clone()), Box::new(uv.clone())))?;
            emit_map_set(asm, map_l, key_l, val_l, entry_ty_id, span, locals)?;
            *locals -= 3;
            asm.drop_local();
            asm.drop_local();
            asm.drop_local();
            Ok(Ty::Map(Box::new(uk), Box::new(uv)))
        }
        (Ty::Map(k, v), "delete") => {
            let kt = expr::compile(l, asm, &rest[0], scope, locals)?;
            crate::tagged_enums::coerce_id(asm, &kt, &k);
            asm.bind_local();
            let k_l = next_local(locals, span)?;
            let end = asm.label();
            asm.each_item(Opcode::Filter, end);
            let item_l = next_local(locals, span)?;
            let _idx_l = next_local(locals, span)?;
            asm.load_local(item_l);
            asm.field(0);
            asm.load_local(k_l);
            asm.simple(Opcode::Ne);
            *locals -= 2;
            asm.place(end);
            *locals -= 1;
            asm.drop_local();
            Ok(Ty::Map(k, v))
        }
        (Ty::Map(k, _), "keys") => {
            let end = asm.label();
            asm.each_item(Opcode::Map, end);
            let item_l = next_local(locals, span)?;
            let _idx_l = next_local(locals, span)?;
            asm.load_local(item_l);
            asm.field(0);
            *locals -= 2;
            asm.place(end);
            Ok(Ty::List(k))
        }
        (Ty::Map(_, v), "values") => {
            let end = asm.label();
            asm.each_item(Opcode::Map, end);
            let item_l = next_local(locals, span)?;
            let _idx_l = next_local(locals, span)?;
            asm.load_local(item_l);
            asm.field(1);
            *locals -= 2;
            asm.place(end);
            Ok(Ty::List(v))
        }
        (Ty::Map(k, v), "entries") => Ok(Ty::List(Box::new(Ty::MapEntry(k, v)))),
        (Ty::Set(elem), "has") => {
            let vt = expr::compile(l, asm, &rest[0], scope, locals)?;
            crate::tagged_enums::coerce_id(asm, &vt, &elem);
            asm.call(Stdlib::Includes);
            Ok(Ty::Bool)
        }
        (Ty::Set(elem), "add") => {
            asm.bind_local();
            let set_l = next_local(locals, span)?;
            let vt = expr::compile(l, asm, &rest[0], scope, locals)?;
            let ue = elem.unify(&vt).unwrap_or(*elem);
            crate::tagged_enums::coerce_id(asm, &vt, &ue);
            asm.bind_local();
            let val_l = next_local(locals, span)?;
            asm.load_local(set_l);
            asm.load_local(val_l);
            asm.call(Stdlib::Includes);
            let append = asm.label();
            let done = asm.label();
            asm.jump_if_false(append);
            asm.load_local(set_l);
            asm.jump(done);
            asm.place(append);
            asm.load_local(set_l);
            asm.load_local(val_l);
            asm.list(1);
            asm.call(Stdlib::Concat);
            asm.place(done);
            *locals -= 2;
            asm.drop_local();
            asm.drop_local();
            Ok(Ty::Set(Box::new(ue)))
        }
        (Ty::Set(elem), "delete") => {
            let vt = expr::compile(l, asm, &rest[0], scope, locals)?;
            crate::tagged_enums::coerce_id(asm, &vt, &elem);
            asm.bind_local();
            let val_l = next_local(locals, span)?;
            let end = asm.label();
            asm.each_item(Opcode::Filter, end);
            let item_l = next_local(locals, span)?;
            let _idx_l = next_local(locals, span)?;
            asm.load_local(item_l);
            asm.load_local(val_l);
            asm.simple(Opcode::Ne);
            *locals -= 2;
            asm.place(end);
            *locals -= 1;
            asm.drop_local();
            Ok(Ty::Set(elem))
        }
        (Ty::Set(elem), "values") => Ok(Ty::List(elem)),
        (other, _) => err(
            "lower-method",
            format!("`{other}` has no method `.{method}(…)`"),
            span,
        ),
    }
}

/// Lower `x is Ok | Idle | Cancelled` (`@isOk` / `@isIdle` / `@isCancelled`) (`LLP 1217.000` D4).
pub(crate) fn compile_lifecycle_predicate(
    l: &mut Lowerer<'_>,
    asm: &mut Asm,
    name: &str,
    args: &[Expr],
    span: Span,
    scope: &Scope,
) -> Result<Ty, LowerError> {
    let [Expr::Ident(target, _)] = args else {
        return err(
            "lower-lifecycle",
            "lifecycle state predicate takes one resource or mutation",
            span,
        );
    };
    let is_ok = name == contract_syntax::IS_OK_CALL;
    match scope.lookup(target) {
        Some((Ref::Resource(i), _)) => {
            if is_ok {
                let r = l.resources[i as usize];
                let nope = asm.label();
                let done = asm.label();
                asm.pending_resource(r);
                asm.simple(Opcode::Not);
                asm.jump_if_false(nope);
                asm.failed_resource(r);
                asm.simple(Opcode::Not);
                asm.jump(done);
                asm.place(nope);
                asm.bool(false);
                asm.place(done);
            } else {
                asm.bool(false);
            }
            Ok(Ty::Bool)
        }
        Some((Ref::Mutation(i), _)) => {
            let m = l.mutations[i as usize];
            let slot = l.mutation_slots[i as usize];
            let nope = asm.label();
            let is_none = asm.label();
            let done = asm.label();
            asm.pending_mutation(m);
            asm.simple(Opcode::Not);
            asm.jump_if_false(nope);
            asm.failed_mutation(m);
            asm.simple(Opcode::Not);
            asm.jump_if_false(nope);
            asm.load_slot(slot);
            asm.jump_if_none(is_none);
            asm.simple(Opcode::Pop);
            asm.bool(is_ok);
            asm.jump(done);
            asm.place(is_none);
            asm.simple(Opcode::Pop);
            asm.bool(!is_ok);
            asm.jump(done);
            asm.place(nope);
            asm.bool(false);
            asm.place(done);
            Ok(Ty::Bool)
        }
        _ => err(
            "lower-lifecycle",
            format!("`{target}` is not a resource or mutation"),
            span,
        ),
    }
}

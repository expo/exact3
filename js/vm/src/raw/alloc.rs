//! Out-of-line safe fast-path handlers for allocation, construction, and
//! high-frequency property/element operations called from `raw::dispatch`.
//!
//! Keeping these helpers `#[inline(never)]` preserves register allocation and
//! L1 instruction-cache locality inside `run_current_raw` while avoiding the
//! full dispatch-loop exit/re-entry path.

use crate::{
    arrays, call, counts, dispatch, functions, heap, ic, shape,
    verify::{Body, Literal, Program},
    ElementKind, HandleKind as K, JsValue as V, Realm, Run,
};
use exact_js_vm_api::bytecode::Op;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FastOpOutcome {
    Miss,
    Done,
    DoneAllocated,
    JumpAllocated(u32),
}

#[inline(never)]
pub(super) fn try_fast_ctor_return(
    realm: &mut Realm,
    boundary: usize,
    ret_val: V,
) -> Option<(u32, usize, V, usize, usize)> {
    let depth = realm.frames.len();
    if depth <= boundary + 1
        || realm.special_return()
        || realm.resumptions.last().is_some_and(|&(d, _)| d == depth)
        || !realm.constructors.last().is_some_and(|c| c.depth == depth)
    {
        return None;
    }
    let c = realm.constructors.pop().unwrap();
    realm.aux_charge -= 24;
    let ret = if ret_val.is_object() {
        ret_val
    } else {
        c.receiver
    };
    let popped = realm.frames.pop().unwrap();
    let (pbase, ptop) = (popped.base(), popped.top as usize);
    realm.regs.truncate(ptop);
    if pbase < ptop && !realm.seeded(counts::Seed::StaleCallArgument) {
        realm.regs[pbase..ptop].fill(V::UNDEFINED);
    }
    let caller = realm.frames.last().unwrap();
    let caller_base = caller.base();
    if popped.dest != call::DISCARD {
        realm.regs[caller_base + popped.dest as usize] = ret;
    }
    let floor = (boundary + 1).max(realm.special_depth());
    Some((
        caller.func,
        caller_base,
        caller.closure,
        caller.pc as usize,
        floor,
    ))
}

#[inline(never)]
pub(super) fn try_fast_construct_call(
    realm: &mut Realm,
    target: V,
    base: usize,
    first_arg: usize,
    argc: usize,
    dest: u32,
) -> Run<Option<Option<(u32, V)>>> {
    if argc < 2
        || !matches!(
            target.core_operation(),
            Some((
                exact_js_builtins_core::Group::Global,
                exact_js_builtins_core::Operation::Construct
            ))
        )
    {
        return Ok(None);
    }
    let cls = realm.regs[base + first_arg];
    let nt = realm.regs[base + first_arg + 1];
    let Some(entry) = realm.lookup_ctor_cache(cls, nt) else {
        return Ok(None);
    };
    realm
        .run_cached_construct_regs(entry, base, first_arg + 2, argc - 2, argc, dest)
        .map(Some)
}

#[inline(never)]
pub(super) fn try_fast_op(
    realm: &mut Realm,
    p: &Program,
    body: &Body,
    base: usize,
    word: dispatch::Word,
    inst_pc: u32,
) -> Run<FastOpOutcome> {
    #[cfg(debug_assertions)]
    if realm.seeded(counts::Seed::SpanReads) || realm.seeded(counts::Seed::RecordWord) {
        return Ok(FastOpOutcome::Miss);
    }
    let op = word.opcode();
    if op == Op::NewObject as u8 {
        let a = word.a();
        let b = word.b();
        let shape = realm.state.layouts[b];
        if !realm.state.shapes.full() && shape != shape::DICTIONARY {
            let n = p.shapes[b].len();
            let scratch = realm.roots.len();
            let res = realm.pack_object_undefined(shape, n);
            realm.roots.truncate(scratch);
            realm.regs[base + a] = res?;
            return Ok(FastOpOutcome::DoneAllocated);
        }
        return Ok(FastOpOutcome::Miss);
    }
    if op == Op::NewArray as u8 {
        let a = word.a();
        if realm.alloc_variant & crate::VARIANT_TEMPLATE_ARRAY != 0 {
            if let Some(tpl) = body.array_templates.get(&inst_pc) {
                let arr = realm.alloc_template_array(tpl, base)?;
                if let Some((tmp, val)) = tpl.last_tmp {
                    realm.regs[base + tmp as usize] = val;
                }
                realm.regs[base + a] = arr;
                return Ok(FastOpOutcome::JumpAllocated(tpl.end_pc));
            }
        }
        realm.regs[base + a] = realm.record(K::Array, &[], None)?;
        return Ok(FastOpOutcome::DoneAllocated);
    }
    if op == Op::NewCell as u8 {
        let a = word.a();
        let v = realm.regs[base + word.b()];
        realm.regs[base + a] = realm.record(K::Cell, &[v], None)?;
        return Ok(FastOpOutcome::DoneAllocated);
    }
    if op == Op::ArrayPush as u8 {
        let arr = realm.regs[base + word.a()];
        let v = realm.regs[base + word.b()];
        if realm.alloc_variant & crate::VARIANT_TEMPLATE_ARRAY != 0 {
            if let Some(tail) = body.array_push_tails.get(&inst_pc) {
                if realm.push_array_tail(arr, v, tail)? {
                    if let Some((tmp, val)) = tail.last_tmp {
                        realm.regs[base + tmp as usize] = val;
                    }
                    return Ok(FastOpOutcome::JumpAllocated(tail.end_pc));
                }
            }
        }
        return Ok(match realm.push_dense(arr, v)? {
            Some(false) => FastOpOutcome::Done,
            Some(true) => FastOpOutcome::DoneAllocated,
            None => FastOpOutcome::Miss,
        });
    }
    if op == Op::SetElem as u8 {
        let obj = realm.regs[base + word.a()];
        if let Some(id) = obj.handle_id(K::Array) {
            let key = realm.regs[base + word.b()];
            if let Some(idx) = Realm::index(key) {
                let kind = if let Some(entry) = realm.state.heap.entry_for(id, K::Array) {
                    if entry.side_tables & heap::SIDE_ATTR == 0
                        && entry.elements != ElementKind::Dictionary
                    {
                        let bytes = realm.state.heap.slice_by_id(id);
                        (idx < bytes.len() / 8 && heap::word_at(bytes, idx)? != V::HOLE)
                            .then_some(entry.elements)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(kind) = kind {
                    let val = realm.regs[base + word.c()];
                    realm.state.heap.set_word(obj, idx, val)?;
                    let next = kind.max(ElementKind::of(val));
                    if next != kind {
                        realm.state.heap.entry_mut(obj)?.elements = next;
                    }
                    return Ok(FastOpOutcome::Done);
                }
            }
        }
        return Ok(FastOpOutcome::Miss);
    }
    if op == Op::GetElem as u8 {
        let obj = realm.regs[base + word.b()];
        let key = realm.regs[base + word.c()];
        if matches!(obj.reference(), Some((K::Object | K::Instance, _)))
            && matches!(key.reference(), Some((K::String | K::Symbol, _)))
        {
            if let Some(val) = realm.keyed_read_fast(obj, key)? {
                realm.regs[base + word.a()] = val;
                return Ok(FastOpOutcome::Done);
            }
        }
        return Ok(FastOpOutcome::Miss);
    }
    if op == Op::HasProperty as u8 {
        let key = realm.regs[base + word.b()];
        let obj = realm.regs[base + word.c()];
        if matches!(obj.reference(), Some((K::Object | K::Instance, _)))
            && matches!(key.reference(), Some((K::String | K::Symbol, _)))
        {
            if let Some((_, offset)) = realm.keyed_slot(obj, key)? {
                realm.regs[base + word.a()] = V::bool(offset != ic::ABSENT);
                return Ok(FastOpOutcome::Done);
            }
        }
        return Ok(FastOpOutcome::Miss);
    }
    if op == Op::GetProp as u8 {
        let c = word.c();
        if matches!(&p.constants[c], Literal::String(s) if s.as_slice() == b"length") {
            let obj = realm.regs[base + word.b()];
            if let Some(id) = obj.handle_id(K::Array) {
                if !realm.state.heap.has_side(id, heap::SIDE_ATTR) {
                    let len = realm.array_length(obj)?;
                    realm.regs[base + word.a()] = V::number(len as f64);
                    return Ok(FastOpOutcome::Done);
                }
            } else if obj.handle_id(K::String).is_some() {
                let len = realm.str_parts(obj)?.1.len;
                realm.regs[base + word.a()] = V::number(len as f64);
                return Ok(FastOpOutcome::Done);
            }
        }
        return Ok(FastOpOutcome::Miss);
    }
    if op == Op::InstanceOf as u8 {
        let val = realm.regs[base + word.b()];
        let target = realm.regs[base + word.c()];
        if let Some(ans) = realm.fast_instance_of(val, target)? {
            realm.regs[base + word.a()] = V::bool(ans);
            return Ok(FastOpOutcome::Done);
        }
        return Ok(FastOpOutcome::Miss);
    }
    if op == Op::IteratorStep as u8 {
        let src = realm.regs[base + word.b()];
        let c = word.c();
        if let Some(i) = Realm::index(realm.regs[base + c]) {
            let step = if let Some(id) = src.handle_id(K::Array) {
                if let Some(entry) = realm.state.heap.entry_for(id, K::Array) {
                    if entry.elements != ElementKind::Dictionary {
                        let bytes = realm.state.heap.slice_by_id(id);
                        let len = bytes.len() / 8;
                        if i < len {
                            let w = heap::word_at(bytes, i)?;
                            (w != V::HOLE).then_some(Some(w))
                        } else {
                            Some(None)
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else if let Some(iter_id) = src.handle_id(K::Iterator) {
                let iter_words = realm
                    .state
                    .heap
                    .entry_for(iter_id, K::Iterator)
                    .map(|_| realm.state.heap.slice_by_id(iter_id))
                    .filter(|bytes| bytes.len() >= 24)
                    .and_then(|bytes| {
                        Some((
                            heap::word_at(bytes, 0).ok()?,
                            heap::word_at(bytes, 1).ok()?,
                            heap::word_at(bytes, 2).ok()?,
                        ))
                    });
                match iter_words {
                    Some((V::UNDEFINED, mode, _)) if mode == V::int(arrays::ITER_VALUES) => {
                        Some(None)
                    }
                    Some((arr, mode, cur_v)) if mode == V::int(arrays::ITER_VALUES) => {
                        if let (Some(arr_id), Some(cur)) =
                            (arr.handle_id(K::Array), Realm::index(cur_v))
                        {
                            let item =
                                if let Some(entry) = realm.state.heap.entry_for(arr_id, K::Array) {
                                    if entry.elements != ElementKind::Dictionary
                                        && entry.side_tables & heap::SIDE_ATTR == 0
                                    {
                                        let bytes = realm.state.heap.slice_by_id(arr_id);
                                        let len = bytes.len() / 8;
                                        if cur >= len {
                                            Some(None)
                                        } else {
                                            let w = heap::word_at(bytes, cur)?;
                                            (w != V::HOLE && w.handle_id(K::Getter).is_none())
                                                .then_some(Some(w))
                                        }
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                };
                            match item {
                                Some(None) => {
                                    realm.state.heap.set_word(src, 0, V::UNDEFINED)?;
                                    Some(None)
                                }
                                Some(Some(w)) => {
                                    realm.state.heap.set_word(
                                        src,
                                        2,
                                        V::number((cur + 1) as f64),
                                    )?;
                                    Some(Some(w))
                                }
                                None => None,
                            }
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            } else {
                None
            };
            if let Some(item) = step {
                let d = (word.0 >> 44) as u8 as usize;
                let next = i.saturating_add(1).min(u32::MAX as usize);
                realm.regs[base + c] = V::number(next as f64);
                realm.regs[base + d] = V::bool(item.is_none());
                realm.regs[base + word.a()] = item.unwrap_or(V::UNDEFINED);
                return Ok(FastOpOutcome::Done);
            }
        }
        return Ok(FastOpOutcome::Miss);
    }
    if op == Op::DefineFields as u8 {
        let obj = realm.regs[base + word.a()];
        let layout = word.b();
        let first = base + word.c();
        if realm.define_fields_fast(obj, layout, first)? {
            return Ok(FastOpOutcome::DoneAllocated);
        }
        return Ok(FastOpOutcome::Miss);
    }
    if op == dispatch::WIDE {
        let inst = body.wide[(word.0 >> 8) as usize];
        if inst.op == Op::NewFunction {
            let [a, b, c, d, e] = inst.args;
            let first = base + c as usize;
            let captures = d as usize - 2;
            let total = captures + 1 + functions::FUNCTION_FIELDS;
            if total <= 14 {
                let (name, source) = (
                    realm.regs[first + captures],
                    realm.regs[first + captures + 1],
                );
                if !realm.kind_matches(name, K::String) || !realm.kind_matches(source, K::String) {
                    return Err(heap::type_error());
                }
                let fields = [
                    V::UNDEFINED,
                    name,
                    V::int((e >> 1) as i32),
                    source,
                    V::bool(e & 1 != 0),
                ];
                let mut few = [V::UNDEFINED; 14];
                realm.pay_sized(captures)?;
                realm.doing(captures);
                few[0] = V::int(b as i32);
                few[1..=captures].copy_from_slice(&realm.regs[first..first + captures]);
                few[captures + 1..total].copy_from_slice(&fields);
                realm.regs[base + a as usize] = realm.record(K::Closure, &few[..total], None)?;
                #[cfg(debug_assertions)]
                counts::bump(&realm.state.counts.ops[Op::NewFunction as usize], 1);
                return Ok(FastOpOutcome::DoneAllocated);
            }
        }
    }
    Ok(FastOpOutcome::Miss)
}

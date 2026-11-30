//! Out-of-line safe fast-path handlers for allocation, construction, and
//! high-frequency property/element operations called from `raw::dispatch`.
//!
//! Keeping these helpers `#[inline(never)]` preserves register allocation and
//! L1 instruction-cache locality inside `run_current_raw` while avoiding the
//! full dispatch-loop exit/re-entry path.

use super::{dispatch, ops};
use crate::{
    arrays, call, counts, dispatch as vm_dispatch, functions, heap, ic, seam, shape, suspension,
    verify::{Body, Literal, Program},
    ElementKind, Frame, HandleKind as K, JsValue as V, Realm, Run,
};
use exact_js_builtins_core::{Group, Operation as Builtin};
use exact_js_vm_api::bytecode::Op;

#[inline(always)]
fn closure_func<const VALUE: bool, const OBJECT: bool>(heap: &heap::Heap, id: u32) -> Option<u32> {
    let word = if OBJECT {
        let ptr = ops::handle_ptr_unchecked(heap, id);
        ops::ptr_word_read(ptr, 0)
    } else {
        heap.word_at_kind(V::handle(K::Closure, id), K::Closure, 0)
            .ok()?
    };
    let bits = word.bits();
    if (bits >> 48) == 0x7ffc {
        Some(bits as u32)
    } else {
        dispatch::as_number::<VALUE>(word).map(|n| n as u32)
    }
}

#[inline(never)]
pub(super) fn resolve_closure_call<'a, const FETCH: bool, const VALUE: bool, const OBJECT: bool>(
    realm: &mut Realm,
    p: &'a Program,
    target: V,
) -> Option<(u32, &'a Body)> {
    let cid = target.handle_id(K::Closure)?;
    let generation = realm.string_generation;
    let idx = (cid as usize) & 63;
    if let Some(cache) = realm.call_cache.as_deref() {
        let entry = cache[idx];
        if entry.0 == target && entry.1 == generation {
            let func = entry.2;
            let body = if FETCH {
                ops::table_get(&p.functions, func as usize)
            } else {
                &p.functions[func as usize]
            };
            return Some((func, body));
        }
    }
    let func = closure_func::<VALUE, OBJECT>(&realm.state.heap, cid)?;
    let body = p.functions.get(func as usize)?;
    let cache = realm
        .call_cache
        .get_or_insert_with(|| Box::new([(V::HOLE, 0, 0); 64]));
    cache[idx] = (target, generation, func);
    Some((func, body))
}

#[cold]
#[inline(never)]
pub(super) fn push_frame_cold(frames: &mut Vec<Frame>, frame: Frame) {
    frames.push(frame);
}

#[cold]
#[inline(never)]
pub(super) fn grow_regs_undef(regs: &mut Vec<V>, clear_start: usize, end: usize) {
    let top = regs.len();
    if clear_start < top {
        regs[clear_start..top].fill(V::UNDEFINED);
    }
    if end > top {
        regs.resize(end, V::UNDEFINED);
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn push_copy_call(
    realm: &mut Realm,
    callee_func: u32,
    target: V,
    caller_base: usize,
    caller_in_place: bool,
    clear_tail: bool,
    first_arg: usize,
    argc: usize,
    dest: u32,
) -> Run<()> {
    let mut stack = [V::UNDEFINED; 9];
    if caller_in_place {
        let regs = realm.state.heap.suspended_regs_mut(caller_base as u32);
        stack[..argc].copy_from_slice(&regs[first_arg..first_arg + argc]);
        if clear_tail {
            regs[first_arg..].fill(V::UNDEFINED);
        }
    } else {
        let from = caller_base + first_arg;
        stack[..argc].copy_from_slice(&realm.regs[from..from + argc]);
    }
    realm.count_call(counts::ORDINARY);
    realm.frame(callee_func, target, &stack[..argc], dest)
}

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
) -> Option<(u32, usize, bool, V, usize, usize)> {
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
    if !popped.in_place() && pbase < ptop && !realm.seeded(counts::Seed::StaleCallArgument) {
        realm.regs[pbase..ptop].fill(V::UNDEFINED);
    }
    let caller = *realm.frames.last().unwrap();
    let caller_base = caller.base();
    if popped.dest != call::DISCARD {
        realm.frame_reg_set(&caller, popped.dest as usize, ret);
    }
    let floor = (boundary + 1).max(realm.special_depth());
    Some((
        caller.func,
        caller_base,
        caller.in_place(),
        caller.closure,
        caller.pc as usize,
        floor,
    ))
}

/// G1 fast in-loop generator resumption: resumes a `PARKED` `K::Generator`
/// directly in place on its `K::Suspended` register tail (`ptrs[cap_id] + 4`),
/// copying zero registers and staying inside `run_ptrs`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn try_fast_gen_next(
    realm: &mut Realm,
    p: &Program,
    target: V,
    first_arg: usize,
    argc: usize,
    dest: u32,
    saved_pc: u32,
) -> Run<Option<(u32, usize, V, usize, usize)>> {
    if realm.alloc_variant & crate::VARIANT_G1_IN_PLACE == 0
        || argc < 1
        || realm.seeded(counts::Seed::ChargeAfterRefusal)
    {
        return Ok(None);
    }
    let Some(fn_id) = target.handle_id(K::BuiltinFn) else {
        return Ok(None);
    };
    let Some(identity) = realm.state.heap.word_at_id(fn_id, K::BuiltinFn, 0) else {
        return Ok(None);
    };
    if !matches!(
        identity.core_operation(),
        Some((Group::Generator, Builtin::Next))
    ) {
        return Ok(None);
    }
    let gen = realm.top_reg(first_arg);
    let Some(gen_id) = gen.handle_id(K::Generator) else {
        return Ok(None);
    };
    let (Some(status), Some(capsule)) = (
        realm.state.heap.word_at_id(gen_id, K::Generator, 0),
        realm.state.heap.word_at_id(gen_id, K::Generator, 1),
    ) else {
        return Ok(None);
    };
    if status != V::int(0) {
        return Ok(None);
    }
    let Some(cap_id) = capsule.handle_id(K::Suspended) else {
        return Ok(None);
    };
    let Some(&cap_entry) = realm.state.heap.entries.get(cap_id as usize) else {
        return Ok(None);
    };
    if !cap_entry.occupied()
        || cap_entry.kind != K::Suspended
        || cap_entry.storage() == heap::STORAGE_SHARED
        || cap_entry.len < 32
    {
        return Ok(None);
    }
    let terms = (cap_entry.len as usize / 8) - 4;
    let (Some(cap_closure), Some(pc_v), Some(ac_v), Some(rd_v)) = (
        realm.state.heap.word_at_id(cap_id, K::Suspended, 0),
        realm.state.heap.word_at_id(cap_id, K::Suspended, 1),
        realm.state.heap.word_at_id(cap_id, K::Suspended, 2),
        realm.state.heap.word_at_id(cap_id, K::Suspended, 3),
    ) else {
        return Ok(None);
    };
    let (Some(cap_pc), Some(cap_argc)) = (Realm::index(pc_v), Realm::index(ac_v)) else {
        return Ok(None);
    };
    let cap_dest = Realm::index(rd_v);
    let Some(cl_id) = cap_closure.handle_id(K::Closure) else {
        return Ok(None);
    };
    let Some(fn_word) = realm.state.heap.word_at_id(cl_id, K::Closure, 0) else {
        return Ok(None);
    };
    let Some(cap_func_idx) = Realm::index(fn_word) else {
        return Ok(None);
    };
    let Some(cap_body) = p.functions.get(cap_func_idx) else {
        return Ok(None);
    };
    let cap_func = cap_func_idx as u32;
    let need = cap_body.registers as usize + if cap_body.preserve_args { cap_argc } else { 0 };
    let depth = realm.frames.len();
    if terms < need
        || cap_dest.is_some_and(|d| d >= terms)
        || depth >= 10_000
        || (cap_id as usize) >= Frame::MAX_INDEX
        || realm.regs.len() >= Frame::MAX_INDEX
        || cap_argc >= Frame::MAX_INDEX
    {
        return Ok(None);
    }
    let arg0 = if argc >= 2 {
        realm.top_reg(first_arg + 1)
    } else {
        V::UNDEFINED
    };
    realm.frames.last_mut().unwrap().pc = saved_pc;
    realm.count_call(counts::NATIVE);
    #[cfg(debug_assertions)]
    realm
        .executed
        .insert(((Group::Generator as u32) << 16) | Builtin::Next as u32);
    realm.spend((argc - 1) as u64)?;
    realm.count_call(counts::RESUME);
    #[cfg(debug_assertions)]
    counts::bump(&realm.state.counts.frames, 1);
    realm.ensure_fixed(&[gen, capsule, arg0], suspension::Delivery::BYTES + 64)?;
    if let Some(d) = cap_dest {
        realm.state.heap.suspended_regs_mut(cap_id)[d] = arg0;
    }
    let ok = realm
        .state
        .heap
        .set_word_id(gen_id, K::Generator, 0, V::int(1));
    debug_assert!(ok);
    let new_depth = depth + 1;
    realm
        .deliveries
        .push((new_depth, suspension::Delivery::Generator(gen)));
    realm
        .resumptions
        .push((new_depth, suspension::Resume::Next));
    realm.aux_charge += suspension::Delivery::BYTES + 16;
    let mut frame = Frame::new_in_place(
        cap_func,
        cap_closure,
        cap_id,
        realm.regs.len() as u32,
        cap_argc as u32,
        dest,
    );
    frame.pc = cap_pc as u32;
    realm.frames.push(frame);
    Ok(Some((
        cap_func,
        cap_id as usize,
        cap_closure,
        cap_pc,
        new_depth,
    )))
}

/// G1 fast in-loop `Builtin::Yield`: suspends an in-place generator frame
/// without copying registers, returns `{value, done: false}` (or forwards `arg0`
/// for `yield*`) directly into the caller frame, and stays inside `run_ptrs`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn try_fast_gen_yield(
    realm: &mut Realm,
    boundary: usize,
    target: V,
    cap_id: u32,
    first_arg: usize,
    argc: usize,
    yield_dest: u32,
    pc: u32,
) -> Run<Option<(u32, usize, bool, V, usize, usize)>> {
    if realm.alloc_variant & crate::VARIANT_G1_IN_PLACE == 0
        || !matches!(
            target.core_operation(),
            Some((Group::Global, Builtin::Yield))
        )
    {
        return Ok(None);
    }
    let depth = realm.frames.len();
    if depth <= boundary + 1 {
        return Ok(None);
    }
    let Some(&(del_depth, suspension::Delivery::Generator(gen))) = realm.deliveries.last() else {
        return Ok(None);
    };
    if del_depth != depth
        || !realm.resumptions.last().is_some_and(|&(d, _)| d == depth)
        || realm.constructors.last().is_some_and(|c| c.depth == depth)
        || realm
            .derived_fields
            .last()
            .is_some_and(|f| f.depth == depth)
        || realm.frames.last().unwrap().iterator_result()
    {
        return Ok(None);
    }
    let (arg0, forward) = {
        let regs = realm.state.heap.suspended_regs(cap_id);
        let a0 = if argc > 0 {
            regs[first_arg]
        } else {
            V::UNDEFINED
        };
        let a1 = if argc > 1 {
            regs[first_arg + 1]
        } else {
            V::UNDEFINED
        };
        (a0, a1 == V::bool(true))
    };
    let Some(gen_id) = gen.handle_id(K::Generator) else {
        return Ok(None);
    };
    debug_assert_eq!(
        realm.state.heap.word_at_id(gen_id, K::Generator, 1),
        Some(V::handle(K::Suspended, cap_id))
    );
    let ok1 = realm
        .state
        .heap
        .set_word_id(cap_id, K::Suspended, 1, V::number(pc.into()));
    let ok2 = realm
        .state
        .heap
        .set_word_id(cap_id, K::Suspended, 3, V::number(yield_dest.into()));
    let ok3 = realm
        .state
        .heap
        .set_word_id(gen_id, K::Generator, 0, V::int(0));
    debug_assert!(ok1 && ok2 && ok3);
    realm.deliveries.pop();
    realm.resumptions.pop();
    realm.aux_charge -= suspension::Delivery::BYTES + 16;
    let popped = realm.frames.pop().unwrap();
    realm.regs.truncate(popped.top as usize);
    let ret = if forward {
        arg0
    } else {
        realm.iterator_result_fast(arg0, false)?
    };
    let caller = *realm.frames.last().unwrap();
    if popped.dest != call::DISCARD {
        realm.frame_reg_set(&caller, popped.dest as usize, ret);
    }
    let floor = (boundary + 1).max(realm.special_depth());
    Ok(Some((
        caller.func,
        caller.base(),
        caller.in_place(),
        caller.closure,
        caller.pc as usize,
        floor,
    )))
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
    let cls = realm.top_reg(first_arg);
    let nt = realm.top_reg(first_arg + 1);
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
    word: vm_dispatch::Word,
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
            realm.set_top_reg(a, res?);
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
                    realm.set_top_reg(tmp as usize, val);
                }
                realm.set_top_reg(a, arr);
                return Ok(FastOpOutcome::JumpAllocated(tpl.end_pc));
            }
        }
        let arr = realm.record(K::Array, &[], None)?;
        realm.set_top_reg(a, arr);
        return Ok(FastOpOutcome::DoneAllocated);
    }
    if op == Op::NewCell as u8 {
        let a = word.a();
        let v = realm.top_reg(word.b());
        let cell = realm.record(K::Cell, &[v], None)?;
        realm.set_top_reg(a, cell);
        return Ok(FastOpOutcome::DoneAllocated);
    }
    if op == Op::ArrayPush as u8 {
        let arr = realm.top_reg(word.a());
        let v = realm.top_reg(word.b());
        if realm.alloc_variant & crate::VARIANT_TEMPLATE_ARRAY != 0 {
            if let Some(tail) = body.array_push_tails.get(&inst_pc) {
                if realm.push_array_tail(arr, v, tail)? {
                    if let Some((tmp, val)) = tail.last_tmp {
                        realm.set_top_reg(tmp as usize, val);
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
        let obj = realm.top_reg(word.a());
        if let Some(id) = obj.handle_id(K::Array) {
            let key = realm.top_reg(word.b());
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
                    let val = realm.top_reg(word.c());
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
        let obj = realm.top_reg(word.b());
        let key = realm.top_reg(word.c());
        if matches!(obj.reference(), Some((K::Object | K::Instance, _)))
            && matches!(key.reference(), Some((K::String | K::Symbol, _)))
        {
            if let Some(val) = realm.keyed_read_fast(obj, key)? {
                realm.set_top_reg(word.a(), val);
                return Ok(FastOpOutcome::Done);
            }
        }
        return Ok(FastOpOutcome::Miss);
    }
    if op == Op::HasProperty as u8 {
        let key = realm.top_reg(word.b());
        let obj = realm.top_reg(word.c());
        if matches!(obj.reference(), Some((K::Object | K::Instance, _)))
            && matches!(key.reference(), Some((K::String | K::Symbol, _)))
        {
            if let Some((_, offset)) = realm.keyed_slot(obj, key)? {
                realm.set_top_reg(word.a(), V::bool(offset != ic::ABSENT));
                return Ok(FastOpOutcome::Done);
            }
        }
        return Ok(FastOpOutcome::Miss);
    }
    if op == Op::GetProp as u8 {
        let c = word.c();
        if matches!(&p.constants[c], Literal::String(s) if s.as_slice() == b"length") {
            let obj = realm.top_reg(word.b());
            if let Some(id) = obj.handle_id(K::Array) {
                if !realm.state.heap.has_side(id, heap::SIDE_ATTR) {
                    let len = realm.array_length(obj)?;
                    realm.set_top_reg(word.a(), V::number(len as f64));
                    return Ok(FastOpOutcome::Done);
                }
            } else if obj.handle_id(K::String).is_some() {
                let len = realm.str_parts(obj)?.1.len;
                realm.set_top_reg(word.a(), V::number(len as f64));
                return Ok(FastOpOutcome::Done);
            }
        } else if matches!(&p.constants[c], Literal::String(s) if s.as_slice() == b"next")
            && !realm.seeded(counts::Seed::SiteMiss)
            && !realm.seeded(counts::Seed::PrototypeIdentity)
        {
            let obj = realm.top_reg(word.b());
            if let Some(gen_id) = obj.handle_id(K::Generator) {
                if !realm.state.heap.has_side(gen_id, heap::SIDE_ATTR) {
                    let proto = realm.state.heap.word_at_kind(obj, K::Generator, 2)?;
                    if let Some((c_proto, c_proto_id, c_val, c_fuel)) = realm.gen_next_cache {
                        if proto == c_proto
                            && realm.state.heap.word_at_id(c_proto_id, K::Object, 0)
                                == Some(V::number(0.0))
                        {
                            realm.spend(c_fuel)?;
                            realm.set_top_reg(word.a(), c_val);
                            return Ok(FastOpOutcome::Done);
                        }
                    }
                    if let Some(proto_id) = proto.handle_id(K::Object) {
                        if realm.state.heap.word_at_id(proto_id, K::Object, 0)
                            == Some(V::number(0.0))
                        {
                            if let Some(parent) = realm
                                .state
                                .attributes
                                .get(&proto_id)
                                .and_then(|a| a.prototype)
                            {
                                if let Some(parent_id) = parent.handle_id(K::Object) {
                                    let parent_tracked = realm.prototype_epoch(parent).is_some();
                                    let slot = if parent_tracked
                                        && !realm.state.heap.has_side(parent_id, heap::SIDE_VIEW)
                                    {
                                        realm.object_shape(parent).ok().and_then(|sh| {
                                            (sh != shape::DICTIONARY)
                                                .then(|| realm.state.shapes.slot(sh, b"next"))
                                                .flatten()
                                        })
                                    } else {
                                        None
                                    };
                                    let safe_non_getter = slot
                                        .and_then(|s| realm.slot_value(parent, s).ok())
                                        .is_some_and(|v| v.handle_id(K::BuiltinFn).is_some());
                                    if safe_non_getter {
                                        let before_fuel = realm.state.fuel;
                                        let before_res = realm.reservations;
                                        if let Some(val) =
                                            realm.lookup(obj, seam::Key::Name(b"next"))?
                                        {
                                            let spent =
                                                realm.state.fuel.saturating_sub(before_fuel);
                                            if realm.reservations == before_res {
                                                realm.gen_next_cache =
                                                    Some((proto, proto_id, val, spent));
                                            }
                                            realm.set_top_reg(word.a(), val);
                                            return Ok(if realm.reservations == before_res {
                                                FastOpOutcome::Done
                                            } else {
                                                FastOpOutcome::DoneAllocated
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        return Ok(FastOpOutcome::Miss);
    }
    if op == Op::InstanceOf as u8 {
        let val = realm.top_reg(word.b());
        let target = realm.top_reg(word.c());
        if let Some(ans) = realm.fast_instance_of(val, target)? {
            realm.set_top_reg(word.a(), V::bool(ans));
            return Ok(FastOpOutcome::Done);
        }
        return Ok(FastOpOutcome::Miss);
    }
    if op == Op::IteratorStep as u8 {
        let src = realm.top_reg(word.b());
        let c = word.c();
        if let Some(i) = Realm::index(realm.top_reg(c)) {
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
                realm.set_top_reg(c, V::number(next as f64));
                realm.set_top_reg(d, V::bool(item.is_none()));
                realm.set_top_reg(word.a(), item.unwrap_or(V::UNDEFINED));
                return Ok(FastOpOutcome::Done);
            }
        }
        return Ok(FastOpOutcome::Miss);
    }
    if op == Op::DefineFields as u8 {
        let obj = realm.top_reg(word.a());
        let layout = word.b();
        let first = if realm.frames.last().is_some_and(Frame::in_place) {
            word.c()
        } else {
            base + word.c()
        };
        if realm.define_fields_fast(obj, layout, first)? {
            return Ok(FastOpOutcome::DoneAllocated);
        }
        return Ok(FastOpOutcome::Miss);
    }
    if op == vm_dispatch::WIDE {
        let inst = body.wide[(word.0 >> 8) as usize];
        if inst.op == Op::NewFunction {
            let [a, b, c, d, e] = inst.args;
            let first = c as usize;
            let captures = d as usize - 2;
            let total = captures + 1 + functions::FUNCTION_FIELDS;
            if total <= 14 {
                let (name, source) = (
                    realm.active_regs()[first + captures],
                    realm.active_regs()[first + captures + 1],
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
                few[1..=captures].copy_from_slice(&realm.active_regs()[first..first + captures]);
                few[captures + 1..total].copy_from_slice(&fields);
                let closure = realm.record(K::Closure, &few[..total], None)?;
                realm.set_top_reg(a as usize, closure);
                #[cfg(debug_assertions)]
                counts::bump(&realm.state.counts.ops[Op::NewFunction as usize], 1);
                return Ok(FastOpOutcome::DoneAllocated);
            }
        }
    }
    Ok(FastOpOutcome::Miss)
}

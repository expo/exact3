#![deny(unsafe_code)]
//! Const-specialized interpreter loop backed by the confined unchecked
//! primitives in `ops`. No `unsafe` appears in this module.

use super::{
    inline::{inline_constant, store_hit_values, InlineReadsRaw},
    ops::{self, RawValue},
    step::{
        step, step_metered, step_rare, unpack_word, Step, METERED_CONST_STR, METERED_STR_EQ,
        METERED_TYPEOF,
    },
};
use crate::{
    call, counts, debit,
    dispatch::{self, Word},
    heap::Heap,
    ic,
    suspension::Segment,
    verify::{Body, Instruction, Literal, Program},
    vm::Control,
    Frame, HandleKind as K, JsValue as V, Realm, Run,
};
use exact_js_vm_api::{bytecode::Op, Failure, Host, LimitKind, Thrown};

pub(super) trait RegAccess {
    fn get(&self, idx: usize) -> V;
    fn set(&mut self, idx: usize, val: V);
}

struct SafeRegs<'a>(&'a mut [V]);
impl RegAccess for SafeRegs<'_> {
    #[inline(always)]
    fn get(&self, idx: usize) -> V {
        self.0[idx]
    }
    #[inline(always)]
    fn set(&mut self, idx: usize, val: V) {
        self.0[idx] = val;
    }
}

struct RawSliceRegs<'a>(&'a mut [V]);
impl RegAccess for RawSliceRegs<'_> {
    #[inline(always)]
    fn get(&self, idx: usize) -> V {
        ops::reg_get(self.0, idx)
    }
    #[inline(always)]
    fn set(&mut self, idx: usize, val: V) {
        ops::reg_set(self.0, idx, val);
    }
}

struct RawPtrRegs(*mut V);
impl RegAccess for RawPtrRegs {
    #[inline(always)]
    fn get(&self, idx: usize) -> V {
        ops::reg_ptr_get(self.0, idx)
    }
    #[inline(always)]
    fn set(&mut self, idx: usize, val: V) {
        ops::reg_ptr_set(self.0, idx, val);
    }
}

#[inline(always)]
fn ptr_diff(end: *const Word, start: *const Word) -> usize {
    (end as usize - start as usize) / core::mem::size_of::<Word>()
}

#[inline(always)]
pub(super) fn fetch_const<const FETCH: bool>(constants: &[Literal], idx: usize) -> &Literal {
    if FETCH {
        ops::table_get(constants, idx)
    } else {
        &constants[idx]
    }
}

#[inline(always)]
pub(super) fn fetch_global<const FETCH: bool>(globals: &[V], idx: usize) -> V {
    if FETCH {
        *ops::table_get(globals, idx)
    } else {
        globals[idx]
    }
}

#[inline(always)]
pub(super) fn store_global<const FETCH: bool>(globals: &mut [V], idx: usize, val: V) {
    if FETCH {
        ops::global_set(globals, idx, val);
    } else {
        globals[idx] = val;
    }
}

#[inline(always)]
pub(super) fn as_number<const VALUE: bool>(v: V) -> Option<f64> {
    if VALUE {
        match ops::decode_value(v) {
            RawValue::Number(n) => Some(n),
            _ => None,
        }
    } else {
        v.as_number()
    }
}

#[inline(always)]
pub(super) fn as_bool<const VALUE: bool>(v: V) -> Option<bool> {
    if VALUE {
        match ops::decode_value(v) {
            RawValue::Bool(b) => Some(b),
            _ => None,
        }
    } else {
        v.as_bool()
    }
}

#[inline(always)]
pub(super) fn is_object<const VALUE: bool>(v: V) -> bool {
    if VALUE {
        match ops::decode_value(v) {
            RawValue::Native(id) => id < 0x2_0000,
            RawValue::Handle(k, _) => !matches!(k, K::String | K::Symbol | K::BigInt),
            _ => false,
        }
    } else {
        v.is_object()
    }
}

#[inline(always)]
pub(super) fn truthy<const VALUE: bool>(v: V) -> Option<bool> {
    if VALUE {
        match ops::decode_value(v) {
            RawValue::Bool(b) => Some(b),
            RawValue::Number(n) => Some(n != 0.0 && !n.is_nan()),
            RawValue::Null | RawValue::Undefined => Some(false),
            RawValue::Handle(K::String | K::BigInt, _) => None,
            RawValue::Handle(_, _) | RawValue::Native(_) | RawValue::Hole => Some(true),
        }
    } else {
        dispatch::truthy(v)
    }
}

#[inline(always)]
pub(super) fn strictly_equal<const VALUE: bool>(x: V, y: V) -> Option<bool> {
    if VALUE {
        if let (RawValue::Number(a), RawValue::Number(b)) =
            (ops::decode_value(x), ops::decode_value(y))
        {
            return Some(a == b);
        }
        if x == y {
            return Some(true);
        }
        match (ops::decode_value(x), ops::decode_value(y)) {
            (RawValue::Handle(K::String, _), RawValue::Handle(K::String, _))
            | (RawValue::Handle(K::BigInt, _), RawValue::Handle(K::BigInt, _)) => None,
            _ => Some(false),
        }
    } else {
        dispatch::strictly_equal(x, y)
    }
}

#[inline(always)]
pub(super) fn loosely_equal<const VALUE: bool>(x: V, y: V) -> Option<bool> {
    if VALUE {
        if strictly_equal::<true>(x, y)? {
            return Some(true);
        }
        let nullish = |v| matches!(v, V::NULL | V::UNDEFINED);
        if nullish(x) || nullish(y) {
            return Some(nullish(x) && nullish(y));
        }
        (as_number::<true>(x).is_some() && as_number::<true>(y).is_some()).then_some(false)
    } else {
        dispatch::loosely_equal(x, y)
    }
}

#[inline(always)]
pub(super) fn index_of<const VALUE: bool>(v: V) -> Option<usize> {
    let n = as_number::<VALUE>(v)?;
    let index = n as u32;
    (n == f64::from(index)).then_some(index as usize)
}

#[inline(always)]
fn closure_func<const VALUE: bool, const OBJECT: bool>(heap: &Heap, id: u32) -> Option<u32> {
    let word = if OBJECT {
        let bytes = ops::entry_bytes_unchecked(heap, id);
        ops::word_read_unchecked(bytes, 0)
    } else {
        let entry = heap.entry_for(id, K::Closure)?;
        ic::word_at(heap.entry_bytes(entry).ok()?, 0)?
    };
    let bits = word.bits();
    if (bits >> 48) == 0x7ffc {
        Some(bits as u32)
    } else {
        as_number::<VALUE>(word).map(|n| n as u32)
    }
}

#[inline(never)]
fn resolve_closure_call<'a, const FETCH: bool, const VALUE: bool, const OBJECT: bool>(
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

enum LoopExit {
    Execute(Instruction, u32),
    Thrown(Thrown, u32),
}

#[cold]
#[inline(never)]
fn push_frame_cold(frames: &mut Vec<Frame>, frame: Frame) {
    frames.push(frame);
}

#[cold]
#[inline(never)]
fn grow_regs_undef(regs: &mut Vec<V>, clear_start: usize, end: usize) {
    let top = regs.len();
    if clear_start < top {
        regs[clear_start..top].fill(V::UNDEFINED);
    }
    if end > top {
        regs.resize(end, V::UNDEFINED);
    }
}

#[inline(never)]
fn push_copy_call(
    realm: &mut Realm,
    callee_func: u32,
    target: V,
    caller_base: usize,
    first_arg: usize,
    argc: usize,
    dest: u32,
) -> Run<()> {
    let mut stack = [V::UNDEFINED; 9];
    let from = caller_base + first_arg;
    stack[..argc].copy_from_slice(&realm.regs[from..from + argc]);
    realm.count_call(counts::ORDINARY);
    realm.frame(callee_func, target, &stack[..argc], dest)
}

#[inline(never)]
fn try_fast_ctor_return(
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
fn try_fast_construct_call(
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

#[inline(always)]
fn spend_raw(realm: &mut Realm, amount: u64) -> Run<()> {
    #[cfg(debug_assertions)]
    counts::bump(&realm.state.counts.fuel_checks, 1);
    #[cfg(test)]
    let amount = amount * realm.debit_scale;
    debit(&mut realm.remaining, &mut realm.state.fuel, amount)
}

pub(super) fn run<
    const REGS: bool,
    const FETCH: bool,
    const PTRS: bool,
    const VALUE: bool,
    const OBJECT: bool,
>(
    realm: &mut Realm,
    boundary: usize,
    host: &mut dyn Host,
) -> Run<V> {
    let p = realm.program()?;
    let bitwise_enabled = p.fuel_version >= 7;
    let strings_v6 = p.fuel_version >= 6;
    loop {
        let f = realm.frames.last().unwrap();
        let (mut func, mut base, mut closure) = (f.func, f.base(), f.closure);
        let mut body = if FETCH {
            ops::table_get(&p.functions, func as usize)
        } else {
            &p.functions[func as usize]
        };
        #[cfg(debug_assertions)]
        let seeded = realm.general_dispatch();
        #[cfg(debug_assertions)]
        let record_words = realm.seeded(counts::Seed::RecordWord);
        #[cfg(debug_assertions)]
        let call_seeded = seeded
            || realm.seeded(counts::Seed::FrameCopy)
            || realm.seeded(counts::Seed::ClosureRead)
            || realm.seeded(counts::Seed::ArgumentVector)
            || realm.seeded(counts::Seed::WindowDropsArguments)
            || realm.seeded(counts::Seed::WindowKeepsValues)
            || realm.seeded(counts::Seed::FrameProgram);
        #[cfg(not(debug_assertions))]
        let call_seeded = false;
        let helpers: Option<&[Option<V>]> = if realm.seeded(counts::Seed::HelperSearch) {
            None
        } else {
            Some(&p.helpers)
        };
        let exit = if PTRS {
            let mut code_base = body.code.as_ptr();
            let mut ip = ops::code_ptr_seek(code_base, f.pc as usize);
            let mut fp = RawPtrRegs(realm.regs[base..].as_mut_ptr());
            let mut fast_return_floor = (boundary + 1).max(realm.special_depth());
            let mut frame_mem_budget = usize::MAX;
            let mut rem = realm.remaining;
            let mut entry_rem = rem;
            let mut last_closure = V::HOLE;
            let mut last_func = 0u32;
            let mut last_body: &Body = body;
            let mut regs_init_ptr = realm.regs.as_ptr() as usize;
            let mut regs_init_len = realm.regs.len();
            macro_rules! record_regs_init {
                ($len:expr) => {{
                    let ptr = realm.regs.as_ptr() as usize;
                    if ptr == regs_init_ptr {
                        regs_init_len = regs_init_len.max($len);
                    } else {
                        regs_init_ptr = ptr;
                        regs_init_len = $len;
                    }
                }};
            }
            macro_rules! sync_fuel {
                () => {{
                    let spent = entry_rem - rem;
                    realm.remaining = rem;
                    realm.state.fuel = realm.state.fuel.saturating_add(spent);
                    #[allow(unused_assignments)]
                    {
                        entry_rem = rem;
                    }
                }};
            }
            loop {
                if rem == 0 {
                    sync_fuel!();
                    let pc = ptr_diff(ip, code_base) as u32;
                    let saved_pc = if realm.seeded(counts::Seed::FramePcOffByOne) {
                        pc.saturating_sub(1)
                    } else {
                        pc
                    };
                    realm.frames.last_mut().unwrap().pc = saved_pc;
                    return Err(Failure::Limit(LimitKind::Fuel));
                }
                let first = ops::code_ptr_read(ip);
                if let Some(index) = first.reduction_index() {
                    sync_fuel!();
                    let reduction = if FETCH {
                        ops::table_get(&body.reductions, index)
                    } else {
                        &body.reductions[index]
                    };
                    if realm.reduce_bytes(reduction, base).is_some() {
                        #[cfg(debug_assertions)]
                        counts::bump(&realm.state.counts.reductions, 1);
                        rem = realm.remaining;
                        entry_rem = rem;
                        frame_mem_budget = usize::MAX;
                        last_closure = V::HOLE;
                        regs_init_ptr = realm.regs.as_ptr() as usize;
                        regs_init_len = realm.regs.len();
                        fp = RawPtrRegs(realm.regs[base..].as_mut_ptr());
                        continue;
                    }
                }
                let span = first.span().min(rem) as usize;
                let mut cold = None;
                let mut extra = 0u64;
                let mut cur = ip;
                let mut span_limit = ops::code_ptr_seek(ip, span);
                let mut next_ip = span_limit;
                let mut used = span;
                #[cfg(debug_assertions)]
                let span_seeds = (
                    realm.seeded(counts::Seed::SpanReads),
                    realm.seeded(counts::Seed::SpanAbsenceUnguarded),
                    realm.seeded(counts::Seed::PrototypeIdentity),
                    realm.seeded(counts::Seed::SiblingParent),
                    realm.seeded(counts::Seed::DictionarySlotShaped),
                    realm.seeded(counts::Seed::SiteMiss),
                    realm.seeded(counts::Seed::FeedbackRows),
                );
                #[cfg(debug_assertions)]
                let metered_debug_flags = {
                    let mut f = 0u8;
                    if strings_v6
                        && !realm.constant_strings_stale
                        && !realm.seeded(counts::Seed::ConstantStrings)
                        && realm.constant_strings.len() == p.constants.len()
                    {
                        f |= METERED_CONST_STR;
                    }
                    if strings_v6
                        && !realm.constant_strings_stale
                        && !realm.seeded(counts::Seed::EngineNames)
                        && !seeded
                    {
                        f |= METERED_TYPEOF;
                    }
                    if !seeded && realm.work_reading.get().is_none() {
                        f |= METERED_STR_EQ;
                    }
                    f
                };
                let state = &mut realm.state;
                let mut feedback = Some(&mut realm.feedback);
                let mut inline: Option<InlineReadsRaw<'_>> = None;
                let globals = &mut state.globals;
                let remaining = rem;
                while cur < span_limit {
                    let word = ops::code_ptr_read(cur);
                    cur = ops::code_ptr_seek(cur, 1);
                    #[cfg(debug_assertions)]
                    counts::bump(&state.counts.ops[word.count_opcode() as usize], 1);
                    #[cfg(debug_assertions)]
                    if (seeded && word.seeded_general()) || (record_words && word.reads_record()) {
                        cold = Some(word);
                        used = ptr_diff(cur, ip);
                        next_ip = cur;
                        break;
                    }
                    match step::<FETCH, VALUE, OBJECT, _>(
                        word,
                        &mut fp,
                        globals,
                        &state.heap,
                        closure,
                        &p.constants,
                    ) {
                        Step::Next => continue,
                        Step::Jump(target) => {
                            debug_assert_eq!(cur, span_limit);
                            next_ip = ops::code_ptr_seek(code_base, target as usize);
                            break;
                        }
                        Step::Cold => {}
                    }
                    if word.rare() {
                        match step_rare::<FETCH, VALUE, _>(
                            word,
                            &mut fp,
                            closure,
                            helpers,
                            bitwise_enabled,
                        ) {
                            Step::Next => continue,
                            Step::Jump(target) => {
                                debug_assert_eq!(cur, span_limit);
                                next_ip = ops::code_ptr_seek(code_base, target as usize);
                                break;
                            }
                            Step::Cold => {}
                        }
                    }
                    let op = word.opcode();
                    let read = if op == dispatch::GET_PROP || op == dispatch::GET_ELEM {
                        let ir = inline.get_or_insert_with(|| {
                            InlineReadsRaw::new(
                                &state.heap,
                                &state.attributes,
                                state.object_proto,
                                feedback.take().unwrap(),
                                body.site_row,
                                #[cfg(debug_assertions)]
                                span_seeds,
                            )
                        });
                        let read = ir.execute::<FETCH, VALUE, OBJECT, _>(word, &fp);
                        #[cfg(debug_assertions)]
                        if read.is_some() {
                            counts::bump(&state.counts.inline_reads, 1);
                        }
                        read
                    } else if op == dispatch::LOAD_CONST
                        || op == dispatch::TYPE_OF
                        || op == dispatch::STRICT_EQ
                    {
                        #[cfg(debug_assertions)]
                        let flags = metered_debug_flags;
                        #[cfg(not(debug_assertions))]
                        let flags = {
                            let mut f = METERED_STR_EQ;
                            if strings_v6 && !realm.constant_strings_stale {
                                f |= METERED_TYPEOF;
                                if realm.constant_strings.len() == p.constants.len() {
                                    f |= METERED_CONST_STR;
                                }
                            }
                            f
                        };
                        step_metered::<FETCH, VALUE, OBJECT, _>(
                            word,
                            &fp,
                            &p.constants,
                            &realm.constant_strings,
                            &realm.typeof_cache,
                            &state.heap,
                            realm.string_generation,
                            flags,
                        )
                    } else {
                        None
                    };
                    if let Some((dest, value, fuel)) = read {
                        let done = ptr_diff(cur, ip) as u64;
                        if fuel > remaining - done - extra {
                            let pc = ptr_diff(cur, code_base) as u32;
                            realm.frames.last_mut().unwrap().pc = pc;
                            #[cfg(debug_assertions)]
                            counts::bump(&realm.state.counts.fuel_checks, 1);
                            rem = 0;
                            sync_fuel!();
                            return Err(Failure::Limit(LimitKind::Fuel));
                        }
                        extra += fuel;
                        let new_end = (span as u64).min(remaining - extra) as usize;
                        span_limit = ops::code_ptr_seek(ip, new_end);
                        next_ip = span_limit;
                        used = new_end;
                        fp.set(dest, value);
                        continue;
                    }
                    cold = Some(word);
                    used = ptr_diff(cur, ip);
                    next_ip = cur;
                    break;
                }
                ip = next_ip;
                #[cfg(test)]
                {
                    realm.block_debits += 1;
                }
                #[cfg(debug_assertions)]
                counts::bump(&realm.state.counts.fuel_checks, 1);
                #[cfg(test)]
                {
                    let amount = (used as u64 + extra) * realm.debit_scale;
                    if amount > rem {
                        rem = 0;
                        sync_fuel!();
                        return Err(Failure::Limit(LimitKind::Fuel));
                    }
                    rem -= amount;
                }
                #[cfg(not(test))]
                {
                    let amount = used as u64 + extra;
                    debug_assert!(amount <= rem);
                    rem -= amount;
                }
                let Some(word) = cold else { continue };
                let opcode = word.opcode();
                if opcode == dispatch::RETURN && !call_seeded {
                    let depth = realm.frames.len();
                    if depth > fast_return_floor {
                        if let Some((popped, caller)) =
                            ops::frame_pop_ordinary_unchecked(&mut realm.frames)
                        {
                            let ret_val = fp.get(word.a());
                            let (pbase, ptop) = (popped.base(), popped.top as usize);
                            func = caller.func;
                            base = caller.base();
                            closure = caller.closure;
                            let caller_pc = caller.pc as usize;
                            if pbase < ptop && !realm.seeded(counts::Seed::StaleCallArgument) {
                                if REGS {
                                    ops::regs_fill_undef_and_set_len(&mut realm.regs, pbase, ptop);
                                } else {
                                    realm.regs.truncate(ptop);
                                    realm.regs[pbase..ptop].fill(V::UNDEFINED);
                                }
                            } else {
                                realm.regs.truncate(ptop);
                            }
                            body = if FETCH {
                                ops::table_get(&p.functions, func as usize)
                            } else {
                                &p.functions[func as usize]
                            };
                            code_base = body.code.as_ptr();
                            ip = ops::code_ptr_seek(code_base, caller_pc);
                            fp = RawPtrRegs(realm.regs[base..].as_mut_ptr());
                            if popped.dest != call::DISCARD {
                                fp.set(popped.dest as usize, ret_val);
                            }
                            continue;
                        }
                    } else if let Some((cf, cbase, cclosure, cpc, floor)) =
                        try_fast_ctor_return(realm, boundary, fp.get(word.a()))
                    {
                        func = cf;
                        base = cbase;
                        closure = cclosure;
                        fast_return_floor = floor;
                        frame_mem_budget = usize::MAX;
                        body = if FETCH {
                            ops::table_get(&p.functions, func as usize)
                        } else {
                            &p.functions[func as usize]
                        };
                        code_base = body.code.as_ptr();
                        ip = ops::code_ptr_seek(code_base, cpc);
                        fp = RawPtrRegs(realm.regs[base..].as_mut_ptr());
                        continue;
                    }
                } else if opcode == dispatch::CALL_WINDOWED && body.windows && !call_seeded {
                    let target = fp.get(word.b());
                    let resolved = if target == last_closure {
                        Some((last_func, last_body))
                    } else if let Some((cf, cb)) =
                        resolve_closure_call::<FETCH, VALUE, OBJECT>(realm, &p, target)
                    {
                        last_closure = target;
                        last_func = cf;
                        last_body = cb;
                        Some((cf, cb))
                    } else {
                        None
                    };
                    if let Some((callee_func, callee_body)) = resolved {
                        let pc = ptr_diff(ip, code_base) as u32;
                        let saved_pc = if realm.seeded(counts::Seed::FramePcOffByOne) {
                            pc.saturating_sub(1)
                        } else {
                            pc
                        };
                        realm.frames.last_mut().unwrap().pc = saved_pc;
                        let recv = word.c();
                        let argc = ((word.0 >> 44) as u8 as usize) + 1;
                        let dest = word.a() as u32;
                        let at = base + recv;
                        let top = realm.regs.len();
                        let count = callee_body.registers as usize;
                        let end = (at + count).max(top);
                        let depth = realm.frames.len();
                        if frame_mem_budget == usize::MAX {
                            frame_mem_budget = realm.frame_mem_budget();
                        }
                        let fast_fit = !realm.seeded(counts::Seed::ChargeAfterRefusal)
                            && depth < 10_000
                            && !callee_body.preserve_args
                            && end < Frame::MAX_INDEX
                            && end
                                .checked_mul(8)
                                .and_then(|b| b.checked_add((depth + 1) * 48))
                                .is_some_and(|need| need <= frame_mem_budget);
                        realm.count_call(counts::ORDINARY);
                        if fast_fit {
                            #[cfg(debug_assertions)]
                            counts::bump(&realm.state.counts.frames, 1);
                            #[cfg(debug_assertions)]
                            counts::bump(&realm.state.counts.fuel_checks, 1);
                            let clear_start = if realm.seeded(counts::Seed::StaleCallArgument) {
                                top
                            } else {
                                (at + argc).min(top)
                            };
                            let ff = callee_body.frame_fuel;
                            if ff != 0 {
                                if clear_start < top {
                                    realm.regs[clear_start..top].fill(V::UNDEFINED);
                                }
                                #[cfg(test)]
                                let ff = ff * realm.debit_scale;
                                if ff > rem {
                                    rem = 0;
                                    sync_fuel!();
                                    return Err(Failure::Limit(LimitKind::Fuel));
                                }
                                rem -= ff;
                                if end > top {
                                    if REGS && end <= realm.regs.capacity() {
                                        ops::regs_fill_undef_and_set_len(&mut realm.regs, top, end);
                                    } else {
                                        grow_regs_undef(&mut realm.regs, top, end);
                                    }
                                    record_regs_init!(end);
                                }
                            } else if REGS && end <= realm.regs.capacity() {
                                #[cfg(debug_assertions)]
                                let skip_blocked = seeded || record_words;
                                #[cfg(not(debug_assertions))]
                                let skip_blocked = false;
                                let def_fuel = callee_body.def_prefix_len as u64;
                                #[cfg(test)]
                                let fuel_ok = realm.debit_scale == 1 && rem >= def_fuel;
                                #[cfg(not(test))]
                                let fuel_ok = rem >= def_fuel;
                                if !skip_blocked
                                    && def_fuel != 0
                                    && top <= at + count
                                    && fuel_ok
                                    && realm.regs.as_ptr() as usize == regs_init_ptr
                                    && end <= regs_init_len
                                {
                                    let zero_end =
                                        (at + callee_body.skip_zero_from as usize).max(clear_start);
                                    ops::regs_fill_prefix_and_set_len(
                                        &mut realm.regs,
                                        clear_start,
                                        zero_end,
                                        end,
                                    );
                                } else {
                                    ops::regs_fill_undef_and_set_len(
                                        &mut realm.regs,
                                        clear_start,
                                        end,
                                    );
                                    record_regs_init!(end);
                                }
                            } else {
                                grow_regs_undef(&mut realm.regs, clear_start, end);
                                record_regs_init!(end);
                            }
                            realm.reservations = realm.reservations.wrapping_add(1);
                            let frame = Frame::new_fast(
                                callee_func,
                                target,
                                at as u32,
                                top as u32,
                                argc as u32,
                                dest,
                            );
                            if realm.frames.len() < realm.frames.capacity() {
                                ops::frame_push_unchecked(&mut realm.frames, frame);
                            } else {
                                push_frame_cold(&mut realm.frames, frame);
                            }
                            func = callee_func;
                            base = at;
                            closure = target;
                            body = callee_body;
                            code_base = body.code.as_ptr();
                            ip = code_base;
                            fp = RawPtrRegs(realm.regs[base..].as_mut_ptr());
                            continue;
                        }
                        sync_fuel!();
                        match realm.frame_in_place(callee_func, target, at, argc, dest) {
                            Ok(()) => {
                                rem = realm.remaining;
                                entry_rem = rem;
                                frame_mem_budget = realm.frame_mem_budget();
                                last_closure = V::HOLE;
                                regs_init_ptr = realm.regs.as_ptr() as usize;
                                regs_init_len = realm.regs.len();
                                func = callee_func;
                                base = at;
                                closure = target;
                                body = callee_body;
                                code_base = body.code.as_ptr();
                                ip = code_base;
                                fp = RawPtrRegs(realm.regs[base..].as_mut_ptr());
                                continue;
                            }
                            Err(Failure::Thrown(msg)) => {
                                break LoopExit::Thrown(msg, pc);
                            }
                            Err(e) => return Err(e),
                        }
                    }
                } else if (opcode == dispatch::CALL
                    || (opcode == dispatch::CALL_WINDOWED && !body.windows))
                    && !call_seeded
                {
                    let argc = ((word.0 >> 44) as u8 as usize)
                        + usize::from(opcode == dispatch::CALL_WINDOWED);
                    let target = fp.get(word.b());
                    if argc <= 9 {
                        let resolved = if target == last_closure {
                            Some((last_func, last_body))
                        } else if target.handle_id(K::Closure).is_some() {
                            if let Some((cf, cb)) =
                                resolve_closure_call::<FETCH, VALUE, OBJECT>(realm, &p, target)
                            {
                                last_closure = target;
                                last_func = cf;
                                last_body = cb;
                                Some((cf, cb))
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        if let Some((callee_func, callee_body)) = resolved {
                            let pc = ptr_diff(ip, code_base) as u32;
                            let saved_pc = if realm.seeded(counts::Seed::FramePcOffByOne) {
                                pc.saturating_sub(1)
                            } else {
                                pc
                            };
                            realm.frames.last_mut().unwrap().pc = saved_pc;
                            let first_arg = word.c();
                            let dest = word.a() as u32;
                            let top = realm.regs.len();
                            let count = callee_body.registers as usize;
                            let end = top.saturating_add(count);
                            let depth = realm.frames.len();
                            if frame_mem_budget == usize::MAX {
                                frame_mem_budget = realm.frame_mem_budget();
                            }
                            let fast_fit = !realm.seeded(counts::Seed::ChargeAfterRefusal)
                                && depth < 10_000
                                && !callee_body.preserve_args
                                && end < Frame::MAX_INDEX
                                && end
                                    .checked_mul(8)
                                    .and_then(|b| b.checked_add((depth + 1) * 48))
                                    .is_some_and(|need| need <= frame_mem_budget);
                            if fast_fit {
                                realm.count_call(counts::ORDINARY);
                                #[cfg(debug_assertions)]
                                counts::bump(&realm.state.counts.frames, 1);
                                #[cfg(debug_assertions)]
                                counts::bump(&realm.state.counts.fuel_checks, 1);
                                let ff = callee_body.frame_fuel;
                                if ff != 0 {
                                    #[cfg(test)]
                                    let ff = ff * realm.debit_scale;
                                    if ff > rem {
                                        rem = 0;
                                        sync_fuel!();
                                        return Err(Failure::Limit(LimitKind::Fuel));
                                    }
                                    rem -= ff;
                                }
                                realm.reservations = realm.reservations.wrapping_add(1);
                                if REGS && end <= realm.regs.capacity() {
                                    ops::regs_fill_undef_and_set_len(&mut realm.regs, top, end);
                                } else {
                                    grow_regs_undef(&mut realm.regs, top, end);
                                }
                                record_regs_init!(end);
                                let n = argc.min(count);
                                if n > 0 {
                                    realm
                                        .regs
                                        .copy_within(base + first_arg..base + first_arg + n, top);
                                    #[cfg(debug_assertions)]
                                    counts::bump(&realm.state.counts.copied_registers, n as u64);
                                }
                                let frame = Frame::new_fast(
                                    callee_func,
                                    target,
                                    top as u32,
                                    top as u32,
                                    argc as u32,
                                    dest,
                                );
                                if realm.frames.len() < realm.frames.capacity() {
                                    ops::frame_push_unchecked(&mut realm.frames, frame);
                                } else {
                                    push_frame_cold(&mut realm.frames, frame);
                                }
                                func = callee_func;
                                base = top;
                                closure = target;
                                body = callee_body;
                                code_base = body.code.as_ptr();
                                ip = code_base;
                                fp = RawPtrRegs(realm.regs[base..].as_mut_ptr());
                                continue;
                            }
                            sync_fuel!();
                            match push_copy_call(
                                realm,
                                callee_func,
                                target,
                                base,
                                first_arg,
                                argc,
                                dest,
                            ) {
                                Ok(()) => {
                                    rem = realm.remaining;
                                    entry_rem = rem;
                                    frame_mem_budget = realm.frame_mem_budget();
                                    last_closure = V::HOLE;
                                    regs_init_ptr = realm.regs.as_ptr() as usize;
                                    regs_init_len = realm.regs.len();
                                    func = callee_func;
                                    base = realm.frames.last().unwrap().base();
                                    closure = target;
                                    body = callee_body;
                                    code_base = body.code.as_ptr();
                                    ip = code_base;
                                    fp = RawPtrRegs(realm.regs[base..].as_mut_ptr());
                                    continue;
                                }
                                Err(Failure::Thrown(msg)) => {
                                    break LoopExit::Thrown(msg, pc);
                                }
                                Err(e) => return Err(e),
                            }
                        }
                    }
                    if opcode == dispatch::CALL && argc >= 2 && target.core_id().is_some() {
                        let pc = ptr_diff(ip, code_base) as u32;
                        let saved_pc = if realm.seeded(counts::Seed::FramePcOffByOne) {
                            pc.saturating_sub(1)
                        } else {
                            pc
                        };
                        realm.frames.last_mut().unwrap().pc = saved_pc;
                        sync_fuel!();
                        match try_fast_construct_call(
                            realm,
                            target,
                            base,
                            word.c(),
                            argc,
                            word.a() as u32,
                        ) {
                            Ok(Some(Some((callee_func, callee_ctor)))) => {
                                rem = realm.remaining;
                                entry_rem = rem;
                                frame_mem_budget = usize::MAX;
                                fast_return_floor = fast_return_floor.max(realm.frames.len());
                                last_closure = V::HOLE;
                                regs_init_ptr = realm.regs.as_ptr() as usize;
                                regs_init_len = realm.regs.len();
                                func = callee_func;
                                base = realm.frames.last().unwrap().base();
                                closure = callee_ctor;
                                body = if FETCH {
                                    ops::table_get(&p.functions, func as usize)
                                } else {
                                    &p.functions[func as usize]
                                };
                                code_base = body.code.as_ptr();
                                ip = code_base;
                                fp = RawPtrRegs(realm.regs[base..].as_mut_ptr());
                                continue;
                            }
                            Ok(Some(None)) => {
                                rem = realm.remaining;
                                entry_rem = rem;
                                frame_mem_budget = usize::MAX;
                                last_closure = V::HOLE;
                                continue;
                            }
                            Ok(None) => {
                                rem = realm.remaining;
                                entry_rem = rem;
                            }
                            Err(Failure::Thrown(msg)) => {
                                break LoopExit::Thrown(msg, pc);
                            }
                            Err(e) => return Err(e),
                        }
                    }
                } else if let Some([a, key, c, site_idx]) = word.packed_operands(Op::SetProp) {
                    sync_fuel!();
                    let obj = fp.get(a as usize);
                    let val = fp.get(c as usize);
                    #[cfg(debug_assertions)]
                    let store_seeds = (
                        realm.seeded(counts::Seed::GeneralStores),
                        realm.seeded(counts::Seed::StoreUnchecked),
                        realm.seeded(counts::Seed::FeedbackRows),
                    );
                    match store_hit_values::<FETCH, VALUE, OBJECT>(
                        &mut realm.state,
                        &mut realm.feedback,
                        &mut realm.remaining,
                        #[cfg(test)]
                        realm.debit_scale,
                        #[cfg(debug_assertions)]
                        store_seeds,
                        obj,
                        val,
                        key,
                        site_idx,
                        body.site_row,
                    ) {
                        Ok(true) => {
                            rem = realm.remaining;
                            entry_rem = rem;
                            continue;
                        }
                        Ok(false) => {
                            match realm.store_add_hit(obj, val, key, site_idx, body.site_row) {
                                Ok(ic::AddOutcome::HitInPlace) => {
                                    rem = realm.remaining;
                                    entry_rem = rem;
                                    continue;
                                }
                                Ok(ic::AddOutcome::HitAllocated) => {
                                    rem = realm.remaining;
                                    entry_rem = rem;
                                    frame_mem_budget = usize::MAX;
                                    continue;
                                }
                                Ok(ic::AddOutcome::Miss) => {
                                    rem = realm.remaining;
                                    entry_rem = rem;
                                }
                                Err(e) => {
                                    let pc = ptr_diff(ip, code_base) as u32;
                                    realm.frames.last_mut().unwrap().pc = pc;
                                    return Err(e);
                                }
                            }
                        }
                        Err(e) => {
                            let pc = ptr_diff(ip, code_base) as u32;
                            realm.frames.last_mut().unwrap().pc = pc;
                            return Err(e);
                        }
                    }
                } else if opcode == Op::StoreCell as u8
                    && strings_v6
                    && !realm.seeded(counts::Seed::CellRewrite)
                {
                    #[cfg(debug_assertions)]
                    let ok = !seeded;
                    #[cfg(not(debug_assertions))]
                    let ok = true;
                    if ok {
                        let cell = fp.get(word.a());
                        let val = fp.get(word.b());
                        if cell.handle_id(K::Cell).is_some()
                            && realm.state.heap.set_word(cell, 0, val).is_ok()
                        {
                            continue;
                        }
                    }
                }
                sync_fuel!();
                let pc = ptr_diff(ip, code_base) as u32;
                let saved_pc = if realm.seeded(counts::Seed::FramePcOffByOne) {
                    pc.saturating_sub(1)
                } else {
                    pc
                };
                realm.frames.last_mut().unwrap().pc = saved_pc;
                let inst = unpack_word::<FETCH>(body, word);
                #[cfg(debug_assertions)]
                counts::bump(&realm.state.counts.general[inst.op as usize], 1);
                break LoopExit::Execute(inst, pc);
            }
        } else {
            let mut pc = f.pc;
            let inst = loop {
                if realm.remaining == 0 {
                    realm.frames.last_mut().unwrap().pc = pc;
                    return Err(Failure::Limit(LimitKind::Fuel));
                }
                let start = pc as usize;
                let (first, slice) = if FETCH {
                    ops::fetch_span(&body.code, start, realm.remaining)
                } else {
                    let first = body.code[start];
                    let span = first.span().min(realm.remaining) as usize;
                    (first, &body.code[start..start + span])
                };
                if let Some(index) = first.reduction_index() {
                    let reduction = if FETCH {
                        ops::table_get(&body.reductions, index)
                    } else {
                        &body.reductions[index]
                    };
                    if realm.reduce_bytes(reduction, base).is_some() {
                        #[cfg(debug_assertions)]
                        counts::bump(&realm.state.counts.reductions, 1);
                        continue;
                    }
                }
                let span = slice.len();
                let mut cold = None;
                let mut used = span;
                let mut extra = 0u64;
                let mut end = span;
                #[cfg(debug_assertions)]
                let span_seeds = (
                    realm.seeded(counts::Seed::SpanReads),
                    realm.seeded(counts::Seed::SpanAbsenceUnguarded),
                    realm.seeded(counts::Seed::PrototypeIdentity),
                    realm.seeded(counts::Seed::SiblingParent),
                    realm.seeded(counts::Seed::DictionarySlotShaped),
                    realm.seeded(counts::Seed::SiteMiss),
                    realm.seeded(counts::Seed::FeedbackRows),
                );
                let const_strings_ok = strings_v6
                    && !realm.constant_strings_stale
                    && !realm.seeded(counts::Seed::ConstantStrings)
                    && realm.constant_strings.len() == p.constants.len();
                let const_strings = &realm.constant_strings[..];
                let string_gen = realm.string_generation;
                let state = &mut realm.state;
                let mut inline = InlineReadsRaw::new(
                    &state.heap,
                    &state.attributes,
                    state.object_proto,
                    &mut realm.feedback,
                    body.site_row,
                    #[cfg(debug_assertions)]
                    span_seeds,
                );
                let globals = &mut state.globals;
                let remaining = realm.remaining;
                let regs_slice = &mut realm.regs[base..];
                macro_rules! run_span {
                    ($regs:expr) => {{
                        let mut regs = $regs;
                        for (offset, &word) in slice.iter().enumerate() {
                            if offset == end {
                                used = end;
                                break;
                            }
                            pc += 1;
                            #[cfg(debug_assertions)]
                            counts::bump(&state.counts.ops[word.count_opcode() as usize], 1);
                            #[cfg(debug_assertions)]
                            if (seeded && word.seeded_general())
                                || (record_words && word.reads_record())
                            {
                                cold = Some(word);
                                used = offset + 1;
                                break;
                            }
                            match step::<FETCH, VALUE, OBJECT, _>(
                                word,
                                &mut regs,
                                globals,
                                &state.heap,
                                closure,
                                &p.constants,
                            ) {
                                Step::Next => continue,
                                Step::Jump(target) => {
                                    pc = target;
                                    used = offset + 1;
                                    break;
                                }
                                Step::Cold => {}
                            }
                            if word.rare() {
                                match step_rare::<FETCH, VALUE, _>(
                                    word,
                                    &mut regs,
                                    closure,
                                    helpers,
                                    bitwise_enabled,
                                ) {
                                    Step::Next => continue,
                                    Step::Jump(target) => {
                                        pc = target;
                                        used = offset + 1;
                                        break;
                                    }
                                    Step::Cold => {}
                                }
                            }
                            let read = if word.loads_constant() {
                                if const_strings_ok {
                                    inline_constant::<FETCH>(
                                        word,
                                        &p.constants,
                                        const_strings,
                                        string_gen,
                                    )
                                } else {
                                    None
                                }
                            } else {
                                let read = inline.execute::<FETCH, VALUE, OBJECT, _>(word, &regs);
                                #[cfg(debug_assertions)]
                                if read.is_some() {
                                    counts::bump(&state.counts.inline_reads, 1);
                                }
                                read
                            };
                            if let Some((dest, value, fuel)) = read {
                                if fuel > remaining - (offset as u64 + 1) - extra {
                                    realm.frames.last_mut().unwrap().pc = pc;
                                    spend_raw(realm, remaining)?;
                                    return Err(Failure::Limit(LimitKind::Fuel));
                                }
                                extra += fuel;
                                end = (span as u64).min(remaining - extra) as usize;
                                regs.set(dest, value);
                                continue;
                            }
                            cold = Some(word);
                            used = offset + 1;
                            break;
                        }
                    }};
                }
                if REGS {
                    run_span!(RawSliceRegs(regs_slice));
                } else {
                    run_span!(SafeRegs(regs_slice));
                }
                #[cfg(test)]
                {
                    realm.block_debits += 1;
                }
                spend_raw(realm, used as u64 + extra)?;
                let Some(word) = cold else { continue };
                realm.frames.last_mut().unwrap().pc = pc;
                if let Some([a, key, c, site_idx]) = word.packed_operands(Op::SetProp) {
                    let (obj, val) = if REGS {
                        let regs = &realm.regs[base..];
                        (
                            ops::reg_get(regs, a as usize),
                            ops::reg_get(regs, c as usize),
                        )
                    } else {
                        (realm.regs[base + a as usize], realm.regs[base + c as usize])
                    };
                    #[cfg(debug_assertions)]
                    let store_seeds = (
                        realm.seeded(counts::Seed::GeneralStores),
                        realm.seeded(counts::Seed::StoreUnchecked),
                        realm.seeded(counts::Seed::FeedbackRows),
                    );
                    if store_hit_values::<FETCH, VALUE, OBJECT>(
                        &mut realm.state,
                        &mut realm.feedback,
                        &mut realm.remaining,
                        #[cfg(test)]
                        realm.debit_scale,
                        #[cfg(debug_assertions)]
                        store_seeds,
                        obj,
                        val,
                        key,
                        site_idx,
                        body.site_row,
                    )? || realm.store_add_hit(obj, val, key, site_idx, body.site_row)?
                        != ic::AddOutcome::Miss
                    {
                        continue;
                    }
                }
                let inst = unpack_word::<FETCH>(body, word);
                #[cfg(debug_assertions)]
                counts::bump(&realm.state.counts.general[inst.op as usize], 1);
                break inst;
            };
            LoopExit::Execute(inst, pc)
        };
        let (inst, pc) = match exit {
            LoopExit::Execute(inst, pc) => (inst, pc),
            LoopExit::Thrown(message, pc) => {
                let thrown = realm.thrown_value(&message)?;
                realm.record_throw_site(thrown, func, pc.saturating_sub(1));
                if let Some(value) = realm.unwind_throw(&p, boundary, thrown, host)? {
                    return Ok(value);
                }
                continue;
            }
        };
        let scratch = realm.roots.len();
        let step = realm.execute(inst, host);
        realm.roots.truncate(scratch);
        let thrown = match step {
            Ok(Control::Next) => continue,
            Ok(Control::Return(value)) if !realm.special_return() => {
                let value = realm.constructor_result(value);
                let frame = realm.pop();
                if realm.frames.len() == boundary {
                    return Ok(value);
                }
                realm.store_call(frame.dest, Some(value))?;
                continue;
            }
            Ok(Control::Return(value)) => {
                let segment = match realm.pause.take() {
                    Some((frame, kind)) => Segment::Paused { frame, value, kind },
                    None => Segment::Returned(value),
                };
                match realm.return_segment(segment, host) {
                    Ok((dest, value)) => {
                        if realm.frames.len() == boundary {
                            if let Some(value) = value {
                                return Ok(value);
                            }
                        }
                        realm.store_call(dest, value)?;
                        continue;
                    }
                    Err(Failure::Thrown(message)) if realm.frames.len() > boundary => {
                        realm.thrown_value(&message)?
                    }
                    Err(failure) => return Err(failure),
                }
            }
            Ok(Control::Throw(value)) => value,
            Err(Failure::Thrown(message)) => realm.thrown_value(&message)?,
            Err(failure) => return Err(failure),
        };
        realm.record_throw_site(thrown, func, pc.saturating_sub(1));
        if let Some(value) = realm.unwind_throw(&p, boundary, thrown, host)? {
            return Ok(value);
        }
    }
}

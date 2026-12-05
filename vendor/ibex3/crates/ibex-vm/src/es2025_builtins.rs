//! ES2024/ES2025 built-in methods: spec-compliant Promise combinators, Set methods,
//! Iterator helpers, `Array.fromAsync`, `RegExp.escape`, `Math.sumPrecise`,
//! `Map`/`WeakMap.prototype.getOrInsertComputed`, `Uint8Array.prototype.setFromBase64`,
//! `ArrayBuffer.prototype.sliceToImmutable`, and Annex B String HTML methods.

use crate::builtins::BuiltinId;
use crate::collections::{
    SYM_ITERATOR, alloc_collection, set_add, set_delete, set_has, symbol_to_prop_key,
};
use crate::object::{alloc_array, alloc_native_fn, array_set, get_prop_result};
use crate::promise::{
    PROMISE_FULFILLED, PROMISE_REJECTED, alloc_promise, builtin_promise_resolve,
    make_resolver_pair, perform_promise_then, settle_promise,
};
use crate::proxy::is_callable;
use crate::string::value_to_bool;
use crate::vm::{BoundCallback, Vm};
use ibex_heap::{CellHeader, CellKind, ElementsKind};
use ibex_value::{HeapPtr32, Value};

/// Collect an iterable into a `Vec<Value>`, returning `Err(exc)` WITHOUT closing the iterator
/// if `next()`, `.done`, or `.value` throws (per ES2024 `PerformPromiseAll`/`Race`/`Any`).
fn collect_iterable_no_close_on_step(vm: &mut Vm, iterable: Value) -> Result<Vec<Value>, Value> {
    if iterable.is_null() || iterable.is_undefined() {
        return Err(vm.make_type_error("value is not iterable"));
    }
    let saved = vm.push_root(iterable);
    let sym_atom = vm.roots.atoms.intern(&symbol_to_prop_key(SYM_ITERATOR));
    let method = get_prop_result(vm, vm.root_at(saved), sym_atom, None)
        .inspect_err(|_| vm.pop_roots(saved))?;
    if !is_callable(vm, method) {
        vm.pop_roots(saved);
        return Err(vm.make_type_error("value is not iterable"));
    }
    let iter = vm
        .call_value(method, vm.root_at(saved), &[])
        .inspect_err(|_| vm.pop_roots(saved))?;
    if !iter.is_object() {
        vm.pop_roots(saved);
        return Err(vm.make_type_error("Iterator result is not an object"));
    }
    let r_iter = vm.push_root(iter);
    let a_next = vm.roots.atoms.intern("next");
    let a_done = vm.roots.atoms.intern("done");
    let a_value = vm.roots.atoms.intern("value");
    let next_fn = get_prop_result(vm, vm.root_at(r_iter), a_next, None)
        .inspect_err(|_| vm.pop_roots(saved))?;
    if !is_callable(vm, next_fn) {
        vm.pop_roots(saved);
        return Err(vm.make_type_error("iterator.next is not a function"));
    }
    let r_next = vm.push_root(next_fn);
    let mut item_roots = Vec::new();
    loop {
        let step = vm
            .call_value(vm.root_at(r_next), vm.root_at(r_iter), &[])
            .inspect_err(|_| vm.pop_roots(saved))?;
        if !step.is_object() {
            vm.pop_roots(saved);
            return Err(vm.make_type_error("Iterator result is not an object"));
        }
        let r_step = vm.push_root(step);
        let done_v = get_prop_result(vm, vm.root_at(r_step), a_done, None)
            .inspect_err(|_| vm.pop_roots(saved))?;
        if unsafe { value_to_bool(vm.heap.cage_base(), done_v) } {
            vm.pop_roots(r_step);
            break;
        }
        let val = get_prop_result(vm, vm.root_at(r_step), a_value, None)
            .inspect_err(|_| vm.pop_roots(saved))?;
        vm.pop_roots(r_step);
        item_roots.push(vm.push_root(val));
    }
    let out: Vec<Value> = item_roots.into_iter().map(|r| vm.root_at(r)).collect();
    vm.pop_roots(saved);
    Ok(out)
}

/// ES2024 `Promise.all` (`kind = 0`), `Promise.race` (`1`), `Promise.allSettled` (`2`),
/// `Promise.any` (`3`) with `IfAbruptRejectPromise`, non-closing step/value errors, and
/// custom constructor `C` support (`C.resolve(item).then(onFulfilled, onRejected)`).
pub fn builtin_promise_combinator_spec(
    vm: &mut Vm,
    kind: u8,
    this_val: Value,
    args: &[Value],
) -> Result<Value, Value> {
    if !this_val.is_object() {
        return Err(vm.make_type_error("Promise combinator called on non-object"));
    }
    let iterable = args.first().copied().unwrap_or(Value::UNDEFINED);
    let promise_ctor = Value::from_object(vm.roots.intrinsics.promise_ctor);
    let is_builtin_promise = this_val == promise_ctor;

    let saved = vm.push_root(this_val);
    let r_iter = vm.push_root(iterable);

    // 1. GetPromiseResolve(C) + NewPromiseCapability(C)
    let a_resolve = vm.roots.atoms.intern("resolve");
    let a_then = vm.roots.atoms.intern("then");
    let out_p = alloc_promise(vm).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let r_out = vm.push_root(Value::from_object(out_p));

    let items = match collect_iterable_no_close_on_step(vm, vm.root_at(r_iter)) {
        Ok(v) => v,
        Err(exc) => {
            let p_live = vm.root_at(r_out).as_ptr().unwrap();
            let _ = settle_promise(vm, p_live, PROMISE_REJECTED, exc);
            let out = vm.root_at(r_out);
            vm.pop_roots(saved);
            return Ok(out);
        }
    };
    let count = items.len();
    let items_base = vm.roots.handles.len();
    for &item in &items {
        vm.push_root(item);
    }

    let c_resolve = if is_builtin_promise {
        Value::UNDEFINED
    } else {
        match get_prop_result(vm, vm.root_at(saved), a_resolve, None) {
            Ok(v) if is_callable(vm, v) => v,
            Ok(_) => {
                let err = vm.make_type_error("Promise resolve is not a function");
                let p_live = vm.root_at(r_out).as_ptr().unwrap();
                let _ = settle_promise(vm, p_live, PROMISE_REJECTED, err);
                let out = vm.root_at(r_out);
                vm.pop_roots(saved);
                return Ok(out);
            }
            Err(exc) => {
                let p_live = vm.root_at(r_out).as_ptr().unwrap();
                let _ = settle_promise(vm, p_live, PROMISE_REJECTED, exc);
                let out = vm.root_at(r_out);
                vm.pop_roots(saved);
                return Ok(out);
            }
        }
    };
    let r_c_resolve = vm.push_root(c_resolve);

    if count == 0 {
        match kind {
            0 | 2 => {
                let empty = alloc_array(vm, 0, ElementsKind::PackedValues).map_err(|_| {
                    vm.pop_roots(saved);
                    vm.make_range_error("Out of memory")
                })?;
                let p_live = vm.root_at(r_out).as_ptr().unwrap();
                let _ = settle_promise(vm, p_live, PROMISE_FULFILLED, Value::from_object(empty));
            }
            3 => {
                let err = vm.make_type_error("All promises were rejected");
                let p_live = vm.root_at(r_out).as_ptr().unwrap();
                let _ = settle_promise(vm, p_live, PROMISE_REJECTED, err);
            }
            _ => {}
        }
        let out = vm.root_at(r_out);
        vm.pop_roots(saved);
        return Ok(out);
    }

    if kind == 1 {
        let out_ptr = vm.root_at(r_out).as_ptr().unwrap();
        let (res_fn, rej_fn) = make_resolver_pair(vm, out_ptr).map_err(|_| {
            vm.pop_roots(saved);
            vm.make_range_error("Out of memory")
        })?;
        let r_rf = vm.push_root(res_fn);
        let r_rj = vm.push_root(rej_fn);
        for i in 0..count {
            let item = vm.root_at(items_base + i);
            let p_res = if is_builtin_promise {
                builtin_promise_resolve(vm, &[item])
            } else {
                vm.call_value(vm.root_at(r_c_resolve), vm.root_at(saved), &[item])
            };
            let p_val = match p_res {
                Ok(v) => v,
                Err(exc) => {
                    let p_live = vm.root_at(r_out).as_ptr().unwrap();
                    let _ = settle_promise(vm, p_live, PROMISE_REJECTED, exc);
                    let out = vm.root_at(r_out);
                    vm.pop_roots(saved);
                    return Ok(out);
                }
            };
            let r_p = vm.push_root(p_val);
            if is_builtin_promise
                && p_val.is_object()
                && unsafe {
                    (*(vm.heap.ptr_to_raw(p_val.as_ptr().unwrap()) as *const CellHeader)).kind()
                } == Some(CellKind::Promise)
            {
                let p_ptr = vm.root_at(r_p).as_ptr().unwrap();
                let rf = vm.root_at(r_rf);
                let rj = vm.root_at(r_rj);
                let _ = perform_promise_then(vm, p_ptr, rf, rj, HeapPtr32::NULL);
            } else {
                let then_fn = get_prop_result(vm, vm.root_at(r_p), a_then, None);
                if let Ok(tf) = then_fn
                    && is_callable(vm, tf)
                {
                    let rf = vm.root_at(r_rf);
                    let rj = vm.root_at(r_rj);
                    if let Err(exc) = vm.call_value(tf, vm.root_at(r_p), &[rf, rj]) {
                        let p_live = vm.root_at(r_out).as_ptr().unwrap();
                        let _ = settle_promise(vm, p_live, PROMISE_REJECTED, exc);
                        let out = vm.root_at(r_out);
                        vm.pop_roots(saved);
                        return Ok(out);
                    }
                }
            }
            vm.pop_roots(r_p);
        }
        let out = vm.root_at(r_out);
        vm.pop_roots(saved);
        return Ok(out);
    }

    // Promise.all / allSettled / any
    let results_arr = alloc_array(vm, count, ElementsKind::PackedValues).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let r_arr = vm.push_root(Value::from_object(results_arr));
    for i in 0..count {
        let arr_ptr = vm.root_at(r_arr).as_ptr().unwrap();
        let _ = array_set(vm, arr_ptr, i, Value::UNDEFINED);
    }
    let counter_pin = vm.pin_combinator_remaining(count as u32);
    let settled_pin = vm.pin_promise_settled(false);

    for i in 0..count {
        let item = vm.root_at(items_base + i);
        let p_res = if is_builtin_promise {
            builtin_promise_resolve(vm, &[item])
        } else {
            vm.call_value(vm.root_at(r_c_resolve), vm.root_at(saved), &[item])
        };
        let p_val = match p_res {
            Ok(v) => v,
            Err(exc) => {
                vm.unpin_settled(settled_pin);
                vm.unpin_counter(counter_pin);
                let p_live = vm.root_at(r_out).as_ptr().unwrap();
                let _ = settle_promise(vm, p_live, PROMISE_REJECTED, exc);
                let out = vm.root_at(r_out);
                vm.pop_roots(saved);
                return Ok(out);
            }
        };
        let r_p = vm.push_root(p_val);

        let ful_fn =
            alloc_native_fn(vm, BuiltinId::BoundCallback as u32, "", u32::MAX).map_err(|_| {
                vm.unpin_settled(settled_pin);
                vm.unpin_counter(counter_pin);
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
        let out_live = vm.root_at(r_out).as_ptr().unwrap();
        let arr_live = vm.root_at(r_arr).as_ptr().unwrap();
        let cid = vm.pinned_counter(counter_pin);
        let sid = vm.pinned_settled(settled_pin);
        vm.attach_bound_callback(
            ful_fn,
            BoundCallback::PromiseCombStep {
                kind,
                is_reject: false,
                index: i as u32,
                out_promise: out_live,
                results_arr: arr_live,
                counter_id: cid,
                settled_id: sid,
            },
        );
        let r_ful = vm.push_root(Value::from_object(ful_fn));

        let rej_fn =
            alloc_native_fn(vm, BuiltinId::BoundCallback as u32, "", u32::MAX).map_err(|_| {
                vm.unpin_settled(settled_pin);
                vm.unpin_counter(counter_pin);
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
        let out_live = vm.root_at(r_out).as_ptr().unwrap();
        let arr_live = vm.root_at(r_arr).as_ptr().unwrap();
        let cid = vm.pinned_counter(counter_pin);
        let sid = vm.pinned_settled(settled_pin);
        vm.attach_bound_callback(
            rej_fn,
            BoundCallback::PromiseCombStep {
                kind,
                is_reject: true,
                index: i as u32,
                out_promise: out_live,
                results_arr: arr_live,
                counter_id: cid,
                settled_id: sid,
            },
        );
        let r_rej = vm.push_root(Value::from_object(rej_fn));

        let p_live = vm.root_at(r_p);
        let is_real_p = p_live.is_object()
            && unsafe {
                (*(vm.heap.ptr_to_raw(p_live.as_ptr().unwrap()) as *const CellHeader)).kind()
            } == Some(CellKind::Promise);
        if is_builtin_promise && is_real_p {
            let p_ptr = p_live.as_ptr().unwrap();
            let _ = perform_promise_then(
                vm,
                p_ptr,
                vm.root_at(r_ful),
                vm.root_at(r_rej),
                HeapPtr32::NULL,
            );
        } else {
            let then_res = get_prop_result(vm, p_live, a_then, None);
            match then_res {
                Ok(tf) if is_callable(vm, tf) => {
                    if let Err(exc) =
                        vm.call_value(tf, vm.root_at(r_p), &[vm.root_at(r_ful), vm.root_at(r_rej)])
                    {
                        vm.unpin_settled(settled_pin);
                        vm.unpin_counter(counter_pin);
                        let p_out = vm.root_at(r_out).as_ptr().unwrap();
                        let _ = settle_promise(vm, p_out, PROMISE_REJECTED, exc);
                        let out = vm.root_at(r_out);
                        vm.pop_roots(saved);
                        return Ok(out);
                    }
                }
                Ok(_) => {
                    let err = vm.make_type_error("then is not a function");
                    vm.unpin_settled(settled_pin);
                    vm.unpin_counter(counter_pin);
                    let p_out = vm.root_at(r_out).as_ptr().unwrap();
                    let _ = settle_promise(vm, p_out, PROMISE_REJECTED, err);
                    let out = vm.root_at(r_out);
                    vm.pop_roots(saved);
                    return Ok(out);
                }
                Err(exc) => {
                    vm.unpin_settled(settled_pin);
                    vm.unpin_counter(counter_pin);
                    let p_out = vm.root_at(r_out).as_ptr().unwrap();
                    let _ = settle_promise(vm, p_out, PROMISE_REJECTED, exc);
                    let out = vm.root_at(r_out);
                    vm.pop_roots(saved);
                    return Ok(out);
                }
            }
        }
        vm.pop_roots(r_p);
    }

    vm.unpin_settled(settled_pin);
    vm.unpin_counter(counter_pin);
    let out = vm.root_at(r_out);
    vm.pop_roots(saved);
    Ok(out)
}

// =============================================================================
// ES2025 Set.prototype methods: union, intersection, difference,
// symmetricDifference, isSubsetOf, isSupersetOf, isDisjointFrom
// =============================================================================

fn require_set_receiver(vm: &mut Vm, this: Value) -> Result<HeapPtr32, Value> {
    if let Some(p) = this.as_ptr().filter(|_| this.is_object()) {
        let hdr = unsafe { *(vm.heap.ptr_to_raw(p) as *const CellHeader) };
        if hdr.kind() == Some(CellKind::Set) {
            return Ok(p);
        }
    }
    Err(vm.make_type_error("Method Set.prototype called on incompatible receiver"))
}

struct SetRecord {
    size: f64,
    has_root: usize,
    keys_root: usize,
}

fn get_set_record(vm: &mut Vm, other: Value, base_root: usize) -> Result<SetRecord, Value> {
    if !other.is_object() {
        vm.pop_roots(base_root);
        return Err(vm.make_type_error("Set method argument must be an object"));
    }
    let r_other = vm.push_root(other);
    let a_size = vm.roots.atoms.intern("size");
    let a_has = vm.roots.atoms.intern("has");
    let a_keys = vm.roots.atoms.intern("keys");
    let raw_size = get_prop_result(vm, vm.root_at(r_other), a_size, None)
        .inspect_err(|_| vm.pop_roots(base_root))?;
    let num_size =
        crate::coerce::to_number(vm, raw_size).inspect_err(|_| vm.pop_roots(base_root))?;
    if num_size.is_nan() {
        vm.pop_roots(base_root);
        return Err(vm.make_type_error("Set-like size is NaN"));
    }
    let int_size = if num_size.is_infinite() {
        num_size
    } else {
        num_size.trunc()
    };
    if int_size < 0.0 {
        vm.pop_roots(base_root);
        return Err(vm.make_range_error("Set-like size must be non-negative"));
    }
    let has_fn = get_prop_result(vm, vm.root_at(r_other), a_has, None)
        .inspect_err(|_| vm.pop_roots(base_root))?;
    if !is_callable(vm, has_fn) {
        vm.pop_roots(base_root);
        return Err(vm.make_type_error("Set-like object has non-callable 'has'"));
    }
    let has_root = vm.push_root(has_fn);
    let keys_fn = get_prop_result(vm, vm.root_at(r_other), a_keys, None)
        .inspect_err(|_| vm.pop_roots(base_root))?;
    if !is_callable(vm, keys_fn) {
        vm.pop_roots(base_root);
        return Err(vm.make_type_error("Set-like object has non-callable 'keys'"));
    }
    let keys_root = vm.push_root(keys_fn);
    Ok(SetRecord {
        size: int_size,
        has_root,
        keys_root,
    })
}

fn iter_set_keys(vm: &mut Vm, other: Value, keys_fn: Value) -> Result<Vec<Value>, Value> {
    let saved = vm.push_root(other);
    let iter = vm
        .call_value(keys_fn, other, &[])
        .inspect_err(|_| vm.pop_roots(saved))?;
    if !iter.is_object() {
        vm.pop_roots(saved);
        return Err(vm.make_type_error("Set-like keys() did not return an object"));
    }
    let r_iter = vm.push_root(iter);
    let a_next = vm.roots.atoms.intern("next");
    let a_done = vm.roots.atoms.intern("done");
    let a_value = vm.roots.atoms.intern("value");
    let next_fn = get_prop_result(vm, vm.root_at(r_iter), a_next, None)
        .inspect_err(|_| vm.pop_roots(saved))?;
    if !is_callable(vm, next_fn) {
        vm.pop_roots(saved);
        return Err(vm.make_type_error("keys iterator next is not callable"));
    }
    let r_next = vm.push_root(next_fn);
    let mut key_roots = Vec::new();
    loop {
        let step = vm
            .call_value(vm.root_at(r_next), vm.root_at(r_iter), &[])
            .inspect_err(|_| vm.pop_roots(saved))?;
        if !step.is_object() {
            vm.pop_roots(saved);
            return Err(vm.make_type_error("Iterator result is not an object"));
        }
        let r_step = vm.push_root(step);
        let done_v = get_prop_result(vm, vm.root_at(r_step), a_done, None)
            .inspect_err(|_| vm.pop_roots(saved))?;
        if unsafe { value_to_bool(vm.heap.cage_base(), done_v) } {
            vm.pop_roots(r_step);
            break;
        }
        let val = get_prop_result(vm, vm.root_at(r_step), a_value, None)
            .inspect_err(|_| vm.pop_roots(saved))?;
        vm.pop_roots(r_step);
        key_roots.push(vm.push_root(val));
    }
    let out: Vec<Value> = key_roots.into_iter().map(|r| vm.root_at(r)).collect();
    vm.pop_roots(saved);
    Ok(out)
}

fn set_keys_snapshot(vm: &Vm, col_ptr: HeapPtr32) -> Vec<Value> {
    let entries =
        unsafe { (*(vm.heap.ptr_to_raw(col_ptr) as *const ibex_heap::CollectionCell)).entries };
    if entries.is_null() {
        return Vec::new();
    }
    let raw = vm.heap.ptr_to_raw(entries);
    let len = unsafe { (*(raw as *const ibex_heap::SmallValueArrayCell)).len as usize };
    let slots = unsafe {
        core::slice::from_raw_parts(
            raw.add(core::mem::size_of::<ibex_heap::SmallValueArrayCell>())
                as *const ibex_value::SmallValue,
            len,
        )
    };
    let mut out = Vec::with_capacity(len);
    for &s in slots {
        if s != ibex_value::SmallValue::EMPTY {
            out.push(vm.unpack_small_value(s));
        }
    }
    out
}

/// Dispatch ES2025 `Set.prototype.{union, intersection, difference, symmetricDifference,
/// isSubsetOf, isSupersetOf, isDisjointFrom}` (`op`: 0..=6).
pub fn builtin_set_method(vm: &mut Vm, op: u8, this: Value, other: Value) -> Result<Value, Value> {
    let _ = require_set_receiver(vm, this)?;
    let saved = vm.push_root(this);
    let r_other = vm.push_root(other);
    let rec = get_set_record(vm, vm.root_at(r_other), saved)?;
    let this_keys = set_keys_snapshot(vm, vm.root_at(saved).as_ptr().unwrap());
    let this_size = this_keys.len() as f64;
    let tk_base = vm.roots.handles.len();
    for &k in &this_keys {
        vm.push_root(k);
    }
    let tk_len = this_keys.len();

    match op {
        0 => {
            // union(other)
            let other_keys = iter_set_keys(vm, vm.root_at(r_other), vm.root_at(rec.keys_root))
                .inspect_err(|_| vm.pop_roots(saved))?;
            let ok_base = vm.roots.handles.len();
            for &k in &other_keys {
                vm.push_root(k);
            }
            let out_set = alloc_collection(vm, CellKind::Set, vm.roots.intrinsics.set_proto)
                .map_err(|_| {
                    vm.pop_roots(saved);
                    vm.make_range_error("Out of memory")
                })?;
            let r_out = vm.push_root(Value::from_object(out_set));
            for i in 0..tk_len {
                let k = vm.root_at(tk_base + i);
                set_add(vm, vm.root_at(r_out).as_ptr().unwrap(), k, false).map_err(|_| {
                    vm.pop_roots(saved);
                    vm.make_range_error("Out of memory")
                })?;
            }
            for i in 0..other_keys.len() {
                let k = vm.root_at(ok_base + i);
                set_add(vm, vm.root_at(r_out).as_ptr().unwrap(), k, false).map_err(|_| {
                    vm.pop_roots(saved);
                    vm.make_range_error("Out of memory")
                })?;
            }
            let out = vm.root_at(r_out);
            vm.pop_roots(saved);
            Ok(out)
        }
        1 => {
            // intersection(other)
            let out_set = alloc_collection(vm, CellKind::Set, vm.roots.intrinsics.set_proto)
                .map_err(|_| {
                    vm.pop_roots(saved);
                    vm.make_range_error("Out of memory")
                })?;
            let r_out = vm.push_root(Value::from_object(out_set));
            if this_size <= rec.size {
                for i in 0..tk_len {
                    let k = vm.root_at(tk_base + i);
                    let in_other = vm
                        .call_value(vm.root_at(rec.has_root), vm.root_at(r_other), &[k])
                        .inspect_err(|_| vm.pop_roots(saved))?;
                    if unsafe { value_to_bool(vm.heap.cage_base(), in_other) } {
                        let k_live = vm.root_at(tk_base + i);
                        set_add(vm, vm.root_at(r_out).as_ptr().unwrap(), k_live, false).map_err(
                            |_| {
                                vm.pop_roots(saved);
                                vm.make_range_error("Out of memory")
                            },
                        )?;
                    }
                }
            } else {
                let other_keys = iter_set_keys(vm, vm.root_at(r_other), vm.root_at(rec.keys_root))
                    .inspect_err(|_| vm.pop_roots(saved))?;
                let ok_base = vm.roots.handles.len();
                for &k in &other_keys {
                    vm.push_root(k);
                }
                for i in 0..other_keys.len() {
                    let k = vm.root_at(ok_base + i);
                    let this_p = vm.root_at(saved).as_ptr().unwrap();
                    if set_has(vm, this_p, k) {
                        set_add(vm, vm.root_at(r_out).as_ptr().unwrap(), k, false).map_err(
                            |_| {
                                vm.pop_roots(saved);
                                vm.make_range_error("Out of memory")
                            },
                        )?;
                    }
                }
            }
            let out = vm.root_at(r_out);
            vm.pop_roots(saved);
            Ok(out)
        }
        2 => {
            // difference(other)
            let out_set = alloc_collection(vm, CellKind::Set, vm.roots.intrinsics.set_proto)
                .map_err(|_| {
                    vm.pop_roots(saved);
                    vm.make_range_error("Out of memory")
                })?;
            let r_out = vm.push_root(Value::from_object(out_set));
            if this_size <= rec.size {
                for i in 0..tk_len {
                    let k = vm.root_at(tk_base + i);
                    let in_other = vm
                        .call_value(vm.root_at(rec.has_root), vm.root_at(r_other), &[k])
                        .inspect_err(|_| vm.pop_roots(saved))?;
                    if !unsafe { value_to_bool(vm.heap.cage_base(), in_other) } {
                        let k_live = vm.root_at(tk_base + i);
                        set_add(vm, vm.root_at(r_out).as_ptr().unwrap(), k_live, false).map_err(
                            |_| {
                                vm.pop_roots(saved);
                                vm.make_range_error("Out of memory")
                            },
                        )?;
                    }
                }
            } else {
                for i in 0..tk_len {
                    let k = vm.root_at(tk_base + i);
                    set_add(vm, vm.root_at(r_out).as_ptr().unwrap(), k, false).map_err(|_| {
                        vm.pop_roots(saved);
                        vm.make_range_error("Out of memory")
                    })?;
                }
                let other_keys = iter_set_keys(vm, vm.root_at(r_other), vm.root_at(rec.keys_root))
                    .inspect_err(|_| vm.pop_roots(saved))?;
                for k in other_keys {
                    set_delete(vm, vm.root_at(r_out).as_ptr().unwrap(), k);
                }
            }
            let out = vm.root_at(r_out);
            vm.pop_roots(saved);
            Ok(out)
        }
        3 => {
            // symmetricDifference(other)
            let other_keys = iter_set_keys(vm, vm.root_at(r_other), vm.root_at(rec.keys_root))
                .inspect_err(|_| vm.pop_roots(saved))?;
            let ok_base = vm.roots.handles.len();
            for &k in &other_keys {
                vm.push_root(k);
            }
            let out_set = alloc_collection(vm, CellKind::Set, vm.roots.intrinsics.set_proto)
                .map_err(|_| {
                    vm.pop_roots(saved);
                    vm.make_range_error("Out of memory")
                })?;
            let r_out = vm.push_root(Value::from_object(out_set));
            for i in 0..tk_len {
                let k = vm.root_at(tk_base + i);
                set_add(vm, vm.root_at(r_out).as_ptr().unwrap(), k, false).map_err(|_| {
                    vm.pop_roots(saved);
                    vm.make_range_error("Out of memory")
                })?;
            }
            for i in 0..other_keys.len() {
                let k = vm.root_at(ok_base + i);
                let this_p = vm.root_at(saved).as_ptr().unwrap();
                let out_p = vm.root_at(r_out).as_ptr().unwrap();
                if set_has(vm, this_p, k) {
                    set_delete(vm, out_p, k);
                } else {
                    set_add(vm, out_p, k, false).map_err(|_| {
                        vm.pop_roots(saved);
                        vm.make_range_error("Out of memory")
                    })?;
                }
            }
            let out = vm.root_at(r_out);
            vm.pop_roots(saved);
            Ok(out)
        }
        4 => {
            // isSubsetOf(other)
            if this_size > rec.size {
                vm.pop_roots(saved);
                return Ok(Value::FALSE);
            }
            for i in 0..tk_len {
                let k = vm.root_at(tk_base + i);
                let in_other = vm
                    .call_value(vm.root_at(rec.has_root), vm.root_at(r_other), &[k])
                    .inspect_err(|_| vm.pop_roots(saved))?;
                if !unsafe { value_to_bool(vm.heap.cage_base(), in_other) } {
                    vm.pop_roots(saved);
                    return Ok(Value::FALSE);
                }
            }
            vm.pop_roots(saved);
            Ok(Value::TRUE)
        }
        5 => {
            // isSupersetOf(other)
            if this_size < rec.size {
                vm.pop_roots(saved);
                return Ok(Value::FALSE);
            }
            let other_keys = iter_set_keys(vm, vm.root_at(r_other), vm.root_at(rec.keys_root))
                .inspect_err(|_| vm.pop_roots(saved))?;
            for k in other_keys {
                let this_p = vm.root_at(saved).as_ptr().unwrap();
                if !set_has(vm, this_p, k) {
                    vm.pop_roots(saved);
                    return Ok(Value::FALSE);
                }
            }
            vm.pop_roots(saved);
            Ok(Value::TRUE)
        }
        _ => {
            // isDisjointFrom(other)
            if this_size <= rec.size {
                for i in 0..tk_len {
                    let k = vm.root_at(tk_base + i);
                    let in_other = vm
                        .call_value(vm.root_at(rec.has_root), vm.root_at(r_other), &[k])
                        .inspect_err(|_| vm.pop_roots(saved))?;
                    if unsafe { value_to_bool(vm.heap.cage_base(), in_other) } {
                        vm.pop_roots(saved);
                        return Ok(Value::FALSE);
                    }
                }
            } else {
                let other_keys = iter_set_keys(vm, vm.root_at(r_other), vm.root_at(rec.keys_root))
                    .inspect_err(|_| vm.pop_roots(saved))?;
                for k in other_keys {
                    let this_p = vm.root_at(saved).as_ptr().unwrap();
                    if set_has(vm, this_p, k) {
                        vm.pop_roots(saved);
                        return Ok(Value::FALSE);
                    }
                }
            }
            vm.pop_roots(saved);
            Ok(Value::TRUE)
        }
    }
}

/// ES2025 `RegExp.escape(S)` (§22.2.5.1).
pub fn builtin_regexp_escape(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let s_val = args.first().copied().unwrap_or(Value::UNDEFINED);
    if !s_val.is_string() {
        return Err(vm.make_type_error("RegExp.escape requires a string argument"));
    }
    let s =
        unsafe { crate::string::heap_string_to_rust(vm.heap.cage_base(), s_val.as_ptr().unwrap()) };
    let mut out = String::with_capacity(s.len() * 2);
    for (idx, ch) in s.chars().enumerate() {
        let cp = ch as u32;
        if idx == 0 && ch.is_ascii_alphanumeric() {
            out.push_str(&format!("\\x{cp:02x}"));
        } else if matches!(
            ch,
            '^' | '$'
                | '\\'
                | '.'
                | '*'
                | '+'
                | '?'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '|'
                | '/'
        ) {
            out.push('\\');
            out.push(ch);
        } else if ch == '\t' {
            out.push_str("\\t");
        } else if ch == '\n' {
            out.push_str("\\n");
        } else if ch == '\x0B' {
            out.push_str("\\v");
        } else if ch == '\x0C' {
            out.push_str("\\f");
        } else if ch == '\r' {
            out.push_str("\\r");
        } else if matches!(
            ch,
            ',' | '-'
                | '='
                | '<'
                | '>'
                | '#'
                | '&'
                | '!'
                | '%'
                | ':'
                | ';'
                | '@'
                | '~'
                | '\''
                | '`'
                | '"'
        ) || ch.is_whitespace()
            || matches!(cp, 0x2028 | 0x2029)
        {
            if cp <= 0xFF {
                out.push_str(&format!("\\x{cp:02x}"));
            } else {
                out.push_str(&format!("\\u{cp:04x}"));
            }
        } else {
            out.push(ch);
        }
    }
    let p = vm
        .alloc_str(&out)
        .map_err(|_| vm.make_range_error("Out of memory"))?;
    Ok(Value::from_string(p))
}

/// Bit-exact 2240-bit binary superaccumulator for ES2025 `Math.sumPrecise`.
fn sum_precise_exact(nums: &[f64]) -> f64 {
    const LIMBS: usize = 70; // 70 * 32 = 2240 bits, covers exponents -1074..=1165
    let mut acc = [0i64; LIMBS];
    let mut saw_pos_inf = false;
    let mut saw_neg_inf = false;
    let mut saw_nan = false;
    let mut all_neg_zero = true;
    for &x in nums {
        if x.is_nan() {
            saw_nan = true;
            continue;
        }
        if x.is_infinite() {
            if x.is_sign_positive() {
                saw_pos_inf = true;
            } else {
                saw_neg_inf = true;
            }
            continue;
        }
        if x == 0.0 {
            if x.is_sign_positive() {
                all_neg_zero = false;
            }
            continue;
        }
        all_neg_zero = false;
        let bits = x.to_bits();
        let neg = (bits >> 63) != 0;
        let exp_bits = ((bits >> 52) & 0x7FF) as usize;
        let frac = bits & ((1u64 << 52) - 1);
        let (shift, mant): (usize, u64) = if exp_bits == 0 {
            (0, frac)
        } else {
            (exp_bits - 1, (1u64 << 52) | frac)
        };
        let limb = shift / 32;
        let bit = shift % 32;
        let v = (mant as u128) << bit;
        let w0 = (v & 0xFFFF_FFFF) as i64;
        let w1 = ((v >> 32) & 0xFFFF_FFFF) as i64;
        let w2 = ((v >> 64) & 0xFFFF_FFFF) as i64;
        if neg {
            acc[limb] -= w0;
            acc[limb + 1] -= w1;
            acc[limb + 2] -= w2;
        } else {
            acc[limb] += w0;
            acc[limb + 1] += w1;
            acc[limb + 2] += w2;
        }
    }
    if saw_nan || (saw_pos_inf && saw_neg_inf) {
        return f64::NAN;
    }
    if saw_pos_inf {
        return f64::INFINITY;
    }
    if saw_neg_inf {
        return f64::NEG_INFINITY;
    }
    // Propagate signed carries into 2's complement u32 limbs.
    let mut mag = [0u32; LIMBS];
    let mut carry: i64 = 0;
    for i in 0..LIMBS {
        let s = acc[i] + carry;
        mag[i] = (s & 0xFFFF_FFFF) as u32;
        carry = s >> 32;
    }
    let neg = carry < 0;
    if neg {
        let mut c: u64 = 1;
        for m in &mut mag {
            let s = (!*m as u64) + c;
            *m = (s & 0xFFFF_FFFF) as u32;
            c = s >> 32;
        }
    }
    // Locate highest non-zero bit.
    let mut top_limb = None;
    for i in (0..LIMBS).rev() {
        if mag[i] != 0 {
            top_limb = Some(i);
            break;
        }
    }
    let Some(hi) = top_limb else {
        return if all_neg_zero { -0.0 } else { 0.0 };
    };
    let top_bit = hi * 32 + (31 - mag[hi].leading_zeros() as usize);
    let sign_bit = if neg { 1u64 << 63 } else { 0 };
    let mut e = (top_bit as i32) - 1074;
    if e >= 1024 {
        return if neg {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    let get_bit = |b: usize| -> u64 { ((mag[b / 32] >> (b % 32)) & 1) as u64 };
    if e < -1022 {
        // Subnormal: bit 0 is already 2^-1074, exact with no rounding needed.
        let lo = (mag[0] as u64) | (((mag[1] & 0x000F_FFFF) as u64) << 32);
        return f64::from_bits(sign_bit | lo);
    }
    // Normal: extract 53-bit significand [top_bit - 52 ..= top_bit].
    let mut sig: u64 = 0;
    for k in 0..53 {
        let bit_idx = top_bit - k;
        sig |= get_bit(bit_idx) << (52 - k);
    }
    let round_bit = if top_bit >= 53 {
        get_bit(top_bit - 53) != 0
    } else {
        false
    };
    let sticky = if top_bit >= 54 {
        let stop = top_bit - 54;
        let stop_limb = stop / 32;
        let stop_bit = stop % 32;
        let mask = if stop_bit == 31 {
            u32::MAX
        } else {
            (1u32 << (stop_bit + 1)) - 1
        };
        (mag[stop_limb] & mask) != 0 || mag[..stop_limb].iter().any(|&w| w != 0)
    } else {
        false
    };
    if round_bit && (sticky || (sig & 1) == 1) {
        sig += 1;
        if sig == (1u64 << 53) {
            sig >>= 1;
            e += 1;
            if e >= 1024 {
                return if neg {
                    f64::NEG_INFINITY
                } else {
                    f64::INFINITY
                };
            }
        }
    }
    let exp_bits = ((e + 1023) as u64) << 52;
    let frac = sig & ((1u64 << 52) - 1);
    f64::from_bits(sign_bit | exp_bits | frac)
}

/// ES2025 `Math.sumPrecise(items)`.
pub fn builtin_math_sum_precise(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let items = args.first().copied().unwrap_or(Value::UNDEFINED);
    if items.is_null() || items.is_undefined() {
        return Err(vm.make_type_error("Math.sumPrecise requires an iterable"));
    }
    let saved = vm.push_root(items);
    let sym_atom = vm.roots.atoms.intern(&symbol_to_prop_key(SYM_ITERATOR));
    let iter_fn = get_prop_result(vm, vm.root_at(saved), sym_atom, None)
        .inspect_err(|_| vm.pop_roots(saved))?;
    if !is_callable(vm, iter_fn) {
        vm.pop_roots(saved);
        return Err(vm.make_type_error("Math.sumPrecise argument is not iterable"));
    }
    let iter = vm
        .call_value(iter_fn, vm.root_at(saved), &[])
        .inspect_err(|_| vm.pop_roots(saved))?;
    if !iter.is_object() {
        vm.pop_roots(saved);
        return Err(vm.make_type_error("Iterator is not an object"));
    }
    let r_iter = vm.push_root(iter);
    let a_next = vm.roots.atoms.intern("next");
    let next_fn = get_prop_result(vm, vm.root_at(r_iter), a_next, None)
        .inspect_err(|_| vm.pop_roots(saved))?;
    if !is_callable(vm, next_fn) {
        vm.pop_roots(saved);
        return Err(vm.make_type_error("Iterator next is not callable"));
    }
    let r_next = vm.push_root(next_fn);
    let a_done = vm.roots.atoms.intern("done");
    let a_val = vm.roots.atoms.intern("value");
    let mut nums = Vec::new();
    loop {
        let step = vm
            .call_value(vm.root_at(r_next), vm.root_at(r_iter), &[])
            .inspect_err(|_| vm.pop_roots(saved))?;
        if !step.is_object() {
            vm.pop_roots(saved);
            return Err(vm.make_type_error("Iterator result is not an object"));
        }
        let r_step = vm.push_root(step);
        let done = get_prop_result(vm, vm.root_at(r_step), a_done, None)
            .inspect_err(|_| vm.pop_roots(saved))?;
        if unsafe { value_to_bool(vm.heap.cage_base(), done) } {
            vm.pop_roots(r_step);
            break;
        }
        let v = get_prop_result(vm, vm.root_at(r_step), a_val, None)
            .inspect_err(|_| vm.pop_roots(saved))?;
        vm.pop_roots(r_step);
        if !v.is_number() {
            let _ = crate::es2025_iter::iterator_close(vm, vm.root_at(r_iter), true);
            vm.pop_roots(saved);
            return Err(vm.make_type_error("Math.sumPrecise expects Number elements"));
        }
        nums.push(v.as_f64().unwrap());
    }
    vm.pop_roots(saved);
    Ok(Value::from_f64(sum_precise_exact(&nums)))
}

/// TC39 Upsert: `Map.prototype.{getOrInsert, getOrInsertComputed}` and
/// `WeakMap.prototype.{getOrInsert, getOrInsertComputed}`.
pub fn builtin_map_get_or_insert(
    vm: &mut Vm,
    this: Value,
    args: &[Value],
    is_weak: bool,
    computed: bool,
) -> Result<Value, Value> {
    let expected = if is_weak {
        CellKind::WeakMap
    } else {
        CellKind::Map
    };
    let Some(ptr) = this.as_ptr().filter(|_| this.is_object()) else {
        return Err(vm.make_type_error("Method called on incompatible receiver"));
    };
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if hdr.kind() != Some(expected) {
        return Err(vm.make_type_error("Method called on incompatible receiver"));
    }
    let mut key = args.first().copied().unwrap_or(Value::UNDEFINED);
    let val_or_cb = args.get(1).copied().unwrap_or(Value::UNDEFINED);
    if is_weak && !key.is_object() {
        return Err(vm.make_type_error("Invalid value used as weak map key"));
    }
    if computed && !is_callable(vm, val_or_cb) {
        return Err(vm.make_type_error("callbackfn is not a function"));
    }
    if !is_weak && key.as_f64() == Some(0.0) {
        key = Value::from_f64(0.0);
    }
    if let Some(existing) = crate::collections::map_get(vm, ptr, key) {
        return Ok(existing);
    }
    let saved = vm.push_root(this);
    let r_key = vm.push_root(key);
    let val = if computed {
        vm.call_value(val_or_cb, Value::UNDEFINED, &[key])
            .inspect_err(|_| vm.pop_roots(saved))?
    } else {
        val_or_cb
    };
    let r_val = vm.push_root(val);
    let p_live = vm.root_at(saved).as_ptr().unwrap();
    let k_live = vm.root_at(r_key);
    let v_live = vm.root_at(r_val);
    crate::collections::map_set(vm, p_live, k_live, v_live, is_weak).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let out = vm.root_at(r_val);
    vm.pop_roots(saved);
    Ok(out)
}

//! ES2025 `Iterator` helpers, `DisposableStack` / `AsyncDisposableStack`,
//! `using`/`await using` runtime hooks, and Wave 4B intrinsic registration + dispatch.

use crate::builtins::BuiltinId;
use crate::collections::{
    SYM_ASYNC_DISPOSE, SYM_DISPOSE, SYM_ITERATOR, SYM_TO_STRING_TAG, same_value_zero,
    symbol_to_prop_key,
};
use crate::es2024_extra::{ITER_PROTO_KEY, get_hidden_fn_proto};
use crate::intrinsics::{def_method, def_non_enum_val, def_prop_attrs, def_val};
use crate::iter_ops::make_iter_result_obj;
use crate::object::{
    alloc_array, alloc_native_fn, alloc_object_with_proto, array_get, array_len, array_push,
    get_prop_result, put_own_prop_unchecked,
};
use crate::proxy::is_callable;
use crate::string::value_to_bool;
use crate::vm::Vm;
use ibex_heap::{CellHeader, CellKind, ElementsKind, OutOfMemory};
use ibex_value::Value;

const ITER_HELPER_PROTO_KEY: &str = "\0__iter_helper_proto__";
pub(crate) const DISP_STACK_PROTO_KEY: &str = "\0__disp_stack_proto__";
pub(crate) const ASYNC_DISP_STACK_PROTO_KEY: &str = "\0__async_disp_stack_proto__";

const IH_KIND: &str = "\0__ih_kind__";
const IH_ITER: &str = "\0__ih_iter__";
const IH_NEXT: &str = "\0__ih_next__";
const IH_FN: &str = "\0__ih_fn__";
const IH_IDX: &str = "\0__ih_idx__";
const IH_LIMIT: &str = "\0__ih_limit__";
const IH_DONE: &str = "\0__ih_done__";
const IH_INNER_ITER: &str = "\0__ih_inner_iter__";
const IH_INNER_NEXT: &str = "\0__ih_inner_next__";
const IH_BUF: &str = "\0__ih_buf__";

/// ES2024 `IteratorClose(iteratorRecord, completion)` helper.
pub fn iterator_close(vm: &mut Vm, iter: Value, is_abrupt: bool) -> Result<(), Value> {
    if !iter.is_object() {
        return Ok(());
    }
    let saved = vm.push_root(iter);
    let a_ret = vm.roots.atoms.intern("return");
    let ret_fn = match get_prop_result(vm, vm.root_at(saved), a_ret, None) {
        Ok(v) => v,
        Err(e) => {
            vm.pop_roots(saved);
            return if is_abrupt { Ok(()) } else { Err(e) };
        }
    };
    if ret_fn.is_undefined() || ret_fn.is_null() {
        vm.pop_roots(saved);
        return Ok(());
    }
    if !is_callable(vm, ret_fn) {
        vm.pop_roots(saved);
        return if is_abrupt {
            Ok(())
        } else {
            Err(vm.make_type_error("Iterator return is not callable"))
        };
    }
    let res = vm.call_value(ret_fn, vm.root_at(saved), &[]);
    vm.pop_roots(saved);
    if is_abrupt {
        return Ok(());
    }
    let v = res?;
    if !v.is_object() {
        return Err(vm.make_type_error("Iterator return result is not an object"));
    }
    Ok(())
}

pub(crate) fn get_hidden_slot(vm: &mut Vm, obj: Value, key: &str) -> Value {
    let Some(p) = obj.as_ptr().filter(|_| obj.is_object()) else {
        return Value::UNDEFINED;
    };
    let a = vm.roots.atoms.intern(key);
    let hdr = unsafe { *(vm.heap.ptr_to_raw(p) as *const CellHeader) };
    if hdr.kind() == Some(CellKind::Object)
        && let Some(desc) = vm.shapes.lookup(hdr.extra, a)
    {
        return crate::object::read_own_slot(vm, p, desc.slot);
    }
    Value::UNDEFINED
}

pub(crate) fn set_hidden_slot(vm: &mut Vm, obj: Value, key: &str, val: Value) -> Result<(), Value> {
    let saved = vm.push_root(obj);
    let r_val = vm.push_root(val);
    let a = vm.roots.atoms.intern(key);
    let p = vm.root_at(saved).as_ptr().unwrap();
    let v = vm.root_at(r_val);
    let res = put_own_prop_unchecked(vm, p, a, v).map_err(|_| vm.make_range_error("Out of memory"));
    vm.pop_roots(saved);
    res
}

fn get_iterator_direct(vm: &mut Vm, obj: Value) -> Result<(Value, Value), Value> {
    if !obj.is_object() {
        return Err(vm.make_type_error("Iterator method called on non-object"));
    }
    let saved = vm.push_root(obj);
    let a_next = vm.roots.atoms.intern("next");
    let next = get_prop_result(vm, vm.root_at(saved), a_next, None)
        .inspect_err(|_| vm.pop_roots(saved))?;
    if !is_callable(vm, next) {
        vm.pop_roots(saved);
        return Err(vm.make_type_error("Iterator next is not callable"));
    }
    let o_live = vm.root_at(saved);
    vm.pop_roots(saved);
    Ok((o_live, next))
}

fn step_direct(vm: &mut Vm, iter: Value, next_fn: Value) -> Result<Option<Value>, Value> {
    let saved = vm.push_root(iter);
    let _r_n = vm.push_root(next_fn);
    let step = vm
        .call_value(next_fn, vm.root_at(saved), &[])
        .inspect_err(|_| vm.pop_roots(saved))?;
    if !step.is_object() {
        vm.pop_roots(saved);
        return Err(vm.make_type_error("Iterator result is not an object"));
    }
    let r_step = vm.push_root(step);
    let a_done = vm.roots.atoms.intern("done");
    let done = get_prop_result(vm, vm.root_at(r_step), a_done, None)
        .inspect_err(|_| vm.pop_roots(saved))?;
    if unsafe { value_to_bool(vm.heap.cage_base(), done) } {
        vm.pop_roots(saved);
        return Ok(None);
    }
    let a_val = vm.roots.atoms.intern("value");
    let val = get_prop_result(vm, vm.root_at(r_step), a_val, None)
        .inspect_err(|_| vm.pop_roots(saved))?;
    vm.pop_roots(saved);
    Ok(Some(val))
}

fn alloc_iter_helper(
    vm: &mut Vm,
    kind: u8,
    iter: Value,
    next_fn: Value,
    func: Value,
    limit: f64,
) -> Result<Value, Value> {
    let saved = vm.push_root(iter);
    let r_next = vm.push_root(next_fn);
    let r_fn = vm.push_root(func);
    let proto =
        get_hidden_fn_proto(vm, ITER_HELPER_PROTO_KEY).unwrap_or(vm.roots.intrinsics.object_proto);
    let obj = alloc_object_with_proto(vm, proto, 8).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let r_obj = vm.push_root(Value::from_object(obj));
    set_hidden_slot(vm, vm.root_at(r_obj), IH_KIND, Value::from_f64(kind as f64))
        .inspect_err(|_| vm.pop_roots(saved))?;
    let it_live = vm.root_at(saved);
    set_hidden_slot(vm, vm.root_at(r_obj), IH_ITER, it_live)
        .inspect_err(|_| vm.pop_roots(saved))?;
    let nx_live = vm.root_at(r_next);
    set_hidden_slot(vm, vm.root_at(r_obj), IH_NEXT, nx_live)
        .inspect_err(|_| vm.pop_roots(saved))?;
    let fn_live = vm.root_at(r_fn);
    set_hidden_slot(vm, vm.root_at(r_obj), IH_FN, fn_live).inspect_err(|_| vm.pop_roots(saved))?;
    set_hidden_slot(vm, vm.root_at(r_obj), IH_IDX, Value::from_f64(0.0))
        .inspect_err(|_| vm.pop_roots(saved))?;
    set_hidden_slot(vm, vm.root_at(r_obj), IH_LIMIT, Value::from_f64(limit))
        .inspect_err(|_| vm.pop_roots(saved))?;
    set_hidden_slot(vm, vm.root_at(r_obj), IH_DONE, Value::FALSE)
        .inspect_err(|_| vm.pop_roots(saved))?;
    let out = vm.root_at(r_obj);
    vm.pop_roots(saved);
    Ok(out)
}

fn builtin_iter_helper_return(vm: &mut Vm, this: Value) -> Result<Value, Value> {
    if !this.is_object() || get_hidden_slot(vm, this, IH_KIND).is_undefined() {
        return Err(
            vm.make_type_error("Iterator Helper.prototype.return called on incompatible receiver")
        );
    }
    let saved = vm.push_root(this);
    let done = get_hidden_slot(vm, vm.root_at(saved), IH_DONE)
        .as_bool()
        .unwrap_or(false);
    if !done {
        set_hidden_slot(vm, vm.root_at(saved), IH_DONE, Value::TRUE)
            .inspect_err(|_| vm.pop_roots(saved))?;
        let inner = get_hidden_slot(vm, vm.root_at(saved), IH_INNER_ITER);
        if inner.is_object() {
            let _ = iterator_close(vm, inner, false);
        }
        let underlying = get_hidden_slot(vm, vm.root_at(saved), IH_ITER);
        iterator_close(vm, underlying, false).inspect_err(|_| vm.pop_roots(saved))?;
    }
    vm.pop_roots(saved);
    make_iter_result_obj(vm, Value::UNDEFINED, true)
}

fn builtin_iter_helper_next(vm: &mut Vm, this: Value) -> Result<Value, Value> {
    if !this.is_object() {
        return Err(
            vm.make_type_error("Iterator Helper.prototype.next called on incompatible receiver")
        );
    }
    let kind_v = get_hidden_slot(vm, this, IH_KIND);
    let Some(kind_f) = kind_v.as_f64() else {
        return Err(
            vm.make_type_error("Iterator Helper.prototype.next called on incompatible receiver")
        );
    };
    let kind = kind_f as u8;
    let saved = vm.push_root(this);
    if get_hidden_slot(vm, vm.root_at(saved), IH_DONE)
        .as_bool()
        .unwrap_or(false)
    {
        vm.pop_roots(saved);
        return make_iter_result_obj(vm, Value::UNDEFINED, true);
    }
    let iter = get_hidden_slot(vm, vm.root_at(saved), IH_ITER);
    let next_fn = get_hidden_slot(vm, vm.root_at(saved), IH_NEXT);
    let r_iter = vm.push_root(iter);
    let r_next = vm.push_root(next_fn);
    let res = match kind {
        0 => {
            // map
            match step_direct(vm, vm.root_at(r_iter), vm.root_at(r_next))? {
                None => {
                    set_hidden_slot(vm, vm.root_at(saved), IH_DONE, Value::TRUE)?;
                    make_iter_result_obj(vm, Value::UNDEFINED, true)
                }
                Some(val) => {
                    let idx = get_hidden_slot(vm, vm.root_at(saved), IH_IDX)
                        .as_f64()
                        .unwrap_or(0.0);
                    set_hidden_slot(vm, vm.root_at(saved), IH_IDX, Value::from_f64(idx + 1.0))?;
                    let mapper = get_hidden_slot(vm, vm.root_at(saved), IH_FN);
                    match vm.call_value(mapper, Value::UNDEFINED, &[val, Value::from_f64(idx)]) {
                        Ok(mapped) => make_iter_result_obj(vm, mapped, false),
                        Err(e) => {
                            let _ = set_hidden_slot(vm, vm.root_at(saved), IH_DONE, Value::TRUE);
                            let _ = iterator_close(vm, vm.root_at(r_iter), true);
                            Err(e)
                        }
                    }
                }
            }
        }
        1 => {
            // filter
            loop {
                match step_direct(vm, vm.root_at(r_iter), vm.root_at(r_next))? {
                    None => {
                        set_hidden_slot(vm, vm.root_at(saved), IH_DONE, Value::TRUE)?;
                        break make_iter_result_obj(vm, Value::UNDEFINED, true);
                    }
                    Some(val) => {
                        let r_val = vm.push_root(val);
                        let idx = get_hidden_slot(vm, vm.root_at(saved), IH_IDX)
                            .as_f64()
                            .unwrap_or(0.0);
                        set_hidden_slot(vm, vm.root_at(saved), IH_IDX, Value::from_f64(idx + 1.0))?;
                        let pred = get_hidden_slot(vm, vm.root_at(saved), IH_FN);
                        let v_live = vm.root_at(r_val);
                        match vm.call_value(pred, Value::UNDEFINED, &[v_live, Value::from_f64(idx)])
                        {
                            Ok(sel) => {
                                let keep = unsafe { value_to_bool(vm.heap.cage_base(), sel) };
                                let v_out = vm.root_at(r_val);
                                vm.pop_roots(r_val);
                                if keep {
                                    break make_iter_result_obj(vm, v_out, false);
                                }
                            }
                            Err(e) => {
                                vm.pop_roots(r_val);
                                let _ =
                                    set_hidden_slot(vm, vm.root_at(saved), IH_DONE, Value::TRUE);
                                let _ = iterator_close(vm, vm.root_at(r_iter), true);
                                break Err(e);
                            }
                        }
                    }
                }
            }
        }
        2 => {
            // take
            let rem = get_hidden_slot(vm, vm.root_at(saved), IH_LIMIT)
                .as_f64()
                .unwrap_or(0.0);
            if rem <= 0.0 {
                set_hidden_slot(vm, vm.root_at(saved), IH_DONE, Value::TRUE)?;
                iterator_close(vm, vm.root_at(r_iter), false)?;
                make_iter_result_obj(vm, Value::UNDEFINED, true)
            } else {
                set_hidden_slot(vm, vm.root_at(saved), IH_LIMIT, Value::from_f64(rem - 1.0))?;
                match step_direct(vm, vm.root_at(r_iter), vm.root_at(r_next))? {
                    None => {
                        set_hidden_slot(vm, vm.root_at(saved), IH_DONE, Value::TRUE)?;
                        make_iter_result_obj(vm, Value::UNDEFINED, true)
                    }
                    Some(v) => make_iter_result_obj(vm, v, false),
                }
            }
        }
        3 => {
            // drop
            let mut rem = get_hidden_slot(vm, vm.root_at(saved), IH_LIMIT)
                .as_f64()
                .unwrap_or(0.0);
            let mut exhausted = false;
            while rem > 0.0 {
                rem -= 1.0;
                if step_direct(vm, vm.root_at(r_iter), vm.root_at(r_next))?.is_none() {
                    exhausted = true;
                    break;
                }
            }
            set_hidden_slot(vm, vm.root_at(saved), IH_LIMIT, Value::from_f64(0.0))?;
            if exhausted {
                set_hidden_slot(vm, vm.root_at(saved), IH_DONE, Value::TRUE)?;
                make_iter_result_obj(vm, Value::UNDEFINED, true)
            } else {
                match step_direct(vm, vm.root_at(r_iter), vm.root_at(r_next))? {
                    None => {
                        set_hidden_slot(vm, vm.root_at(saved), IH_DONE, Value::TRUE)?;
                        make_iter_result_obj(vm, Value::UNDEFINED, true)
                    }
                    Some(v) => make_iter_result_obj(vm, v, false),
                }
            }
        }
        4 => {
            // flatMap
            loop {
                let inner_it = get_hidden_slot(vm, vm.root_at(saved), IH_INNER_ITER);
                if inner_it.is_object() {
                    let inner_nx = get_hidden_slot(vm, vm.root_at(saved), IH_INNER_NEXT);
                    match step_direct(vm, inner_it, inner_nx) {
                        Ok(Some(v)) => break make_iter_result_obj(vm, v, false),
                        Ok(None) => {
                            set_hidden_slot(
                                vm,
                                vm.root_at(saved),
                                IH_INNER_ITER,
                                Value::UNDEFINED,
                            )?;
                            set_hidden_slot(
                                vm,
                                vm.root_at(saved),
                                IH_INNER_NEXT,
                                Value::UNDEFINED,
                            )?;
                        }
                        Err(e) => {
                            let _ = set_hidden_slot(vm, vm.root_at(saved), IH_DONE, Value::TRUE);
                            let _ = iterator_close(vm, vm.root_at(r_iter), true);
                            break Err(e);
                        }
                    }
                }
                match step_direct(vm, vm.root_at(r_iter), vm.root_at(r_next))? {
                    None => {
                        set_hidden_slot(vm, vm.root_at(saved), IH_DONE, Value::TRUE)?;
                        break make_iter_result_obj(vm, Value::UNDEFINED, true);
                    }
                    Some(val) => {
                        let idx = get_hidden_slot(vm, vm.root_at(saved), IH_IDX)
                            .as_f64()
                            .unwrap_or(0.0);
                        set_hidden_slot(vm, vm.root_at(saved), IH_IDX, Value::from_f64(idx + 1.0))?;
                        let mapper = get_hidden_slot(vm, vm.root_at(saved), IH_FN);
                        let mapped = match vm.call_value(
                            mapper,
                            Value::UNDEFINED,
                            &[val, Value::from_f64(idx)],
                        ) {
                            Ok(v) if v.is_object() => v,
                            Ok(_) => {
                                let _ =
                                    set_hidden_slot(vm, vm.root_at(saved), IH_DONE, Value::TRUE);
                                let _ = iterator_close(vm, vm.root_at(r_iter), true);
                                break Err(
                                    vm.make_type_error("flatMap mapper must return an object")
                                );
                            }
                            Err(e) => {
                                let _ =
                                    set_hidden_slot(vm, vm.root_at(saved), IH_DONE, Value::TRUE);
                                let _ = iterator_close(vm, vm.root_at(r_iter), true);
                                break Err(e);
                            }
                        };
                        let r_m = vm.push_root(mapped);
                        let sym_iter = vm.roots.atoms.intern(&symbol_to_prop_key(SYM_ITERATOR));
                        let it_method = get_prop_result(vm, vm.root_at(r_m), sym_iter, None);
                        let inner_obj = match it_method {
                            Ok(mf) if !mf.is_undefined() && !mf.is_null() => {
                                if !is_callable(vm, mf) {
                                    vm.pop_roots(r_m);
                                    let _ = iterator_close(vm, vm.root_at(r_iter), true);
                                    break Err(vm.make_type_error("flatMap result is not iterable"));
                                }
                                vm.call_value(mf, vm.root_at(r_m), &[])
                            }
                            Ok(_) => Ok(vm.root_at(r_m)),
                            Err(e) => Err(e),
                        };
                        vm.pop_roots(r_m);
                        match inner_obj.and_then(|o| get_iterator_direct(vm, o)) {
                            Ok((io, inx)) => {
                                let r_io = vm.push_root(io);
                                let r_inx = vm.push_root(inx);
                                set_hidden_slot(
                                    vm,
                                    vm.root_at(saved),
                                    IH_INNER_ITER,
                                    vm.root_at(r_io),
                                )?;
                                set_hidden_slot(
                                    vm,
                                    vm.root_at(saved),
                                    IH_INNER_NEXT,
                                    vm.root_at(r_inx),
                                )?;
                                vm.pop_roots(r_io);
                            }
                            Err(e) => {
                                let _ =
                                    set_hidden_slot(vm, vm.root_at(saved), IH_DONE, Value::TRUE);
                                let _ = iterator_close(vm, vm.root_at(r_iter), true);
                                break Err(e);
                            }
                        }
                    }
                }
            }
        }
        5 => {
            // chunks(chunkSize)
            let size = get_hidden_slot(vm, vm.root_at(saved), IH_LIMIT)
                .as_f64()
                .unwrap_or(1.0) as usize;
            let arr = alloc_array(vm, size.min(64), ElementsKind::PackedValues)
                .map_err(|_| vm.make_range_error("Out of memory"))?;
            let r_arr = vm.push_root(Value::from_object(arr));
            let mut count = 0usize;
            while count < size {
                match step_direct(vm, vm.root_at(r_iter), vm.root_at(r_next))? {
                    None => {
                        set_hidden_slot(vm, vm.root_at(saved), IH_DONE, Value::TRUE)?;
                        break;
                    }
                    Some(v) => {
                        array_push(vm, vm.root_at(r_arr).as_ptr().unwrap(), v)
                            .map_err(|_| vm.make_range_error("Out of memory"))?;
                        count += 1;
                    }
                }
            }
            let out_a = vm.root_at(r_arr);
            vm.pop_roots(r_arr);
            if count == 0 {
                make_iter_result_obj(vm, Value::UNDEFINED, true)
            } else {
                make_iter_result_obj(vm, out_a, false)
            }
        }
        6 => {
            // windows(windowSize)
            let size = get_hidden_slot(vm, vm.root_at(saved), IH_LIMIT)
                .as_f64()
                .unwrap_or(1.0) as usize;
            let mut buf = get_hidden_slot(vm, vm.root_at(saved), IH_BUF);
            if !buf.is_object() {
                let b = alloc_array(vm, size.min(64), ElementsKind::PackedValues)
                    .map_err(|_| vm.make_range_error("Out of memory"))?;
                buf = Value::from_object(b);
                set_hidden_slot(vm, vm.root_at(saved), IH_BUF, buf)?;
            }
            let r_buf = vm.push_root(buf);
            let cur_len = array_len(vm, vm.root_at(r_buf).as_ptr().unwrap());
            let mut hit_end = false;
            if cur_len < size {
                while array_len(vm, vm.root_at(r_buf).as_ptr().unwrap()) < size {
                    match step_direct(vm, vm.root_at(r_iter), vm.root_at(r_next))? {
                        None => {
                            hit_end = true;
                            break;
                        }
                        Some(v) => {
                            array_push(vm, vm.root_at(r_buf).as_ptr().unwrap(), v)
                                .map_err(|_| vm.make_range_error("Out of memory"))?;
                        }
                    }
                }
            } else {
                match step_direct(vm, vm.root_at(r_iter), vm.root_at(r_next))? {
                    None => hit_end = true,
                    Some(v) => {
                        let r_v = vm.push_root(v);
                        let bp = vm.root_at(r_buf).as_ptr().unwrap();
                        let bl = array_len(vm, bp);
                        let new_b = alloc_array(vm, bl, ElementsKind::PackedValues)
                            .map_err(|_| vm.make_range_error("Out of memory"))?;
                        let r_nb = vm.push_root(Value::from_object(new_b));
                        for i in 1..bl {
                            let el = array_get(vm, vm.root_at(r_buf).as_ptr().unwrap(), i);
                            array_push(vm, vm.root_at(r_nb).as_ptr().unwrap(), el)
                                .map_err(|_| vm.make_range_error("Out of memory"))?;
                        }
                        let v_live = vm.root_at(r_v);
                        array_push(vm, vm.root_at(r_nb).as_ptr().unwrap(), v_live)
                            .map_err(|_| vm.make_range_error("Out of memory"))?;
                        let nb_v = vm.root_at(r_nb);
                        set_hidden_slot(vm, vm.root_at(saved), IH_BUF, nb_v)?;
                        vm.pop_roots(r_v);
                    }
                }
            }
            vm.pop_roots(r_buf);
            if hit_end {
                set_hidden_slot(vm, vm.root_at(saved), IH_DONE, Value::TRUE)?;
                make_iter_result_obj(vm, Value::UNDEFINED, true)
            } else {
                let bp = get_hidden_slot(vm, vm.root_at(saved), IH_BUF)
                    .as_ptr()
                    .unwrap();
                let r_bp = vm.push_root(Value::from_object(bp));
                let bl = array_len(vm, bp);
                let out_arr = alloc_array(vm, bl, ElementsKind::PackedValues)
                    .map_err(|_| vm.make_range_error("Out of memory"))?;
                let r_out = vm.push_root(Value::from_object(out_arr));
                for i in 0..bl {
                    let el = array_get(vm, vm.root_at(r_bp).as_ptr().unwrap(), i);
                    array_push(vm, vm.root_at(r_out).as_ptr().unwrap(), el)
                        .map_err(|_| vm.make_range_error("Out of memory"))?;
                }
                let out_v = vm.root_at(r_out);
                vm.pop_roots(r_bp);
                make_iter_result_obj(vm, out_v, false)
            }
        }
        _ => make_iter_result_obj(vm, Value::UNDEFINED, true),
    };
    vm.pop_roots(saved);
    res
}

fn validate_nonneg_int_closing(vm: &mut Vm, iter: Value, val: Value) -> Result<f64, Value> {
    let saved = vm.push_root(iter);
    let n = match crate::coerce::to_number(vm, val) {
        Ok(n) => n,
        Err(e) => {
            let _ = iterator_close(vm, vm.root_at(saved), true);
            vm.pop_roots(saved);
            return Err(e);
        }
    };
    if n.is_nan() {
        let _ = iterator_close(vm, vm.root_at(saved), true);
        vm.pop_roots(saved);
        return Err(vm.make_range_error("Iterator limit cannot be NaN"));
    }
    let int = if n.is_infinite() { n } else { n.trunc() };
    if int < 0.0 {
        let _ = iterator_close(vm, vm.root_at(saved), true);
        vm.pop_roots(saved);
        return Err(vm.make_range_error("Iterator limit cannot be negative"));
    }
    vm.pop_roots(saved);
    Ok(int)
}

fn validate_u32_pos_int_closing(vm: &mut Vm, iter: Value, val: Value) -> Result<f64, Value> {
    let saved = vm.push_root(iter);
    if !val.is_number() {
        let _ = iterator_close(vm, vm.root_at(saved), true);
        vm.pop_roots(saved);
        return Err(vm.make_type_error("Window/chunk size must be a number"));
    }
    let n = val.as_f64().unwrap();
    if !n.is_finite() || n.trunc() != n || !(1.0..=4_294_967_295.0).contains(&n) {
        let _ = iterator_close(vm, vm.root_at(saved), true);
        vm.pop_roots(saved);
        return Err(vm.make_range_error("Window/chunk size out of range"));
    }
    vm.pop_roots(saved);
    Ok(n)
}

fn dispatch_iterator_method(
    vm: &mut Vm,
    id: BuiltinId,
    this: Value,
    args: &[Value],
) -> Result<Value, Value> {
    match id {
        BuiltinId::IteratorCtor => {
            let Some(nt) = vm.current_native_new_target() else {
                return Err(vm.make_type_error("Constructor Iterator requires 'new'"));
            };
            let g = Value::from_object(vm.roots.intrinsics.global_obj);
            let a_it = vm.roots.atoms.intern("Iterator");
            let iter_ctor = crate::object::get_prop_by_atom(vm, g, a_it);
            if nt == iter_ctor {
                return Err(
                    vm.make_type_error("Abstract class Iterator not directly constructable")
                );
            }
            let default_proto =
                get_hidden_fn_proto(vm, ITER_PROTO_KEY).unwrap_or(vm.roots.intrinsics.object_proto);
            let proto = crate::es2024_extra::get_prototype_from_constructor(vm, nt, default_proto)?;
            let obj = alloc_object_with_proto(vm, proto, 4)
                .map_err(|_| vm.make_range_error("Out of memory"))?;
            Ok(Value::from_object(obj))
        }
        BuiltinId::IteratorFrom => {
            let o = args.first().copied().unwrap_or(Value::UNDEFINED);
            if !o.is_object() && !o.is_string() {
                return Err(vm.make_type_error("Iterator.from requires an object or string"));
            }
            let saved = vm.push_root(o);
            let sym_iter = vm.roots.atoms.intern(&symbol_to_prop_key(SYM_ITERATOR));
            let m = get_prop_result(vm, vm.root_at(saved), sym_iter, None)
                .inspect_err(|_| vm.pop_roots(saved))?;
            let iter = if !m.is_undefined() && !m.is_null() {
                if !is_callable(vm, m) {
                    vm.pop_roots(saved);
                    return Err(vm.make_type_error("Symbol.iterator is not callable"));
                }
                vm.call_value(m, vm.root_at(saved), &[])
                    .inspect_err(|_| vm.pop_roots(saved))?
            } else {
                vm.root_at(saved)
            };
            vm.pop_roots(saved);
            Ok(iter)
        }
        BuiltinId::IteratorHelperNext => builtin_iter_helper_next(vm, this),
        BuiltinId::IteratorHelperReturn => builtin_iter_helper_return(vm, this),
        BuiltinId::IteratorMap | BuiltinId::IteratorFilter | BuiltinId::IteratorFlatMap => {
            if !this.is_object() {
                return Err(vm.make_type_error("Iterator helper called on non-object"));
            }
            let cb = args.first().copied().unwrap_or(Value::UNDEFINED);
            if !is_callable(vm, cb) {
                let _ = iterator_close(vm, this, true);
                return Err(vm.make_type_error("Iterator helper callback is not callable"));
            }
            let saved = vm.push_root(this);
            let r_cb = vm.push_root(cb);
            let (it, nx) =
                get_iterator_direct(vm, vm.root_at(saved)).inspect_err(|_| vm.pop_roots(saved))?;
            let kind = match id {
                BuiltinId::IteratorMap => 0,
                BuiltinId::IteratorFilter => 1,
                _ => 4,
            };
            let out = alloc_iter_helper(vm, kind, it, nx, vm.root_at(r_cb), 0.0);
            vm.pop_roots(saved);
            out
        }
        BuiltinId::IteratorTake | BuiltinId::IteratorDrop => {
            if !this.is_object() {
                return Err(vm.make_type_error("Iterator helper called on non-object"));
            }
            let saved = vm.push_root(this);
            let limit = validate_nonneg_int_closing(
                vm,
                vm.root_at(saved),
                args.first().copied().unwrap_or(Value::UNDEFINED),
            )
            .inspect_err(|_| vm.pop_roots(saved))?;
            let (it, nx) =
                get_iterator_direct(vm, vm.root_at(saved)).inspect_err(|_| vm.pop_roots(saved))?;
            let kind = if id == BuiltinId::IteratorTake { 2 } else { 3 };
            let out = alloc_iter_helper(vm, kind, it, nx, Value::UNDEFINED, limit);
            vm.pop_roots(saved);
            out
        }
        BuiltinId::IteratorChunks | BuiltinId::IteratorWindows => {
            if !this.is_object() {
                return Err(vm.make_type_error("Iterator helper called on non-object"));
            }
            let saved = vm.push_root(this);
            let size = validate_u32_pos_int_closing(
                vm,
                vm.root_at(saved),
                args.first().copied().unwrap_or(Value::UNDEFINED),
            )
            .inspect_err(|_| vm.pop_roots(saved))?;
            let (it, nx) =
                get_iterator_direct(vm, vm.root_at(saved)).inspect_err(|_| vm.pop_roots(saved))?;
            let kind = if id == BuiltinId::IteratorChunks {
                5
            } else {
                6
            };
            let out = alloc_iter_helper(vm, kind, it, nx, Value::UNDEFINED, size);
            vm.pop_roots(saved);
            out
        }
        BuiltinId::IteratorToArray => {
            let (it, nx) = get_iterator_direct(vm, this)?;
            let saved = vm.push_root(it);
            let r_nx = vm.push_root(nx);
            let arr = alloc_array(vm, 8, ElementsKind::PackedValues).map_err(|_| {
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
            let r_arr = vm.push_root(Value::from_object(arr));
            while let Some(v) = step_direct(vm, vm.root_at(saved), vm.root_at(r_nx))
                .inspect_err(|_| vm.pop_roots(saved))?
            {
                array_push(vm, vm.root_at(r_arr).as_ptr().unwrap(), v).map_err(|_| {
                    vm.pop_roots(saved);
                    vm.make_range_error("Out of memory")
                })?;
            }
            let out = vm.root_at(r_arr);
            vm.pop_roots(saved);
            Ok(out)
        }
        BuiltinId::IteratorReduce => {
            if !this.is_object() {
                return Err(vm.make_type_error("Iterator.prototype.reduce called on non-object"));
            }
            let reducer = args.first().copied().unwrap_or(Value::UNDEFINED);
            if !is_callable(vm, reducer) {
                let _ = iterator_close(vm, this, true);
                return Err(
                    vm.make_type_error("Iterator.prototype.reduce callback is not callable")
                );
            }
            let saved = vm.push_root(this);
            let r_red = vm.push_root(reducer);
            let has_init = args.len() >= 2;
            let init_v = args.get(1).copied().unwrap_or(Value::UNDEFINED);
            let r_init = vm.push_root(init_v);
            let (it, nx) =
                get_iterator_direct(vm, vm.root_at(saved)).inspect_err(|_| vm.pop_roots(saved))?;
            let r_it = vm.push_root(it);
            let r_nx = vm.push_root(nx);
            let (mut acc, mut counter) = if has_init {
                (vm.root_at(r_init), 0.0f64)
            } else {
                match step_direct(vm, vm.root_at(r_it), vm.root_at(r_nx))
                    .inspect_err(|_| vm.pop_roots(saved))?
                {
                    None => {
                        vm.pop_roots(saved);
                        return Err(
                            vm.make_type_error("Reduce of empty iterator with no initial value")
                        );
                    }
                    Some(v) => (v, 1.0f64),
                }
            };
            let r_acc = vm.push_root(acc);
            while let Some(v) = step_direct(vm, vm.root_at(r_it), vm.root_at(r_nx))
                .inspect_err(|_| vm.pop_roots(saved))?
            {
                let call_res = vm.call_value(
                    vm.root_at(r_red),
                    Value::UNDEFINED,
                    &[vm.root_at(r_acc), v, Value::from_f64(counter)],
                );
                match call_res {
                    Ok(next_acc) => {
                        vm.roots.handles[r_acc] = next_acc;
                        acc = next_acc;
                        counter += 1.0;
                    }
                    Err(e) => {
                        let _ = iterator_close(vm, vm.root_at(r_it), true);
                        vm.pop_roots(saved);
                        return Err(e);
                    }
                }
            }
            let _ = acc;
            let out = vm.root_at(r_acc);
            vm.pop_roots(saved);
            Ok(out)
        }
        BuiltinId::IteratorForEach
        | BuiltinId::IteratorSome
        | BuiltinId::IteratorEvery
        | BuiltinId::IteratorFind => {
            if !this.is_object() {
                return Err(vm.make_type_error("Iterator method called on non-object"));
            }
            let cb = args.first().copied().unwrap_or(Value::UNDEFINED);
            if !is_callable(vm, cb) {
                let _ = iterator_close(vm, this, true);
                return Err(vm.make_type_error("Iterator callback is not callable"));
            }
            let saved = vm.push_root(this);
            let r_cb = vm.push_root(cb);
            let (it, nx) =
                get_iterator_direct(vm, vm.root_at(saved)).inspect_err(|_| vm.pop_roots(saved))?;
            let r_it = vm.push_root(it);
            let r_nx = vm.push_root(nx);
            let mut counter = 0.0f64;
            while let Some(v) = step_direct(vm, vm.root_at(r_it), vm.root_at(r_nx))
                .inspect_err(|_| vm.pop_roots(saved))?
            {
                let r_v = vm.push_root(v);
                let res = vm.call_value(
                    vm.root_at(r_cb),
                    Value::UNDEFINED,
                    &[vm.root_at(r_v), Value::from_f64(counter)],
                );
                let val = match res {
                    Ok(x) => x,
                    Err(e) => {
                        let _ = iterator_close(vm, vm.root_at(r_it), true);
                        vm.pop_roots(saved);
                        return Err(e);
                    }
                };
                let b = unsafe { value_to_bool(vm.heap.cage_base(), val) };
                let v_live = vm.root_at(r_v);
                vm.pop_roots(r_v);
                counter += 1.0;
                match id {
                    BuiltinId::IteratorSome if b => {
                        iterator_close(vm, vm.root_at(r_it), false)
                            .inspect_err(|_| vm.pop_roots(saved))?;
                        vm.pop_roots(saved);
                        return Ok(Value::TRUE);
                    }
                    BuiltinId::IteratorEvery if !b => {
                        iterator_close(vm, vm.root_at(r_it), false)
                            .inspect_err(|_| vm.pop_roots(saved))?;
                        vm.pop_roots(saved);
                        return Ok(Value::FALSE);
                    }
                    BuiltinId::IteratorFind if b => {
                        iterator_close(vm, vm.root_at(r_it), false)
                            .inspect_err(|_| vm.pop_roots(saved))?;
                        vm.pop_roots(saved);
                        return Ok(v_live);
                    }
                    _ => {}
                }
            }
            vm.pop_roots(saved);
            Ok(match id {
                BuiltinId::IteratorSome => Value::FALSE,
                BuiltinId::IteratorEvery => Value::TRUE,
                _ => Value::UNDEFINED,
            })
        }
        BuiltinId::IteratorIncludes => {
            if !this.is_object() {
                return Err(vm.make_type_error("Iterator.prototype.includes called on non-object"));
            }
            let search = args.first().copied().unwrap_or(Value::UNDEFINED);
            let skip_arg = args.get(1).copied().unwrap_or(Value::UNDEFINED);
            let saved = vm.push_root(this);
            let r_search = vm.push_root(search);
            // Validate skippedElements BEFORE reading `this.next`!
            let skip: u64 = if skip_arg.is_undefined() {
                0
            } else if !skip_arg.is_number() {
                let _ = iterator_close(vm, vm.root_at(saved), true);
                vm.pop_roots(saved);
                return Err(vm.make_type_error("skippedElements must be a number"));
            } else {
                let n = skip_arg.as_f64().unwrap();
                if !n.is_finite() || n.trunc() != n || !(0.0..=9_007_199_254_740_991.0).contains(&n)
                {
                    let _ = iterator_close(vm, vm.root_at(saved), true);
                    vm.pop_roots(saved);
                    return Err(vm.make_range_error("skippedElements out of range"));
                }
                n as u64
            };
            let (it, nx) =
                get_iterator_direct(vm, vm.root_at(saved)).inspect_err(|_| vm.pop_roots(saved))?;
            let r_it = vm.push_root(it);
            let r_nx = vm.push_root(nx);
            let mut skipped = 0u64;
            while let Some(v) = step_direct(vm, vm.root_at(r_it), vm.root_at(r_nx))
                .inspect_err(|_| vm.pop_roots(saved))?
            {
                if skipped < skip {
                    skipped += 1;
                    continue;
                }
                if same_value_zero(vm, v, vm.root_at(r_search)) {
                    iterator_close(vm, vm.root_at(r_it), false)
                        .inspect_err(|_| vm.pop_roots(saved))?;
                    vm.pop_roots(saved);
                    return Ok(Value::TRUE);
                }
            }
            vm.pop_roots(saved);
            Ok(Value::FALSE)
        }
        _ => Ok(Value::UNDEFINED),
    }
}

/// Register Wave 4B ES2025 intrinsics (called at the end of `init_extra_intrinsics`).
pub fn init_es2025_intrinsics(vm: &mut Vm) -> Result<(), OutOfMemory> {
    let tag_key = symbol_to_prop_key(SYM_TO_STRING_TAG);
    let disp_key = symbol_to_prop_key(SYM_DISPOSE);
    let adisp_key = symbol_to_prop_key(SYM_ASYNC_DISPOSE);

    // Array.fromAsync, RegExp.escape, Math.sumPrecise
    def_method(
        vm,
        vm.roots.intrinsics.array_ctor,
        "fromAsync",
        BuiltinId::ArrayFromAsync,
    )?;
    def_method(
        vm,
        vm.roots.intrinsics.regexp_ctor,
        "escape",
        BuiltinId::RegExpEscape,
    )?;
    def_method(
        vm,
        vm.roots.intrinsics.math_obj,
        "sumPrecise",
        BuiltinId::MathSumPrecise,
    )?;

    // Map / WeakMap upsert
    let mp = vm.roots.intrinsics.map_proto;
    def_method(vm, mp, "getOrInsert", BuiltinId::MapGetOrInsert)?;
    let mp = vm.roots.intrinsics.map_proto;
    def_method(
        vm,
        mp,
        "getOrInsertComputed",
        BuiltinId::MapGetOrInsertComputed,
    )?;
    let wmp = vm.roots.intrinsics.weakmap_proto;
    def_method(vm, wmp, "getOrInsert", BuiltinId::WeakMapGetOrInsert)?;
    let wmp = vm.roots.intrinsics.weakmap_proto;
    def_method(
        vm,
        wmp,
        "getOrInsertComputed",
        BuiltinId::WeakMapGetOrInsertComputed,
    )?;

    // Uint8Array.prototype.setFromBase64 & ArrayBuffer.prototype.sliceToImmutable
    let u8p = vm.roots.intrinsics.uint8_array_proto;
    def_method(vm, u8p, "setFromBase64", BuiltinId::Uint8ArraySetFromBase64)?;
    let abp = vm.roots.intrinsics.array_buffer_proto;
    def_method(
        vm,
        abp,
        "sliceToImmutable",
        BuiltinId::ArrayBufferSliceToImmutable,
    )?;

    // Error.prototype.stack accessor
    {
        let get_fn = alloc_native_fn(vm, BuiltinId::ErrorProtoGetStack as u32, "get stack", 0)?;
        let saved = vm.push_root(Value::from_object(get_fn));
        let set_fn = alloc_native_fn(vm, BuiltinId::ErrorProtoSetStack as u32, "set stack", 0)?;
        let r_set = vm.push_root(Value::from_object(set_fn));
        let op = vm.roots.intrinsics.object_proto;
        let desc = alloc_object_with_proto(vm, op, 4)?;
        let r_desc = vm.push_root(Value::from_object(desc));
        let a_get = vm.roots.atoms.intern("get");
        let a_set = vm.roots.atoms.intern("set");
        let a_e = vm.roots.atoms.intern("enumerable");
        let a_c = vm.roots.atoms.intern("configurable");
        let g_live = vm.root_at(saved);
        put_own_prop_unchecked(vm, vm.root_at(r_desc).as_ptr().unwrap(), a_get, g_live)?;
        let s_live = vm.root_at(r_set);
        put_own_prop_unchecked(vm, vm.root_at(r_desc).as_ptr().unwrap(), a_set, s_live)?;
        put_own_prop_unchecked(vm, vm.root_at(r_desc).as_ptr().unwrap(), a_e, Value::FALSE)?;
        put_own_prop_unchecked(vm, vm.root_at(r_desc).as_ptr().unwrap(), a_c, Value::TRUE)?;
        let key_s = vm.alloc_ascii(b"stack")?;
        let ep = Value::from_object(vm.roots.intrinsics.error_proto);
        let d_live = vm.root_at(r_desc);
        let _ =
            crate::descriptor::builtin_define_property(vm, ep, Value::from_string(key_s), d_live);
        vm.pop_roots(saved);
    }

    // Iterator global + Iterator.prototype helpers + %IteratorHelperPrototype%
    if let Some(iter_proto) = get_hidden_fn_proto(vm, ITER_PROTO_KEY) {
        let r_ip = vm.push_root(Value::from_object(iter_proto));
        let iter_ctor = alloc_native_fn(vm, BuiltinId::IteratorCtor as u32, "Iterator", 0)?;
        let r_ic = vm.push_root(Value::from_object(iter_ctor));
        def_prop_attrs(
            vm,
            vm.root_at(r_ic).as_ptr().unwrap(),
            "prototype",
            vm.root_at(r_ip),
            false,
            false,
            false,
        )?;
        def_method(
            vm,
            vm.root_at(r_ic).as_ptr().unwrap(),
            "from",
            BuiltinId::IteratorFrom,
        )?;
        def_non_enum_val(
            vm,
            vm.root_at(r_ip).as_ptr().unwrap(),
            "constructor",
            vm.root_at(r_ic),
        )?;
        let it_tag = vm.alloc_ascii(b"Iterator")?;
        def_prop_attrs(
            vm,
            vm.root_at(r_ip).as_ptr().unwrap(),
            &tag_key,
            Value::from_string(it_tag),
            false,
            false,
            true,
        )?;
        for (n, id) in [
            ("map", BuiltinId::IteratorMap),
            ("filter", BuiltinId::IteratorFilter),
            ("take", BuiltinId::IteratorTake),
            ("drop", BuiltinId::IteratorDrop),
            ("flatMap", BuiltinId::IteratorFlatMap),
            ("reduce", BuiltinId::IteratorReduce),
            ("toArray", BuiltinId::IteratorToArray),
            ("forEach", BuiltinId::IteratorForEach),
            ("some", BuiltinId::IteratorSome),
            ("every", BuiltinId::IteratorEvery),
            ("find", BuiltinId::IteratorFind),
            ("includes", BuiltinId::IteratorIncludes),
            ("chunks", BuiltinId::IteratorChunks),
            ("windows", BuiltinId::IteratorWindows),
        ] {
            def_method(vm, vm.root_at(r_ip).as_ptr().unwrap(), n, id)?;
        }
        let ihp = alloc_object_with_proto(vm, vm.root_at(r_ip).as_ptr().unwrap(), 4)?;
        let r_ihp = vm.push_root(Value::from_object(ihp));
        def_method(
            vm,
            vm.root_at(r_ihp).as_ptr().unwrap(),
            "next",
            BuiltinId::IteratorHelperNext,
        )?;
        def_method(
            vm,
            vm.root_at(r_ihp).as_ptr().unwrap(),
            "return",
            BuiltinId::IteratorHelperReturn,
        )?;
        let ih_tag = vm.alloc_ascii(b"Iterator Helper")?;
        def_prop_attrs(
            vm,
            vm.root_at(r_ihp).as_ptr().unwrap(),
            &tag_key,
            Value::from_string(ih_tag),
            false,
            false,
            true,
        )?;
        let a = vm.roots.atoms.intern(ITER_HELPER_PROTO_KEY);
        put_own_prop_unchecked(vm, vm.roots.intrinsics.function_proto, a, vm.root_at(r_ihp))?;
        def_val(
            vm,
            vm.roots.intrinsics.global_obj,
            "Iterator",
            vm.root_at(r_ic),
        )?;
        vm.pop_roots(r_ip);
    }

    // DisposableStack & AsyncDisposableStack
    {
        let op = vm.roots.intrinsics.object_proto;
        let dsp = alloc_object_with_proto(vm, op, 8)?;
        let r_dsp = vm.push_root(Value::from_object(dsp));
        let dsc = alloc_native_fn(
            vm,
            BuiltinId::DisposableStackCtor as u32,
            "DisposableStack",
            0,
        )?;
        let r_dsc = vm.push_root(Value::from_object(dsc));
        def_prop_attrs(
            vm,
            vm.root_at(r_dsc).as_ptr().unwrap(),
            "prototype",
            vm.root_at(r_dsp),
            false,
            false,
            false,
        )?;
        def_non_enum_val(
            vm,
            vm.root_at(r_dsp).as_ptr().unwrap(),
            "constructor",
            vm.root_at(r_dsc),
        )?;
        def_method(
            vm,
            vm.root_at(r_dsp).as_ptr().unwrap(),
            "use",
            BuiltinId::DisposableStackUse,
        )?;
        def_method(
            vm,
            vm.root_at(r_dsp).as_ptr().unwrap(),
            "adopt",
            BuiltinId::DisposableStackAdopt,
        )?;
        def_method(
            vm,
            vm.root_at(r_dsp).as_ptr().unwrap(),
            "defer",
            BuiltinId::DisposableStackDefer,
        )?;
        let disp_fn = alloc_native_fn(vm, BuiltinId::DisposableStackDispose as u32, "dispose", 0)?;
        let r_df = vm.push_root(Value::from_object(disp_fn));
        def_non_enum_val(
            vm,
            vm.root_at(r_dsp).as_ptr().unwrap(),
            "dispose",
            vm.root_at(r_df),
        )?;
        def_non_enum_val(
            vm,
            vm.root_at(r_dsp).as_ptr().unwrap(),
            &disp_key,
            vm.root_at(r_df),
        )?;
        let ds_tag = vm.alloc_ascii(b"DisposableStack")?;
        def_prop_attrs(
            vm,
            vm.root_at(r_dsp).as_ptr().unwrap(),
            &tag_key,
            Value::from_string(ds_tag),
            false,
            false,
            true,
        )?;
        let a = vm.roots.atoms.intern(DISP_STACK_PROTO_KEY);
        put_own_prop_unchecked(vm, vm.roots.intrinsics.function_proto, a, vm.root_at(r_dsp))?;
        def_val(
            vm,
            vm.roots.intrinsics.global_obj,
            "DisposableStack",
            vm.root_at(r_dsc),
        )?;
        vm.pop_roots(r_dsp);

        let op = vm.roots.intrinsics.object_proto;
        let adsp = alloc_object_with_proto(vm, op, 8)?;
        let r_adsp = vm.push_root(Value::from_object(adsp));
        let adsc = alloc_native_fn(
            vm,
            BuiltinId::AsyncDisposableStackCtor as u32,
            "AsyncDisposableStack",
            0,
        )?;
        let r_adsc = vm.push_root(Value::from_object(adsc));
        def_prop_attrs(
            vm,
            vm.root_at(r_adsc).as_ptr().unwrap(),
            "prototype",
            vm.root_at(r_adsp),
            false,
            false,
            false,
        )?;
        def_non_enum_val(
            vm,
            vm.root_at(r_adsp).as_ptr().unwrap(),
            "constructor",
            vm.root_at(r_adsc),
        )?;
        def_method(
            vm,
            vm.root_at(r_adsp).as_ptr().unwrap(),
            "use",
            BuiltinId::AsyncDisposableStackUse,
        )?;
        def_method(
            vm,
            vm.root_at(r_adsp).as_ptr().unwrap(),
            "adopt",
            BuiltinId::AsyncDisposableStackAdopt,
        )?;
        def_method(
            vm,
            vm.root_at(r_adsp).as_ptr().unwrap(),
            "defer",
            BuiltinId::AsyncDisposableStackDefer,
        )?;
        let adisp_fn = alloc_native_fn(
            vm,
            BuiltinId::AsyncDisposableStackDisposeAsync as u32,
            "disposeAsync",
            0,
        )?;
        let r_adf = vm.push_root(Value::from_object(adisp_fn));
        def_non_enum_val(
            vm,
            vm.root_at(r_adsp).as_ptr().unwrap(),
            "disposeAsync",
            vm.root_at(r_adf),
        )?;
        def_non_enum_val(
            vm,
            vm.root_at(r_adsp).as_ptr().unwrap(),
            &adisp_key,
            vm.root_at(r_adf),
        )?;
        let ads_tag = vm.alloc_ascii(b"AsyncDisposableStack")?;
        def_prop_attrs(
            vm,
            vm.root_at(r_adsp).as_ptr().unwrap(),
            &tag_key,
            Value::from_string(ads_tag),
            false,
            false,
            true,
        )?;
        let a = vm.roots.atoms.intern(ASYNC_DISP_STACK_PROTO_KEY);
        put_own_prop_unchecked(
            vm,
            vm.roots.intrinsics.function_proto,
            a,
            vm.root_at(r_adsp),
        )?;
        def_val(
            vm,
            vm.roots.intrinsics.global_obj,
            "AsyncDisposableStack",
            vm.root_at(r_adsc),
        )?;
        vm.pop_roots(r_adsp);
    }

    Ok(())
}

/// Dispatch Wave 4B ES2025 builtins (`523..=563`).
pub fn dispatch_es2025(
    vm: &mut Vm,
    id: BuiltinId,
    this: Value,
    args: &[Value],
) -> Result<Value, Value> {
    match id {
        BuiltinId::ArrayFromAsync => crate::es2025_misc::builtin_array_from_async(vm, this, args),
        BuiltinId::RegExpEscape => crate::es2025_builtins::builtin_regexp_escape(vm, args),
        BuiltinId::MathSumPrecise => crate::es2025_builtins::builtin_math_sum_precise(vm, args),
        BuiltinId::MapGetOrInsert => {
            crate::es2025_builtins::builtin_map_get_or_insert(vm, this, args, false, false)
        }
        BuiltinId::MapGetOrInsertComputed => {
            crate::es2025_builtins::builtin_map_get_or_insert(vm, this, args, false, true)
        }
        BuiltinId::WeakMapGetOrInsert => {
            crate::es2025_builtins::builtin_map_get_or_insert(vm, this, args, true, false)
        }
        BuiltinId::WeakMapGetOrInsertComputed => {
            crate::es2025_builtins::builtin_map_get_or_insert(vm, this, args, true, true)
        }
        BuiltinId::Uint8ArraySetFromBase64 => {
            crate::es2025_misc::builtin_uint8array_set_from_base64(vm, this, args)
        }
        BuiltinId::ArrayBufferSliceToImmutable => {
            crate::es2025_misc::builtin_array_buffer_slice_to_immutable(vm, this, args)
        }
        BuiltinId::ErrorProtoGetStack => {
            crate::es2025_misc::builtin_error_proto_get_stack(vm, this)
        }
        BuiltinId::ErrorProtoSetStack => {
            crate::es2025_misc::builtin_error_proto_set_stack(vm, this, args)
        }
        BuiltinId::IteratorCtor
        | BuiltinId::IteratorFrom
        | BuiltinId::IteratorHelperNext
        | BuiltinId::IteratorHelperReturn
        | BuiltinId::IteratorMap
        | BuiltinId::IteratorFilter
        | BuiltinId::IteratorTake
        | BuiltinId::IteratorDrop
        | BuiltinId::IteratorFlatMap
        | BuiltinId::IteratorReduce
        | BuiltinId::IteratorToArray
        | BuiltinId::IteratorForEach
        | BuiltinId::IteratorSome
        | BuiltinId::IteratorEvery
        | BuiltinId::IteratorFind
        | BuiltinId::IteratorIncludes
        | BuiltinId::IteratorChunks
        | BuiltinId::IteratorWindows => dispatch_iterator_method(vm, id, this, args),
        BuiltinId::DisposableStackCtor
        | BuiltinId::DisposableStackUse
        | BuiltinId::DisposableStackAdopt
        | BuiltinId::DisposableStackDefer
        | BuiltinId::DisposableStackDispose
        | BuiltinId::AsyncDisposableStackCtor
        | BuiltinId::AsyncDisposableStackUse
        | BuiltinId::AsyncDisposableStackAdopt
        | BuiltinId::AsyncDisposableStackDefer
        | BuiltinId::AsyncDisposableStackDisposeAsync => {
            crate::es2025_misc::dispatch_disposable_stack(vm, id, this, args)
        }
        BuiltinId::AddDisposableResource => {
            crate::es2025_misc::builtin_add_disposable_resource(vm, args)
        }
        BuiltinId::PopDisposableResource => {
            crate::es2025_misc::builtin_pop_disposable_resource(vm, args)
        }
        _ => Ok(Value::UNDEFINED),
    }
}

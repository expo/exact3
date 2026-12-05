//! Additional ES2024/ES2025 built-ins: `Uint8Array.prototype.setFromBase64`,
//! `ArrayBuffer.prototype.sliceToImmutable`, `Error.prototype.stack` accessor,
//! and `Array.fromAsync`.

use crate::builtins::BuiltinId;
use crate::collections::{SYM_ASYNC_DISPOSE, SYM_DISPOSE, SYM_ITERATOR, symbol_to_prop_key};
use crate::es2024_extra::get_hidden_fn_proto;
use crate::es2025_iter::{
    ASYNC_DISP_STACK_PROTO_KEY, DISP_STACK_PROTO_KEY, get_hidden_slot, set_hidden_slot,
};
use crate::object::{
    alloc_array, alloc_object_with_proto, array_get, array_len, array_pop, array_push, array_set,
    get_prop_result,
};
use crate::promise::{PROMISE_FULFILLED, PROMISE_REJECTED, alloc_promise, settle_promise};
use crate::proxy::is_callable;
use crate::string::value_to_bool;
use crate::vm::Vm;
use ibex_heap::{CellHeader, CellKind, ElementsKind};
use ibex_value::Value;

/// ES2025 `Uint8Array.prototype.setFromBase64(string [, options])`.
pub fn builtin_uint8array_set_from_base64(
    vm: &mut Vm,
    this: Value,
    args: &[Value],
) -> Result<Value, Value> {
    let Some(ptr) = this.as_ptr().filter(|_| this.is_object()) else {
        return Err(
            vm.make_type_error("Uint8Array.prototype.setFromBase64 called on non-Uint8Array")
        );
    };
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if hdr.kind() != Some(CellKind::TypedArray)
        || hdr.aux() != (ibex_heap::TypedArrayKind::Uint8 as u16)
    {
        return Err(
            vm.make_type_error("Uint8Array.prototype.setFromBase64 called on non-Uint8Array")
        );
    }
    let s_val = args.first().copied().unwrap_or(Value::UNDEFINED);
    if !s_val.is_string() {
        return Err(vm.make_type_error("First argument to setFromBase64 must be a string"));
    }
    let opts = args.get(1).copied().unwrap_or(Value::UNDEFINED);
    if !opts.is_undefined() && !opts.is_object() {
        return Err(vm.make_type_error("Options must be an object"));
    }
    let saved = vm.push_root(this);
    let r_str = vm.push_root(s_val);
    let r_opts = vm.push_root(opts);
    let mut url_alphabet = false;
    let mut last_chunk = 0u8; // 0 = loose, 1 = strict, 2 = stop-before-partial
    if !opts.is_undefined() {
        let a_alpha = vm.roots.atoms.intern("alphabet");
        let av = get_prop_result(vm, vm.root_at(r_opts), a_alpha, None)
            .inspect_err(|_| vm.pop_roots(saved))?;
        if !av.is_undefined() {
            if !av.is_string() {
                vm.pop_roots(saved);
                return Err(vm.make_type_error("Invalid base64 alphabet option"));
            }
            let as_s = unsafe {
                crate::string::heap_string_to_rust(vm.heap.cage_base(), av.as_ptr().unwrap())
            };
            match as_s.as_str() {
                "base64" => url_alphabet = false,
                "base64url" => url_alphabet = true,
                _ => {
                    vm.pop_roots(saved);
                    return Err(vm.make_type_error("Invalid base64 alphabet option"));
                }
            }
        }
        let a_lch = vm.roots.atoms.intern("lastChunkHandling");
        let lv = get_prop_result(vm, vm.root_at(r_opts), a_lch, None)
            .inspect_err(|_| vm.pop_roots(saved))?;
        if !lv.is_undefined() {
            if !lv.is_string() {
                vm.pop_roots(saved);
                return Err(vm.make_type_error("Invalid lastChunkHandling option"));
            }
            let ls = unsafe {
                crate::string::heap_string_to_rust(vm.heap.cage_base(), lv.as_ptr().unwrap())
            };
            match ls.as_str() {
                "loose" => last_chunk = 0,
                "strict" => last_chunk = 1,
                "stop-before-partial" => last_chunk = 2,
                _ => {
                    vm.pop_roots(saved);
                    return Err(vm.make_type_error("Invalid lastChunkHandling option"));
                }
            }
        }
    }
    let ta_ptr = vm.root_at(saved).as_ptr().unwrap();
    let max_len = unsafe {
        let ta = &*(vm.heap.ptr_to_raw(ta_ptr) as *const ibex_heap::TypedArrayCell);
        if crate::typed_array::is_typed_array_detached(vm, ta) {
            vm.pop_roots(saved);
            return Err(vm.make_type_error("Cannot decode into detached Uint8Array"));
        }
        ta.header.extra as usize
    };
    let input = unsafe {
        crate::string::heap_string_to_rust(vm.heap.cage_base(), vm.root_at(r_str).as_ptr().unwrap())
    };
    let bytes = input.as_bytes();
    let decode_char = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' if !url_alphabet => Some(62),
            b'/' if !url_alphabet => Some(63),
            b'-' if url_alphabet => Some(62),
            b'_' if url_alphabet => Some(63),
            _ => None,
        }
    };
    let is_ascii_ws = |b: u8| matches!(b, b'\t' | b'\n' | 0x0C | b'\r' | b' ');
    let mut out_buf: Vec<u8> = Vec::with_capacity(max_len.min((bytes.len() / 4 + 1) * 3));
    let mut chunk = [0u8; 4];
    let mut chunk_len = 0usize;
    let mut idx = 0usize;
    let mut read = 0usize;
    let mut saw_pad = false;
    while idx < bytes.len() {
        let b = bytes[idx];
        if is_ascii_ws(b) {
            idx += 1;
            continue;
        }
        if b == b'=' {
            saw_pad = true;
            if chunk_len < 2 {
                vm.pop_roots(saved);
                return Err(vm.make_syntax_error("Invalid base64 padding"));
            }
            if chunk_len == 2 {
                idx += 1;
                while idx < bytes.len() && is_ascii_ws(bytes[idx]) {
                    idx += 1;
                }
                if idx >= bytes.len() || bytes[idx] != b'=' {
                    vm.pop_roots(saved);
                    return Err(vm.make_syntax_error("Incomplete base64 padding"));
                }
                idx += 1;
                if last_chunk == 1 && (chunk[1] & 0x0F) != 0 {
                    vm.pop_roots(saved);
                    return Err(vm.make_syntax_error("Non-zero padding bits in strict base64"));
                }
                if out_buf.len() + 1 > max_len {
                    break;
                }
                out_buf.push((chunk[0] << 2) | (chunk[1] >> 4));
                chunk_len = 0;
            } else {
                idx += 1;
                if last_chunk == 1 && (chunk[2] & 0x03) != 0 {
                    vm.pop_roots(saved);
                    return Err(vm.make_syntax_error("Non-zero padding bits in strict base64"));
                }
                if out_buf.len() + 2 > max_len {
                    break;
                }
                out_buf.push((chunk[0] << 2) | (chunk[1] >> 4));
                out_buf.push((chunk[1] << 4) | (chunk[2] >> 2));
                chunk_len = 0;
            }
            while idx < bytes.len() && is_ascii_ws(bytes[idx]) {
                idx += 1;
            }
            if idx < bytes.len() {
                vm.pop_roots(saved);
                return Err(vm.make_syntax_error("Unexpected characters after base64 padding"));
            }
            read = idx;
            break;
        }
        let Some(v) = decode_char(b) else {
            vm.pop_roots(saved);
            return Err(vm.make_syntax_error("Invalid base64 character"));
        };
        if out_buf.len() == max_len {
            break;
        }
        chunk[chunk_len] = v;
        chunk_len += 1;
        idx += 1;
        if chunk_len == 4 {
            if out_buf.len() + 3 > max_len {
                break;
            }
            out_buf.push((chunk[0] << 2) | (chunk[1] >> 4));
            out_buf.push((chunk[1] << 4) | (chunk[2] >> 2));
            out_buf.push((chunk[2] << 6) | chunk[3]);
            chunk_len = 0;
            read = idx;
        }
    }
    if !saw_pad && chunk_len > 0 && out_buf.len() < max_len {
        if last_chunk == 1 {
            vm.pop_roots(saved);
            return Err(vm.make_syntax_error("Incomplete base64 chunk in strict mode"));
        }
        if last_chunk == 0 {
            if chunk_len == 1 {
                vm.pop_roots(saved);
                return Err(vm.make_syntax_error("Invalid single trailing base64 character"));
            } else if chunk_len == 2 && out_buf.len() + 1 <= max_len {
                out_buf.push((chunk[0] << 2) | (chunk[1] >> 4));
                read = idx;
            } else if chunk_len == 3 && out_buf.len() + 2 <= max_len {
                out_buf.push((chunk[0] << 2) | (chunk[1] >> 4));
                out_buf.push((chunk[1] << 4) | (chunk[2] >> 2));
                read = idx;
            }
        }
    } else if !saw_pad && chunk_len == 0 && idx == bytes.len() {
        read = idx;
    }
    let written = out_buf.len();
    let ta_ptr = vm.root_at(saved).as_ptr().unwrap();
    unsafe {
        let ta = &*(vm.heap.ptr_to_raw(ta_ptr) as *const ibex_heap::TypedArrayCell);
        if !ta.data_ptr.is_null() && written > 0 {
            core::ptr::copy_nonoverlapping(out_buf.as_ptr(), ta.data_ptr, written);
        }
    }
    let op = vm.roots.intrinsics.object_proto;
    let res_obj = crate::object::alloc_object_with_proto(vm, op, 2).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let r_res = vm.push_root(Value::from_object(res_obj));
    let a_read = vm.roots.atoms.intern("read");
    let a_written = vm.roots.atoms.intern("written");
    let _ = crate::object::put_own_prop_unchecked(
        vm,
        vm.root_at(r_res).as_ptr().unwrap(),
        a_read,
        Value::from_f64(read as f64),
    );
    let _ = crate::object::put_own_prop_unchecked(
        vm,
        vm.root_at(r_res).as_ptr().unwrap(),
        a_written,
        Value::from_f64(written as f64),
    );
    let out = vm.root_at(r_res);
    vm.pop_roots(saved);
    Ok(out)
}

/// `ArrayBuffer.prototype.sliceToImmutable(start?, end?)`.
pub fn builtin_array_buffer_slice_to_immutable(
    vm: &mut Vm,
    this: Value,
    args: &[Value],
) -> Result<Value, Value> {
    let sliced = crate::typed_array::builtin_array_buffer_slice(vm, this, args)?;
    if let Some(p) = sliced.as_ptr().filter(|_| sliced.is_object()) {
        unsafe {
            (*(vm.heap.ptr_to_raw(p) as *mut CellHeader)).meta |= ibex_heap::FLAG_FROZEN;
        }
    }
    Ok(sliced)
}

/// `get Error.prototype.stack`.
pub fn builtin_error_proto_get_stack(vm: &mut Vm, this: Value) -> Result<Value, Value> {
    if !this.is_object() {
        return Err(vm.make_type_error("get Error.prototype.stack requires an Object receiver"));
    }
    let ptr = this.as_ptr().unwrap();
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if hdr.kind() == Some(CellKind::Object) {
        let a_hidden = vm.roots.atoms.intern("\0__error_stack__");
        if let Some(desc) = vm.shapes.lookup(hdr.extra, a_hidden) {
            return Ok(crate::object::read_own_slot(vm, ptr, desc.slot));
        }
    }
    Ok(Value::UNDEFINED)
}

/// `set Error.prototype.stack(v)` (TC39 `error-stack-accessor`).
pub fn builtin_error_proto_set_stack(
    vm: &mut Vm,
    this: Value,
    args: &[Value],
) -> Result<Value, Value> {
    if !this.is_object() {
        return Err(vm.make_type_error("set Error.prototype.stack requires an Object receiver"));
    }
    let v = args.first().copied().unwrap_or(Value::UNDEFINED);
    if !v.is_string() {
        return Err(vm.make_type_error("Error.prototype.stack value must be a string"));
    }
    let ptr = this.as_ptr().unwrap();
    if ptr == vm.roots.intrinsics.error_proto {
        return Err(vm.make_type_error("Cannot set stack on Error.prototype"));
    }
    let saved = vm.push_root(this);
    let r_v = vm.push_root(v);
    let key_s = vm.alloc_ascii(b"stack").map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let r_ks = vm.push_root(Value::from_string(key_s));
    let op = vm.roots.intrinsics.object_proto;
    let desc = crate::object::alloc_object_with_proto(vm, op, 4).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let r_desc = vm.push_root(Value::from_object(desc));
    let a_val = vm.roots.atoms.intern("value");
    let a_w = vm.roots.atoms.intern("writable");
    let a_e = vm.roots.atoms.intern("enumerable");
    let a_c = vm.roots.atoms.intern("configurable");
    let v_live = vm.root_at(r_v);
    let _ = crate::object::put_own_prop_unchecked(
        vm,
        vm.root_at(r_desc).as_ptr().unwrap(),
        a_val,
        v_live,
    );
    let _ = crate::object::put_own_prop_unchecked(
        vm,
        vm.root_at(r_desc).as_ptr().unwrap(),
        a_w,
        Value::TRUE,
    );
    let _ = crate::object::put_own_prop_unchecked(
        vm,
        vm.root_at(r_desc).as_ptr().unwrap(),
        a_e,
        Value::TRUE,
    );
    let _ = crate::object::put_own_prop_unchecked(
        vm,
        vm.root_at(r_desc).as_ptr().unwrap(),
        a_c,
        Value::TRUE,
    );
    let res = crate::descriptor::builtin_define_property(
        vm,
        vm.root_at(saved),
        vm.root_at(r_ks),
        vm.root_at(r_desc),
    );
    vm.pop_roots(saved);
    res?;
    Ok(Value::UNDEFINED)
}

/// ES2024 `Array.fromAsync(items [, mapfn [, thisArg]])`.
pub fn builtin_array_from_async(vm: &mut Vm, this: Value, args: &[Value]) -> Result<Value, Value> {
    let items = args.first().copied().unwrap_or(Value::UNDEFINED);
    let mapfn = args.get(1).copied().unwrap_or(Value::UNDEFINED);
    let this_arg = args.get(2).copied().unwrap_or(Value::UNDEFINED);
    let saved = vm.push_root(this);
    let r_this = saved;
    let r_items = vm.push_root(items);
    let r_map = vm.push_root(mapfn);
    let r_ta = vm.push_root(this_arg);
    let out_p = alloc_promise(vm).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let r_out = vm.push_root(Value::from_object(out_p));

    let reject_out =
        |vm: &mut Vm, saved: usize, r_out: usize, exc: Value| -> Result<Value, Value> {
            let p = vm.root_at(r_out).as_ptr().unwrap();
            let _ = settle_promise(vm, p, PROMISE_REJECTED, exc);
            let out = vm.root_at(r_out);
            vm.pop_roots(saved);
            Ok(out)
        };

    let mapfn_live = vm.root_at(r_map);
    let has_map = !mapfn_live.is_undefined();
    if has_map && !is_callable(vm, mapfn_live) {
        let err = vm.make_type_error("Array.fromAsync mapfn is not a function");
        return reject_out(vm, saved, r_out, err);
    }
    let items_live = vm.root_at(r_items);
    if items_live.is_null() || items_live.is_undefined() {
        let err = vm.make_type_error("Cannot convert undefined or null to object");
        return reject_out(vm, saved, r_out, err);
    }

    let a_async_iter = vm
        .roots
        .atoms
        .intern(&symbol_to_prop_key(crate::collections::SYM_ASYNC_ITERATOR));
    let a_sync_iter = vm.roots.atoms.intern(&symbol_to_prop_key(SYM_ITERATOR));
    let async_method = match get_prop_result(vm, vm.root_at(r_items), a_async_iter, None) {
        Ok(v) => v,
        Err(e) => return reject_out(vm, saved, r_out, e),
    };
    let r_am = vm.push_root(async_method);
    let sync_method = if async_method.is_undefined() || async_method.is_null() {
        match get_prop_result(vm, vm.root_at(r_items), a_sync_iter, None) {
            Ok(v) => v,
            Err(e) => return reject_out(vm, saved, r_out, e),
        }
    } else {
        Value::UNDEFINED
    };
    let r_sm = vm.push_root(sync_method);

    let mut collected_roots: Vec<usize> = Vec::new();
    let async_method = vm.root_at(r_am);
    let sync_method = vm.root_at(r_sm);
    if !async_method.is_undefined() && !async_method.is_null() {
        if !is_callable(vm, async_method) {
            let err = vm.make_type_error("Symbol.asyncIterator is not callable");
            return reject_out(vm, saved, r_out, err);
        }
        let iter = match vm.call_value(vm.root_at(r_am), vm.root_at(r_items), &[]) {
            Ok(v) if v.is_object() => v,
            Ok(_) => {
                let err = vm.make_type_error("Async iterator is not an object");
                return reject_out(vm, saved, r_out, err);
            }
            Err(e) => return reject_out(vm, saved, r_out, e),
        };
        let r_iter = vm.push_root(iter);
        let a_next = vm.roots.atoms.intern("next");
        let a_done = vm.roots.atoms.intern("done");
        let a_val = vm.roots.atoms.intern("value");
        let next_fn = match get_prop_result(vm, vm.root_at(r_iter), a_next, None) {
            Ok(v) if is_callable(vm, v) => v,
            Ok(_) => {
                let err = vm.make_type_error("Async iterator next is not callable");
                return reject_out(vm, saved, r_out, err);
            }
            Err(e) => return reject_out(vm, saved, r_out, e),
        };
        let r_next = vm.push_root(next_fn);
        loop {
            let step_p = match vm.call_value(vm.root_at(r_next), vm.root_at(r_iter), &[]) {
                Ok(v) => v,
                Err(e) => return reject_out(vm, saved, r_out, e),
            };
            let r_sp = vm.push_root(step_p);
            let step_val = if let Some(pp) = vm
                .root_at(r_sp)
                .as_ptr()
                .filter(|_| vm.root_at(r_sp).is_object())
            {
                let ph = unsafe { *(vm.heap.ptr_to_raw(pp) as *const CellHeader) };
                if ph.kind() == Some(CellKind::Promise) {
                    let _ = vm.drain_microtasks();
                    let pp_live = vm.root_at(r_sp).as_ptr().unwrap();
                    let pc =
                        unsafe { &*(vm.heap.ptr_to_raw(pp_live) as *const ibex_heap::PromiseCell) };
                    if pc.header.aux() == PROMISE_REJECTED {
                        let rej = vm.unpack_small_value(pc.result);
                        return reject_out(vm, saved, r_out, rej);
                    }
                    vm.unpack_small_value(pc.result)
                } else {
                    vm.root_at(r_sp)
                }
            } else {
                vm.root_at(r_sp)
            };
            vm.pop_roots(r_sp);
            if !step_val.is_object() {
                let err = vm.make_type_error("Iterator result is not an object");
                return reject_out(vm, saved, r_out, err);
            }
            let r_sv = vm.push_root(step_val);
            let done = match get_prop_result(vm, vm.root_at(r_sv), a_done, None) {
                Ok(v) => v,
                Err(e) => return reject_out(vm, saved, r_out, e),
            };
            if unsafe { value_to_bool(vm.heap.cage_base(), done) } {
                vm.pop_roots(r_sv);
                break;
            }
            let val = match get_prop_result(vm, vm.root_at(r_sv), a_val, None) {
                Ok(v) => v,
                Err(e) => return reject_out(vm, saved, r_out, e),
            };
            vm.pop_roots(r_sv);
            collected_roots.push(vm.push_root(val));
        }
    } else if !sync_method.is_undefined() && !sync_method.is_null() {
        if !is_callable(vm, sync_method) {
            let err = vm.make_type_error("Symbol.iterator is not callable");
            return reject_out(vm, saved, r_out, err);
        }
        let iter = match vm.call_value(vm.root_at(r_sm), vm.root_at(r_items), &[]) {
            Ok(v) if v.is_object() => v,
            Ok(_) => {
                let err = vm.make_type_error("Iterator is not an object");
                return reject_out(vm, saved, r_out, err);
            }
            Err(e) => return reject_out(vm, saved, r_out, e),
        };
        let r_iter = vm.push_root(iter);
        let a_next = vm.roots.atoms.intern("next");
        let a_done = vm.roots.atoms.intern("done");
        let a_val = vm.roots.atoms.intern("value");
        let next_fn = match get_prop_result(vm, vm.root_at(r_iter), a_next, None) {
            Ok(v) if is_callable(vm, v) => v,
            Ok(_) => {
                let err = vm.make_type_error("Iterator next is not callable");
                return reject_out(vm, saved, r_out, err);
            }
            Err(e) => return reject_out(vm, saved, r_out, e),
        };
        let r_next = vm.push_root(next_fn);
        loop {
            let step = match vm.call_value(vm.root_at(r_next), vm.root_at(r_iter), &[]) {
                Ok(v) if v.is_object() => v,
                Ok(_) => {
                    let err = vm.make_type_error("Iterator result is not an object");
                    return reject_out(vm, saved, r_out, err);
                }
                Err(e) => return reject_out(vm, saved, r_out, e),
            };
            let r_sv = vm.push_root(step);
            let done = match get_prop_result(vm, vm.root_at(r_sv), a_done, None) {
                Ok(v) => v,
                Err(e) => return reject_out(vm, saved, r_out, e),
            };
            if unsafe { value_to_bool(vm.heap.cage_base(), done) } {
                vm.pop_roots(r_sv);
                break;
            }
            let val = match get_prop_result(vm, vm.root_at(r_sv), a_val, None) {
                Ok(v) => v,
                Err(e) => return reject_out(vm, saved, r_out, e),
            };
            vm.pop_roots(r_sv);
            collected_roots.push(vm.push_root(val));
        }
    } else {
        let len_v = match get_prop_result(vm, vm.root_at(r_items), vm.wk.length, None) {
            Ok(v) => v,
            Err(e) => return reject_out(vm, saved, r_out, e),
        };
        let len_n = match crate::coerce::to_number(vm, len_v) {
            Ok(n) => n,
            Err(e) => return reject_out(vm, saved, r_out, e),
        };
        let len = if len_n.is_nan() || len_n <= 0.0 {
            0usize
        } else {
            (len_n.trunc() as usize).min(1_000_000)
        };
        for i in 0..len {
            let a = vm.roots.atoms.intern(&i.to_string());
            let v = match get_prop_result(vm, vm.root_at(r_items), a, None) {
                Ok(v) => v,
                Err(e) => return reject_out(vm, saved, r_out, e),
            };
            collected_roots.push(vm.push_root(v));
        }
    }

    let n = collected_roots.len();
    let arr = if crate::es2024_extra::is_constructor(vm, vm.root_at(r_this))
        && vm.root_at(r_this) != Value::from_object(vm.roots.intrinsics.array_ctor)
    {
        match crate::es2024_extra::construct_with_new_target(
            vm,
            vm.root_at(r_this),
            &[],
            vm.root_at(r_this),
        ) {
            Ok(v) => v,
            Err(e) => return reject_out(vm, saved, r_out, e),
        }
    } else {
        match alloc_array(vm, n, ElementsKind::PackedValues) {
            Ok(p) => Value::from_object(p),
            Err(_) => {
                vm.pop_roots(saved);
                return Err(vm.make_range_error("Out of memory"));
            }
        }
    };
    let r_arr = vm.push_root(arr);
    for (i, &rc) in collected_roots.iter().enumerate() {
        let mut elem = vm.root_at(rc);
        if has_map {
            elem = match vm.call_value(
                vm.root_at(r_map),
                vm.root_at(r_ta),
                &[elem, Value::from_f64(i as f64)],
            ) {
                Ok(v) => v,
                Err(e) => return reject_out(vm, saved, r_out, e),
            };
        }
        let arr_live = vm.root_at(r_arr);
        if let Some(ap) = arr_live.as_ptr().filter(|_| arr_live.is_object()) {
            let ah = unsafe { *(vm.heap.ptr_to_raw(ap) as *const CellHeader) };
            if ah.kind() == Some(CellKind::Array) {
                if array_set(vm, ap, i, elem).is_err() {
                    vm.pop_roots(saved);
                    return Err(vm.make_range_error("Out of memory"));
                }
                continue;
            }
        }
        let a = vm.roots.atoms.intern(&i.to_string());
        if let Err(e) = crate::object::put_prop_with_ic(vm, arr_live, a, elem, None) {
            return reject_out(vm, saved, r_out, e);
        }
    }
    let p_live = vm.root_at(r_out).as_ptr().unwrap();
    let final_arr = vm.root_at(r_arr);
    let _ = settle_promise(vm, p_live, PROMISE_FULFILLED, final_arr);
    let out = vm.root_at(r_out);
    vm.pop_roots(saved);
    Ok(out)
}

const DS_STACK: &str = "\0__ds_stack__";
const DS_DISPOSED: &str = "\0__ds_disposed__";

/// Add a disposable resource `(val, method)` to `stack_arr` per TC39 Explicit Resource Management.
pub fn builtin_add_disposable_resource(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let stack = args.first().copied().unwrap_or(Value::UNDEFINED);
    let val = args.get(1).copied().unwrap_or(Value::UNDEFINED);
    let is_async = args
        .get(2)
        .copied()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if val.is_null() || val.is_undefined() {
        return Ok(val);
    }
    if !val.is_object() {
        return Err(vm.make_type_error("Disposable resource must be an object, null, or undefined"));
    }
    let saved = vm.push_root(stack);
    let r_val = vm.push_root(val);
    let method = if is_async {
        let a_ad = vm
            .roots
            .atoms
            .intern(&symbol_to_prop_key(SYM_ASYNC_DISPOSE));
        let m = get_prop_result(vm, vm.root_at(r_val), a_ad, None)
            .inspect_err(|_| vm.pop_roots(saved))?;
        if !m.is_undefined() && !m.is_null() {
            m
        } else {
            let a_d = vm.roots.atoms.intern(&symbol_to_prop_key(SYM_DISPOSE));
            get_prop_result(vm, vm.root_at(r_val), a_d, None)
                .inspect_err(|_| vm.pop_roots(saved))?
        }
    } else {
        let a_d = vm.roots.atoms.intern(&symbol_to_prop_key(SYM_DISPOSE));
        get_prop_result(vm, vm.root_at(r_val), a_d, None).inspect_err(|_| vm.pop_roots(saved))?
    };
    if !is_callable(vm, method) {
        vm.pop_roots(saved);
        return Err(vm.make_type_error("Object does not have a callable dispose method"));
    }
    let r_m = vm.push_root(method);
    let pair = alloc_array(vm, 2, ElementsKind::PackedValues).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let r_pair = vm.push_root(Value::from_object(pair));
    let v_live = vm.root_at(r_val);
    array_push(vm, vm.root_at(r_pair).as_ptr().unwrap(), v_live).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let m_live = vm.root_at(r_m);
    array_push(vm, vm.root_at(r_pair).as_ptr().unwrap(), m_live).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let pair_v = vm.root_at(r_pair);
    if let Some(sp) = vm
        .root_at(saved)
        .as_ptr()
        .filter(|_| vm.root_at(saved).is_object())
    {
        array_push(vm, sp, pair_v).map_err(|_| {
            vm.pop_roots(saved);
            vm.make_range_error("Out of memory")
        })?;
    }
    let out = vm.root_at(r_val);
    vm.pop_roots(saved);
    Ok(out)
}

/// Pop and invoke the top `[val, method]` entry from a disposable resource stack array.
pub fn builtin_pop_disposable_resource(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let stack = args.first().copied().unwrap_or(Value::UNDEFINED);
    let Some(sp) = stack.as_ptr().filter(|_| stack.is_object()) else {
        return Ok(Value::UNDEFINED);
    };
    if array_len(vm, sp) == 0 {
        return Ok(Value::UNDEFINED);
    }
    let pair = array_pop(vm, sp);
    let Some(pp) = pair.as_ptr().filter(|_| pair.is_object()) else {
        return Ok(Value::UNDEFINED);
    };
    let val = array_get(vm, pp, 0);
    let method = array_get(vm, pp, 1);
    if is_callable(vm, method) {
        vm.call_value(method, val, &[])
    } else {
        Ok(Value::UNDEFINED)
    }
}

pub(crate) fn dispatch_disposable_stack(
    vm: &mut Vm,
    id: BuiltinId,
    this: Value,
    args: &[Value],
) -> Result<Value, Value> {
    match id {
        BuiltinId::DisposableStackCtor | BuiltinId::AsyncDisposableStackCtor => {
            let Some(nt) = vm.current_native_new_target() else {
                return Err(vm.make_type_error("Constructor DisposableStack requires 'new'"));
            };
            let is_async = id == BuiltinId::AsyncDisposableStackCtor;
            let key = if is_async {
                ASYNC_DISP_STACK_PROTO_KEY
            } else {
                DISP_STACK_PROTO_KEY
            };
            let default_proto =
                get_hidden_fn_proto(vm, key).unwrap_or(vm.roots.intrinsics.object_proto);
            let proto = crate::es2024_extra::get_prototype_from_constructor(vm, nt, default_proto)?;
            let obj = alloc_object_with_proto(vm, proto, 4)
                .map_err(|_| vm.make_range_error("Out of memory"))?;
            let saved = vm.push_root(Value::from_object(obj));
            let arr = alloc_array(vm, 4, ElementsKind::PackedValues).map_err(|_| {
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
            set_hidden_slot(vm, vm.root_at(saved), DS_STACK, Value::from_object(arr))
                .inspect_err(|_| vm.pop_roots(saved))?;
            set_hidden_slot(vm, vm.root_at(saved), DS_DISPOSED, Value::FALSE)
                .inspect_err(|_| vm.pop_roots(saved))?;
            let out = vm.root_at(saved);
            vm.pop_roots(saved);
            Ok(out)
        }
        BuiltinId::DisposableStackUse | BuiltinId::AsyncDisposableStackUse => {
            let stack = get_hidden_slot(vm, this, DS_STACK);
            if !stack.is_object() {
                return Err(
                    vm.make_type_error("DisposableStack method called on incompatible receiver")
                );
            }
            if get_hidden_slot(vm, this, DS_DISPOSED)
                .as_bool()
                .unwrap_or(false)
            {
                let proto = vm.roots.intrinsics.reference_error_proto;
                return Err(vm.make_error_with_proto(
                    proto,
                    "ReferenceError",
                    "DisposableStack has already been disposed",
                ));
            }
            let val = args.first().copied().unwrap_or(Value::UNDEFINED);
            let is_async = id == BuiltinId::AsyncDisposableStackUse;
            builtin_add_disposable_resource(vm, &[stack, val, Value::from_bool(is_async)])
        }
        BuiltinId::DisposableStackAdopt | BuiltinId::AsyncDisposableStackAdopt => {
            let stack = get_hidden_slot(vm, this, DS_STACK);
            if !stack.is_object() {
                return Err(
                    vm.make_type_error("DisposableStack method called on incompatible receiver")
                );
            }
            if get_hidden_slot(vm, this, DS_DISPOSED)
                .as_bool()
                .unwrap_or(false)
            {
                let proto = vm.roots.intrinsics.reference_error_proto;
                return Err(vm.make_error_with_proto(
                    proto,
                    "ReferenceError",
                    "DisposableStack has already been disposed",
                ));
            }
            let val = args.first().copied().unwrap_or(Value::UNDEFINED);
            let on_disp = args.get(1).copied().unwrap_or(Value::UNDEFINED);
            if !is_callable(vm, on_disp) {
                return Err(vm.make_type_error("onDispose is not a function"));
            }
            let saved = vm.push_root(stack);
            let r_val = vm.push_root(val);
            let r_cb = vm.push_root(on_disp);
            let pair = alloc_array(vm, 2, ElementsKind::PackedValues).map_err(|_| {
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
            let r_pair = vm.push_root(Value::from_object(pair));
            let v_live = vm.root_at(r_val);
            let _ = array_push(vm, vm.root_at(r_pair).as_ptr().unwrap(), v_live);
            let cb_live = vm.root_at(r_cb);
            let _ = array_push(vm, vm.root_at(r_pair).as_ptr().unwrap(), cb_live);
            let pair_v = vm.root_at(r_pair);
            let _ = array_push(vm, vm.root_at(saved).as_ptr().unwrap(), pair_v);
            let out = vm.root_at(r_val);
            vm.pop_roots(saved);
            Ok(out)
        }
        BuiltinId::DisposableStackDefer | BuiltinId::AsyncDisposableStackDefer => {
            let stack = get_hidden_slot(vm, this, DS_STACK);
            if !stack.is_object() {
                return Err(
                    vm.make_type_error("DisposableStack method called on incompatible receiver")
                );
            }
            if get_hidden_slot(vm, this, DS_DISPOSED)
                .as_bool()
                .unwrap_or(false)
            {
                let proto = vm.roots.intrinsics.reference_error_proto;
                return Err(vm.make_error_with_proto(
                    proto,
                    "ReferenceError",
                    "DisposableStack has already been disposed",
                ));
            }
            let on_disp = args.first().copied().unwrap_or(Value::UNDEFINED);
            if !is_callable(vm, on_disp) {
                return Err(vm.make_type_error("onDispose is not a function"));
            }
            let saved = vm.push_root(stack);
            let r_cb = vm.push_root(on_disp);
            let pair = alloc_array(vm, 2, ElementsKind::PackedValues).map_err(|_| {
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
            let r_pair = vm.push_root(Value::from_object(pair));
            let _ = array_push(vm, vm.root_at(r_pair).as_ptr().unwrap(), Value::UNDEFINED);
            let cb_live = vm.root_at(r_cb);
            let _ = array_push(vm, vm.root_at(r_pair).as_ptr().unwrap(), cb_live);
            let pair_v = vm.root_at(r_pair);
            let _ = array_push(vm, vm.root_at(saved).as_ptr().unwrap(), pair_v);
            vm.pop_roots(saved);
            Ok(Value::UNDEFINED)
        }
        BuiltinId::DisposableStackDispose => {
            let stack = get_hidden_slot(vm, this, DS_STACK);
            if !stack.is_object() {
                return Err(vm.make_type_error(
                    "DisposableStack.prototype.dispose called on incompatible receiver",
                ));
            }
            if get_hidden_slot(vm, this, DS_DISPOSED)
                .as_bool()
                .unwrap_or(false)
            {
                return Ok(Value::UNDEFINED);
            }
            let saved = vm.push_root(this);
            let r_st = vm.push_root(stack);
            set_hidden_slot(vm, vm.root_at(saved), DS_DISPOSED, Value::TRUE)
                .inspect_err(|_| vm.pop_roots(saved))?;
            while array_len(vm, vm.root_at(r_st).as_ptr().unwrap()) > 0 {
                let _ = builtin_pop_disposable_resource(vm, &[vm.root_at(r_st)])
                    .inspect_err(|_| vm.pop_roots(saved))?;
            }
            vm.pop_roots(saved);
            Ok(Value::UNDEFINED)
        }
        BuiltinId::AsyncDisposableStackDisposeAsync => {
            let saved = vm.push_root(this);
            let r_this = saved;
            let out_p = alloc_promise(vm).map_err(|_| {
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
            let r_out = vm.push_root(Value::from_object(out_p));
            let stack = get_hidden_slot(vm, vm.root_at(r_this), DS_STACK);
            if !stack.is_object() {
                let err = vm.make_type_error(
                    "AsyncDisposableStack.prototype.disposeAsync called on incompatible receiver",
                );
                let _ = settle_promise(
                    vm,
                    vm.root_at(r_out).as_ptr().unwrap(),
                    PROMISE_REJECTED,
                    err,
                );
                let out = vm.root_at(r_out);
                vm.pop_roots(saved);
                return Ok(out);
            }
            if !get_hidden_slot(vm, vm.root_at(r_this), DS_DISPOSED)
                .as_bool()
                .unwrap_or(false)
            {
                let r_st = vm.push_root(stack);
                let _ = set_hidden_slot(vm, vm.root_at(r_this), DS_DISPOSED, Value::TRUE);
                while array_len(vm, vm.root_at(r_st).as_ptr().unwrap()) > 0 {
                    if let Err(e) = builtin_pop_disposable_resource(vm, &[vm.root_at(r_st)]) {
                        let _ = settle_promise(
                            vm,
                            vm.root_at(r_out).as_ptr().unwrap(),
                            PROMISE_REJECTED,
                            e,
                        );
                        let out = vm.root_at(r_out);
                        vm.pop_roots(saved);
                        return Ok(out);
                    }
                }
            }
            let _ = settle_promise(
                vm,
                vm.root_at(r_out).as_ptr().unwrap(),
                PROMISE_FULFILLED,
                Value::UNDEFINED,
            );
            let out = vm.root_at(r_out);
            vm.pop_roots(saved);
            Ok(out)
        }
        _ => Ok(Value::UNDEFINED),
    }
}

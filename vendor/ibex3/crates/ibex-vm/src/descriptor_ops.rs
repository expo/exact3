use super::*;

/// Implicit own `name` and `length` properties on `ClosureCell` and `NativeFnCell`.
pub fn fn_implicit_prop(vm: &mut Vm, ptr: HeapPtr32, kind: CellKind, atom: u32) -> Option<Value> {
    if atom != vm.wk.name && atom != vm.wk.length {
        return None;
    }
    let raw = vm.heap.ptr_to_raw(ptr);
    let hdr = unsafe { *(raw as *const CellHeader) };
    if (atom == vm.wk.name && (hdr.flags() & FLAG_FN_NAME_DELETED) != 0)
        || (atom == vm.wk.length && (hdr.flags() & FLAG_FN_LENGTH_DELETED) != 0)
    {
        return None;
    }
    match kind {
        CellKind::Closure => {
            let (fn_id, mod_id) = unsafe {
                let cl = &*(raw as *const ClosureCell);
                (cl.header.extra as usize, cl.module_id as usize)
            };
            let (num_params, flags, name_str) = {
                let m = vm.modules.get(mod_id)?;
                let meta = m.func_metas.get(fn_id)?;
                (meta.num_params, meta.flags, meta.name_str)
            };
            if atom == vm.wk.length {
                let len = if (flags & ibex_bc::FUNC_FLAG_HAS_EXPECTED_ARGC) != 0 {
                    (flags >> 8) as f64
                } else {
                    num_params as f64
                };
                return Some(Value::from_f64(len));
            }
            let s_ptr = vm
                .get_mod_string_in(mod_id, name_str)
                .ok()
                .filter(|p| !p.is_null())
                .or_else(|| vm.get_empty_str().ok())?;
            Some(Value::from_string(s_ptr))
        }
        CellKind::NativeFn => {
            let (nf_name, bid) = unsafe {
                let nf = &*(raw as *const NativeFnCell);
                (nf.name_str, nf.header.extra)
            };
            if atom == vm.wk.name {
                let s_ptr = if nf_name.is_null() {
                    vm.get_empty_str().ok()?
                } else {
                    nf_name
                };
                return Some(Value::from_string(s_ptr));
            }
            let len = crate::builtin_ids::BuiltinId::from_u32(bid).spec_length();
            Some(Value::from_f64(len as f64))
        }
        _ => None,
    }
}

/// Returns `true` if `atom` is an un-deleted implicit read-only property (`name`/`length`) on `ptr`.
pub fn fn_implicit_is_present(vm: &Vm, ptr: HeapPtr32, atom: u32) -> bool {
    if atom != vm.wk.name && atom != vm.wk.length {
        return false;
    }
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if atom == vm.wk.name {
        (hdr.flags() & FLAG_FN_NAME_DELETED) == 0
    } else {
        (hdr.flags() & FLAG_FN_LENGTH_DELETED) == 0
    }
}

/// Mark implicit `name`/`length` deleted on a `NativeFn` or `Closure` cell.
pub fn fn_mark_implicit_deleted(vm: &mut Vm, ptr: HeapPtr32, atom: u32) {
    let bit = if atom == vm.wk.name {
        FLAG_FN_NAME_DELETED
    } else if atom == vm.wk.length {
        FLAG_FN_LENGTH_DELETED
    } else {
        return;
    };
    unsafe {
        (*(vm.heap.ptr_to_raw(ptr) as *mut CellHeader)).meta |= bit;
    }
}

/// Lazily materialize `fn.prototype` with non-enumerable `prototype.constructor = fn`
/// (or plain object inheriting from `%GeneratorPrototype%` / `%AsyncGeneratorPrototype%` with
/// no own properties for generator functions per ES2024 27.3.3.1).
pub fn ensure_closure_prototype(vm: &mut Vm, receiver: Value) -> Result<Value, Value> {
    let saved = vm.push_root(receiver);
    let (is_gen, is_async) = if let Some(ptr) = receiver.as_ptr().filter(|_| receiver.is_object()) {
        let raw = vm.heap.ptr_to_raw(ptr);
        let hdr = unsafe { *(raw as *const CellHeader) };
        if hdr.kind() == Some(CellKind::Closure) {
            let (fn_id, mod_id) = unsafe {
                let cl = &*(raw as *const ClosureCell);
                (cl.header.extra as usize, cl.module_id as usize)
            };
            let flags = vm
                .modules
                .get(mod_id)
                .and_then(|m| m.func_metas.get(fn_id))
                .map(|m| m.flags)
                .unwrap_or(0);
            (
                (flags & ibex_bc::FUNC_FLAG_GENERATOR) != 0,
                (flags & ibex_bc::FUNC_FLAG_ASYNC) != 0,
            )
        } else {
            (false, false)
        }
    } else {
        (false, false)
    };
    let parent_proto = if is_gen {
        let key = if is_async {
            crate::es2024_extra::ASYNC_GEN_PROTO_KEY
        } else {
            crate::es2024_extra::GEN_PROTO_KEY
        };
        crate::es2024_extra::get_hidden_fn_proto(vm, key)
            .unwrap_or(vm.roots.intrinsics.object_proto)
    } else {
        vm.roots.intrinsics.object_proto
    };
    if let Ok(proto_obj) = alloc_object_with_proto(vm, parent_proto, 4) {
        let r_proto = vm.push_root(Value::from_object(proto_obj));
        if !is_gen {
            // Set non-enumerable `proto.constructor = fn`.
            let op = vm.roots.intrinsics.object_proto;
            if let Ok(desc) = alloc_object_with_proto(vm, op, 4) {
                let r_desc = vm.push_root(Value::from_object(desc));
                let a_v = vm.roots.atoms.intern("value");
                let a_w = vm.roots.atoms.intern("writable");
                let a_e = vm.roots.atoms.intern("enumerable");
                let a_c = vm.roots.atoms.intern("configurable");
                let d_ptr = vm.root_at(r_desc).as_ptr().unwrap();
                let _ = put_own_prop_unchecked(vm, d_ptr, a_v, vm.root_at(saved));
                let _ = put_own_prop_unchecked(
                    vm,
                    vm.root_at(r_desc).as_ptr().unwrap(),
                    a_w,
                    Value::TRUE,
                );
                let _ = put_own_prop_unchecked(
                    vm,
                    vm.root_at(r_desc).as_ptr().unwrap(),
                    a_e,
                    Value::FALSE,
                );
                let _ = put_own_prop_unchecked(
                    vm,
                    vm.root_at(r_desc).as_ptr().unwrap(),
                    a_c,
                    Value::TRUE,
                );
                if let Ok(ck) = vm.alloc_ascii(b"constructor") {
                    let p_val = vm.root_at(r_proto);
                    let d_val = vm.root_at(r_desc);
                    let _ = builtin_define_property(vm, p_val, Value::from_string(ck), d_val);
                }
            }
        }
        let fn_live = vm.root_at(saved).as_ptr().unwrap();
        let proto_live = vm.root_at(r_proto);
        let _ = put_own_prop_unchecked(vm, fn_live, vm.wk.prototype, proto_live);
        let out = vm.root_at(r_proto);
        vm.pop_roots(saved);
        return Ok(out);
    }
    vm.pop_roots(saved);
    Ok(Value::UNDEFINED)
}

// ============================================================================
// OrdinaryOwnPropertyKeys ordering & shared own-key / hasOwn helpers
// ============================================================================

/// Parse canonical ECMAScript array index (`0 .. 2^32 - 2`, no leading zeros except `"0"`).
#[inline]
pub fn parse_array_index_str(s: &str) -> Option<u32> {
    let b = s.as_bytes();
    if b.is_empty() || b.len() > 10 || !b[0].is_ascii_digit() {
        return None;
    }
    if b.len() > 1 && b[0] == b'0' {
        return None;
    }
    let u = s.parse::<u32>().ok()?;
    if u < u32::MAX { Some(u) } else { None }
}

/// Sort own property keys in ECMAScript `OrdinaryOwnPropertyKeys` order:
/// canonical array indices ascending first, then remaining keys in original insertion order.
pub fn order_own_prop_keys(atoms: &AtomTable, keys: Vec<(u32, PropDesc)>) -> Vec<(u32, PropDesc)> {
    let has_digit_key = keys.iter().any(|&(atom, _)| {
        let b = atoms.get_str(atom).as_bytes();
        !b.is_empty() && b[0].is_ascii_digit()
    });
    if !has_digit_key {
        return keys;
    }
    let mut indices: Vec<(u32, (u32, PropDesc))> = Vec::new();
    let mut others: Vec<(u32, PropDesc)> = Vec::with_capacity(keys.len());
    for pair in keys {
        if let Some(idx) = parse_array_index_str(atoms.get_str(pair.0)) {
            indices.push((idx, pair));
        } else {
            others.push(pair);
        }
    }
    if indices.is_empty() {
        return others;
    }
    indices.sort_by_key(|&(idx, _)| idx);
    let mut out = Vec::with_capacity(indices.len() + others.len());
    out.extend(indices.into_iter().map(|(_, p)| p));
    out.extend(others);
    out
}

pub(super) fn push_kv_item(
    vm: &mut Vm,
    arr_root: usize,
    mode: u8,
    key_name: &str,
    val: Value,
) -> Result<(), Value> {
    let vr = vm.push_root(val);
    let item = match mode {
        0 => {
            let sp = vm
                .alloc_str(key_name)
                .map_err(|_| vm.make_range_error("oom"))?;
            Value::from_string(sp)
        }
        1 => vm.root_at(vr),
        _ => {
            let pair = alloc_array(vm, 2, ElementsKind::PackedValues)
                .map_err(|_| vm.make_range_error("oom"))?;
            let pr = vm.push_root(Value::from_object(pair));
            let sp = vm
                .alloc_str(key_name)
                .map_err(|_| vm.make_range_error("oom"))?;
            let p_live = vm.root_at(pr).as_ptr().unwrap();
            let _ = array_push(vm, p_live, Value::from_string(sp));
            let p_live = vm.root_at(pr).as_ptr().unwrap();
            let v_live = vm.root_at(vr);
            let _ = array_push(vm, p_live, v_live);
            let out_pair = vm.root_at(pr);
            vm.pop_roots(pr);
            out_pair
        }
    };
    vm.pop_roots(vr);
    let arr_live = vm.root_at(arr_root).as_ptr().unwrap();
    array_push(vm, arr_live, item)
        .map(|_| ())
        .map_err(|_| vm.make_range_error("oom"))
}

/// GC-stress-safe shared implementation for `Object.keys` (`mode = 0`), `Object.values` (`1`),
/// and `Object.entries` (`2`) using ECMAScript `OrdinaryOwnPropertyKeys` ordering.
pub fn builtin_object_keys_values_entries(
    vm: &mut Vm,
    target: Value,
    mode: u8,
) -> Result<Value, Value> {
    let saved = vm.push_root(target);
    let arr = alloc_array(vm, 4, ElementsKind::PackedValues)
        .map_err(|_| vm.make_range_error("out of memory"))?;
    let arr_r = vm.push_root(Value::from_object(arr));
    let target_live = vm.root_at(saved);
    if target_live.is_string() {
        let s = unsafe {
            crate::string::heap_string_to_rust(vm.heap.cage_base(), target_live.as_ptr().unwrap())
        };
        let units: Vec<u16> = s.encode_utf16().collect();
        for (i, u) in units.into_iter().enumerate() {
            let v = if mode != 0 {
                let ch = String::from_utf16_lossy(&[u]);
                let p = vm.alloc_str(&ch).map_err(|_| vm.make_range_error("oom"))?;
                Value::from_string(p)
            } else {
                Value::UNDEFINED
            };
            push_kv_item(vm, arr_r, mode, &i.to_string(), v)?;
        }
        let res = vm.root_at(arr_r);
        vm.pop_roots(saved);
        return Ok(res);
    }
    if !target_live.is_object() {
        let res = vm.root_at(arr_r);
        vm.pop_roots(saved);
        return Ok(res);
    }
    let ptr = target_live.as_ptr().unwrap();
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    match hdr.kind() {
        Some(CellKind::Object) => {
            let keys = order_own_prop_keys(&vm.roots.atoms, vm.shapes.own_keys_in_order(hdr.extra));
            for (atom, desc) in keys {
                if (desc.attrs & PROP_ENUMERABLE) == 0
                    || is_hidden_prop_key(vm.roots.atoms.get_str(atom))
                {
                    continue;
                }
                let name = vm.roots.atoms.get_str(atom).to_owned();
                let val = if mode != 0 {
                    let obj_v = vm.root_at(saved);
                    let obj_p = obj_v.as_ptr().unwrap();
                    read_own_prop_value(vm, obj_v, obj_p, desc)?
                } else {
                    Value::UNDEFINED
                };
                push_kv_item(vm, arr_r, mode, &name, val)?;
            }
        }
        Some(CellKind::Array) => {
            let len = array_len(vm, ptr);
            for i in 0..len {
                let arr_p = vm.root_at(saved).as_ptr().unwrap();
                if !array_has(vm, arr_p, i) {
                    continue;
                }
                let val = if mode != 0 {
                    array_get(vm, arr_p, i)
                } else {
                    Value::UNDEFINED
                };
                push_kv_item(vm, arr_r, mode, &i.to_string(), val)?;
            }
            let props = unsafe {
                (*(vm.heap.ptr_to_raw(vm.root_at(saved).as_ptr().unwrap()) as *const ArrayCell))
                    .props
            };
            if !props.is_null() {
                let ps = unsafe {
                    (*(vm.heap.ptr_to_raw(props) as *const ObjectCell))
                        .header
                        .extra
                };
                let keys = order_own_prop_keys(&vm.roots.atoms, vm.shapes.own_keys_in_order(ps));
                for (atom, desc) in keys {
                    if (desc.attrs & PROP_ENUMERABLE) == 0
                        || is_hidden_prop_key(vm.roots.atoms.get_str(atom))
                    {
                        continue;
                    }
                    let name = vm.roots.atoms.get_str(atom).to_owned();
                    let val = if mode != 0 {
                        let arr_v = vm.root_at(saved);
                        let p_live = unsafe {
                            (*(vm.heap.ptr_to_raw(arr_v.as_ptr().unwrap()) as *const ArrayCell))
                                .props
                        };
                        read_own_prop_value(vm, arr_v, p_live, desc)?
                    } else {
                        Value::UNDEFINED
                    };
                    push_kv_item(vm, arr_r, mode, &name, val)?;
                }
            }
        }
        Some(CellKind::TypedArray) => {
            let len = hdr.extra as usize;
            for i in 0..len {
                let val = if mode != 0 {
                    typed_array_get(vm, vm.root_at(saved).as_ptr().unwrap(), i)
                } else {
                    Value::UNDEFINED
                };
                push_kv_item(vm, arr_r, mode, &i.to_string(), val)?;
            }
        }
        Some(CellKind::Closure | CellKind::NativeFn) => {
            let is_cl = hdr.kind() == Some(CellKind::Closure);
            let props = if is_cl {
                unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const ClosureCell)).props }
            } else {
                unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const NativeFnCell)).props }
            };
            if !props.is_null() {
                let ps = unsafe {
                    (*(vm.heap.ptr_to_raw(props) as *const ObjectCell))
                        .header
                        .extra
                };
                let keys = order_own_prop_keys(&vm.roots.atoms, vm.shapes.own_keys_in_order(ps));
                for (atom, desc) in keys {
                    if (desc.attrs & PROP_ENUMERABLE) == 0
                        || is_hidden_prop_key(vm.roots.atoms.get_str(atom))
                    {
                        continue;
                    }
                    let name = vm.roots.atoms.get_str(atom).to_owned();
                    let val = if mode != 0 {
                        let fn_v = vm.root_at(saved);
                        let p_live = if is_cl {
                            unsafe {
                                (*(vm.heap.ptr_to_raw(fn_v.as_ptr().unwrap())
                                    as *const ClosureCell))
                                    .props
                            }
                        } else {
                            unsafe {
                                (*(vm.heap.ptr_to_raw(fn_v.as_ptr().unwrap())
                                    as *const NativeFnCell))
                                    .props
                            }
                        };
                        read_own_prop_value(vm, fn_v, p_live, desc)?
                    } else {
                        Value::UNDEFINED
                    };
                    push_kv_item(vm, arr_r, mode, &name, val)?;
                }
            }
        }
        Some(CellKind::Proxy) => {
            let own_keys =
                crate::proxy::proxy_own_keys(vm, ptr).inspect_err(|_| vm.pop_roots(saved))?;
            let k_base = vm.roots.handles.len();
            for &k in &own_keys {
                vm.push_root(k);
            }
            let k_count = own_keys.len();
            let a_enum = vm.roots.atoms.intern("enumerable");
            for ki in 0..k_count {
                let key_v = vm.root_at(k_base + ki);
                if !key_v.is_string() {
                    continue;
                }
                let p_live = vm.root_at(saved).as_ptr().unwrap();
                let desc = crate::proxy::proxy_get_own_property_descriptor(vm, p_live, key_v)
                    .inspect_err(|_| vm.pop_roots(saved))?;
                if desc.is_undefined() {
                    continue;
                }
                let en_v =
                    get_prop_result(vm, desc, a_enum, None).inspect_err(|_| vm.pop_roots(saved))?;
                if !unsafe { value_to_bool(vm.heap.cage_base(), en_v) } {
                    continue;
                }
                let key_live = vm.root_at(k_base + ki);
                let name = unsafe {
                    crate::string::heap_string_to_rust(
                        vm.heap.cage_base(),
                        key_live.as_ptr().unwrap(),
                    )
                };
                let val = if mode != 0 {
                    let atom = vm.roots.atoms.intern(&name);
                    get_prop_result(vm, vm.root_at(saved), atom, None)
                        .inspect_err(|_| vm.pop_roots(saved))?
                } else {
                    Value::UNDEFINED
                };
                push_kv_item(vm, arr_r, mode, &name, val).inspect_err(|_| vm.pop_roots(saved))?;
            }
        }
        _ => {}
    }
    let res = vm.root_at(arr_r);
    vm.pop_roots(saved);
    Ok(res)
}

/// Shared own property names list (including non-enumerable) for `Object.getOwnPropertyNames`.
pub fn collect_own_property_names(vm: &Vm, target: Value) -> Vec<String> {
    let mut out = Vec::new();
    if !target.is_object() {
        return out;
    }
    let ptr = target.as_ptr().unwrap();
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    match hdr.kind() {
        Some(CellKind::Object) => {
            let keys = order_own_prop_keys(&vm.roots.atoms, vm.shapes.own_keys_in_order(hdr.extra));
            for (atom, _) in keys {
                let name = vm.roots.atoms.get_str(atom);
                if !is_hidden_prop_key(name) {
                    out.push(name.to_owned());
                }
            }
        }
        Some(CellKind::Array) => {
            let len = array_len(vm, ptr);
            for i in 0..len {
                if array_has(vm, ptr, i) {
                    out.push(i.to_string());
                }
            }
            out.push("length".to_owned());
            let props = unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const ArrayCell)).props };
            if !props.is_null() {
                let ps = unsafe {
                    (*(vm.heap.ptr_to_raw(props) as *const ObjectCell))
                        .header
                        .extra
                };
                let keys = order_own_prop_keys(&vm.roots.atoms, vm.shapes.own_keys_in_order(ps));
                for (atom, _) in keys {
                    let name = vm.roots.atoms.get_str(atom);
                    if !is_hidden_prop_key(name) {
                        out.push(name.to_owned());
                    }
                }
            }
        }
        Some(CellKind::TypedArray) => {
            for i in 0..(hdr.extra as usize) {
                out.push(i.to_string());
            }
        }
        Some(CellKind::Closure | CellKind::NativeFn) => {
            let mut has_length = false;
            let mut has_name = false;
            let mut extra = Vec::new();
            let props = if hdr.kind() == Some(CellKind::Closure) {
                unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const ClosureCell)).props }
            } else {
                unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const NativeFnCell)).props }
            };
            if !props.is_null() {
                let ps = unsafe {
                    (*(vm.heap.ptr_to_raw(props) as *const ObjectCell))
                        .header
                        .extra
                };
                let keys = order_own_prop_keys(&vm.roots.atoms, vm.shapes.own_keys_in_order(ps));
                for (atom, _) in keys {
                    let name = vm.roots.atoms.get_str(atom);
                    if !is_hidden_prop_key(name) {
                        if name == "length" {
                            has_length = true;
                        } else if name == "name" {
                            has_name = true;
                        }
                        extra.push(name.to_owned());
                    }
                }
            }
            // ES2024 CreateBuiltinFunction / OrdinaryFunctionCreate property order: length, name.
            if !has_length && fn_implicit_is_present(vm, ptr, vm.wk.length) {
                out.push("length".to_owned());
            }
            if !has_name && fn_implicit_is_present(vm, ptr, vm.wk.name) {
                out.push("name".to_owned());
            }
            out.extend(extra);
        }
        _ => {}
    }
    out
}

/// Shared `Object.hasOwn` / `Object.prototype.hasOwnProperty` check.
pub fn has_own_property(vm: &mut Vm, target: Value, key: Value) -> bool {
    if !target.is_object() {
        return false;
    }
    let ptr = target.as_ptr().unwrap();
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    match hdr.kind() {
        Some(CellKind::Object) => {
            let atom = prop_key_to_atom(vm, key);
            vm.shapes.lookup(hdr.extra, atom).is_some()
        }
        Some(CellKind::Array) => {
            if let Some(idx) = value_to_array_index(vm, key)
                && array_has(vm, ptr, idx)
            {
                return true;
            }
            let atom = prop_key_to_atom(vm, key);
            if atom == vm.wk.length {
                return true;
            }
            let props = unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const ArrayCell)).props };
            if !props.is_null() {
                let ps = unsafe {
                    (*(vm.heap.ptr_to_raw(props) as *const ObjectCell))
                        .header
                        .extra
                };
                return vm.shapes.lookup(ps, atom).is_some();
            }
            false
        }
        Some(CellKind::TypedArray) => {
            if let Some(idx) = value_to_array_index(vm, key) {
                return idx < hdr.extra as usize;
            }
            false
        }
        Some(CellKind::Closure | CellKind::NativeFn) => {
            let atom = prop_key_to_atom(vm, key);
            if fn_implicit_is_present(vm, ptr, atom) {
                return true;
            }
            let props = if hdr.kind() == Some(CellKind::Closure) {
                unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const ClosureCell)).props }
            } else {
                unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const NativeFnCell)).props }
            };
            if !props.is_null() {
                let ps = unsafe {
                    (*(vm.heap.ptr_to_raw(props) as *const ObjectCell))
                        .header
                        .extra
                };
                return vm.shapes.lookup(ps, atom).is_some();
            }
            false
        }
        _ => false,
    }
}

/// `Object.defineProperties(obj, props)` per ES2024 20.1.2.3.
pub fn builtin_define_properties(vm: &mut Vm, obj: Value, props: Value) -> Result<Value, Value> {
    if !obj.is_object() {
        return Err(vm.make_type_error("Object.defineProperties called on non-object"));
    }
    if props.is_null() || props.is_undefined() {
        return Err(vm.make_type_error("Cannot convert undefined or null to object"));
    }
    if !props.is_object() {
        return Ok(obj);
    }
    let saved = vm.push_root(obj);
    let r_props = vm.push_root(props);
    let keys = collect_own_property_names(vm, props);
    for key in keys {
        // Only copy own enumerable properties per ES2024 Object.defineProperties
        let key_s_check = match vm.alloc_str(&key) {
            Ok(s) => s,
            Err(_) => {
                vm.pop_roots(saved);
                return Err(vm.make_range_error("Out of memory"));
            }
        };
        let own_d = builtin_get_own_property_descriptor(
            vm,
            vm.root_at(r_props),
            Value::from_string(key_s_check),
        )?;
        if own_d.is_object() {
            let a_en = vm.roots.atoms.intern("enumerable");
            let en = crate::object::get_prop_by_atom(vm, own_d, a_en);
            if en == Value::FALSE {
                continue;
            }
        }
        let atom = vm.roots.atoms.intern(&key);
        let desc = match get_prop_result(vm, vm.root_at(r_props), atom, None) {
            Ok(v) => v,
            Err(e) => {
                vm.pop_roots(saved);
                return Err(e);
            }
        };
        let r_desc = vm.push_root(desc);
        let key_s = match vm.alloc_str(&key) {
            Ok(s) => s,
            Err(_) => {
                vm.pop_roots(saved);
                return Err(vm.make_range_error("Out of memory"));
            }
        };
        let res = builtin_define_property(
            vm,
            vm.root_at(saved),
            Value::from_string(key_s),
            vm.root_at(r_desc),
        );
        vm.pop_roots(r_desc);
        if let Err(e) = res {
            vm.pop_roots(saved);
            return Err(e);
        }
    }
    let out = vm.root_at(saved);
    vm.pop_roots(saved);
    Ok(out)
}

/// `Object.getOwnPropertyDescriptors(obj)` per ES2024 20.1.2.9.
pub fn builtin_get_own_property_descriptors(vm: &mut Vm, obj: Value) -> Result<Value, Value> {
    if obj.is_null() || obj.is_undefined() {
        return Err(vm.make_type_error("Cannot convert undefined or null to object"));
    }
    let saved = vm.push_root(obj);
    let op = vm.roots.intrinsics.object_proto;
    let out = match alloc_object_with_proto(vm, op, 8) {
        Ok(p) => p,
        Err(_) => {
            vm.pop_roots(saved);
            return Err(vm.make_range_error("Out of memory"));
        }
    };
    let r_out = vm.push_root(Value::from_object(out));
    let keys = collect_own_property_names(vm, vm.root_at(saved));
    for key in keys {
        let key_s = match vm.alloc_str(&key) {
            Ok(s) => s,
            Err(_) => {
                vm.pop_roots(saved);
                return Err(vm.make_range_error("Out of memory"));
            }
        };
        let desc = match builtin_get_own_property_descriptor(
            vm,
            vm.root_at(saved),
            Value::from_string(key_s),
        ) {
            Ok(v) => v,
            Err(e) => {
                vm.pop_roots(saved);
                return Err(e);
            }
        };
        if !desc.is_undefined() {
            let atom = vm.roots.atoms.intern(&key);
            let out_live = vm.root_at(r_out).as_ptr().unwrap();
            if put_own_prop_unchecked(vm, out_live, atom, desc).is_err() {
                vm.pop_roots(saved);
                return Err(vm.make_range_error("Out of memory"));
            }
        }
    }
    let res = vm.root_at(r_out);
    vm.pop_roots(saved);
    Ok(res)
}

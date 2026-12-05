//! ES2024/ES2025 runtime helpers: primitive wrapper boxing (`new Number`/`Boolean`/`String`,
//! `Object(prim)`), `GetPrototypeFromConstructor`, `Reflect.construct`, and new built-in methods.

use crate::intrinsics::def_prop_attrs;
use crate::object::{
    alloc_object_with_proto, get_prop_result, put_own_prop_unchecked, read_own_slot,
};
use crate::shape::{PROP_CONFIGURABLE, PROP_WRITABLE};
use crate::string::heap_string_to_rust;
use crate::vm::Vm;
use ibex_heap::{CellHeader, CellKind};
use ibex_value::{HeapPtr32, Value};

/// Hidden own-property key storing the `[[PrimitiveValue]]` internal slot on
/// boxed `Boolean`, `Number`, `String`, `Symbol`, and `BigInt` wrapper objects.
/// Starts with `'\0'` so `is_hidden_prop_key` excludes it from all reflection APIs.
pub const PRIM_VALUE_KEY: &str = "\0__prim__";

/// Extract `[[PrimitiveValue]]` from a wrapper object, if present.
pub fn unwrap_primitive(vm: &mut Vm, val: Value) -> Option<Value> {
    if !val.is_object() {
        return None;
    }
    let ptr = val.as_ptr()?;
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if hdr.kind() != Some(CellKind::Object) {
        return None;
    }
    let atom = vm.roots.atoms.intern(PRIM_VALUE_KEY);
    let desc = vm.shapes.lookup(hdr.extra, atom)?;
    Some(read_own_slot(vm, ptr, desc.slot))
}

/// ECMA-262 `GetPrototypeFromConstructor(constructor, intrinsicDefaultProto)`.
pub fn get_prototype_from_constructor(
    vm: &mut Vm,
    new_target: Value,
    default_proto: HeapPtr32,
) -> Result<HeapPtr32, Value> {
    if !new_target.is_object() {
        return Ok(default_proto);
    }
    let proto_atom = vm.wk.prototype;
    let proto = get_prop_result(vm, new_target, proto_atom, None)?;
    if proto.is_object() {
        Ok(proto.as_ptr().unwrap())
    } else {
        Ok(default_proto)
    }
}

/// Allocate a primitive wrapper object for `prim` (boolean, number, string, symbol, or bigint).
pub fn alloc_primitive_wrapper(
    vm: &mut Vm,
    prim: Value,
    new_target: Option<Value>,
) -> Result<Value, Value> {
    let default_proto = if prim.is_bool() {
        vm.roots.intrinsics.boolean_proto
    } else if prim.is_number() {
        vm.roots.intrinsics.number_proto
    } else if prim.is_string() {
        vm.roots.intrinsics.string_proto
    } else if prim.is_symbol() {
        vm.roots.intrinsics.symbol_proto
    } else if prim.is_bigint() {
        vm.roots.intrinsics.bigint_proto
    } else {
        vm.roots.intrinsics.object_proto
    };
    let saved = vm.push_root(prim);
    let proto = match new_target {
        Some(nt) => {
            let r = get_prototype_from_constructor(vm, nt, default_proto);
            match r {
                Ok(p) => p,
                Err(e) => {
                    vm.pop_roots(saved);
                    return Err(e);
                }
            }
        }
        None => default_proto,
    };
    let obj = alloc_object_with_proto(vm, proto, 4).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let r_obj = vm.push_root(Value::from_object(obj));
    let prim_atom = vm.roots.atoms.intern(PRIM_VALUE_KEY);
    let prim_live = vm.root_at(saved);
    let obj_ptr = vm.root_at(r_obj).as_ptr().unwrap();
    put_own_prop_unchecked(vm, obj_ptr, prim_atom, prim_live).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;

    // Boxed String objects have non-writable, non-enumerable, non-configurable `length`
    // and non-writable, enumerable, non-configurable UTF-16 code unit index properties.
    let prim_live = vm.root_at(saved);
    if prim_live.is_string() {
        let s = unsafe { heap_string_to_rust(vm.heap.cage_base(), prim_live.as_ptr().unwrap()) };
        let units: Vec<u16> = s.encode_utf16().collect();
        let obj_ptr = vm.root_at(r_obj).as_ptr().unwrap();
        def_prop_attrs(
            vm,
            obj_ptr,
            "length",
            Value::from_f64(units.len() as f64),
            false,
            false,
            false,
        )
        .map_err(|_| {
            vm.pop_roots(saved);
            vm.make_range_error("Out of memory")
        })?;
        for (i, &u) in units.iter().enumerate() {
            let ch = String::from_utf16_lossy(&[u]);
            let ch_ptr = vm.alloc_str(&ch).map_err(|_| {
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
            let idx_str = i.to_string();
            let obj_ptr = vm.root_at(r_obj).as_ptr().unwrap();
            def_prop_attrs(
                vm,
                obj_ptr,
                &idx_str,
                Value::from_string(ch_ptr),
                false,
                true,
                false,
            )
            .map_err(|_| {
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
        }
    }

    let out = vm.root_at(r_obj);
    vm.pop_roots(saved);
    Ok(out)
}

/// ECMA-262 `thisNumberValue(value)`.
pub fn this_number_value(vm: &mut Vm, this: Value) -> Result<f64, Value> {
    if let Some(n) = this.as_f64() {
        return Ok(n);
    }
    if let Some(prim) = unwrap_primitive(vm, this)
        && let Some(n) = prim.as_f64()
    {
        return Ok(n);
    }
    Err(vm.make_type_error("Number.prototype method requires a Number receiver"))
}

/// ECMA-262 `thisBooleanValue(value)`.
pub fn this_boolean_value(vm: &mut Vm, this: Value) -> Result<bool, Value> {
    if let Some(b) = this.as_bool() {
        return Ok(b);
    }
    if let Some(prim) = unwrap_primitive(vm, this)
        && let Some(b) = prim.as_bool()
    {
        return Ok(b);
    }
    Err(vm.make_type_error("Boolean.prototype method requires a Boolean receiver"))
}

/// ECMA-262 `thisStringValue(value)`.
pub fn this_string_value(vm: &mut Vm, this: Value) -> Result<Value, Value> {
    if this.is_string() {
        return Ok(this);
    }
    if let Some(prim) = unwrap_primitive(vm, this)
        && prim.is_string()
    {
        return Ok(prim);
    }
    Err(vm.make_type_error("String.prototype method requires a String receiver"))
}

/// Hidden own-property marker for `arguments` exotic objects.
pub const ARGS_MARKER_KEY: &str = "\0__args__";

/// Returns `true` if `val` is an `arguments` object.
pub fn is_arguments_obj(vm: &mut Vm, val: Value) -> bool {
    let Some(ptr) = val.as_ptr().filter(|_| val.is_object()) else {
        return false;
    };
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if hdr.kind() != Some(CellKind::Object) {
        return false;
    }
    let atom = vm.roots.atoms.intern(ARGS_MARKER_KEY);
    vm.shapes.lookup(hdr.extra, atom).is_some()
}

/// Convert a compiler-built temporary argument array into an ECMAScript unmapped
/// `arguments` object (`[[ParameterMap]]` omitted in strict mode) whose
/// `Object.prototype.toString` tag is `"[object Arguments]"`.
pub fn builtin_make_arguments(vm: &mut Vm, arr_val: Value) -> Result<Value, Value> {
    let saved = vm.push_root(arr_val);
    let len = if let Some(p) = arr_val.as_ptr().filter(|_| arr_val.is_object()) {
        let hdr = unsafe { *(vm.heap.ptr_to_raw(p) as *const CellHeader) };
        if hdr.kind() == Some(CellKind::Array) {
            crate::array::array_len(vm, p)
        } else {
            0
        }
    } else {
        0
    };
    let op = vm.roots.intrinsics.object_proto;
    let obj = alloc_object_with_proto(vm, op, (len + 4).min(64) as u16).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let r_obj = vm.push_root(Value::from_object(obj));
    for i in 0..len {
        let arr_p = vm.root_at(saved).as_ptr().unwrap();
        let elem = crate::array::array_get(vm, arr_p, i);
        let idx_atom = vm.roots.atoms.intern(&i.to_string());
        let obj_p = vm.root_at(r_obj).as_ptr().unwrap();
        put_own_prop_unchecked(vm, obj_p, idx_atom, elem).map_err(|_| {
            vm.pop_roots(saved);
            vm.make_range_error("Out of memory")
        })?;
    }
    let obj_p = vm.root_at(r_obj).as_ptr().unwrap();
    def_prop_attrs(
        vm,
        obj_p,
        "length",
        Value::from_f64(len as f64),
        true,
        false,
        true,
    )
    .map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let iter_key = crate::collections::symbol_to_prop_key(crate::collections::SYM_ITERATOR);
    let iter_atom = vm.roots.atoms.intern(&iter_key);
    let arr_proto = Value::from_object(vm.roots.intrinsics.array_proto);
    let iter_fn = crate::object::get_prop_by_atom(vm, arr_proto, iter_atom);
    let obj_p = vm.root_at(r_obj).as_ptr().unwrap();
    def_prop_attrs(vm, obj_p, &iter_key, iter_fn, true, false, true).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let marker_atom = vm.roots.atoms.intern(ARGS_MARKER_KEY);
    let obj_p = vm.root_at(r_obj).as_ptr().unwrap();
    put_own_prop_unchecked(vm, obj_p, marker_atom, Value::TRUE).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let out = vm.root_at(r_obj);
    vm.pop_roots(saved);
    Ok(out)
}

/// If `val` is a `Closure` (or `Proxy` chain wrapping a `Closure`), return its
/// `AsyncFunction` / `GeneratorFunction` / `AsyncGeneratorFunction` tag if applicable.
pub fn closure_builtin_tag(vm: &Vm, val: Value) -> Option<&'static str> {
    let mut cur = val;
    for _ in 0..64 {
        let ptr = cur.as_ptr().filter(|_| cur.is_object())?;
        let raw = vm.heap.ptr_to_raw(ptr);
        let hdr = unsafe { *(raw as *const CellHeader) };
        match hdr.kind() {
            Some(CellKind::Closure) => {
                let (fn_id, mod_id) = unsafe {
                    let cl = &*(raw as *const ibex_heap::ClosureCell);
                    (cl.header.extra as usize, cl.module_id as usize)
                };
                let flags = vm.modules.get(mod_id)?.func_metas.get(fn_id)?.flags;
                let is_async = (flags & ibex_bc::FUNC_FLAG_ASYNC) != 0;
                let is_gen = (flags & ibex_bc::FUNC_FLAG_GENERATOR) != 0;
                return match (is_async, is_gen) {
                    (true, true) => Some("[object AsyncGeneratorFunction]"),
                    (true, false) => Some("[object AsyncFunction]"),
                    (false, true) => Some("[object GeneratorFunction]"),
                    (false, false) => None,
                };
            }
            Some(CellKind::Proxy) => {
                let c = unsafe { &*(raw as *const ibex_heap::ProxyCell) };
                if c.header.extra != 0 || c.target.is_null() {
                    return None;
                }
                cur = Value::from_object(c.target);
            }
            _ => return None,
        }
    }
    None
}

/// ECMA-262 `OrdinarySetWithOwnDescriptor(O, P, V, Receiver, ownDesc)` when `Receiver != O`.
pub fn ordinary_set_with_receiver(
    vm: &mut Vm,
    target: Value,
    atom: u32,
    val: Value,
    recv: Value,
) -> Result<Value, Value> {
    let saved = vm.push_root(target);
    let r_val = vm.push_root(val);
    let r_recv = vm.push_root(recv);
    // Walk target's prototype chain to find existing own descriptor.
    let mut cur = if target.is_object() {
        target.as_ptr().unwrap()
    } else {
        vm.pop_roots(saved);
        return Ok(Value::FALSE);
    };
    let mut found_desc: Option<(HeapPtr32, crate::shape::PropDesc)> = None;
    let mut depth = 0usize;
    while !cur.is_null() && depth < 128 {
        let raw = vm.heap.ptr_to_raw(cur);
        let hdr = unsafe { *(raw as *const CellHeader) };
        match hdr.kind() {
            Some(CellKind::Object) => {
                if let Some(d) = vm.shapes.lookup(hdr.extra, atom) {
                    found_desc = Some((cur, d));
                    break;
                }
                cur = unsafe { (*(raw as *const ibex_heap::ObjectCell)).proto };
            }
            Some(CellKind::Closure | CellKind::NativeFn | CellKind::Array) => {
                let (props, next) = match hdr.kind() {
                    Some(CellKind::Closure) => unsafe {
                        let c = &*(raw as *const ibex_heap::ClosureCell);
                        (c.props, c.proto)
                    },
                    Some(CellKind::NativeFn) => unsafe {
                        let c = &*(raw as *const ibex_heap::NativeFnCell);
                        (c.props, c.proto)
                    },
                    _ => unsafe {
                        let c = &*(raw as *const ibex_heap::ArrayCell);
                        (c.props, c.proto)
                    },
                };
                if !props.is_null() {
                    let ps = unsafe {
                        (*(vm.heap.ptr_to_raw(props) as *const ibex_heap::ObjectCell))
                            .header
                            .extra
                    };
                    if let Some(d) = vm.shapes.lookup(ps, atom) {
                        found_desc = Some((props, d));
                        break;
                    }
                }
                cur = next;
            }
            _ => break,
        }
        depth += 1;
    }

    if let Some((holder, desc)) = found_desc {
        if (desc.attrs & crate::shape::PROP_ACCESSOR) != 0 {
            let slot_val = read_own_slot(vm, holder, desc.slot);
            let (_, setter) = crate::descriptor::read_accessor_pair(vm, slot_val);
            if setter.is_undefined() {
                vm.pop_roots(saved);
                return Ok(Value::FALSE);
            }
            let res = vm.call_value(setter, vm.root_at(r_recv), &[vm.root_at(r_val)]);
            vm.pop_roots(saved);
            res?;
            return Ok(Value::TRUE);
        }
        if (desc.attrs & PROP_WRITABLE) == 0 {
            vm.pop_roots(saved);
            return Ok(Value::FALSE);
        }
    }

    let recv_live = vm.root_at(r_recv);
    let val_live = vm.root_at(r_val);
    vm.pop_roots(saved);
    if !recv_live.is_object() {
        return Ok(Value::FALSE);
    }
    if crate::proxy::is_proxy(vm, recv_live) {
        return Ok(Value::from_bool(crate::proxy::proxy_set(
            vm,
            recv_live.as_ptr().unwrap(),
            atom,
            val_live,
            recv_live,
        )?));
    }
    // Create or update own data property on Receiver.
    let recv_ptr = recv_live.as_ptr().unwrap();
    let recv_hdr = unsafe { *(vm.heap.ptr_to_raw(recv_ptr) as *const CellHeader) };
    if recv_hdr.is_frozen_cell() {
        return Ok(Value::FALSE);
    }
    if recv_hdr.kind() == Some(CellKind::Object) {
        if let Some(d) = vm.shapes.lookup(recv_hdr.extra, atom) {
            if (d.attrs & crate::shape::PROP_ACCESSOR) != 0 || (d.attrs & PROP_WRITABLE) == 0 {
                return Ok(Value::FALSE);
            }
            let ok = crate::object::write_own_slot(vm, recv_ptr, d.slot, val_live).is_ok();
            return Ok(Value::from_bool(ok));
        }
        if vm.shapes.is_non_extensible(recv_hdr.extra) {
            return Ok(Value::FALSE);
        }
        let ok = put_own_prop_unchecked(vm, recv_ptr, atom, val_live).is_ok();
        return Ok(Value::from_bool(ok));
    }
    let ok = crate::object::put_prop_with_ic(vm, recv_live, atom, val_live, None).is_ok();
    Ok(Value::from_bool(ok))
}

/// Build a frozen ES2024 template object `{ 0..n, raw: frozen(raw_arr) }`.
pub fn builtin_make_template_object(
    vm: &mut Vm,
    cooked_arr: Value,
    raw_arr: Value,
) -> Result<Value, Value> {
    let saved = vm.push_root(cooked_arr);
    let r_raw = vm.push_root(raw_arr);
    if let Some(raw_ptr) = vm.root_at(r_raw).as_ptr() {
        crate::descriptor::freeze_object(vm, raw_ptr);
    }
    let cooked_live = vm.root_at(saved);
    let raw_live = vm.root_at(r_raw);
    if let Some(c_ptr) = cooked_live.as_ptr() {
        def_prop_attrs(vm, c_ptr, "raw", raw_live, false, false, false).map_err(|_| {
            vm.pop_roots(saved);
            vm.make_range_error("Out of memory")
        })?;
        let c_ptr = vm.root_at(saved).as_ptr().unwrap();
        crate::descriptor::freeze_object(vm, c_ptr);
    }
    let out = vm.root_at(saved);
    vm.pop_roots(saved);
    Ok(out)
}

pub const ITER_PROTO_KEY: &str = "\0__iter_proto__";
pub const GEN_PROTO_KEY: &str = "\0__gen_proto__";
pub const GEN_FN_PROTO_KEY: &str = "\0__gen_fn_proto__";
pub const ASYNC_FN_PROTO_KEY: &str = "\0__async_fn_proto__";
pub const ASYNC_GEN_PROTO_KEY: &str = "\0__async_gen_proto__";
pub const ASYNC_GEN_FN_PROTO_KEY: &str = "\0__async_gen_fn_proto__";
pub const TA_AUX_MAP_KEY: &str = "\0__ta_aux__";

/// Read a hidden intrinsic prototype stored on `Function.prototype` without mutating `Vm`.
pub fn get_hidden_fn_proto(vm: &Vm, key: &str) -> Option<HeapPtr32> {
    let fp = vm.roots.intrinsics.function_proto;
    if fp.is_null() {
        return None;
    }
    let atom = vm.roots.atoms.lookup(key)?;
    let hdr = unsafe { *(vm.heap.ptr_to_raw(fp) as *const CellHeader) };
    let desc = vm.shapes.lookup(hdr.extra, atom)?;
    let v = read_own_slot(vm, fp, desc.slot);
    v.as_ptr().filter(|_| v.is_object())
}

/// Return the intrinsic prototype for a `Closure` whose `.proto == Function.prototype`.
pub fn closure_default_proto(vm: &Vm, ptr: HeapPtr32) -> HeapPtr32 {
    let raw = vm.heap.ptr_to_raw(ptr);
    let (fn_id, mod_id) = unsafe {
        let cl = &*(raw as *const ibex_heap::ClosureCell);
        (cl.header.extra as usize, cl.module_id as usize)
    };
    let flags = vm
        .modules
        .get(mod_id)
        .and_then(|m| m.func_metas.get(fn_id))
        .map(|m| m.flags)
        .unwrap_or(0);
    let is_async = (flags & ibex_bc::FUNC_FLAG_ASYNC) != 0;
    let is_gen = (flags & ibex_bc::FUNC_FLAG_GENERATOR) != 0;
    let key = match (is_async, is_gen) {
        (true, true) => ASYNC_GEN_FN_PROTO_KEY,
        (true, false) => ASYNC_FN_PROTO_KEY,
        (false, true) => GEN_FN_PROTO_KEY,
        (false, false) => return vm.roots.intrinsics.function_proto,
    };
    get_hidden_fn_proto(vm, key).unwrap_or(vm.roots.intrinsics.function_proto)
}

/// Initialize `%Iterator.prototype%`, `%GeneratorPrototype%`, `%GeneratorFunction.prototype%`,
/// `%AsyncFunction.prototype%`, `%AsyncGeneratorPrototype%`, and `%AsyncGeneratorFunction.prototype%`.
pub fn init_extra_intrinsics(vm: &mut Vm) -> Result<(), ibex_heap::OutOfMemory> {
    use crate::builtins::BuiltinId;
    use crate::intrinsics::def_method;
    let op = vm.roots.intrinsics.object_proto;
    let fp = vm.roots.intrinsics.function_proto;
    let tag_key = crate::collections::symbol_to_prop_key(crate::collections::SYM_TO_STRING_TAG);
    let iter_key = crate::collections::symbol_to_prop_key(crate::collections::SYM_ITERATOR);
    let async_iter_key =
        crate::collections::symbol_to_prop_key(crate::collections::SYM_ASYNC_ITERATOR);

    // %Iterator.prototype%
    let iter_proto = alloc_object_with_proto(vm, op, 8)?;
    let r_iter = vm.push_root(Value::from_object(iter_proto));
    def_method(vm, iter_proto, &iter_key, BuiltinId::ReturnThis)?;
    let a = vm.roots.atoms.intern(ITER_PROTO_KEY);
    put_own_prop_unchecked(
        vm,
        vm.roots.intrinsics.function_proto,
        a,
        vm.root_at(r_iter),
    )?;

    // %GeneratorPrototype%
    let gen_proto = alloc_object_with_proto(vm, vm.root_at(r_iter).as_ptr().unwrap(), 8)?;
    let r_gp = vm.push_root(Value::from_object(gen_proto));
    def_method(
        vm,
        vm.root_at(r_gp).as_ptr().unwrap(),
        "next",
        BuiltinId::GenProtoNext,
    )?;
    def_method(
        vm,
        vm.root_at(r_gp).as_ptr().unwrap(),
        "return",
        BuiltinId::GenProtoReturn,
    )?;
    def_method(
        vm,
        vm.root_at(r_gp).as_ptr().unwrap(),
        "throw",
        BuiltinId::GenProtoThrow,
    )?;
    let gen_tag = vm.alloc_ascii(b"Generator")?;
    def_prop_attrs(
        vm,
        vm.root_at(r_gp).as_ptr().unwrap(),
        &tag_key,
        Value::from_string(gen_tag),
        false,
        false,
        true,
    )?;
    let a = vm.roots.atoms.intern(GEN_PROTO_KEY);
    put_own_prop_unchecked(vm, vm.roots.intrinsics.function_proto, a, vm.root_at(r_gp))?;

    // %GeneratorFunction.prototype%
    let gen_fn_proto = alloc_object_with_proto(vm, fp, 4)?;
    let r_gfp = vm.push_root(Value::from_object(gen_fn_proto));
    def_prop_attrs(
        vm,
        vm.root_at(r_gfp).as_ptr().unwrap(),
        "prototype",
        vm.root_at(r_gp),
        false,
        false,
        true,
    )?;
    let gf_tag = vm.alloc_ascii(b"GeneratorFunction")?;
    def_prop_attrs(
        vm,
        vm.root_at(r_gfp).as_ptr().unwrap(),
        &tag_key,
        Value::from_string(gf_tag),
        false,
        false,
        true,
    )?;
    let a = vm.roots.atoms.intern(GEN_FN_PROTO_KEY);
    put_own_prop_unchecked(vm, vm.roots.intrinsics.function_proto, a, vm.root_at(r_gfp))?;

    // %AsyncFunction.prototype%
    let async_fn_proto = alloc_object_with_proto(vm, fp, 4)?;
    let r_afp = vm.push_root(Value::from_object(async_fn_proto));
    let af_tag = vm.alloc_ascii(b"AsyncFunction")?;
    def_prop_attrs(
        vm,
        vm.root_at(r_afp).as_ptr().unwrap(),
        &tag_key,
        Value::from_string(af_tag),
        false,
        false,
        true,
    )?;
    let a = vm.roots.atoms.intern(ASYNC_FN_PROTO_KEY);
    put_own_prop_unchecked(vm, vm.roots.intrinsics.function_proto, a, vm.root_at(r_afp))?;

    // %AsyncGeneratorPrototype%
    let async_gen_proto = alloc_object_with_proto(vm, op, 8)?;
    let r_agp = vm.push_root(Value::from_object(async_gen_proto));
    def_method(
        vm,
        vm.root_at(r_agp).as_ptr().unwrap(),
        &async_iter_key,
        BuiltinId::ReturnThis,
    )?;
    def_method(
        vm,
        vm.root_at(r_agp).as_ptr().unwrap(),
        "next",
        BuiltinId::GenProtoNext,
    )?;
    def_method(
        vm,
        vm.root_at(r_agp).as_ptr().unwrap(),
        "return",
        BuiltinId::GenProtoReturn,
    )?;
    def_method(
        vm,
        vm.root_at(r_agp).as_ptr().unwrap(),
        "throw",
        BuiltinId::GenProtoThrow,
    )?;
    let ag_tag = vm.alloc_ascii(b"AsyncGenerator")?;
    def_prop_attrs(
        vm,
        vm.root_at(r_agp).as_ptr().unwrap(),
        &tag_key,
        Value::from_string(ag_tag),
        false,
        false,
        true,
    )?;
    let a = vm.roots.atoms.intern(ASYNC_GEN_PROTO_KEY);
    put_own_prop_unchecked(vm, vm.roots.intrinsics.function_proto, a, vm.root_at(r_agp))?;

    // %AsyncGeneratorFunction.prototype%
    let async_gen_fn_proto = alloc_object_with_proto(vm, fp, 4)?;
    let r_agfp = vm.push_root(Value::from_object(async_gen_fn_proto));
    def_prop_attrs(
        vm,
        vm.root_at(r_agfp).as_ptr().unwrap(),
        "prototype",
        vm.root_at(r_agp),
        false,
        false,
        true,
    )?;
    let agf_tag = vm.alloc_ascii(b"AsyncGeneratorFunction")?;
    def_prop_attrs(
        vm,
        vm.root_at(r_agfp).as_ptr().unwrap(),
        &tag_key,
        Value::from_string(agf_tag),
        false,
        false,
        true,
    )?;
    let a = vm.roots.atoms.intern(ASYNC_GEN_FN_PROTO_KEY);
    put_own_prop_unchecked(
        vm,
        vm.roots.intrinsics.function_proto,
        a,
        vm.root_at(r_agfp),
    )?;

    // Hidden WeakMap for own aux properties on TypedArray instances (kept mutable even under lockdown).
    let wm_proto = vm.roots.intrinsics.weakmap_proto;
    let ta_aux = crate::collections::alloc_collection(vm, CellKind::WeakMap, wm_proto)?;
    let r_ta_aux = vm.push_root(Value::from_object(ta_aux));
    let a = vm.roots.atoms.intern(TA_AUX_MAP_KEY);
    put_own_prop_unchecked(
        vm,
        vm.roots.intrinsics.function_proto,
        a,
        vm.root_at(r_ta_aux),
    )?;

    // %ThrowTypeError% poison-pill accessors on Function.prototype.{caller, arguments}.
    let tte = crate::object::alloc_native_fn(vm, BuiltinId::ThrowTypeErrorAccessor as u32, "", 0)?;
    let r_tte = vm.push_root(Value::from_object(tte));
    for prop in ["caller", "arguments"] {
        let op_live = vm.roots.intrinsics.object_proto;
        let desc = alloc_object_with_proto(vm, op_live, 4)?;
        let r_desc = vm.push_root(Value::from_object(desc));
        let a_get = vm.roots.atoms.intern("get");
        let a_set = vm.roots.atoms.intern("set");
        let a_enum = vm.roots.atoms.intern("enumerable");
        let a_conf = vm.roots.atoms.intern("configurable");
        let tte_live = vm.root_at(r_tte);
        put_own_prop_unchecked(vm, vm.root_at(r_desc).as_ptr().unwrap(), a_get, tte_live)?;
        let tte_live = vm.root_at(r_tte);
        put_own_prop_unchecked(vm, vm.root_at(r_desc).as_ptr().unwrap(), a_set, tte_live)?;
        put_own_prop_unchecked(
            vm,
            vm.root_at(r_desc).as_ptr().unwrap(),
            a_enum,
            Value::FALSE,
        )?;
        put_own_prop_unchecked(
            vm,
            vm.root_at(r_desc).as_ptr().unwrap(),
            a_conf,
            Value::TRUE,
        )?;
        let key_s = vm.alloc_ascii(prop.as_bytes())?;
        let fp_live = Value::from_object(vm.roots.intrinsics.function_proto);
        let d_live = vm.root_at(r_desc);
        let _ = crate::descriptor::builtin_define_property(
            vm,
            fp_live,
            Value::from_string(key_s),
            d_live,
        );
        vm.pop_roots(r_desc);
    }

    vm.pop_roots(r_iter);
    crate::es2025_iter::init_es2025_intrinsics(vm)?;
    Ok(())
}

/// ECMA-262 `GlobalDeclarationInstantiation` step 5.c (`HasRestrictedGlobalProperty`).
pub fn builtin_check_restricted_global(vm: &mut Vm, key: Value) -> Result<Value, Value> {
    let atom = crate::collections::prop_key_to_atom(vm, key);
    let g = vm.roots.intrinsics.global_obj;
    let hdr = unsafe { *(vm.heap.ptr_to_raw(g) as *const CellHeader) };
    if let Some(desc) = vm.shapes.lookup(hdr.extra, atom)
        && (desc.attrs & PROP_CONFIGURABLE) == 0
    {
        let name = vm.roots.atoms.get_str(atom).to_string();
        return Err(vm.make_syntax_error(&format!("Identifier '{name}' has already been declared")));
    }
    Ok(Value::UNDEFINED)
}

/// Set a newly created generator instance's `[[Prototype]]` from the active generator
/// function's `.prototype` (falling back to `%GeneratorPrototype%` when non-object).
pub fn builtin_init_generator_instance(
    vm: &mut Vm,
    iter: Value,
    is_async: Value,
) -> Result<Value, Value> {
    if !iter.is_object() {
        return Ok(iter);
    }
    let saved = vm.push_root(iter);
    let default_key = if is_async.as_bool() == Some(true) {
        ASYNC_GEN_PROTO_KEY
    } else {
        GEN_PROTO_KEY
    };
    let default_proto =
        get_hidden_fn_proto(vm, default_key).unwrap_or(vm.roots.intrinsics.object_proto);
    let callee = if !vm.state.fp.is_null() {
        let cl = unsafe { (*vm.state.fp).closure };
        if cl.is_object() { cl } else { Value::UNDEFINED }
    } else {
        Value::UNDEFINED
    };
    let proto = if callee.is_object() {
        get_prototype_from_constructor(vm, callee, default_proto)
            .inspect_err(|_| vm.pop_roots(saved))?
    } else {
        default_proto
    };
    let iter_ptr = vm.root_at(saved).as_ptr().unwrap();
    let res = crate::object::set_prototype_of(vm, iter_ptr, proto);
    let out = vm.root_at(saved);
    vm.pop_roots(saved);
    res?;
    Ok(out)
}

/// Helper: standard non-enumerable, writable, configurable method attributes.
#[allow(dead_code)]
pub const METHOD_ATTRS: u8 = PROP_WRITABLE | PROP_CONFIGURABLE;

/// Read an own auxiliary property on a `TypedArray` instance (backed by the hidden WeakMap).
pub fn ta_aux_get(vm: &mut Vm, ta_ptr: HeapPtr32, atom: u32) -> Option<Result<Value, Value>> {
    let map_ptr = get_hidden_fn_proto(vm, TA_AUX_MAP_KEY)?;
    let bag = crate::collections::map_get(vm, map_ptr, Value::from_object(ta_ptr))?;
    let bag_ptr = bag.as_ptr().filter(|_| bag.is_object())?;
    let sh = unsafe {
        (*(vm.heap.ptr_to_raw(bag_ptr) as *const ibex_heap::ObjectCell))
            .header
            .extra
    };
    let desc = vm.shapes.lookup(sh, atom)?;
    Some(crate::descriptor::read_own_prop_value(
        vm,
        Value::from_object(ta_ptr),
        bag_ptr,
        desc,
    ))
}

/// Set an own auxiliary property on a `TypedArray` instance (backed by the hidden WeakMap).
pub fn ta_aux_put(vm: &mut Vm, ta_ptr: HeapPtr32, atom: u32, val: Value) -> Result<(), Value> {
    let Some(map_ptr) = get_hidden_fn_proto(vm, TA_AUX_MAP_KEY) else {
        return Ok(());
    };
    let saved = vm.push_root(Value::from_object(ta_ptr));
    let r_val = vm.push_root(val);
    let r_map = vm.push_root(Value::from_object(map_ptr));
    let bag_val = match crate::collections::map_get(vm, map_ptr, Value::from_object(ta_ptr)) {
        Some(v) if v.is_object() => v,
        _ => {
            let bag = alloc_object_with_proto(vm, HeapPtr32::NULL, 4).map_err(|_| {
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
            let r_bag = vm.push_root(Value::from_object(bag));
            crate::collections::map_set(
                vm,
                vm.root_at(r_map).as_ptr().unwrap(),
                vm.root_at(saved),
                vm.root_at(r_bag),
                true,
            )
            .map_err(|_| {
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
            vm.root_at(r_bag)
        }
    };
    let v_live = vm.root_at(r_val);
    let res = crate::object::put_prop_with_ic(vm, bag_val, atom, v_live, None);
    vm.pop_roots(saved);
    res
}

/// ECMAScript `IsConstructor` check.
pub fn is_constructor(vm: &Vm, val: Value) -> bool {
    let mut cur = val;
    for _ in 0..64 {
        let Some(p) = cur.as_ptr().filter(|_| cur.is_object()) else {
            return false;
        };
        let hdr = unsafe { *(vm.heap.ptr_to_raw(p) as *const CellHeader) };
        match hdr.kind() {
            Some(CellKind::Closure) => {
                let (fn_id, mod_id) = unsafe {
                    let cl = &*(vm.heap.ptr_to_raw(p) as *const ibex_heap::ClosureCell);
                    (cl.header.extra as usize, cl.module_id as usize)
                };
                let flags = vm
                    .modules
                    .get(mod_id)
                    .and_then(|m| m.func_metas.get(fn_id))
                    .map(|m| m.flags)
                    .unwrap_or(0);
                return (flags & (ibex_bc::FUNC_FLAG_ASYNC | ibex_bc::FUNC_FLAG_GENERATOR)) == 0;
            }
            Some(CellKind::NativeFn) => {
                let (extra, bound_cap) = unsafe {
                    let nf = &*(vm.heap.ptr_to_raw(p) as *const ibex_heap::NativeFnCell);
                    (nf.header.extra, nf.bound_cap)
                };
                let bid = crate::builtins::BuiltinId::from_u32(extra);
                if bid == crate::builtins::BuiltinId::BoundCallback {
                    return match vm.roots.bound_callbacks.get(bound_cap as usize) {
                        Some(crate::vm::BoundCallback::BoundFn { target, .. }) => {
                            is_constructor(vm, *target)
                        }
                        _ => false,
                    };
                }
                return bid.is_constructor(bound_cap);
            }
            Some(CellKind::Proxy) => {
                let cell = unsafe { &*(vm.heap.ptr_to_raw(p) as *const ibex_heap::ProxyCell) };
                if cell.header.extra != 0 || cell.target.is_null() {
                    return false;
                }
                cur = Value::from_object(cell.target);
            }
            _ => return false,
        }
    }
    false
}

/// ECMAScript `Construct(F, argumentsList, newTarget)`.
pub fn construct_with_new_target(
    vm: &mut Vm,
    target: Value,
    args: &[Value],
    new_target: Value,
) -> Result<Value, Value> {
    if !is_constructor(vm, target) {
        return Err(vm.make_type_error("Target is not a constructor"));
    }
    if !is_constructor(vm, new_target) {
        return Err(vm.make_type_error("newTarget is not a constructor"));
    }
    let saved = vm.push_root(target);
    let r_nt = vm.push_root(new_target);
    let r_args_base = vm.roots.handles.len();
    for &a in args {
        vm.push_root(a);
    }
    let argc = args.len();
    let ptr = target.as_ptr().unwrap();
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    let out = match hdr.kind() {
        Some(CellKind::NativeFn) => {
            let (extra, aux, bound_cap, name_str) = unsafe {
                let nf = &*(vm.heap.ptr_to_raw(ptr) as *const ibex_heap::NativeFnCell);
                (nf.header.extra, nf.header.aux(), nf.bound_cap, nf.name_str)
            };
            let bid = crate::builtins::BuiltinId::from_u32(extra);
            if bid == crate::builtins::BuiltinId::BoundCallback
                && let Some(crate::vm::BoundCallback::BoundFn {
                    target: inner,
                    preset_args,
                    ..
                }) = vm.roots.bound_callbacks.get(bound_cap as usize).cloned()
            {
                let mut full = Vec::with_capacity(preset_args.len() + argc);
                full.extend_from_slice(&preset_args);
                for i in 0..argc {
                    full.push(vm.root_at(r_args_base + i));
                }
                let nt_live = if vm.root_at(r_nt) == vm.root_at(saved) {
                    inner
                } else {
                    vm.root_at(r_nt)
                };
                construct_with_new_target(vm, inner, &full, nt_live)
            } else {
                let live_args: Vec<Value> =
                    (0..argc).map(|i| vm.root_at(r_args_base + i)).collect();
                let prev_nt = vm.native_new_target_root.replace(r_nt);
                let res =
                    vm.dispatch_native(bid, aux, name_str, Value::UNDEFINED, &live_args, bound_cap);
                vm.native_new_target_root = prev_nt;
                res
            }
        }
        Some(CellKind::Closure) => {
            let obj_proto = vm.roots.intrinsics.object_proto;
            let nt_live = vm.root_at(r_nt);
            let proto = get_prototype_from_constructor(vm, nt_live, obj_proto)
                .inspect_err(|_| vm.pop_roots(saved))?;
            let inst = alloc_object_with_proto(vm, proto, 4).map_err(|_| {
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
            let r_inst = vm.push_root(Value::from_object(inst));
            let live_args: Vec<Value> = (0..argc).map(|i| vm.root_at(r_args_base + i)).collect();
            let target_live = vm.root_at(saved);
            let inst_live = vm.root_at(r_inst);
            let expected_fp = unsafe { vm.state.fp.add(1) as usize };
            vm.construct_targets.push((expected_fp, r_nt));
            let res = vm.construct_closure(target_live, inst_live, &live_args);
            vm.construct_targets.pop();
            let final_inst = vm.root_at(r_inst);
            res.map(|v| if v.is_object() { v } else { final_inst })
        }
        Some(CellKind::Proxy) => {
            let (p_target, p_handler) = unsafe {
                let c = &*(vm.heap.ptr_to_raw(ptr) as *const ibex_heap::ProxyCell);
                if c.header.extra != 0 || c.target.is_null() || c.handler.is_null() {
                    vm.pop_roots(saved);
                    return Err(vm.make_type_error(
                        "Cannot perform 'construct' on a proxy that has been revoked",
                    ));
                }
                (c.target, c.handler)
            };
            let r_pt = vm.push_root(Value::from_object(p_target));
            let r_ph = vm.push_root(Value::from_object(p_handler));
            let a_construct = vm.roots.atoms.intern("construct");
            let trap = crate::object::get_prop_result(vm, vm.root_at(r_ph), a_construct, None)
                .inspect_err(|_| vm.pop_roots(saved))?;
            if trap.is_undefined() || trap.is_null() {
                let live_args: Vec<Value> =
                    (0..argc).map(|i| vm.root_at(r_args_base + i)).collect();
                construct_with_new_target(vm, vm.root_at(r_pt), &live_args, vm.root_at(r_nt))
            } else if !crate::proxy::is_callable(vm, trap) {
                Err(vm.make_type_error("Proxy construct trap is not a function"))
            } else {
                let r_trap = vm.push_root(trap);
                let arr =
                    crate::object::alloc_array(vm, argc, ibex_heap::ElementsKind::PackedValues)
                        .map_err(|_| {
                            vm.pop_roots(saved);
                            vm.make_range_error("Out of memory")
                        })?;
                let r_arr = vm.push_root(Value::from_object(arr));
                for i in 0..argc {
                    let elem = vm.root_at(r_args_base + i);
                    crate::object::array_push(vm, vm.root_at(r_arr).as_ptr().unwrap(), elem)
                        .map_err(|_| {
                            vm.pop_roots(saved);
                            vm.make_range_error("Out of memory")
                        })?;
                }
                let call_args = [vm.root_at(r_pt), vm.root_at(r_arr), vm.root_at(r_nt)];
                let res = vm.call_value(vm.root_at(r_trap), vm.root_at(r_ph), &call_args)?;
                if !res.is_object() {
                    Err(vm.make_type_error("Proxy construct trap returned non-object"))
                } else {
                    Ok(res)
                }
            }
        }
        _ => Err(vm.make_type_error("Target is not a constructor")),
    };
    vm.pop_roots(saved);
    out
}

/// `Reflect.construct(target, argumentsList [, newTarget])` (ES2024 §28.1.2).
pub fn builtin_reflect_construct(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let target = args.first().copied().unwrap_or(Value::UNDEFINED);
    if !is_constructor(vm, target) {
        return Err(vm.make_type_error("Reflect.construct target is not a constructor"));
    }
    let new_target = if args.len() >= 3 {
        let nt = args[2];
        if !is_constructor(vm, nt) {
            return Err(vm.make_type_error("Reflect.construct newTarget is not a constructor"));
        }
        nt
    } else {
        target
    };
    let arg_list = args.get(1).copied().unwrap_or(Value::UNDEFINED);
    if !arg_list.is_object() {
        return Err(vm.make_type_error("CreateListFromArrayLike called on non-object"));
    }
    let saved = vm.push_root(target);
    let r_nt = vm.push_root(new_target);
    let r_al = vm.push_root(arg_list);
    let len_v = crate::object::get_prop_result(vm, vm.root_at(r_al), vm.wk.length, None)
        .inspect_err(|_| vm.pop_roots(saved))?;
    let len_n = crate::coerce::to_number(vm, len_v).inspect_err(|_| vm.pop_roots(saved))?;
    let len = if len_n.is_nan() || len_n <= 0.0 {
        0usize
    } else if len_n >= 100_000.0 {
        vm.pop_roots(saved);
        return Err(vm.make_range_error("Reflect.construct argumentsList too large"));
    } else {
        len_n.trunc() as usize
    };
    let r_elems = vm.roots.handles.len();
    for i in 0..len {
        let a = vm.roots.atoms.intern(&i.to_string());
        let elem = crate::object::get_prop_result(vm, vm.root_at(r_al), a, None)
            .inspect_err(|_| vm.pop_roots(saved))?;
        vm.push_root(elem);
    }
    let call_args: Vec<Value> = (0..len).map(|i| vm.root_at(r_elems + i)).collect();
    let res = construct_with_new_target(vm, vm.root_at(saved), &call_args, vm.root_at(r_nt));
    vm.pop_roots(saved);
    res
}

fn to_index_ab(vm: &mut Vm, val: Value) -> Result<usize, Value> {
    if val.is_undefined() {
        return Ok(0);
    }
    let n = crate::coerce::to_number(vm, val)?;
    let int = if n.is_nan() || n == 0.0 {
        0.0
    } else {
        n.trunc()
    };
    if !int.is_finite() || int < 0.0 || int > 9_007_199_254_740_991.0 {
        return Err(vm.make_range_error("Invalid array buffer length"));
    }
    if int > (i32::MAX as f64) {
        return Err(vm.make_range_error("Invalid array buffer length"));
    }
    Ok(int as usize)
}

/// `new ArrayBuffer(length [, options])` with ES2024 `{ maxByteLength }` resizable buffer support.
pub fn builtin_array_buffer_ctor(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    if vm.current_native_new_target().is_none() {
        return Err(vm.make_type_error("Constructor ArrayBuffer requires 'new'"));
    }
    let len_arg = args.first().copied().unwrap_or(Value::UNDEFINED);
    let opts = args.get(1).copied().unwrap_or(Value::UNDEFINED);
    let saved = vm.push_root(opts);
    let byte_len = to_index_ab(vm, len_arg).inspect_err(|_| vm.pop_roots(saved))?;
    let opts_live = vm.root_at(saved);
    let max_byte_len = if opts_live.is_object() {
        let a_max = vm.roots.atoms.intern("maxByteLength");
        let mv = crate::object::get_prop_result(vm, opts_live, a_max, None)
            .inspect_err(|_| vm.pop_roots(saved))?;
        if mv.is_undefined() {
            None
        } else {
            let max_n = to_index_ab(vm, mv).inspect_err(|_| vm.pop_roots(saved))?;
            if byte_len > max_n {
                vm.pop_roots(saved);
                return Err(vm.make_range_error("ArrayBuffer byteLength exceeds maxByteLength"));
            }
            Some(max_n)
        }
    } else {
        None
    };
    vm.pop_roots(saved);
    let alloc_cap = max_byte_len.unwrap_or(byte_len);
    let boxed = vec![0u8; alloc_cap].into_boxed_slice();
    let ptr = crate::typed_array::alloc_array_buffer_from_box(vm, boxed)
        .map_err(|_| vm.make_range_error("Out of memory"))?;
    let flags = ibex_heap::FLAG_EXTERNAL
        | if max_byte_len.is_some() {
            ibex_heap::FLAG_COW
        } else {
            0
        };
    unsafe {
        let ab = vm.heap.ptr_to_raw(ptr) as *mut ibex_heap::ArrayBufferCell;
        (*ab).header = CellHeader::new(CellKind::ArrayBuffer, flags, 0, byte_len as u32);
        (*ab).pad = alloc_cap as u32;
    }
    Ok(Value::from_object(ptr))
}

/// `ArrayBuffer.prototype.resize(newByteLength)` (ES2024 §25.1.5.3).
pub fn builtin_array_buffer_resize(
    vm: &mut Vm,
    this: Value,
    args: &[Value],
) -> Result<Value, Value> {
    let Some(ptr) = this.as_ptr().filter(|_| this.is_object()) else {
        return Err(vm.make_type_error(
            "Method ArrayBuffer.prototype.resize called on incompatible receiver",
        ));
    };
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if hdr.kind() != Some(CellKind::ArrayBuffer) || (hdr.flags() & ibex_heap::FLAG_COW) == 0 {
        return Err(vm.make_type_error(
            "Method ArrayBuffer.prototype.resize called on incompatible receiver",
        ));
    }
    let saved = vm.push_root(this);
    let new_len = to_index_ab(vm, args.first().copied().unwrap_or(Value::UNDEFINED))
        .inspect_err(|_| vm.pop_roots(saved))?;
    let ptr_live = vm.root_at(saved).as_ptr().unwrap();
    vm.pop_roots(saved);
    let (data_ptr, old_len, max_len) = unsafe {
        let ab = &*(vm.heap.ptr_to_raw(ptr_live) as *const ibex_heap::ArrayBufferCell);
        (ab.data_ptr, ab.header.extra as usize, ab.pad as usize)
    };
    if data_ptr.is_null() {
        return Err(vm.make_type_error("Cannot resize a detached ArrayBuffer"));
    }
    if new_len > max_len {
        return Err(
            vm.make_range_error("ArrayBuffer.prototype.resize: newLength exceeds maxByteLength")
        );
    }
    if new_len > old_len {
        unsafe {
            core::ptr::write_bytes(data_ptr.add(old_len), 0, new_len - old_len);
        }
    }
    unsafe {
        let ab = vm.heap.ptr_to_raw(ptr_live) as *mut ibex_heap::ArrayBufferCell;
        (*ab).header.extra = new_len as u32;
    }
    vm.heap
        .resize_typed_arrays_for_buffer(ptr_live, new_len as u32);
    Ok(Value::UNDEFINED)
}

pub fn builtin_array_buffer_max_byte_length(vm: &mut Vm, this: Value) -> Result<Value, Value> {
    let Some(ptr) = this.as_ptr().filter(|_| this.is_object()) else {
        return Err(vm.make_type_error(
            "Method ArrayBuffer.prototype.maxByteLength called on incompatible receiver",
        ));
    };
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if hdr.kind() != Some(CellKind::ArrayBuffer) {
        return Err(vm.make_type_error(
            "Method ArrayBuffer.prototype.maxByteLength called on incompatible receiver",
        ));
    }
    let ab = unsafe { &*(vm.heap.ptr_to_raw(ptr) as *const ibex_heap::ArrayBufferCell) };
    if ab.data_ptr.is_null() {
        return Ok(Value::from_f64(0.0));
    }
    let max_len = if (hdr.flags() & ibex_heap::FLAG_COW) != 0 {
        ab.pad
    } else {
        hdr.extra
    };
    Ok(Value::from_f64(max_len as f64))
}

pub fn builtin_array_buffer_resizable(vm: &mut Vm, this: Value) -> Result<Value, Value> {
    let Some(ptr) = this.as_ptr().filter(|_| this.is_object()) else {
        return Err(vm.make_type_error(
            "Method ArrayBuffer.prototype.resizable called on incompatible receiver",
        ));
    };
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if hdr.kind() != Some(CellKind::ArrayBuffer) {
        return Err(vm.make_type_error(
            "Method ArrayBuffer.prototype.resizable called on incompatible receiver",
        ));
    }
    Ok(Value::from_bool((hdr.flags() & ibex_heap::FLAG_COW) != 0))
}

/// Dispatch ES2024/ES2025 builtins with IDs >= 499.
pub fn dispatch_es2024_extra(
    vm: &mut Vm,
    id: crate::builtins::BuiltinId,
    this: Value,
    args: &[Value],
) -> Result<Value, Value> {
    use crate::builtins::BuiltinId;
    match id {
        BuiltinId::NumberValueOf => Ok(Value::from_f64(this_number_value(vm, this)?)),
        BuiltinId::BooleanValueOf => Ok(Value::from_bool(this_boolean_value(vm, this)?)),
        BuiltinId::StringValueOf => this_string_value(vm, this),
        BuiltinId::MakeArguments => {
            builtin_make_arguments(vm, args.first().copied().unwrap_or(Value::UNDEFINED))
        }
        BuiltinId::MakeTemplateObject => builtin_make_template_object(
            vm,
            args.first().copied().unwrap_or(Value::UNDEFINED),
            args.get(1).copied().unwrap_or(Value::UNDEFINED),
        ),
        BuiltinId::HasGlobalBinding => {
            let key = args.first().copied().unwrap_or(Value::UNDEFINED);
            let atom = crate::collections::prop_key_to_atom(vm, key);
            let g = Value::from_object(vm.roots.intrinsics.global_obj);
            Ok(Value::from_bool(crate::object::has_prop_by_atom(
                vm, g, atom,
            )))
        }
        BuiltinId::ThrowReferenceError => {
            let key = args.first().copied().unwrap_or(Value::UNDEFINED);
            let name = vm.format_value(key);
            let proto = vm.roots.intrinsics.reference_error_proto;
            Err(vm.make_error_with_proto(proto, "ReferenceError", &format!("{name} is not defined")))
        }
        BuiltinId::CheckRestrictedGlobal => {
            builtin_check_restricted_global(vm, args.first().copied().unwrap_or(Value::UNDEFINED))
        }
        BuiltinId::InitGeneratorInstance => builtin_init_generator_instance(
            vm,
            args.first().copied().unwrap_or(Value::UNDEFINED),
            args.get(1).copied().unwrap_or(Value::FALSE),
        ),
        BuiltinId::GenProtoNext | BuiltinId::GenProtoReturn | BuiltinId::GenProtoThrow => Err(
            vm.make_type_error("Method Generator.prototype called on incompatible receiver"),
        ),
        BuiltinId::ThrowTypeErrorAccessor => Err(vm.make_type_error(
            "'caller', 'callee', and 'arguments' properties may not be accessed on strict mode functions",
        )),
        BuiltinId::ReflectConstruct => builtin_reflect_construct(vm, args),
        BuiltinId::ArrayBufferGetMaxByteLength => builtin_array_buffer_max_byte_length(vm, this),
        BuiltinId::ArrayBufferGetResizable => builtin_array_buffer_resizable(vm, this),
        BuiltinId::ArrayBufferResize => builtin_array_buffer_resize(vm, this, args),
        BuiltinId::SetUnion
        | BuiltinId::SetIntersection
        | BuiltinId::SetDifference
        | BuiltinId::SetSymmetricDifference
        | BuiltinId::SetIsSubsetOf
        | BuiltinId::SetIsSupersetOf
        | BuiltinId::SetIsDisjointFrom => {
            let op = (id as u32 - BuiltinId::SetUnion as u32) as u8;
            let other = args.first().copied().unwrap_or(Value::UNDEFINED);
            crate::es2025_builtins::builtin_set_method(vm, op, this, other)
        }
        other if (other as u32) >= 523 => crate::es2025_iter::dispatch_es2025(vm, other, this, args),
        _ => Ok(Value::UNDEFINED),
    }
}

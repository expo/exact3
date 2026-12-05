//! Tail of realm intrinsic bootstrap (`globalThis`, TypedArray ctors, prototype constructors,
//! `typeof` string table, and small prototype/meta-property dispatch).

use crate::builtins::BuiltinId;
use crate::intrinsics::{def_method, def_non_enum_val, def_prop_attrs, def_val};
use crate::object::{alloc_native_fn, alloc_object_with_proto};
use crate::vm::Vm;
use ibex_heap::OutOfMemory;
use ibex_value::Value;

pub(crate) fn init_globals_and_ctors(vm: &mut Vm) -> Result<(), OutOfMemory> {
    // Wire globalThis (capability-free: no fs, net, process, require, eval!)
    let gv = Value::from_object(vm.roots.intrinsics.global_obj);
    def_val(vm, vm.roots.intrinsics.global_obj, "globalThis", gv)?;
    def_prop_attrs(
        vm,
        vm.roots.intrinsics.global_obj,
        "undefined",
        Value::UNDEFINED,
        false,
        false,
        false,
    )?;
    def_prop_attrs(
        vm,
        vm.roots.intrinsics.global_obj,
        "NaN",
        Value::NAN,
        false,
        false,
        false,
    )?;
    def_prop_attrs(
        vm,
        vm.roots.intrinsics.global_obj,
        "Infinity",
        Value::from_f64(f64::INFINITY),
        false,
        false,
        false,
    )?;
    let v = Value::from_object(vm.roots.intrinsics.object_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "Object", v)?;
    let v = Value::from_object(vm.roots.intrinsics.function_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "Function", v)?;
    let v = Value::from_object(vm.roots.intrinsics.array_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "Array", v)?;
    let v = Value::from_object(vm.roots.intrinsics.string_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "String", v)?;
    let v = Value::from_object(vm.roots.intrinsics.number_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "Number", v)?;
    let v = Value::from_object(vm.roots.intrinsics.boolean_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "Boolean", v)?;
    let v = Value::from_object(vm.roots.intrinsics.math_obj);
    def_val(vm, vm.roots.intrinsics.global_obj, "Math", v)?;
    let v = Value::from_object(vm.roots.intrinsics.json_obj);
    def_val(vm, vm.roots.intrinsics.global_obj, "JSON", v)?;
    let v = Value::from_object(vm.roots.intrinsics.date_obj);
    def_val(vm, vm.roots.intrinsics.global_obj, "Date", v)?;
    let v = Value::from_object(vm.roots.intrinsics.error_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "Error", v)?;
    let v = Value::from_object(vm.roots.intrinsics.type_error_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "TypeError", v)?;
    let v = Value::from_object(vm.roots.intrinsics.range_error_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "RangeError", v)?;
    let v = Value::from_object(vm.roots.intrinsics.reference_error_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "ReferenceError", v)?;
    let v = Value::from_object(vm.roots.intrinsics.syntax_error_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "SyntaxError", v)?;
    let v = Value::from_object(vm.roots.intrinsics.array_buffer_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "ArrayBuffer", v)?;
    let v = Value::from_object(vm.roots.intrinsics.uint8_array_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "Uint8Array", v)?;
    let v = Value::from_object(vm.roots.intrinsics.int32_array_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "Int32Array", v)?;
    let v = Value::from_object(vm.roots.intrinsics.float64_array_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "Float64Array", v)?;
    let v = Value::from_object(vm.roots.intrinsics.regexp_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "RegExp", v)?;
    let v = Value::from_object(vm.roots.intrinsics.promise_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "Promise", v)?;
    let v = Value::from_object(vm.roots.intrinsics.map_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "Map", v)?;
    let v = Value::from_object(vm.roots.intrinsics.set_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "Set", v)?;
    let v = Value::from_object(vm.roots.intrinsics.weakmap_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "WeakMap", v)?;
    let v = Value::from_object(vm.roots.intrinsics.weakset_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "WeakSet", v)?;
    let v = Value::from_object(vm.roots.intrinsics.weakref_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "WeakRef", v)?;
    let v = Value::from_object(vm.roots.intrinsics.symbol_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "Symbol", v)?;
    let v = Value::from_object(vm.roots.intrinsics.bigint_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "BigInt", v)?;
    let v = Value::from_object(vm.roots.intrinsics.proxy_ctor);
    def_val(vm, vm.roots.intrinsics.global_obj, "Proxy", v)?;
    let v = Value::from_object(vm.roots.intrinsics.reflect_obj);
    def_val(vm, vm.roots.intrinsics.global_obj, "Reflect", v)?;
    def_method(
        vm,
        vm.roots.intrinsics.array_buffer_ctor,
        "isView",
        BuiltinId::ArrayBufferIsView,
    )?;
    for (n, id, kind_cap, bpe) in [
        ("Int8Array", BuiltinId::Int8ArrayCtor, 1u32, 1.0f64),
        (
            "Uint8ClampedArray",
            BuiltinId::Uint8ClampedArrayCtor,
            2,
            1.0,
        ),
        ("Int16Array", BuiltinId::Int16ArrayCtor, 3, 2.0),
        ("Uint16Array", BuiltinId::Uint16ArrayCtor, 4, 2.0),
        ("Uint32Array", BuiltinId::Uint32ArrayCtor, 6, 4.0),
        ("Float32Array", BuiltinId::Float32ArrayCtor, 7, 4.0),
        ("BigInt64Array", BuiltinId::BigInt64ArrayCtor, 9, 8.0),
        ("BigUint64Array", BuiltinId::BigUint64ArrayCtor, 10, 8.0),
    ] {
        let ctor = alloc_native_fn(vm, id as u32, n, 0)?;
        unsafe {
            (*(vm.heap.ptr_to_raw(ctor) as *mut ibex_heap::NativeFnCell)).proto =
                vm.roots.intrinsics.typed_array_ctor;
        }
        let saved = vm.push_root(Value::from_object(ctor));
        let tap = vm.roots.intrinsics.typed_array_proto;
        let proto = alloc_object_with_proto(vm, tap, 4)?;
        let r_proto = vm.push_root(Value::from_object(proto));
        let c_live = vm.root_at(saved).as_ptr().unwrap();
        let p_live = vm.root_at(r_proto).as_ptr().unwrap();
        def_prop_attrs(
            vm,
            c_live,
            "prototype",
            Value::from_object(p_live),
            false,
            false,
            false,
        )?;
        let c_live = vm.root_at(saved);
        let p_live = vm.root_at(r_proto).as_ptr().unwrap();
        def_non_enum_val(vm, p_live, "constructor", c_live)?;
        let p_live = vm.root_at(r_proto).as_ptr().unwrap();
        def_prop_attrs(
            vm,
            p_live,
            "BYTES_PER_ELEMENT",
            Value::from_f64(bpe),
            false,
            false,
            false,
        )?;
        let c_live = vm.root_at(saved).as_ptr().unwrap();
        def_prop_attrs(
            vm,
            c_live,
            "BYTES_PER_ELEMENT",
            Value::from_f64(bpe),
            false,
            false,
            false,
        )?;
        let f_from = alloc_native_fn(vm, BuiltinId::TypedArrayFrom as u32, "from", kind_cap)?;
        let c_live = vm.root_at(saved).as_ptr().unwrap();
        def_non_enum_val(vm, c_live, "from", Value::from_object(f_from))?;
        let f_of = alloc_native_fn(vm, BuiltinId::TypedArrayOf as u32, "of", kind_cap)?;
        let c_live = vm.root_at(saved).as_ptr().unwrap();
        def_non_enum_val(vm, c_live, "of", Value::from_object(f_of))?;
        let c_live = vm.root_at(saved);
        vm.pop_roots(saved);
        def_val(vm, vm.roots.intrinsics.global_obj, n, c_live)?;
    }
    for (n, id) in [
        ("queueMicrotask", BuiltinId::QueueMicrotask),
        ("encodeURI", BuiltinId::EncodeURI),
        ("decodeURI", BuiltinId::DecodeURI),
        ("encodeURIComponent", BuiltinId::EncodeURIComponent),
        ("decodeURIComponent", BuiltinId::DecodeURIComponent),
        ("structuredClone", BuiltinId::StructuredClone),
    ] {
        def_method(vm, vm.roots.intrinsics.global_obj, n, id)?;
    }
    def_method(vm, vm.roots.intrinsics.global_obj, "eval", BuiltinId::Eval)?;
    let v = Value::from_object(vm.roots.intrinsics.console_obj);
    def_val(vm, vm.roots.intrinsics.global_obj, "console", v)?;
    def_method(
        vm,
        vm.roots.intrinsics.global_obj,
        "print",
        BuiltinId::Print,
    )?;
    def_method(
        vm,
        vm.roots.intrinsics.global_obj,
        "__ibex_now_ms",
        BuiltinId::NowMs,
    )?;
    def_method(
        vm,
        vm.roots.intrinsics.global_obj,
        "parseInt",
        BuiltinId::ParseInt,
    )?;
    def_method(
        vm,
        vm.roots.intrinsics.global_obj,
        "parseFloat",
        BuiltinId::ParseFloat,
    )?;
    def_method(
        vm,
        vm.roots.intrinsics.global_obj,
        "isNaN",
        BuiltinId::GlobalIsNaN,
    )?;
    def_method(
        vm,
        vm.roots.intrinsics.global_obj,
        "isFinite",
        BuiltinId::GlobalIsFinite,
    )?;

    crate::dataview::init_dataview_intrinsics(vm)?;
    crate::es2024_extra::init_extra_intrinsics(vm)?;

    // Wire non-enumerable `*.prototype.constructor` links per ES2024.
    for i in 0..25usize {
        let (p, c) = match i {
            0 => (
                vm.roots.intrinsics.object_proto,
                vm.roots.intrinsics.object_ctor,
            ),
            1 => (
                vm.roots.intrinsics.function_proto,
                vm.roots.intrinsics.function_ctor,
            ),
            2 => (
                vm.roots.intrinsics.array_proto,
                vm.roots.intrinsics.array_ctor,
            ),
            3 => (
                vm.roots.intrinsics.string_proto,
                vm.roots.intrinsics.string_ctor,
            ),
            4 => (
                vm.roots.intrinsics.number_proto,
                vm.roots.intrinsics.number_ctor,
            ),
            5 => (
                vm.roots.intrinsics.boolean_proto,
                vm.roots.intrinsics.boolean_ctor,
            ),
            6 => (vm.roots.intrinsics.date_proto, vm.roots.intrinsics.date_obj),
            7 => (
                vm.roots.intrinsics.regexp_proto,
                vm.roots.intrinsics.regexp_ctor,
            ),
            8 => (
                vm.roots.intrinsics.promise_proto,
                vm.roots.intrinsics.promise_ctor,
            ),
            9 => (vm.roots.intrinsics.map_proto, vm.roots.intrinsics.map_ctor),
            10 => (vm.roots.intrinsics.set_proto, vm.roots.intrinsics.set_ctor),
            11 => (
                vm.roots.intrinsics.weakmap_proto,
                vm.roots.intrinsics.weakmap_ctor,
            ),
            12 => (
                vm.roots.intrinsics.weakset_proto,
                vm.roots.intrinsics.weakset_ctor,
            ),
            13 => (
                vm.roots.intrinsics.weakref_proto,
                vm.roots.intrinsics.weakref_ctor,
            ),
            14 => (
                vm.roots.intrinsics.symbol_proto,
                vm.roots.intrinsics.symbol_ctor,
            ),
            15 => (
                vm.roots.intrinsics.bigint_proto,
                vm.roots.intrinsics.bigint_ctor,
            ),
            16 => (
                vm.roots.intrinsics.error_proto,
                vm.roots.intrinsics.error_ctor,
            ),
            17 => (
                vm.roots.intrinsics.type_error_proto,
                vm.roots.intrinsics.type_error_ctor,
            ),
            18 => (
                vm.roots.intrinsics.range_error_proto,
                vm.roots.intrinsics.range_error_ctor,
            ),
            19 => (
                vm.roots.intrinsics.reference_error_proto,
                vm.roots.intrinsics.reference_error_ctor,
            ),
            20 => (
                vm.roots.intrinsics.syntax_error_proto,
                vm.roots.intrinsics.syntax_error_ctor,
            ),
            21 => (
                vm.roots.intrinsics.array_buffer_proto,
                vm.roots.intrinsics.array_buffer_ctor,
            ),
            22 => (
                vm.roots.intrinsics.uint8_array_proto,
                vm.roots.intrinsics.uint8_array_ctor,
            ),
            23 => (
                vm.roots.intrinsics.int32_array_proto,
                vm.roots.intrinsics.int32_array_ctor,
            ),
            _ => (
                vm.roots.intrinsics.float64_array_proto,
                vm.roots.intrinsics.float64_array_ctor,
            ),
        };
        def_non_enum_val(vm, p, "constructor", Value::from_object(c))?;
    }

    #[cfg(feature = "intl")]
    crate::intl_bridge::init_intl_intrinsics(vm)?;

    // Pre-intern the 8 static `typeof` strings for zero-alloc inline `TypeOf`
    for (i, name) in [
        "undefined",
        "object",
        "boolean",
        "number",
        "string",
        "symbol",
        "bigint",
        "function",
    ]
    .into_iter()
    .enumerate()
    {
        vm.roots.intrinsics.typeof_strs[i] = vm.alloc_ascii(name.as_bytes())?;
    }
    Ok(())
}

/// Dispatch small ES2024 prototype / meta-property builtins (`Boolean.prototype.toString`,
/// `Function.prototype.toString`, and `new.target`).
pub(crate) fn dispatch_proto_misc(
    vm: &mut Vm,
    id: BuiltinId,
    this_val: Value,
) -> Result<Value, Value> {
    match id {
        BuiltinId::BooleanToString => {
            let b = crate::es2024_extra::this_boolean_value(vm, this_val)?;
            let s = vm
                .alloc_ascii(if b { b"true" } else { b"false" })
                .map_err(|_| vm.make_range_error("Out of memory"))?;
            Ok(Value::from_string(s))
        }
        BuiltinId::FunctionToString => {
            if !this_val.is_object() {
                return Err(vm.make_type_error("Function.prototype.toString requires a function"));
            }
            let a_name = vm.wk.name;
            let nv = crate::object::get_prop_by_atom(vm, this_val, a_name);
            let name = if nv.is_string() {
                unsafe {
                    crate::string::heap_string_to_rust(vm.heap.cage_base(), nv.as_ptr().unwrap())
                }
            } else {
                String::new()
            };
            let s = vm
                .alloc_str(&format!("function {name}() {{ [native code] }}"))
                .map_err(|_| vm.make_range_error("Out of memory"))?;
            Ok(Value::from_string(s))
        }
        BuiltinId::GetNewTarget => {
            let cur_fp = vm.state.fp as usize;
            let val = vm
                .construct_targets
                .last()
                .and_then(|&(fp, root_idx)| (fp == cur_fp).then(|| vm.root_at(root_idx)))
                .unwrap_or(Value::UNDEFINED);
            Ok(val)
        }
        _ => Ok(Value::UNDEFINED),
    }
}

/// Dispatch `%TypedArray%.prototype` / `ArrayBuffer.prototype` getters and
/// `Object.prototype.{propertyIsEnumerable, isPrototypeOf}`.
pub(crate) fn dispatch_typed_array_and_object_extra(
    vm: &mut Vm,
    id: BuiltinId,
    this: Value,
    args: &[Value],
) -> Result<Value, Value> {
    use crate::object::{get_prop_result, prototype_of};
    use ibex_heap::{CellHeader, CellKind};
    match id {
        BuiltinId::TypedArrayGetBuffer
        | BuiltinId::TypedArrayGetByteLength
        | BuiltinId::TypedArrayGetByteOffset
        | BuiltinId::TypedArrayGetLength => {
            if !this.is_object() {
                return Err(vm.make_type_error("Method called on incompatible receiver"));
            }
            let ptr = this.as_ptr().unwrap();
            let raw = vm.heap.ptr_to_raw(ptr);
            let hdr = unsafe { *(raw as *const CellHeader) };
            if hdr.kind() != Some(CellKind::TypedArray) {
                return Err(vm.make_type_error("Method called on incompatible receiver"));
            }
            let ta = unsafe { &*(raw as *const ibex_heap::TypedArrayCell) };
            let detached = crate::typed_array::is_typed_array_detached(vm, ta);
            match id {
                BuiltinId::TypedArrayGetBuffer => Ok(Value::from_object(ta.buffer)),
                BuiltinId::TypedArrayGetByteLength => Ok(Value::from_f64(if detached {
                    0.0
                } else {
                    ta.byte_len as f64
                })),
                BuiltinId::TypedArrayGetByteOffset => Ok(Value::from_f64(if detached {
                    0.0
                } else {
                    ta.byte_offset as f64
                })),
                BuiltinId::TypedArrayGetLength => Ok(Value::from_f64(if detached {
                    0.0
                } else {
                    hdr.extra as f64
                })),
                _ => unreachable!(),
            }
        }
        BuiltinId::ArrayBufferGetByteLength => {
            if !this.is_object() {
                return Err(vm.make_type_error(
                    "Method ArrayBuffer.prototype.byteLength called on incompatible receiver",
                ));
            }
            let ptr = this.as_ptr().unwrap();
            let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
            if hdr.kind() != Some(CellKind::ArrayBuffer) {
                return Err(vm.make_type_error(
                    "Method ArrayBuffer.prototype.byteLength called on incompatible receiver",
                ));
            }
            Ok(Value::from_f64(hdr.extra as f64))
        }
        BuiltinId::ObjectPropertyIsEnumerable => {
            let key = args.first().copied().unwrap_or(Value::UNDEFINED);
            if this.is_null() || this.is_undefined() {
                return Err(vm.make_type_error("Cannot convert undefined or null to object"));
            }
            let saved = vm.push_root(this);
            let r_key = vm.push_root(key);
            let desc = crate::descriptor::builtin_get_own_property_descriptor(
                vm,
                vm.root_at(saved),
                vm.root_at(r_key),
            )?;
            vm.pop_roots(saved);
            if !desc.is_object() {
                return Ok(Value::FALSE);
            }
            let a_enum = vm.roots.atoms.intern("enumerable");
            let en = get_prop_result(vm, desc, a_enum, None)?;
            Ok(Value::from_bool(en.as_bool().unwrap_or(false)))
        }
        BuiltinId::ObjectIsPrototypeOf => {
            let v = args.first().copied().unwrap_or(Value::UNDEFINED);
            if !v.is_object() {
                return Ok(Value::FALSE);
            }
            if this.is_null() || this.is_undefined() {
                return Err(vm.make_type_error("Cannot convert undefined or null to object"));
            }
            if !this.is_object() {
                return Ok(Value::FALSE);
            }
            let target = this.as_ptr().unwrap();
            let mut cur = prototype_of(vm, v);
            let mut depth = 0usize;
            while !cur.is_null() && depth < 128 {
                if cur == target {
                    return Ok(Value::TRUE);
                }
                cur = prototype_of(vm, Value::from_object(cur));
                depth += 1;
            }
            Ok(Value::FALSE)
        }
        BuiltinId::TypedArrayCtor => {
            Err(vm.make_type_error("Abstract class TypedArray not directly constructable"))
        }
        _ => Ok(Value::UNDEFINED),
    }
}

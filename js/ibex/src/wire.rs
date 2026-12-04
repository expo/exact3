//! Direct canonical `exact_plan::Value` bytes <-> `ibex3` VM heap crossing (`LLP 1208` D2).
//!
//! - Decodes canonical `exact_plan::Value` argument bytes (`tag 6` list) straight onto `ibex3`'s
//!   VM heap without building intermediate Rust `exact_plan::Value` trees.
//! - Reads JS replies directly into canonical `exact_plan::Value` bytes using ordinary
//!   ECMAScript `[[Get]]` (`ibex_vm::object::get_prop_result`), honoring getters, `Proxy` traps,
//!   prototype chains, and `LLP 1198.001` D2 declared-order reads without enumerating `ownKeys`
//!   in release builds.

use exact_js_api::RuntimeFault;
use exact_js_value::Shape;
use exact_plan::Value as PlanValue;
use ibex_heap::{CellHeader, CellKind, ElementsKind};
use ibex_value::Value as JsValue;
use ibex_vm::object::{
    alloc_array, alloc_object_with_proto, array_get, array_len, array_push, get_prop_result,
    put_own_prop_unchecked,
};
use ibex_vm::string::heap_string_to_rust;
use ibex_vm::Vm;

const MAX_DEPTH: usize = 64;

/// Failure returned while decoding a JS reply against its declared `Shape`.
pub(crate) enum ReplyDecodeErr {
    /// Declared shape / non-finite number mismatch (can be routed to `refuse_shape`).
    Shape(String),
    /// Runtime fault (OOM, timeout, or JS exception thrown by a getter / Proxy trap).
    Fault(RuntimeFault),
}

// ============================================================================
// Inbound: exact_plan::Value (or canonical bytes) -> ibex3 VM heap
// ============================================================================

/// Convert `&[exact_plan::Value]` directly into rooted `ibex_value::Value`s on `vm`.
pub(crate) fn encode_plan_args_to_vm(
    vm: &mut Vm,
    args: &[PlanValue],
    shapes: Option<&[Shape]>,
) -> Result<Vec<JsValue>, RuntimeFault> {
    if let Some(s) = shapes {
        if s.len() != args.len() {
            return Err(RuntimeFault::BadArguments {
                detail: format!("expected {} arguments, got {}", s.len(), args.len()),
            });
        }
    }
    let saved = vm.roots.handles.len();
    for (i, arg) in args.iter().enumerate() {
        let shape = shapes.and_then(|s| s.get(i));
        match plan_value_to_js(vm, arg, shape, 0) {
            Ok(v) => {
                vm.push_root(v);
            }
            Err(fault) => {
                vm.pop_roots(saved);
                return Err(fault);
            }
        }
    }
    let out: Vec<JsValue> = (0..args.len()).map(|i| vm.root_at(saved + i)).collect();
    vm.pop_roots(saved);
    Ok(out)
}

fn plan_value_to_js(
    vm: &mut Vm,
    val: &PlanValue,
    shape: Option<&Shape>,
    depth: usize,
) -> Result<JsValue, RuntimeFault> {
    if depth > MAX_DEPTH {
        return Err(RuntimeFault::BadArguments {
            detail: "argument nests deeper than 64".into(),
        });
    }
    match (val, shape) {
        (PlanValue::Number(n), None | Some(Shape::Number)) => {
            if !n.is_finite() {
                return Err(RuntimeFault::BadArguments {
                    detail: "non-finite number argument".into(),
                });
            }
            Ok(JsValue::from_f64(*n))
        }
        (PlanValue::Bool(b), None | Some(Shape::Bool)) => Ok(JsValue::from_bool(*b)),
        (PlanValue::HeapStr(_) | PlanValue::InlineStr(_), None | Some(Shape::String)) => {
            let s = val.as_str().expect("string variant");
            ibex_seam::intern_host_string(vm, s).map_err(|_| RuntimeFault::MemoryLimitExceeded {
                limit_bytes: vm.heap.max_heap_bytes,
            })
        }
        (PlanValue::Unit, None | Some(Shape::Unit))
        | (PlanValue::Option(None), None | Some(Shape::Option(_))) => Ok(JsValue::NULL),
        (PlanValue::Option(Some(inner)), Some(Shape::Option(inner_shape))) => {
            plan_value_to_js(vm, inner, Some(inner_shape), depth + 1)
        }
        (PlanValue::Option(Some(inner)), None) => plan_value_to_js(vm, inner, None, depth + 1),
        (PlanValue::List(items), None | Some(Shape::List(_))) => {
            let elem_shape = match shape {
                Some(Shape::List(inner)) => Some(inner.as_ref()),
                _ => None,
            };
            let arr_ptr =
                alloc_array(vm, items.len(), ElementsKind::PackedValues).map_err(|_| {
                    RuntimeFault::MemoryLimitExceeded {
                        limit_bytes: vm.heap.max_heap_bytes,
                    }
                })?;
            let r_arr = vm.push_root(JsValue::from_object(arr_ptr));
            for item in items.iter() {
                let v = match plan_value_to_js(vm, item, elem_shape, depth + 1) {
                    Ok(v) => v,
                    Err(e) => {
                        vm.pop_roots(r_arr);
                        return Err(e);
                    }
                };
                let ptr = vm.root_at(r_arr).as_ptr().unwrap();
                if array_push(vm, ptr, v).is_err() {
                    vm.pop_roots(r_arr);
                    return Err(RuntimeFault::MemoryLimitExceeded {
                        limit_bytes: vm.heap.max_heap_bytes,
                    });
                }
            }
            let out = vm.root_at(r_arr);
            vm.pop_roots(r_arr);
            Ok(out)
        }
        (PlanValue::Record(fields), Some(Shape::Record(named))) => {
            if fields.len() != named.len() {
                return Err(RuntimeFault::BadArguments {
                    detail: format!(
                        "expected {} record slots, got {}",
                        named.len(),
                        fields.len()
                    ),
                });
            }
            let obj_ptr = alloc_object_with_proto(
                vm,
                vm.roots.intrinsics.object_proto,
                named.len().min(u16::MAX as usize) as u16,
            )
            .map_err(|_| RuntimeFault::MemoryLimitExceeded {
                limit_bytes: vm.heap.max_heap_bytes,
            })?;
            let r_obj = vm.push_root(JsValue::from_object(obj_ptr));
            for (field_val, (name, field_shape)) in fields.iter().zip(named) {
                let v = match plan_value_to_js(vm, field_val, Some(field_shape), depth + 1) {
                    Ok(v) => v,
                    Err(e) => {
                        vm.pop_roots(r_obj);
                        return Err(e);
                    }
                };
                let r_v = vm.push_root(v);
                let atom = vm.roots.atoms.intern(name);
                let ptr = vm.root_at(r_obj).as_ptr().unwrap();
                let v_live = vm.root_at(r_v);
                vm.pop_roots(r_v);
                if put_own_prop_unchecked(vm, ptr, atom, v_live).is_err() {
                    vm.pop_roots(r_obj);
                    return Err(RuntimeFault::MemoryLimitExceeded {
                        limit_bytes: vm.heap.max_heap_bytes,
                    });
                }
            }
            let out = vm.root_at(r_obj);
            vm.pop_roots(r_obj);
            Ok(out)
        }
        (PlanValue::Record(fields), None) => {
            let arr_ptr =
                alloc_array(vm, fields.len(), ElementsKind::PackedValues).map_err(|_| {
                    RuntimeFault::MemoryLimitExceeded {
                        limit_bytes: vm.heap.max_heap_bytes,
                    }
                })?;
            let r_arr = vm.push_root(JsValue::from_object(arr_ptr));
            for field in fields.iter() {
                let v = match plan_value_to_js(vm, field, None, depth + 1) {
                    Ok(v) => v,
                    Err(e) => {
                        vm.pop_roots(r_arr);
                        return Err(e);
                    }
                };
                let ptr = vm.root_at(r_arr).as_ptr().unwrap();
                if array_push(vm, ptr, v).is_err() {
                    vm.pop_roots(r_arr);
                    return Err(RuntimeFault::MemoryLimitExceeded {
                        limit_bytes: vm.heap.max_heap_bytes,
                    });
                }
            }
            let out = vm.root_at(r_arr);
            vm.pop_roots(r_arr);
            Ok(out)
        }
        (_, Some(expected)) => Err(RuntimeFault::BadArguments {
            detail: format!("argument does not match expected shape {expected:?}"),
        }),
    }
}

/// Decode canonical `exact_plan::Value` bytes (expecting a top-level `Value::List`, tag `6`)
/// directly onto `ibex3`'s VM heap — zero intermediate `exact_plan::Value` allocations!
pub(crate) fn decode_plan_bytes_args_to_vm(
    vm: &mut Vm,
    bytes: &[u8],
    shapes: Option<&[Shape]>,
) -> Result<Vec<JsValue>, RuntimeFault> {
    let mut r = PlanBytesReader(bytes);
    let tag = r.read_u8()?;
    if tag != 6 {
        return Err(RuntimeFault::BadArguments {
            detail: "arguments are not one plan list value".into(),
        });
    }
    let count = r.read_u32()? as usize;
    if let Some(s) = shapes {
        if s.len() != count {
            return Err(RuntimeFault::BadArguments {
                detail: format!("expected {} arguments, got {count}", s.len()),
            });
        }
    }
    let saved = vm.roots.handles.len();
    for i in 0..count {
        let shape = shapes.and_then(|s| s.get(i));
        match r.decode_to_js(vm, shape, 0) {
            Ok(v) => {
                vm.push_root(v);
            }
            Err(e) => {
                vm.pop_roots(saved);
                return Err(e);
            }
        }
    }
    if !r.0.is_empty() {
        vm.pop_roots(saved);
        return Err(RuntimeFault::BadArguments {
            detail: format!("trailing {} bytes in argument list", r.0.len()),
        });
    }
    let out: Vec<JsValue> = (0..count).map(|i| vm.root_at(saved + i)).collect();
    vm.pop_roots(saved);
    Ok(out)
}

struct PlanBytesReader<'a>(&'a [u8]);

impl<'a> PlanBytesReader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], RuntimeFault> {
        let (head, rest) =
            self.0
                .split_at_checked(n)
                .ok_or_else(|| RuntimeFault::BadArguments {
                    detail: "truncated plan argument bytes".into(),
                })?;
        self.0 = rest;
        Ok(head)
    }

    fn read_u8(&mut self) -> Result<u8, RuntimeFault> {
        Ok(self.take(1)?[0])
    }

    fn read_u32(&mut self) -> Result<u32, RuntimeFault> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes(b.try_into().unwrap()))
    }

    fn read_f64(&mut self) -> Result<f64, RuntimeFault> {
        let b = self.take(8)?;
        Ok(f64::from_le_bytes(b.try_into().unwrap()))
    }

    fn decode_to_js(
        &mut self,
        vm: &mut Vm,
        shape: Option<&Shape>,
        depth: usize,
    ) -> Result<JsValue, RuntimeFault> {
        if depth > MAX_DEPTH {
            return Err(RuntimeFault::BadArguments {
                detail: "argument nests deeper than 64".into(),
            });
        }
        let tag = self.read_u8()?;
        match (tag, shape) {
            (0, None | Some(Shape::Number)) => {
                let n = self.read_f64()?;
                if !n.is_finite() {
                    return Err(RuntimeFault::BadArguments {
                        detail: "non-finite number argument".into(),
                    });
                }
                Ok(JsValue::from_f64(n))
            }
            (1, None | Some(Shape::Bool)) => Ok(JsValue::from_bool(self.read_u8()? != 0)),
            (2, None | Some(Shape::String)) => {
                let len = self.read_u32()? as usize;
                let bytes = self.take(len)?;
                let s = std::str::from_utf8(bytes).map_err(|_| RuntimeFault::BadArguments {
                    detail: "invalid UTF-8 string argument".into(),
                })?;
                ibex_seam::intern_host_string(vm, s).map_err(|_| {
                    RuntimeFault::MemoryLimitExceeded {
                        limit_bytes: vm.heap.max_heap_bytes,
                    }
                })
            }
            (3, None | Some(Shape::Unit)) | (4, None | Some(Shape::Option(_))) => Ok(JsValue::NULL),
            (5, Some(Shape::Option(inner))) => self.decode_to_js(vm, Some(inner), depth + 1),
            (5, None) => self.decode_to_js(vm, None, depth + 1),
            (6, None | Some(Shape::List(_))) => {
                let elem_shape = match shape {
                    Some(Shape::List(inner)) => Some(inner.as_ref()),
                    _ => None,
                };
                let count = self.read_u32()? as usize;
                let arr_ptr = alloc_array(vm, count, ElementsKind::PackedValues).map_err(|_| {
                    RuntimeFault::MemoryLimitExceeded {
                        limit_bytes: vm.heap.max_heap_bytes,
                    }
                })?;
                let r_arr = vm.push_root(JsValue::from_object(arr_ptr));
                for _ in 0..count {
                    let v = match self.decode_to_js(vm, elem_shape, depth + 1) {
                        Ok(v) => v,
                        Err(e) => {
                            vm.pop_roots(r_arr);
                            return Err(e);
                        }
                    };
                    let ptr = vm.root_at(r_arr).as_ptr().unwrap();
                    if array_push(vm, ptr, v).is_err() {
                        vm.pop_roots(r_arr);
                        return Err(RuntimeFault::MemoryLimitExceeded {
                            limit_bytes: vm.heap.max_heap_bytes,
                        });
                    }
                }
                let out = vm.root_at(r_arr);
                vm.pop_roots(r_arr);
                Ok(out)
            }
            (7, Some(Shape::Record(named))) => {
                let count = self.read_u32()? as usize;
                if count != named.len() {
                    return Err(RuntimeFault::BadArguments {
                        detail: format!("expected {} record slots, got {count}", named.len()),
                    });
                }
                let obj_ptr = alloc_object_with_proto(
                    vm,
                    vm.roots.intrinsics.object_proto,
                    named.len().min(u16::MAX as usize) as u16,
                )
                .map_err(|_| RuntimeFault::MemoryLimitExceeded {
                    limit_bytes: vm.heap.max_heap_bytes,
                })?;
                let r_obj = vm.push_root(JsValue::from_object(obj_ptr));
                for (name, field_shape) in named {
                    let v = match self.decode_to_js(vm, Some(field_shape), depth + 1) {
                        Ok(v) => v,
                        Err(e) => {
                            vm.pop_roots(r_obj);
                            return Err(e);
                        }
                    };
                    let r_v = vm.push_root(v);
                    let atom = vm.roots.atoms.intern(name);
                    let ptr = vm.root_at(r_obj).as_ptr().unwrap();
                    let v_live = vm.root_at(r_v);
                    vm.pop_roots(r_v);
                    if put_own_prop_unchecked(vm, ptr, atom, v_live).is_err() {
                        vm.pop_roots(r_obj);
                        return Err(RuntimeFault::MemoryLimitExceeded {
                            limit_bytes: vm.heap.max_heap_bytes,
                        });
                    }
                }
                let out = vm.root_at(r_obj);
                vm.pop_roots(r_obj);
                Ok(out)
            }
            (7, None) => {
                let count = self.read_u32()? as usize;
                let arr_ptr = alloc_array(vm, count, ElementsKind::PackedValues).map_err(|_| {
                    RuntimeFault::MemoryLimitExceeded {
                        limit_bytes: vm.heap.max_heap_bytes,
                    }
                })?;
                let r_arr = vm.push_root(JsValue::from_object(arr_ptr));
                for _ in 0..count {
                    let v = match self.decode_to_js(vm, None, depth + 1) {
                        Ok(v) => v,
                        Err(e) => {
                            vm.pop_roots(r_arr);
                            return Err(e);
                        }
                    };
                    let ptr = vm.root_at(r_arr).as_ptr().unwrap();
                    if array_push(vm, ptr, v).is_err() {
                        vm.pop_roots(r_arr);
                        return Err(RuntimeFault::MemoryLimitExceeded {
                            limit_bytes: vm.heap.max_heap_bytes,
                        });
                    }
                }
                let out = vm.root_at(r_arr);
                vm.pop_roots(r_arr);
                Ok(out)
            }
            _ => Err(RuntimeFault::BadArguments {
                detail: format!("argument tag {tag} does not match expected shape {shape:?}"),
            }),
        }
    }
}

// ============================================================================
// Outbound: ibex3 VM heap -> canonical exact_plan::Value bytes
// ============================================================================

/// Encode a JS return value directly into canonical `exact_plan::Value` bytes using
/// ordinary ECMAScript `[[Get]]` semantics (`LLP 1198.001` D2).
pub(crate) fn encode_js_reply_to_plan_bytes(
    vm: &mut Vm,
    val: JsValue,
    shape: Option<&Shape>,
    #[cfg(debug_assertions)] mut diagnostic: Option<&mut String>,
) -> Result<Vec<u8>, ReplyDecodeErr> {
    let mut out = Vec::with_capacity(64);
    write_js_value(
        vm,
        val,
        shape,
        0,
        &mut out,
        #[cfg(debug_assertions)]
        &mut diagnostic,
    )?;
    Ok(out)
}

fn is_js_array(vm: &Vm, val: JsValue) -> bool {
    let Some(ptr) = val.as_ptr() else {
        return false;
    };
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    hdr.kind() == Some(CellKind::Array)
}

#[cfg(debug_assertions)]
fn is_plain_object_for_diag(vm: &Vm, val: JsValue) -> bool {
    let Some(ptr) = val.as_ptr() else {
        return false;
    };
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    hdr.kind() == Some(CellKind::Object)
}

fn is_js_object_like(vm: &Vm, val: JsValue) -> bool {
    let Some(ptr) = val.as_ptr() else {
        return false;
    };
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    matches!(
        hdr.kind(),
        Some(CellKind::Object | CellKind::Proxy | CellKind::Closure | CellKind::NativeFn)
    )
}

fn write_js_value(
    vm: &mut Vm,
    val: JsValue,
    shape: Option<&Shape>,
    depth: usize,
    out: &mut Vec<u8>,
    #[cfg(debug_assertions)] diagnostic: &mut Option<&mut String>,
) -> Result<(), ReplyDecodeErr> {
    if depth > MAX_DEPTH {
        return Err(ReplyDecodeErr::Shape("reply nests deeper than 64".into()));
    }
    if vm.timed_out() {
        return Err(ReplyDecodeErr::Fault(RuntimeFault::TurnTimeout {
            timeout_ms: 0,
        }));
    }

    match shape {
        Some(Shape::Unit) => {
            if val.is_undefined() || val.is_null() {
                out.push(3);
                Ok(())
            } else {
                Err(ReplyDecodeErr::Shape(
                    "expected unit (null/undefined)".into(),
                ))
            }
        }
        Some(Shape::Bool) => {
            if val.is_bool() {
                out.push(1);
                out.push(u8::from(val.as_bool().unwrap()));
                Ok(())
            } else {
                Err(ReplyDecodeErr::Shape("expected boolean".into()))
            }
        }
        Some(Shape::Number) => {
            if let Some(n) = val.as_f64() {
                if !n.is_finite() {
                    return Err(ReplyDecodeErr::Shape(
                        "non-finite number returned from JS".into(),
                    ));
                }
                out.push(0);
                out.extend_from_slice(&n.to_le_bytes());
                Ok(())
            } else {
                Err(ReplyDecodeErr::Shape("expected number".into()))
            }
        }
        Some(Shape::String) => {
            if val.is_string() {
                let s = unsafe { heap_string_to_rust(vm.heap.cage_base(), val.as_ptr().unwrap()) };
                out.push(2);
                out.extend_from_slice(&(s.len() as u32).to_le_bytes());
                out.extend_from_slice(s.as_bytes());
                Ok(())
            } else {
                Err(ReplyDecodeErr::Shape("expected string".into()))
            }
        }
        Some(Shape::Option(inner)) => {
            if val.is_null() || val.is_undefined() {
                out.push(4);
                Ok(())
            } else {
                out.push(5);
                write_js_value(
                    vm,
                    val,
                    Some(inner),
                    depth + 1,
                    out,
                    #[cfg(debug_assertions)]
                    diagnostic,
                )
            }
        }
        Some(Shape::List(inner)) => {
            if !is_js_array(vm, val) {
                return Err(ReplyDecodeErr::Shape("expected array".into()));
            }
            let r_arr = vm.push_root(val);
            let len = array_len(vm, val.as_ptr().unwrap()) as usize;
            out.push(6);
            out.extend_from_slice(&(len as u32).to_le_bytes());
            for i in 0..len {
                let ptr = vm.root_at(r_arr).as_ptr().unwrap();
                let elem = array_get(vm, ptr, i);
                if let Err(e) = write_js_value(
                    vm,
                    elem,
                    Some(inner),
                    depth + 1,
                    out,
                    #[cfg(debug_assertions)]
                    diagnostic,
                ) {
                    vm.pop_roots(r_arr);
                    return Err(e);
                }
            }
            vm.pop_roots(r_arr);
            Ok(())
        }
        Some(Shape::Record(fields)) => {
            if !val.is_object() || is_js_array(vm, val) || !is_js_object_like(vm, val) {
                return Err(ReplyDecodeErr::Shape("expected record object".into()));
            }
            let r_obj = vm.push_root(val);
            out.push(7);
            out.extend_from_slice(&(fields.len() as u32).to_le_bytes());
            for (name, field_shape) in fields {
                let atom = vm.roots.atoms.intern(name);
                let live_obj = vm.root_at(r_obj);
                let prop = match get_prop_result(vm, live_obj, atom, None) {
                    Ok(v) => v,
                    Err(exc) => {
                        let msg = vm.format_value(exc);
                        vm.pop_roots(r_obj);
                        if vm.timed_out() {
                            return Err(ReplyDecodeErr::Fault(RuntimeFault::TurnTimeout {
                                timeout_ms: 0,
                            }));
                        }
                        if vm.heap.is_poisoned() {
                            return Err(ReplyDecodeErr::Fault(RuntimeFault::MemoryLimitExceeded {
                                limit_bytes: vm.heap.max_heap_bytes,
                            }));
                        }
                        return Err(ReplyDecodeErr::Fault(RuntimeFault::RuntimeError {
                            detail: msg,
                        }));
                    }
                };
                if let Err(e) = write_js_value(
                    vm,
                    prop,
                    Some(field_shape),
                    depth + 1,
                    out,
                    #[cfg(debug_assertions)]
                    diagnostic,
                ) {
                    vm.pop_roots(r_obj);
                    return Err(e);
                }
            }

            #[cfg(debug_assertions)]
            if let Some(diag) = diagnostic.as_deref_mut() {
                let live_obj = vm.root_at(r_obj);
                if is_plain_object_for_diag(vm, live_obj) {
                    let ptr = live_obj.as_ptr().unwrap();
                    let shape_id = unsafe {
                        (*(vm.heap.ptr_to_raw(ptr) as *const ibex_heap::ObjectCell))
                            .header
                            .extra
                    };
                    let own_keys: Vec<String> = vm
                        .shapes
                        .own_keys_in_order(shape_id)
                        .into_iter()
                        .filter(|(_, d)| (d.attrs & ibex_vm::shape::PROP_ENUMERABLE) != 0)
                        .map(|(a, _)| vm.roots.atoms.get_str(a).to_owned())
                        .collect();
                    for k in own_keys {
                        if !fields.iter().any(|(decl, _)| decl == &k) {
                            if !diag.is_empty() {
                                diag.push('\n');
                            }
                            diag.push_str(&format!("[warn] undeclared record field `{k}`"));
                        }
                    }
                }
            }

            vm.pop_roots(r_obj);
            Ok(())
        }
        None => {
            // Untyped fallback (no declared signature).
            if val.is_undefined() || val.is_null() {
                out.push(3);
                Ok(())
            } else if val.is_bool() {
                out.push(1);
                out.push(u8::from(val.as_bool().unwrap()));
                Ok(())
            } else if let Some(n) = val.as_f64() {
                if !n.is_finite() {
                    return Err(ReplyDecodeErr::Shape(
                        "non-finite number returned from JS".into(),
                    ));
                }
                out.push(0);
                out.extend_from_slice(&n.to_le_bytes());
                Ok(())
            } else if val.is_string() {
                let s = unsafe { heap_string_to_rust(vm.heap.cage_base(), val.as_ptr().unwrap()) };
                out.push(2);
                out.extend_from_slice(&(s.len() as u32).to_le_bytes());
                out.extend_from_slice(s.as_bytes());
                Ok(())
            } else if is_js_array(vm, val) {
                let r_arr = vm.push_root(val);
                let len = array_len(vm, val.as_ptr().unwrap()) as usize;
                out.push(6);
                out.extend_from_slice(&(len as u32).to_le_bytes());
                for i in 0..len {
                    let ptr = vm.root_at(r_arr).as_ptr().unwrap();
                    let elem = array_get(vm, ptr, i);
                    if let Err(e) = write_js_value(
                        vm,
                        elem,
                        None,
                        depth + 1,
                        out,
                        #[cfg(debug_assertions)]
                        diagnostic,
                    ) {
                        vm.pop_roots(r_arr);
                        return Err(e);
                    }
                }
                vm.pop_roots(r_arr);
                Ok(())
            } else {
                Err(ReplyDecodeErr::Shape(
                    "untyped JS object requires a declared CallSignature".into(),
                ))
            }
        }
    }
}

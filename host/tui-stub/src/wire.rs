//! GC-safe bidirectional `exact_plan::Value` <-> `ibex_value::Value` marshaling
//! guided by the compiled Format 6 `Plan` type table (`ibex3` LLP 0016.001 §3.3).

use exact_plan::{Plan, TypeKind, TypesId, Value as PlanValue};
use ibex_value::Value as JsValue;
use ibex_vm::Vm;
use ibex_vm::array::{alloc_array, array_get, array_len, array_push};
use ibex_vm::coerce::to_string_val;
use ibex_vm::object::{alloc_object_with_proto, get_prop_by_atom, put_own_prop_unchecked};
use ibex_vm::string::heap_string_to_rust;
use std::rc::Rc;

const MAX_DEPTH: usize = 64;

/// Look up the parameter and return `TypesId`s for a source named `source` in `plan`.
pub fn source_signature(plan: &Plan, source: &str) -> Option<(Vec<TypesId>, TypesId)> {
    let row = plan
        .sources
        .iter()
        .find(|row| plan.str(row.name) == source)?;
    let start = row.params.start as usize;
    let end = start + row.params.len as usize;
    let params = plan.source_params[start..end]
        .iter()
        .map(|p| p.ty)
        .collect();
    Some((params, row.ty))
}

/// Decode canonical `exact_plan::Value` argument bytes (`Call.args`) directly into rooted
/// `ibex_value::Value`s on `vm`.
pub fn decode_call_args_to_js(
    vm: &mut Vm,
    plan: &Plan,
    param_types: &[TypesId],
    raw_args: &[u8],
) -> Result<Vec<JsValue>, String> {
    let mut reader = exact_plan::bytes::Reader::new(raw_args);
    let plan_args: Vec<PlanValue> = match PlanValue::decode(&mut reader) {
        Ok(PlanValue::List(items)) => items.to_vec(),
        Ok(other) => vec![other],
        Err(e) => return Err(format!("decode call args: {e:?}")),
    };
    if plan_args.len() != param_types.len() {
        return Err(format!(
            "expected {} argument(s), got {}",
            param_types.len(),
            plan_args.len()
        ));
    }

    let saved = vm.roots.handles.len();
    for (arg, &ty) in plan_args.iter().zip(param_types.iter()) {
        match plan_to_js(vm, plan, arg, ty, 0) {
            Ok(v) => {
                vm.push_root(v);
            }
            Err(e) => {
                vm.pop_roots(saved);
                return Err(e);
            }
        }
    }
    let out = (0..plan_args.len())
        .map(|i| vm.root_at(saved + i))
        .collect();
    vm.pop_roots(saved);
    Ok(out)
}

fn plan_to_js(
    vm: &mut Vm,
    plan: &Plan,
    val: &PlanValue,
    ty: TypesId,
    depth: usize,
) -> Result<JsValue, String> {
    if depth > MAX_DEPTH {
        return Err("argument nesting depth exceeded".into());
    }
    let row = plan
        .types
        .get(ty.0 as usize)
        .ok_or_else(|| format!("unknown type id {}", ty.0))?;
    match (row.kind, val) {
        (TypeKind::Number, PlanValue::Number(n)) => Ok(JsValue::from_f64(*n)),
        (TypeKind::Bool, PlanValue::Bool(b)) => Ok(JsValue::from_bool(*b)),
        (TypeKind::String, PlanValue::HeapStr(_) | PlanValue::InlineStr(_)) => {
            let s = val.as_str().unwrap_or("");
            let ptr = vm
                .alloc_str(s)
                .map_err(|_| "OOM allocating string".to_string())?;
            Ok(JsValue::from_string(ptr))
        }
        (TypeKind::Unit, PlanValue::Unit) => Ok(JsValue::NULL),
        (TypeKind::Option, PlanValue::Option(None)) => Ok(JsValue::NULL),
        (TypeKind::Option, PlanValue::Option(Some(inner))) => {
            let elem = row.elem.ok_or("option type missing elem")?;
            plan_to_js(vm, plan, inner, elem, depth + 1)
        }
        (TypeKind::List, PlanValue::List(items)) => {
            let elem = row.elem.ok_or("list type missing elem")?;
            let arr = alloc_array(vm, items.len(), ibex_heap::ElementsKind::PackedValues)
                .map_err(|_| "OOM allocating array".to_string())?;
            let r_arr = vm.push_root(JsValue::from_object(arr));
            for item in items.iter() {
                let v = match plan_to_js(vm, plan, item, elem, depth + 1) {
                    Ok(v) => v,
                    Err(e) => {
                        vm.pop_roots(r_arr);
                        return Err(e);
                    }
                };
                let arr_ptr = vm.root_at(r_arr).as_ptr().unwrap();
                if array_push(vm, arr_ptr, v).is_err() {
                    vm.pop_roots(r_arr);
                    return Err("OOM pushing array element".into());
                }
            }
            let out = vm.root_at(r_arr);
            vm.pop_roots(r_arr);
            Ok(out)
        }
        (TypeKind::Record, PlanValue::Record(fields)) => {
            let f_start = row.fields.start as usize;
            let f_end = f_start + row.fields.len as usize;
            let schema_fields = &plan.fields[f_start..f_end];
            let obj = alloc_object_with_proto(
                vm,
                vm.roots.intrinsics.object_proto,
                schema_fields.len().max(1) as u16,
            )
            .map_err(|_| "OOM allocating object".to_string())?;
            let r_obj = vm.push_root(JsValue::from_object(obj));
            for (field_def, field_val) in schema_fields.iter().zip(fields.iter()) {
                let v = match plan_to_js(vm, plan, field_val, field_def.ty, depth + 1) {
                    Ok(v) => v,
                    Err(e) => {
                        vm.pop_roots(r_obj);
                        return Err(e);
                    }
                };
                let name = plan.str(field_def.name);
                let atom = vm.roots.atoms.intern(name);
                let obj_ptr = vm.root_at(r_obj).as_ptr().unwrap();
                if put_own_prop_unchecked(vm, obj_ptr, atom, v).is_err() {
                    vm.pop_roots(r_obj);
                    return Err(format!("OOM setting field `{name}`"));
                }
            }
            let out = vm.root_at(r_obj);
            vm.pop_roots(r_obj);
            Ok(out)
        }
        _ => Err(format!(
            "plan arg type mismatch: expected {:?}, got {:?}",
            row.kind, val
        )),
    }
}

/// Convert a JS return value into canonical `exact_plan::Value` bytes conforming to `ty`.
pub fn encode_js_result_to_plan_bytes(
    vm: &mut Vm,
    plan: &Plan,
    val: JsValue,
    ty: TypesId,
) -> Result<Vec<u8>, String> {
    let pv = js_to_plan(vm, plan, val, ty, 0)?;
    let mut writer = exact_plan::bytes::Writer::default();
    pv.encode(&mut writer);
    Ok(writer.into_vec())
}

fn js_to_plan(
    vm: &mut Vm,
    plan: &Plan,
    val: JsValue,
    ty: TypesId,
    depth: usize,
) -> Result<PlanValue, String> {
    if depth > MAX_DEPTH {
        return Err("reply nesting depth exceeded".into());
    }
    let row = plan
        .types
        .get(ty.0 as usize)
        .ok_or_else(|| format!("unknown type id {}", ty.0))?;
    match row.kind {
        TypeKind::Unit => Ok(PlanValue::Unit),
        TypeKind::Bool => {
            if let Some(b) = val.as_bool() {
                Ok(PlanValue::Bool(b))
            } else {
                Err(format!("expected boolean, got {}", vm.format_value(val)))
            }
        }
        TypeKind::Number => {
            if let Some(n) = val.as_f64() {
                if !n.is_finite() {
                    return Err("non-finite number in reply".into());
                }
                Ok(PlanValue::Number(n))
            } else {
                Err(format!("expected number, got {}", vm.format_value(val)))
            }
        }
        TypeKind::String => {
            if val.is_string() {
                let s = unsafe { heap_string_to_rust(&vm.heap, val.as_ptr().unwrap()) };
                Ok(PlanValue::str(&s))
            } else if let Ok(s) = to_string_val(vm, val) {
                Ok(PlanValue::str(&s))
            } else {
                Err(format!("expected string, got {}", vm.format_value(val)))
            }
        }
        TypeKind::Option => {
            if val.is_null() || val.is_undefined() {
                Ok(PlanValue::Option(None))
            } else {
                let elem = row.elem.ok_or("option type missing elem")?;
                let inner = js_to_plan(vm, plan, val, elem, depth + 1)?;
                Ok(PlanValue::Option(Some(Rc::new(inner))))
            }
        }
        TypeKind::List => {
            let elem = row.elem.ok_or("list type missing elem")?;
            if !val.is_object() {
                return Err(format!("expected array, got {}", vm.format_value(val)));
            }
            let r_arr = vm.push_root(val);
            let arr_ptr = vm.root_at(r_arr).as_ptr().unwrap();
            let len = array_len(vm, arr_ptr);
            let mut items = Vec::with_capacity(len);
            for i in 0..len {
                let ptr = vm.root_at(r_arr).as_ptr().unwrap();
                let elem_val = array_get(vm, ptr, i);
                match js_to_plan(vm, plan, elem_val, elem, depth + 1) {
                    Ok(pv) => items.push(pv),
                    Err(e) => {
                        vm.pop_roots(r_arr);
                        return Err(format!("[{i}]: {e}"));
                    }
                }
            }
            vm.pop_roots(r_arr);
            Ok(PlanValue::list(items))
        }
        TypeKind::Record => {
            if !val.is_object() {
                return Err(format!("expected object, got {}", vm.format_value(val)));
            }
            let r_obj = vm.push_root(val);
            let f_start = row.fields.start as usize;
            let f_end = f_start + row.fields.len as usize;
            let schema_fields = &plan.fields[f_start..f_end];
            let mut fields = Vec::with_capacity(schema_fields.len());
            for field_def in schema_fields {
                let name = plan.str(field_def.name);
                let atom = vm.roots.atoms.intern(name);
                let obj_val = vm.root_at(r_obj);
                let prop = get_prop_by_atom(vm, obj_val, atom);
                match js_to_plan(vm, plan, prop, field_def.ty, depth + 1) {
                    Ok(pv) => fields.push(pv),
                    Err(e) => {
                        vm.pop_roots(r_obj);
                        return Err(format!(".{name}: {e}"));
                    }
                }
            }
            vm.pop_roots(r_obj);
            Ok(PlanValue::record(fields))
        }
    }
}

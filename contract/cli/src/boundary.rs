//! Type-directed boundary fuzzers and admission predicates derived directly from
//! compiled plan `types`, `sources`, and `source_params` tables (LLP 1201 D1).

use exact_plan::{Plan, TypeKind, TypesId};
use serde_json::{Map, Number, Value};

const MAX_DEPTH: usize = 16;
const MAX_RECORD_CASES: usize = 16;

/// Synthesizes deterministic boundary and adversarial JSON values directly from
/// `plan.types[ty]` (LLP 1201 D1):
/// - `number`: `0.0`, `-0.0`, `1.0`, `-1.0`, IEEE-754 safe-integer limits (`±9007199254740991`),
/// - `bool`: `false`, `true`,
/// - `string` (enum): every declared enum variant,
/// - `string` (plain): empty string, ASCII scalar, multibyte Unicode, and long string,
/// - `option<T>`: `null` plus boundary values of `T`,
/// - `T[]`: empty list, singleton, and two-element boundary list,
/// - `record`: baseline record plus per-field boundary substitutions.
pub fn boundary_values(plan: &Plan, ty: TypesId) -> Result<Vec<Value>, String> {
    boundary_values_depth(plan, ty, 0)
}

fn boundary_values_depth(plan: &Plan, ty: TypesId, depth: usize) -> Result<Vec<Value>, String> {
    if depth > MAX_DEPTH {
        return Err(format!("type {} exceeds boundary depth {MAX_DEPTH}", ty.0));
    }
    let row = plan
        .types
        .get(ty.0 as usize)
        .ok_or_else(|| format!("type {} out of range", ty.0))?;
    match row.kind {
        TypeKind::Number => Ok(vec![
            Value::Number(Number::from_f64(0.0).unwrap()),
            Value::Number(Number::from_f64(-0.0).unwrap()),
            Value::Number(Number::from_f64(1.0).unwrap()),
            Value::Number(Number::from_f64(-1.0).unwrap()),
            Value::Number(Number::from_f64(9_007_199_254_740_991.0).unwrap()),
            Value::Number(Number::from_f64(-9_007_199_254_740_991.0).unwrap()),
        ]),
        TypeKind::Bool => Ok(vec![Value::Bool(false), Value::Bool(true)]),
        TypeKind::String => {
            let variants: Vec<Value> = row
                .fields
                .iter()
                .map(|fid| Value::String(plan.str(plan.field(fid).name).to_owned()))
                .collect();
            if !variants.is_empty() {
                Ok(variants)
            } else {
                Ok(vec![
                    Value::String(String::new()),
                    Value::String("a".into()),
                    Value::String("hello 🌍".into()),
                    Value::String("x".repeat(64)),
                ])
            }
        }
        TypeKind::Unit => Ok(vec![Value::Null]),
        TypeKind::Option => {
            let elem = row
                .elem
                .ok_or_else(|| format!("option type {} missing element", ty.0))?;
            let inner = boundary_values_depth(plan, elem, depth + 1)?;
            let mut out = vec![Value::Null];
            if let Some(first) = inner.first() {
                out.push(first.clone());
            }
            if inner.len() > 1 {
                if let Some(last) = inner.last() {
                    out.push(last.clone());
                }
            }
            Ok(out)
        }
        TypeKind::List => {
            let elem = row
                .elem
                .ok_or_else(|| format!("list type {} missing element", ty.0))?;
            let inner = boundary_values_depth(plan, elem, depth + 1)?;
            let mut out = vec![Value::Array(Vec::new())];
            if let Some(first) = inner.first() {
                out.push(Value::Array(vec![first.clone()]));
                if let Some(last) = inner.last() {
                    out.push(Value::Array(vec![first.clone(), last.clone()]));
                }
            }
            Ok(out)
        }
        TypeKind::Record => {
            let mut field_cases: Vec<(String, Vec<Value>)> = Vec::new();
            for fid in row.fields.iter() {
                let field = plan.field(fid);
                let name = plan.str(field.name).to_owned();
                let vals = boundary_values_depth(plan, field.ty, depth + 1)?;
                field_cases.push((name, vals));
            }
            let mut base = Map::new();
            for (name, vals) in &field_cases {
                base.insert(name.clone(), vals.first().cloned().unwrap_or(Value::Null));
            }
            let mut out = vec![Value::Object(base.clone())];
            for (name, vals) in &field_cases {
                for alt in vals.iter().skip(1) {
                    if out.len() >= MAX_RECORD_CASES {
                        break;
                    }
                    let mut variant = base.clone();
                    variant.insert(name.clone(), alt.clone());
                    out.push(Value::Object(variant));
                }
            }
            Ok(out)
        }
    }
}

/// Synthesizes deterministic boundary argument tuples for `source_name` from
/// `plan.sources` and `plan.source_params` (LLP 1201 D1).
pub fn boundary_source_calls(plan: &Plan, source_name: &str) -> Result<Vec<Vec<Value>>, String> {
    let source = plan
        .sources
        .iter()
        .find(|s| plan.str(s.name) == source_name)
        .ok_or_else(|| format!("source `{source_name}` is not declared in plan"))?;
    let mut param_cases = Vec::new();
    for param_id in source.params.iter() {
        let param = plan
            .source_params
            .get(param_id.0 as usize)
            .ok_or_else(|| format!("source_param {} out of range", param_id.0))?;
        param_cases.push(boundary_values(plan, param.ty)?);
    }
    if param_cases.is_empty() {
        return Ok(vec![Vec::new()]);
    }
    let baseline: Vec<Value> = param_cases
        .iter()
        .map(|vals| vals.first().cloned().unwrap_or(Value::Null))
        .collect();
    let mut calls = vec![baseline.clone()];
    for (idx, vals) in param_cases.iter().enumerate() {
        for alt in vals.iter().skip(1) {
            let mut tuple = baseline.clone();
            tuple[idx] = alt.clone();
            calls.push(tuple);
        }
    }
    Ok(calls)
}

/// Validates a JSON value against `plan.types[ty]` as a boundary admission
/// predicate (LLP 1201 D1), refusing wrong types, missing or unknown record
/// fields, non-finite numbers, and undeclared enum variants.
pub fn admit_json_for_type(plan: &Plan, ty: TypesId, value: &Value) -> Result<(), String> {
    admit_depth(plan, ty, value, 0, "$")
}

fn admit_depth(
    plan: &Plan,
    ty: TypesId,
    value: &Value,
    depth: usize,
    path: &str,
) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(format!("{path}: exceeds admission depth {MAX_DEPTH}"));
    }
    let row = plan
        .types
        .get(ty.0 as usize)
        .ok_or_else(|| format!("{path}: type {} out of range", ty.0))?;
    match row.kind {
        TypeKind::Number => match value.as_f64() {
            Some(n) if n.is_finite() => Ok(()),
            _ => Err(format!("{path}: expected finite number, got {value}")),
        },
        TypeKind::Bool => {
            if value.is_boolean() {
                Ok(())
            } else {
                Err(format!("{path}: expected bool, got {value}"))
            }
        }
        TypeKind::String => {
            let Some(text) = value.as_str() else {
                return Err(format!("{path}: expected string, got {value}"));
            };
            let variants: Vec<&str> = row
                .fields
                .iter()
                .map(|fid| plan.str(plan.field(fid).name))
                .collect();
            if !variants.is_empty() && !variants.contains(&text) {
                return Err(format!(
                    "{path}: string `{text}` is not in declared enum variants {variants:?}"
                ));
            }
            Ok(())
        }
        TypeKind::Unit => {
            if value.is_null() {
                Ok(())
            } else {
                Err(format!("{path}: expected unit (null), got {value}"))
            }
        }
        TypeKind::Option => {
            if value.is_null() {
                return Ok(());
            }
            let elem = row
                .elem
                .ok_or_else(|| format!("{path}: option type missing element"))?;
            admit_depth(plan, elem, value, depth + 1, path)
        }
        TypeKind::List => {
            let Some(items) = value.as_array() else {
                return Err(format!("{path}: expected array, got {value}"));
            };
            let elem = row
                .elem
                .ok_or_else(|| format!("{path}: list type missing element"))?;
            for (idx, item) in items.iter().enumerate() {
                admit_depth(plan, elem, item, depth + 1, &format!("{path}[{idx}]"))?;
            }
            Ok(())
        }
        TypeKind::Record => {
            let Some(obj) = value.as_object() else {
                return Err(format!("{path}: expected record object, got {value}"));
            };
            let mut declared = Vec::new();
            for fid in row.fields.iter() {
                let field = plan.field(fid);
                let fname = plan.str(field.name);
                declared.push(fname);
                let Some(fval) = obj.get(fname) else {
                    return Err(format!("{path}: missing required field `{fname}`"));
                };
                admit_depth(plan, field.ty, fval, depth + 1, &format!("{path}.{fname}"))?;
            }
            for key in obj.keys() {
                if !declared.contains(&key.as_str()) {
                    return Err(format!("{path}: unexpected extra field `{key}`"));
                }
            }
            Ok(())
        }
    }
}

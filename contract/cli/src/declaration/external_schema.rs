//! Static external schema descriptors (`"kind": "schema"`, LLP 1203 D4):
//! named record shapes, read sources, mutation operations, and optional
//! compatibility metadata lowered directly into Contract's compiler tables.

use super::{fields, keyed, keyed_fields, type_expr};
use contract_syntax::{Field, File, ModuleDecl, ModuleKind, ShapeDecl, Span, TypeExpr};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// Parse a `"kind": "schema"` JSON declaration into `file`.
pub(super) fn read(json: &Value, span: Span, file: &mut File) -> Result<(), String> {
    let Some(root) = json.as_object() else {
        return Err("a schema declaration must be a JSON object".into());
    };
    let name = root
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.chars().any(|c| c.is_whitespace() || c.is_control()))
        .ok_or_else(|| {
            "a schema declaration requires a nonempty `name` without whitespace".to_owned()
        })?;
    let compatibility = parse_compatibility(root.get("compatibility"))?;
    let (parsed_shapes, declared_shapes) = parse_shapes(root.get("shapes"), span)?;
    for shape in &parsed_shapes {
        for field in &shape.fields {
            check_type_refs(
                &field.ty,
                &declared_shapes,
                &format!("shape `{}` field `{}`", shape.name, field.name),
            )?;
        }
    }
    file.shapes = parsed_shapes;

    let mut seen_ops = BTreeSet::new();
    let sources = parse_operations(
        root.get("sources"),
        "sources",
        ModuleKind::Source,
        name,
        compatibility.as_ref(),
        &declared_shapes,
        &mut seen_ops,
        span,
    )?;
    let mutations = parse_operations(
        root.get("mutations"),
        "mutations",
        ModuleKind::Send,
        name,
        compatibility.as_ref(),
        &declared_shapes,
        &mut seen_ops,
        span,
    )?;
    file.modules.extend(sources);
    file.modules.extend(mutations);
    Ok(())
}

fn parse_compatibility(value: Option<&Value>) -> Result<Option<Value>, String> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let Some(obj) = value.as_object() else {
        return Err(
            "`compatibility` must be an object with `version` and optional `capabilities`".into(),
        );
    };
    for key in obj.keys() {
        if !matches!(key.as_str(), "version" | "capabilities") {
            return Err(format!(
                "`compatibility` contains unknown key `{key}`; allowed keys are `version` and `capabilities`"
            ));
        }
    }
    let version = obj
        .get("version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "`compatibility.version` must be a nonempty string".to_owned())?;
    let mut normalized = Map::new();
    normalized.insert("version".into(), Value::String(version.to_owned()));
    if let Some(caps) = obj.get("capabilities").filter(|v| !v.is_null()) {
        let Some(list) = caps.as_array() else {
            return Err("`compatibility.capabilities` must be an array of nonempty strings".into());
        };
        let mut seen = BTreeSet::new();
        let mut out = Vec::with_capacity(list.len());
        for entry in list {
            let Some(cap) = entry.as_str().map(str::trim).filter(|c| {
                !c.is_empty() && !c.chars().any(|ch| ch.is_whitespace() || ch.is_control())
            }) else {
                return Err(
                    "`compatibility.capabilities` entries must be nonempty strings without whitespace"
                        .into(),
                );
            };
            if !seen.insert(cap.to_owned()) {
                return Err(format!(
                    "`compatibility.capabilities` lists `{cap}` more than once"
                ));
            }
            out.push(Value::String(cap.to_owned()));
        }
        normalized.insert("capabilities".into(), Value::Array(out));
    }
    Ok(Some(Value::Object(normalized)))
}

fn parse_shapes(
    value: Option<&Value>,
    span: Span,
) -> Result<(Vec<ShapeDecl>, BTreeSet<String>), String> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok((Vec::new(), BTreeSet::new()));
    };
    let Some(map) = value.as_object() else {
        return Err("`shapes` must be an object mapping shape names to field objects".into());
    };
    let mut declared = BTreeSet::new();
    let mut out = Vec::with_capacity(map.len());
    for (name, body) in map {
        if !is_shape_name(name) {
            return Err(format!(
                "shape name `{name}` must start with an uppercase ASCII letter and contain only ASCII letters, digits, or `_`"
            ));
        }
        let Some(body_map) = body.as_object() else {
            return Err(format!("shape `{name}` must be an object of fields"));
        };
        let shape_fields = match keyed(body) {
            Some(keys) => keyed_fields(name, keys, span)?,
            None => fields(body_map, span)?,
        };
        declared.insert(name.clone());
        out.push(ShapeDecl {
            name: name.clone(),
            fields: shape_fields,
            span,
        });
    }
    Ok((out, declared))
}

#[allow(clippy::too_many_arguments)]
fn parse_operations(
    value: Option<&Value>,
    section: &str,
    kind: ModuleKind,
    schema_name: &str,
    compatibility: Option<&Value>,
    declared_shapes: &BTreeSet<String>,
    seen_ops: &mut BTreeSet<String>,
    span: Span,
) -> Result<Vec<ModuleDecl>, String> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let Some(entries) = value.as_array() else {
        return Err(format!(
            "`{section}` must be an array of operation objects with `name`, optional `params`, and `result`"
        ));
    };
    let extension = schema_name
        .rsplit('/')
        .next()
        .unwrap_or(schema_name)
        .to_owned();
    let mut out = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let Some(obj) = entry.as_object() else {
            return Err(format!("`{section}[{index}]` must be a JSON object"));
        };
        let op_name = obj
            .get("name")
            .and_then(Value::as_str)
            .filter(|n| is_identifier(n))
            .ok_or_else(|| format!("`{section}[{index}]` requires a valid identifier `name`"))?;
        if !seen_ops.insert(op_name.to_owned()) {
            return Err(format!(
                "duplicate operation `{op_name}`: source and mutation names must be unique"
            ));
        }
        let params = parse_params(obj.get("params"), op_name, declared_shapes, span)?;
        let answers = parse_result(obj.get("result"), op_name, kind, declared_shapes, span)?;
        let live = match obj.get("live") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(flag)) if kind == ModuleKind::Source => *flag,
            Some(Value::Bool(_)) => {
                return Err(format!(
                    "mutation `{op_name}` cannot set `live`; only sources may be live"
                ))
            }
            Some(other) => {
                return Err(format!("`{op_name}.live` must be a boolean, not `{other}`"))
            }
        };
        let refusals = parse_refusals(obj.get("refusals"), op_name)?;

        let mut meta = Map::new();
        meta.insert("schema".into(), Value::String(schema_name.to_owned()));
        if let Some(compat) = compatibility {
            meta.insert("compatibility".into(), compat.clone());
        }
        if !refusals.is_empty() {
            meta.insert(
                "refusals".into(),
                Value::Array(refusals.into_iter().map(Value::String).collect()),
            );
        }
        if kind == ModuleKind::Send && answers.is_none() {
            meta.insert("effect".into(), Value::Bool(true));
        }
        out.push(ModuleDecl {
            name: op_name.to_owned(),
            declared: op_name.to_owned(),
            package: schema_name.to_owned(),
            extension: extension.clone(),
            kind,
            options: params,
            words: Vec::new(),
            answers,
            args: Vec::new(),
            raised: String::new(),
            hold: 0,
            budget: 0,
            handler: None,
            live,
            request: "never".to_owned(),
            sync: None,
            data_only: false,
            imported: false,
            view_only: false,
            substitute: Value::Object(meta).to_string(),
            span,
        });
    }
    Ok(out)
}

fn parse_params(
    value: Option<&Value>,
    op_name: &str,
    declared_shapes: &BTreeSet<String>,
    span: Span,
) -> Result<Vec<Field>, String> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let Some(map) = value.as_object() else {
        return Err(format!(
            "`{op_name}.params` must be an object mapping parameter names to types"
        ));
    };
    for param_name in map.keys() {
        if !is_identifier(param_name) {
            return Err(format!(
                "`{op_name}.params` key `{param_name}` must be a valid identifier"
            ));
        }
    }
    let parsed = fields(map, span)?;
    for field in &parsed {
        check_type_refs(
            &field.ty,
            declared_shapes,
            &format!("operation `{op_name}` parameter `{}`", field.name),
        )?;
    }
    Ok(parsed)
}

fn parse_result(
    value: Option<&Value>,
    op_name: &str,
    kind: ModuleKind,
    declared_shapes: &BTreeSet<String>,
    span: Span,
) -> Result<Option<TypeExpr>, String> {
    match (value, kind) {
        (Some(Value::String(ty)), ModuleKind::Source | ModuleKind::Send) => {
            let parsed = type_expr(ty, span)?;
            check_type_refs(
                &parsed,
                declared_shapes,
                &format!("operation `{op_name}` result"),
            )?;
            Ok(Some(parsed))
        }
        (Some(Value::Null), ModuleKind::Send) => Ok(None),
        (_, ModuleKind::Source) => Err(format!(
            "source `{op_name}` requires a string `result` type"
        )),
        _ => Err(format!(
            "mutation `{op_name}` requires `result` as a type string or `null`"
        )),
    }
}

fn parse_refusals(value: Option<&Value>, op_name: &str) -> Result<Vec<String>, String> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let Some(list) = value.as_array() else {
        return Err(format!(
            "`{op_name}.refusals` must be an array of nonempty refusal codes"
        ));
    };
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(list.len());
    for entry in list {
        let Some(code) = entry.as_str().map(str::trim).filter(|c| {
            !c.is_empty() && !c.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        }) else {
            return Err(format!(
                "`{op_name}.refusals` entries must be nonempty strings without whitespace"
            ));
        };
        if !seen.insert(code.to_owned()) {
            return Err(format!(
                "`{op_name}.refusals` lists `{code}` more than once"
            ));
        }
        out.push(code.to_owned());
    }
    Ok(out)
}

fn check_type_refs(
    ty: &TypeExpr,
    declared_shapes: &BTreeSet<String>,
    context: &str,
) -> Result<(), String> {
    match ty {
        TypeExpr::Enum(..) | TypeExpr::Id(..) => Ok(()),
        TypeExpr::Option(inner, _)
        | TypeExpr::List(inner, _)
        | TypeExpr::BoundedList(inner, _, _) => check_type_refs(inner, declared_shapes, context),
        TypeExpr::Named(name, _) => {
            if matches!(name.as_str(), "number" | "string" | "bool" | "unit")
                || declared_shapes.contains(name)
            {
                Ok(())
            } else {
                Err(format!(
                    "{context} references unknown shape `{name}`; declare `{name}` in `shapes`"
                ))
            }
        }
    }
}

fn is_shape_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_uppercase())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_identifier(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

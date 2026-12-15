//! Deterministic Contract declaration export from [`ModuleSchema`] (LLP 1172.008 E3, E7, E14).

use crate::{BundleContribution, ModuleSchema, Target, TypeRef};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const DECLARATION_KIND: &str = "module-schema";
pub const DECLARATION_SCHEMA_VERSION: u32 = 1;

pub fn package_short_name(package_id: &str) -> Option<&str> {
    let short = package_id.strip_prefix("@exact/")?;
    (!short.is_empty() && !short.contains('/')).then_some(short)
}

pub fn export_declaration_json(schema: &ModuleSchema) -> Result<String, String> {
    if let Err(errs) = schema.validate() {
        let msg: Vec<_> = errs.iter().map(ToString::to_string).collect();
        return Err(format!("invalid {}: {}", schema.package_id, msg.join("; ")));
    }
    let enums: BTreeMap<&str, &[String]> = schema
        .enums
        .iter()
        .map(|e| (e.name.as_str(), e.members.as_slice()))
        .collect();
    let fields = |fields: &[crate::FieldDecl]| -> Result<BTreeMap<_, _>, String> {
        fields
            .iter()
            .map(|f| {
                let base = type_string(&f.ty, &enums)?;
                let ty = if f.optional && !matches!(f.ty, TypeRef::Option { .. }) {
                    format!("option<{base}>")
                } else {
                    base
                };
                let descriptor = json!({ "type": ty, "wire": f.ty, "optional": f.optional });
                Ok((f.name.clone(), descriptor))
            })
            .collect()
    };
    let mut shapes = BTreeMap::new();
    for shape in &schema.shapes {
        shapes.insert(&shape.name, fields(&shape.fields)?);
    }
    let slices: BTreeMap<_, _> = schema
        .slices
        .iter()
        .map(|s| {
            let mut row = json!({ "linkUnit": s.link_unit, "grants": s.grants });
            let refused: BTreeMap<_, _> = schema
                .providers
                .iter()
                .flat_map(|p| &p.targets)
                .filter(|t| t.supported)
                .filter_map(|t| Some((t.target.as_str(), t.refusal_for_slice(&s.name)?)))
                .collect();
            if !refused.is_empty() {
                row["targetRefusals"] = json!(refused);
            }
            requirements(&mut row, &s.required_config_keys, &s.contributions);
            packaging_inputs(&mut row, &s.contributions);
            (&s.name, row)
        })
        .collect();
    let mut ops: Vec<_> = schema.operations.iter().collect();
    ops.sort_by_key(|op| &op.name);
    let mut operations = Vec::with_capacity(ops.len());
    for op in ops {
        let answers = match &op.result {
            TypeRef::Unit => Value::Null,
            other => Value::String(type_string(other, &enums)?),
        };
        operations.push(json!({
            "name": op.name, "slice": op.slice, "options": fields(&op.args)?,
            "answers": answers, "result": op.result, "grants": op.grants,
        }));
    }
    let mut refusals = BTreeMap::new();
    let support = schema.providers.iter().flat_map(|p| &p.targets);
    for target in Target::ALL {
        let rows = support.clone().filter(|row| row.target == target);
        if rows.clone().any(|row| row.supported) {
            continue;
        }
        let reasons: BTreeSet<_> = rows
            .filter_map(|row| row.refusal_reason.as_deref())
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
            .collect();
        let why = if reasons.is_empty() {
            format!(
                "{} is not supported on {}",
                schema.package_id,
                target.as_str()
            )
        } else {
            reasons.into_iter().collect::<Vec<_>>().join("; ")
        };
        refusals.insert(target.as_str(), why);
    }
    let streams: BTreeMap<_, _> = schema.streams.iter().map(|s| (&s.name, s)).collect();
    let views: BTreeMap<_, _> = schema.views.iter().map(|v| (&v.name, v)).collect();
    let published: BTreeMap<_, _> = schema
        .published_values
        .iter()
        .map(|p| (&p.name, &p.slice))
        .collect();
    let mut doc = json!({
        "kind": DECLARATION_KIND, "schemaVersion": DECLARATION_SCHEMA_VERSION,
        "name": schema.package_id, "version": schema.version, "slices": slices,
        "shapes": shapes, "enums": enums, "operations": operations, "streams": streams,
        "views": views, "publishedValues": published, "targetRefusals": refusals,
    });
    for target in Target::ALL {
        let Some(provider) = schema.default_provider(target) else {
            continue;
        };
        if !doc["targetRefusals"][target.as_str()].is_null() {
            continue;
        }
        let mut row = json!({});
        requirements(
            &mut row,
            &provider.required_config_keys,
            &provider.contributions,
        );
        if !target.is_apple() {
            row.as_object_mut().unwrap().remove("usageDescriptions");
        }
        if target != Target::Android {
            row.as_object_mut().unwrap().remove("androidPermissions");
        }
        if row.as_object().is_some_and(|fields| !fields.is_empty()) {
            doc["targetRequirements"][target.as_str()] = row;
        }
    }
    serde_json::to_string_pretty(&doc)
        .map(|s| format!("{s}\n"))
        .map_err(|e| e.to_string())
}

fn requirements(row: &mut Value, config: &[String], contributions: &[BundleContribution]) {
    if !config.is_empty() {
        row["requiredConfigKeys"] = json!(config);
    }
    let usage: BTreeSet<_> = contributions
        .iter()
        .filter_map(|contribution| match contribution {
            BundleContribution::InfoPlist { key, .. } if key.ends_with("UsageDescription") => {
                Some(key)
            }
            _ => None,
        })
        .collect();
    if !usage.is_empty() {
        row["usageDescriptions"] = json!(usage);
    }
    let android: BTreeSet<_> = contributions
        .iter()
        .filter_map(|contribution| match contribution {
            BundleContribution::AndroidPermission { name } => Some(name),
            _ => None,
        })
        .collect();
    if !android.is_empty() {
        row["androidPermissions"] = json!(android);
    }
}

/// A slice's per-target implementation files and its Android manifest fragments: what a
/// standalone build of the slice compiles and packages.
fn packaging_inputs(row: &mut Value, contributions: &[BundleContribution]) {
    let mut sources = BTreeMap::new();
    let mut fragments = BTreeSet::new();
    for contribution in contributions {
        match contribution {
            BundleContribution::AdapterSources { target, paths } => {
                sources.insert(target.as_str(), paths);
            }
            BundleContribution::AndroidManifestFragment { path, .. } => {
                fragments.insert(path);
            }
            _ => {}
        }
    }
    if !sources.is_empty() {
        row["adapterSources"] = json!(sources);
    }
    if !fragments.is_empty() {
        row["androidManifestFragments"] = json!(fragments);
    }
}

pub fn type_string(ty: &TypeRef, enums: &BTreeMap<&str, &[String]>) -> Result<String, String> {
    Ok(match ty {
        TypeRef::Bool => "bool".into(),
        TypeRef::Int { .. } | TypeRef::Float { .. } => "number".into(),
        TypeRef::String { .. } => "string".into(),
        TypeRef::Bytes { .. } => "bytes".into(),
        TypeRef::Handle { handle_kind, .. } => format!("handle<{handle_kind}>"),
        TypeRef::Option { inner } => format!("option<{}>", type_string(inner, enums)?),
        TypeRef::List { item, .. } => format!("{}[]", type_string(item, enums)?),
        TypeRef::Named { name } => match enums.get(name.as_str()) {
            Some(m) => format!("enum<{}>", m.join("|")),
            None => name.clone(),
        },
        TypeRef::Unit => return Err("unit is not a value type".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ContentionPolicy, ExecutionAffinity, FieldDecl, ModuleKind, OperationDecl, ProviderDecl,
        ReceiptClass, SliceDecl, TargetSupport,
    };

    fn sample_schema() -> ModuleSchema {
        ModuleSchema {
            package_id: "@exact/sample".into(),
            kind: ModuleKind::FirstParty,
            version: "1.0.0".into(),
            doc: "Sample package".into(),
            allowed_profiles: vec![],
            coordinators: vec![],
            shapes: vec![],
            enums: vec![],
            slices: vec![SliceDecl {
                name: "core".into(),
                link_unit: "exact_pkg_sample".into(),
                shared_rust_core: None,
                host_services: vec![],
                grants: vec![],
                contributions: vec![],
                required_config_keys: vec![],
                doc: String::new(),
            }],
            providers: vec![ProviderDecl {
                name: "sample".into(),
                default_for_targets: vec![Target::Ios],
                targets: Target::ALL
                    .into_iter()
                    .map(|target| TargetSupport {
                        target,
                        supported: target != Target::Web,
                        min_os: None,
                        refusal_reason: (target == Target::Web)
                            .then(|| "Web is unsupported for sample.".into()),
                        binding: (target != Target::Web)
                            .then(|| format!("sample_{}", target.as_str())),
                        predicates: vec![],
                        receipt_class: ReceiptClass::Unattended,
                    })
                    .collect(),
                contributions: vec![],
                required_config_keys: vec![],
            }],
            operations: vec![
                OperationDecl {
                    name: "zeta".into(),
                    slice: "core".into(),
                    affinity: ExecutionAffinity::Pool,
                    sync_from_owner: false,
                    args: vec![],
                    result: TypeRef::Unit,
                    errors: vec!["err_b".into(), "err_a".into()],
                    resources: vec![],
                    coordinators: vec![],
                    contention: ContentionPolicy::Queue,
                    retain_lease_across_callbacks: false,
                    callbacks: vec![],
                    durable: None,
                    grants: vec![],
                    requires_user_activation: false,
                    requires_foreground: false,
                    doc: String::new(),
                },
                OperationDecl {
                    name: "alpha".into(),
                    slice: "core".into(),
                    affinity: ExecutionAffinity::Pool,
                    sync_from_owner: false,
                    args: vec![FieldDecl {
                        name: "text".into(),
                        ty: TypeRef::String { max_bytes: None },
                        optional: false,
                        doc: String::new(),
                    }],
                    result: TypeRef::Bool,
                    errors: vec![],
                    resources: vec![],
                    coordinators: vec![],
                    contention: ContentionPolicy::Queue,
                    retain_lease_across_callbacks: false,
                    callbacks: vec![],
                    durable: None,
                    grants: vec![],
                    requires_user_activation: false,
                    requires_foreground: false,
                    doc: String::new(),
                },
            ],
            published_values: vec![],
            streams: vec![],
            views: vec![],
            activation_roots: vec![],
        }
    }

    #[test]
    fn export_is_canonical_and_carries_operations_and_target_refusals() {
        let a = sample_schema();
        let mut b = sample_schema();
        b.operations.reverse();
        b.providers[0].targets.reverse();
        let json_a = export_declaration_json(&a).expect("export a");
        let json_b = export_declaration_json(&b).expect("export b");
        assert_eq!(
            json_a, json_b,
            "reordered schema must export identical JSON"
        );
        let parsed: Value = serde_json::from_str(&json_a).expect("valid JSON");
        assert_eq!(parsed["kind"], DECLARATION_KIND);
        assert_eq!(parsed["operations"][0]["name"], "alpha");
        assert_eq!(parsed["operations"][1]["name"], "zeta");
        assert!(parsed["targetRefusals"]["ios"].is_null());
        assert_eq!(
            parsed["targetRefusals"]["web"],
            "Web is unsupported for sample."
        );
    }

    #[test]
    fn seeded_invalid_declaration_is_refused() {
        let mut broken = sample_schema();
        broken.operations[0].slice = "missing-slice".into();
        let err = export_declaration_json(&broken).unwrap_err();
        assert!(err.contains("missing-slice"), "unexpected error: {err}");
    }
}

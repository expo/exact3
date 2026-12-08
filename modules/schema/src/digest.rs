//! Deterministic per-slice, per-target schema and implementation digests
//! (LLP 1172.008 E7, E14).

use crate::codegen::reachable_types;
use crate::{
    ActivationRoot, EnumDecl, ModuleSchema, OperationDecl, ProviderDecl, PublishedValueDecl,
    ShapeDecl, SliceDecl, StreamDecl, Target, TargetSupport, ViewDecl,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Canonical projection strictly scoped to `(provider, slice, target)`.
/// Editing another target's support/bindings or another slice leaves this digest identical.
#[derive(Serialize)]
struct TargetSchemaProjection<'a> {
    schema_version: u32,
    package_id: &'a str,
    provider: &'a str,
    slice: &'a str,
    target: Target,
    target_support: &'a TargetSupport,
    slice_decl: &'a SliceDecl,
    provider_contributions: &'a [crate::BundleContribution],
    provider_required_config_keys: &'a [String],
    operations: Vec<&'a OperationDecl>,
    published_values: Vec<&'a PublishedValueDecl>,
    streams: Vec<&'a StreamDecl>,
    views: Vec<&'a ViewDecl>,
    activation_roots: Vec<&'a ActivationRoot>,
    shapes: Vec<&'a ShapeDecl>,
    enums: Vec<&'a EnumDecl>,
}

/// Computes the 64-hex SHA-256 `target_schema_digest` projected strictly onto
/// `(provider, capability_slice, target)` (LLP 1172.008 E7, E14).
pub fn target_schema_digest(
    schema: &ModuleSchema,
    provider_name: &str,
    slice_name: &str,
    target: Target,
) -> Result<String, String> {
    let provider: &ProviderDecl = schema.provider(provider_name).ok_or_else(|| {
        format!(
            "unknown provider {provider_name:?} in {}",
            schema.package_id
        )
    })?;
    let slice_decl = schema
        .slice(slice_name)
        .ok_or_else(|| format!("unknown slice {slice_name:?} in {}", schema.package_id))?;
    let target_support = provider
        .targets
        .iter()
        .find(|t| t.target == target)
        .ok_or_else(|| {
            format!(
                "provider {provider_name:?} lacks target {} in {}",
                target.as_str(),
                schema.package_id
            )
        })?;

    let mut operations: Vec<&OperationDecl> = schema
        .operations
        .iter()
        .filter(|op| op.slice == slice_name)
        .collect();
    operations.sort_by(|a, b| a.name.cmp(&b.name));

    let mut published_values: Vec<&PublishedValueDecl> = schema
        .published_values
        .iter()
        .filter(|pv| pv.slice == slice_name)
        .collect();
    published_values.sort_by(|a, b| a.name.cmp(&b.name));

    let mut streams: Vec<&StreamDecl> = schema
        .streams
        .iter()
        .filter(|st| st.slice == slice_name)
        .collect();
    streams.sort_by(|a, b| a.name.cmp(&b.name));

    let mut views: Vec<&ViewDecl> = schema
        .views
        .iter()
        .filter(|v| v.slice == slice_name)
        .collect();
    views.sort_by(|a, b| a.name.cmp(&b.name));

    let mut activation_roots: Vec<&ActivationRoot> = schema
        .activation_roots
        .iter()
        .filter(|r| r.slice == slice_name)
        .collect();
    activation_roots.sort_by(|a, b| a.id.cmp(&b.id));

    let reached = reachable_types(schema, &[slice_name]);
    let mut shapes = reached.shapes;
    shapes.sort_by(|a, b| a.name.cmp(&b.name));
    let mut enums = reached.enums;
    enums.sort_by(|a, b| a.name.cmp(&b.name));

    let projection = TargetSchemaProjection {
        schema_version: 1,
        package_id: &schema.package_id,
        provider: provider_name,
        slice: slice_name,
        target,
        target_support,
        slice_decl,
        provider_contributions: &provider.contributions,
        provider_required_config_keys: &provider.required_config_keys,
        operations,
        published_values,
        streams,
        views,
        activation_roots,
        shapes,
        enums,
    };

    let bytes = serde_json::to_vec(&projection)
        .map_err(|e| format!("failed to serialize schema projection: {e}"))?;
    Ok(sha256_hex(&bytes))
}

/// Inputs hashed for `target_impl_digest` (LLP 1172.008 E7).
/// Deliberately hashes the slice's generated binding output rather than the codegen binary itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TargetImplInputs {
    pub impl_files: BTreeMap<String, Vec<u8>>,
    pub rust_core_files: BTreeMap<String, Vec<u8>>,
    pub generated_bindings: BTreeMap<String, Vec<u8>>,
    pub vendor_lockfiles: BTreeMap<String, Vec<u8>>,
    pub compiler_sdk_tuple: String,
}

/// Computes the 64-hex SHA-256 `target_impl_digest` (LLP 1172.008 E7).
pub fn target_impl_digest(inputs: &TargetImplInputs) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"exact-module-target-impl-v1\0");
    hash_named_section(&mut hasher, b"impl", &inputs.impl_files);
    hash_named_section(&mut hasher, b"rust-core", &inputs.rust_core_files);
    hash_named_section(
        &mut hasher,
        b"generated-bindings",
        &inputs.generated_bindings,
    );
    hash_named_section(&mut hasher, b"vendor-locks", &inputs.vendor_lockfiles);
    hasher.update(b"tuple\0");
    hasher.update((inputs.compiler_sdk_tuple.len() as u64).to_le_bytes());
    hasher.update(inputs.compiler_sdk_tuple.as_bytes());
    hex_lower(&hasher.finalize())
}

fn hash_named_section(hasher: &mut Sha256, label: &[u8], files: &BTreeMap<String, Vec<u8>>) {
    hasher.update(label);
    hasher.update(b"\0");
    hasher.update((files.len() as u64).to_le_bytes());
    for (path, bytes) in files {
        hasher.update((path.len() as u64).to_le_bytes());
        hasher.update(path.as_bytes());
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_lower(&hasher.finalize())
}

fn hex_lower(digest: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(digest.len() * 2);
    for &b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

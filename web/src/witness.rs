//! Stage 3 static-web build-time lowering witness (`LLP 1196` D5a).
//!
//! Emits a build-time lowering witness map for bodies in the Stage 2/3 fragment,
//! bound to the final artifact SHA-256 and build-recipe SHA-256. Never embeds
//! extra bytes into shipped HTML/JS (`hello` stays at `0 B` script / `118 B` Brotli).

use crate::lowering::{self, Expr};
use crate::plan::Plan;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Deterministic serialization of a publication's emitted files for artifact digest binding.
pub fn canonical_artifact_bytes(files: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, bytes) in files {
        out.extend_from_slice(&(name.len() as u64).to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        out.extend_from_slice(bytes);
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BodyWitness {
    pub body: String,
    pub plan_code_sha256: String,
    pub emitted_js: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoweringWitness {
    pub artifact_sha256: String,
    pub build_recipe_sha256: String,
    pub bodies: Vec<BodyWitness>,
    pub unvalidated: Vec<String>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Stream-hash a publication's emitted files in canonical order without allocating a
/// concatenated buffer (`LLP 1243.001` D3).
pub fn canonical_artifact_digest(files: &BTreeMap<String, Vec<u8>>) -> String {
    let mut hasher = Sha256::new();
    for (name, bytes) in files {
        hasher.update((name.len() as u64).to_le_bytes());
        hasher.update(name.as_bytes());
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Build a Stage 3 lowering witness for `plan` bound to `files` (stream-hashed) and `recipe_digest`.
pub fn build_witness_for_files(
    plan: &exact_plan::Plan,
    files: &BTreeMap<String, Vec<u8>>,
    recipe_digest: &str,
) -> LoweringWitness {
    build_witness_with_digest(plan, canonical_artifact_digest(files), recipe_digest)
}

/// Build a Stage 3 lowering witness for `plan` bound to `final_artifact_bytes` and `recipe_digest`.
pub fn build_witness(
    plan: &exact_plan::Plan,
    final_artifact_bytes: &[u8],
    recipe_digest: &str,
) -> LoweringWitness {
    build_witness_with_digest(plan, sha256_hex(final_artifact_bytes), recipe_digest)
}

fn build_witness_with_digest(
    plan: &exact_plan::Plan,
    artifact_sha256: String,
    recipe_digest: &str,
) -> LoweringWitness {
    let wrapped = Plan::new(plan);
    let mut bodies = Vec::new();
    let mut unvalidated = Vec::new();

    for d in &plan.derives {
        let name = format!("derive {}", plan.str(d.name));
        match lowering::lower(&wrapped, d.body) {
            Ok(body) => bodies.push(BodyWitness {
                body: name,
                plan_code_sha256: sha256_hex(plan.code(d.body)),
                emitted_js: body.value.js(),
            }),
            Err(_) => unvalidated.push(name),
        }
    }

    for a in &plan.actions {
        let name = format!("action {}", plan.str(a.name));
        let args: Vec<Expr> = (0..a.params.len).map(|_| Expr::Input).collect();
        match lowering::parameters(&wrapped, a.body, &args) {
            Ok(body) => {
                let writes_js: Vec<String> = body
                    .writes
                    .iter()
                    .map(|(slot, expr)| format!("s{slot}={}", expr.js()))
                    .collect();
                let emitted_js = if writes_js.is_empty() {
                    body.value.js()
                } else {
                    writes_js.join(";")
                };
                bodies.push(BodyWitness {
                    body: name,
                    plan_code_sha256: sha256_hex(plan.code(a.body)),
                    emitted_js,
                });
            }
            Err(_) => unvalidated.push(name),
        }
    }

    LoweringWitness {
        artifact_sha256,
        build_recipe_sha256: recipe_digest.to_string(),
        bodies,
        unvalidated,
    }
}

/// Validate a build-time Stage 3 witness against the final emitted artifact bytes,
/// build recipe digest, and compiled plan. Fails closed on digest mismatch,
/// altered lowering JS, or unvalidated bodies when `fail_closed_unknown` is true.
pub fn validate_witness(
    witness: &LoweringWitness,
    plan: &exact_plan::Plan,
    final_artifact_bytes: &[u8],
    recipe_digest: &str,
    fail_closed_unknown: bool,
) -> Result<(), String> {
    let actual_artifact = sha256_hex(final_artifact_bytes);
    if witness.artifact_sha256 != actual_artifact {
        return Err(format!(
            "artifact digest mismatch: witness={} actual={actual_artifact}",
            witness.artifact_sha256
        ));
    }
    if witness.build_recipe_sha256 != recipe_digest {
        return Err(format!(
            "build recipe digest mismatch: witness={} actual={recipe_digest}",
            witness.build_recipe_sha256
        ));
    }
    if fail_closed_unknown && !witness.unvalidated.is_empty() {
        return Err(format!(
            "fail-closed unknown: unvalidated web bodies {:?}",
            witness.unvalidated
        ));
    }
    let expected = build_witness(plan, final_artifact_bytes, recipe_digest);
    if witness.bodies != expected.bodies {
        return Err(format!(
            "lowering witness mismatch against plan:\n  witness={:?}\n  expected={:?}",
            witness.bodies, expected.bodies
        ));
    }
    Ok(())
}

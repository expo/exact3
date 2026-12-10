//! Per-cohort OTA compilation planner and deterministic `exact update` codemod
//! planner (`LLP 1209.008` D1, D3).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Deployed store binary cohort pinned by its `toolchainRelease` receipt
/// (`LLP 1209.008` D1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CohortReceipt {
    pub binary_version: String,
    pub toolchain_release: String,
    pub toolchain_sha256: String,
    pub linked_surfaces: Vec<String>,
}

/// Planned per-cohort OTA bundle build targeting one pinned prebuilt toolchain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CohortBuildPlan {
    pub binary_version: String,
    pub toolchain_release: String,
    pub toolchain_sha256: String,
    pub bundle_id: String,
}

/// Named refusal for per-cohort OTA planning (`P13`, `LLP 1172.008` E14).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CohortRefusal {
    NoCohorts,
    InvalidToolchainDigest {
        binary_version: String,
        digest: String,
    },
    UnsupportedLinkedSurface {
        binary_version: String,
        surface: String,
    },
    ReleaseNotFound {
        selector: String,
    },
    WithdrawnRelease {
        selector: String,
        sequence: u64,
    },
}

/// Lifecycle status of a release row in the signed release catalog (`LLP 1242` D5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CatalogReleaseStatus {
    Active,
    Withdrawn,
}

impl CatalogReleaseStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Withdrawn => "withdrawn",
        }
    }
}

/// Content-addressed part pin inside one signed catalog row (`LLP 1242` D5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogPartPin {
    pub sha256: String,
    pub archive_bytes: u64,
}

/// One qualified release entry verified from `trust/catalog.txt` / `catalog/<sha256>.txt`
/// (`LLP 1242` D5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogReleasePin {
    pub sequence: u64,
    pub signed_at: u64,
    pub commit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub status: CatalogReleaseStatus,
    pub record_sha256: String,
    pub core_sha256: String,
    pub core_bytes: u64,
    #[serde(default)]
    pub parts: BTreeMap<String, CatalogPartPin>,
}

/// Resolve a historical qualified `(core, parts)` release from verified signed catalog
/// rows by exact 40-hex commit or SemVer version (`LLP 1242` D5, `LLP 1209.008` D1).
/// Prefers the newest matching sequence and refuses withdrawn rows unless allowed.
pub fn resolve_cohort_release<'a>(
    releases: &'a [CatalogReleasePin],
    selector: &str,
    allow_withdrawn: bool,
) -> Result<&'a CatalogReleasePin, CohortRefusal> {
    let matched = releases
        .iter()
        .filter(|row| row.commit == selector || row.version.as_deref() == Some(selector))
        .max_by_key(|row| row.sequence)
        .ok_or_else(|| CohortRefusal::ReleaseNotFound {
            selector: selector.to_string(),
        })?;
    if matched.status == CatalogReleaseStatus::Withdrawn && !allow_withdrawn {
        return Err(CohortRefusal::WithdrawnRelease {
            selector: selector.to_string(),
            sequence: matched.sequence,
        });
    }
    Ok(matched)
}

fn is_valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Plan per-cohort OTA builds (`LLP 1209.008` D1): every deployed store binary
/// cohort compiles with its receipt-pinned hash-addressed prebuilt toolchain,
/// verifying `LLP 1172.008` E14 linked-surface containment so no older runner
/// executes unknown tables silently (`P13`).
pub fn plan_per_cohort_ota(
    cohorts: &[CohortReceipt],
    candidate_surfaces: &[&str],
) -> Result<Vec<CohortBuildPlan>, CohortRefusal> {
    if cohorts.is_empty() {
        return Err(CohortRefusal::NoCohorts);
    }
    let mut plans = Vec::with_capacity(cohorts.len());
    for cohort in cohorts {
        if !is_valid_sha256(&cohort.toolchain_sha256) {
            return Err(CohortRefusal::InvalidToolchainDigest {
                binary_version: cohort.binary_version.clone(),
                digest: cohort.toolchain_sha256.clone(),
            });
        }
        let linked: BTreeSet<&str> = cohort.linked_surfaces.iter().map(String::as_str).collect();
        for surface in candidate_surfaces {
            if !linked.contains(*surface) {
                return Err(CohortRefusal::UnsupportedLinkedSurface {
                    binary_version: cohort.binary_version.clone(),
                    surface: (*surface).to_string(),
                });
            }
        }
        plans.push(CohortBuildPlan {
            binary_version: cohort.binary_version.clone(),
            toolchain_release: cohort.toolchain_release.clone(),
            toolchain_sha256: cohort.toolchain_sha256.clone(),
            bundle_id: format!(
                "ota-{}-{}",
                cohort.binary_version,
                &cohort.toolchain_sha256[..12]
            ),
        });
    }
    Ok(plans)
}

/// One deterministic mechanical edit emitted by `exact update` (`LLP 1209.008` D3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodemodEdit {
    pub file: String,
    pub description: String,
    pub updated_content: String,
}

/// One `file:line` manual migration step emitted when mechanical rewriting is
/// unsafe (`LLP 1209.008` D3, `LLP 1172.010` E14).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualStep {
    pub file: String,
    pub line: usize,
    pub reason: String,
}

/// Result of planning an additive `1.x` upgrade (`exact update`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatePlan {
    pub from_version: String,
    pub to_version: String,
    pub edits: Vec<CodemodEdit>,
    pub manual_steps: Vec<ManualStep>,
}

fn parse_semver_tuple(v: &str) -> Option<(u32, u32, u32, String)> {
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, p.to_string()),
        None => (v, String::new()),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch, pre))
}

/// Plan an additive `exact update` across `app.json` and project source files
/// (`LLP 1209.008` D3, `LLP 1172.010` E14).
pub fn plan_exact_update(
    from_version: &str,
    to_version: &str,
    manifest_json: &str,
    sources: &[(&str, &str)],
) -> Result<UpdatePlan, String> {
    let from = parse_semver_tuple(from_version)
        .ok_or_else(|| format!("invalid from_version `{from_version}`"))?;
    let to = parse_semver_tuple(to_version)
        .ok_or_else(|| format!("invalid to_version `{to_version}`"))?;
    // Allow rc.1 -> rc.2 -> final within same major, or higher minor/patch; refuse downgrades.
    let is_upgrade = if (to.0, to.1, to.2) != (from.0, from.1, from.2) {
        (to.0, to.1, to.2) > (from.0, from.1, from.2)
    } else {
        match (from.3.is_empty(), to.3.is_empty()) {
            (false, true) => true,
            (false, false) => to.3 > from.3,
            _ => false,
        }
    };
    if !is_upgrade {
        return Err(format!(
            "refused non-forward upgrade `{from_version}` -> `{to_version}`"
        ));
    }

    let mut edits = Vec::new();
    let mut manual_steps = Vec::new();
    let from_needle = format!("\"toolchainRelease\": \"{from_version}\"");
    let to_needle = format!("\"toolchainRelease\": \"{to_version}\"");
    if manifest_json.contains(&from_needle) {
        edits.push(CodemodEdit {
            file: "app.json".into(),
            description: format!("Update toolchainRelease {from_version} -> {to_version}"),
            updated_content: manifest_json.replacen(&from_needle, &to_needle, 1),
        });
    } else {
        manual_steps.push(ManualStep {
            file: "app.json".into(),
            line: 1,
            reason: format!("Set toolchainRelease to \"{to_version}\" manually"),
        });
    }

    for &(path, content) in sources {
        if content.contains("@exact/legacy-") {
            edits.push(CodemodEdit {
                file: path.into(),
                description: "Rewrite deprecated @exact/legacy-* import prefix to @exact/".into(),
                updated_content: content.replace("@exact/legacy-", "@exact/"),
            });
        }
        for (idx, line) in content.lines().enumerate() {
            if line.contains("storage.sqlite") {
                manual_steps.push(ManualStep {
                    file: path.into(),
                    line: idx + 1,
                    reason: "Project storage.sqlite via opt-in @exact/migrate-v2 (LLP 1209.008 D4)"
                        .into(),
                });
            }
        }
    }

    Ok(UpdatePlan {
        from_version: from_version.into(),
        to_version: to_version.into(),
        edits,
        manual_steps,
    })
}

#[cfg(test)]
#[path = "cohort_tests.rs"]
mod cohort_tests;

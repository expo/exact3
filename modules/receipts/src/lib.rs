//! Per-slice, per-target qualification receipts, LLP 1172.025.001 single-signer B1
//! promotion verification, and release link-map/asset scanning (LLP 1172.008 E7, E12).
#![forbid(unsafe_code)]

#[cfg(test)]
mod tests;

use exact_module_schema::support::{DeclaredSupportStatus, HostSupportTable};
use exact_module_schema::{ReceiptClass, Target};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Exact receipt identity tuple from LLP 1172.008 E7.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct QualificationKey {
    pub target_schema_digest: String,
    pub target_impl_digest: String,
    pub provider: String,
    pub capability_slice: String,
    pub target: Target,
    pub os_version: String,
    pub suite_version: String,
    pub receipt_class: ReceiptClass,
}

/// One passing or failing per-slice, per-target qualification receipt (LLP 1172.008 E7).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SliceReceipt {
    pub package_id: String,
    pub key: QualificationKey,
    pub passed: bool,
    /// Must be true: verified on a baked release-linked conformance app driven from outside the process.
    pub baked_release_driven_externally: bool,
    pub destroy_verified: bool,
    pub two_session_isolated: bool,
    pub trace_parity_passed: bool,
}

impl SliceReceipt {
    pub fn satisfies_bar(&self) -> bool {
        self.passed
            && self.baked_release_driven_externally
            && self.destroy_verified
            && self.two_session_isolated
            && self.trace_parity_passed
            && is_hex64(&self.key.target_schema_digest)
            && is_hex64(&self.key.target_impl_digest)
    }
}

/// Hourly-lane `<commit>.json` native-module receipt bundle verified under LLP 1172.025.001's
/// single pinned Ed25519 signer (no second toolchain signing key, LLP 1172.008 E7).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HourlyModuleEvidence {
    pub commit: String,
    pub record_sha256: String,
    pub single_signer_verified: bool,
    /// Live unattended receipts emitted during the hourly CI run.
    pub unattended_receipts: Vec<SliceReceipt>,
    /// Pre-verified `attended` and `peripheral-rig` attestations checked against current digests.
    pub verified_attestations: Vec<SliceReceipt>,
}

/// One cell required by the B1 promotion matrix for advancing `head.json`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RequiredSliceCell {
    pub package_id: String,
    pub provider: String,
    pub slice: String,
    pub target: Target,
    pub expected_impl_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum SliceQualificationStatus {
    Qualified { receipt_class: ReceiptClass },
    DeclaredOnly { reason: String },
    DeclaredRefusal { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromotionVerdict {
    pub admit_head_advance: bool,
    pub statuses: BTreeMap<String, SliceQualificationStatus>,
    pub failures: Vec<String>,
}

/// Verifies B1-required first-party slices against the pure source-derived `HostSupportTable`
/// and hourly `<commit>.json` evidence without mutating build outputs (LLP 1172.008 E7).
pub fn verify_b1_promotion(
    support_table: &HostSupportTable,
    required_cells: &[RequiredSliceCell],
    evidence: &HourlyModuleEvidence,
) -> PromotionVerdict {
    let mut statuses = BTreeMap::new();
    let mut failures = Vec::new();

    if !evidence.single_signer_verified || !is_hex64(&evidence.record_sha256) {
        failures.push(
            "hourly <commit>.json record is not verified under LLP 1172.025.001's single signer"
                .into(),
        );
    }

    for cell in required_cells {
        let cell_id = format!(
            "{}:{}:{}:{}",
            cell.package_id,
            cell.provider,
            cell.slice,
            cell.target.as_str()
        );
        let Some(row) =
            support_table.lookup(&cell.package_id, &cell.provider, &cell.slice, cell.target)
        else {
            failures.push(format!(
                "{cell_id}: missing from generated HostSupportTable"
            ));
            statuses.insert(
                cell_id,
                SliceQualificationStatus::DeclaredOnly {
                    reason: "missing from host-support table".into(),
                },
            );
            continue;
        };

        if let DeclaredSupportStatus::DeclaredRefusal { reason } = &row.status {
            statuses.insert(
                cell_id.clone(),
                SliceQualificationStatus::DeclaredRefusal {
                    reason: reason.clone(),
                },
            );
            failures.push(format!(
                "{cell_id}: B1-required cell is a declared refusal ({reason})"
            ));
            continue;
        }

        let pool = match row.receipt_class {
            ReceiptClass::Unattended => &evidence.unattended_receipts,
            ReceiptClass::Attended | ReceiptClass::PeripheralRig => &evidence.verified_attestations,
        };

        let matching = pool.iter().find(|r| {
            r.package_id == cell.package_id
                && r.key.provider == cell.provider
                && r.key.capability_slice == cell.slice
                && r.key.target == cell.target
                && r.key.receipt_class == row.receipt_class
                && r.key.target_schema_digest == row.target_schema_digest
                && r.key.target_impl_digest == cell.expected_impl_digest
        });

        match matching {
            Some(r) if r.satisfies_bar() => {
                statuses.insert(
                    cell_id,
                    SliceQualificationStatus::Qualified {
                        receipt_class: row.receipt_class,
                    },
                );
            }
            Some(_) => {
                let reason = "receipt failed qualification bar (requires passing baked external run, destroy(), two-session isolation, and trace parity)".to_string();
                statuses.insert(
                    cell_id.clone(),
                    SliceQualificationStatus::DeclaredOnly {
                        reason: reason.clone(),
                    },
                );
                failures.push(format!("{cell_id}: {reason}"));
            }
            None => {
                let reason = format!(
                    "missing matching {:?} receipt for schema={} impl={}",
                    row.receipt_class,
                    &row.target_schema_digest[..row.target_schema_digest.len().min(12)],
                    &cell.expected_impl_digest[..cell.expected_impl_digest.len().min(12)],
                );
                statuses.insert(
                    cell_id.clone(),
                    SliceQualificationStatus::DeclaredOnly {
                        reason: reason.clone(),
                    },
                );
                failures.push(format!("{cell_id}: {reason}"));
            }
        }
    }

    PromotionVerdict {
        admit_head_advance: failures.is_empty(),
        statuses,
        failures,
    }
}

/// Release link-map and bundle asset scanner (LLP 1172.008 E12 step 10).
/// Refuses any test double, `fixture` edge adapter, `Agent*` simulator symbol, or fixture media
/// entering a release binary or bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseLeak {
    pub kind: &'static str,
    pub item: String,
    pub fix: String,
}

const FORBIDDEN_SYMBOLS: &[(&str, &str)] = &[
    ("test-double", "exact_module_doubles"),
    ("test-double", "L0Interpreter"),
    ("test-double", "L1SessionHost"),
    ("fixture-adapter", "FixtureEdgeAdapter"),
    ("fixture-adapter", "_fixture_edge"),
    ("agent-simulator", "AgentStore"),
    ("agent-simulator", "AgentClip"),
    ("agent-simulator", "AgentAttestation"),
    ("agent-simulator", "AgentAgeRange"),
    ("agent-simulator", "AgentCalendar"),
    ("agent-simulator", "AgentContacts"),
    ("agent-simulator", "AgentLibrary"),
];

const FORBIDDEN_ASSET_PATTERNS: &[&str] = &["fixture-media/", ".fixture.", "agent-fixtures/"];

pub fn scan_release_artifacts(
    linked_symbols: &[&str],
    bundled_assets: &[&str],
) -> Result<(), Vec<ReleaseLeak>> {
    let mut leaks = Vec::new();
    let mut seen = BTreeSet::new();
    for sym in linked_symbols {
        for &(kind, needle) in FORBIDDEN_SYMBOLS {
            if sym.contains(needle) && seen.insert((kind, (*sym).to_string())) {
                leaks.push(ReleaseLeak {
                    kind,
                    item: (*sym).to_string(),
                    fix: format!(
                        "remove {needle} from release dependency graph (LLP 1172.008 E12)"
                    ),
                });
            }
        }
    }
    for asset in bundled_assets {
        for &needle in FORBIDDEN_ASSET_PATTERNS {
            if asset.contains(needle) && seen.insert(("fixture-media", (*asset).to_string())) {
                leaks.push(ReleaseLeak {
                    kind: "fixture-media",
                    item: (*asset).to_string(),
                    fix: "exclude fixture media from release bundle packaging (LLP 1172.008 E12)"
                        .into(),
                });
            }
        }
    }
    if leaks.is_empty() {
        Ok(())
    } else {
        Err(leaks)
    }
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Host-side verification mechanism recorded in wave verification receipts (LLP 1210.005 D4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HostVerificationKind {
    WebEsmRuntime,
    WebDeclaredRefusal,
    IosSimulatorSwift6Symbol,
    AndroidJavacBytecodeSymbol,
}

/// Honest physical-device hardware qualification status separate from host compiler/simulator checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PhysicalDeviceStatus {
    HostWebRuntime,
    NotApplicableDeclaredRefusal,
    PendingUsbHardware,
    VerifiedOnHardware,
}

/// One per-slice, per-target Wave verification receipt entry (LLP 1210.005 D4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaveHostVerificationEntry {
    pub package_id: String,
    pub provider: String,
    pub slice: String,
    pub target: Target,
    pub link_symbol: String,
    pub host_file: String,
    pub target_schema_digest: String,
    pub host_file_sha256: String,
    pub host_verification: HostVerificationKind,
    pub host_verified: bool,
    pub physical_device_status: PhysicalDeviceStatus,
    pub notes: String,
}

/// Structured Wave verification ledger stored under `modules/receipts/` (LLP 1210.005 D4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaveVerificationLedger {
    pub schema_version: u32,
    pub wave: String,
    pub entries: Vec<WaveHostVerificationEntry>,
}

/// Validates a `WaveVerificationLedger` against the pure source-derived `HostSupportTable`.
pub fn validate_wave_ledger(
    support_table: &HostSupportTable,
    ledger: &WaveVerificationLedger,
) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    if ledger.schema_version != 1 {
        errors.push(format!(
            "unsupported wave ledger schema_version {}",
            ledger.schema_version
        ));
    }
    if ledger.entries.is_empty() {
        errors.push("wave verification ledger must contain at least one entry".into());
    }
    let mut seen = BTreeSet::new();
    for entry in &ledger.entries {
        let cell_id = format!(
            "{}:{}:{}:{}",
            entry.package_id,
            entry.provider,
            entry.slice,
            entry.target.as_str()
        );
        if !seen.insert(cell_id.clone()) {
            errors.push(format!("{cell_id}: duplicate wave receipt entry"));
            continue;
        }
        if !is_hex64(&entry.target_schema_digest) {
            errors.push(format!("{cell_id}: invalid target_schema_digest"));
        }
        if !is_hex64(&entry.host_file_sha256) {
            errors.push(format!("{cell_id}: invalid host_file_sha256"));
        }
        if entry.link_symbol.trim().is_empty() || entry.host_file.trim().is_empty() {
            errors.push(format!("{cell_id}: link_symbol and host_file are required"));
        }
        let Some(row) = support_table.lookup(
            &entry.package_id,
            &entry.provider,
            &entry.slice,
            entry.target,
        ) else {
            errors.push(format!("{cell_id}: missing from HostSupportTable"));
            continue;
        };
        if row.target_schema_digest != entry.target_schema_digest {
            errors.push(format!(
                "{cell_id}: target_schema_digest drift (ledger={}, table={})",
                entry.target_schema_digest, row.target_schema_digest
            ));
        }
        match &row.status {
            DeclaredSupportStatus::DeclaredRefusal { .. } => {
                if entry.physical_device_status
                    != PhysicalDeviceStatus::NotApplicableDeclaredRefusal
                {
                    errors.push(format!(
                        "{cell_id}: declared refusal must record not-applicable-declared-refusal"
                    ));
                }
            }
            DeclaredSupportStatus::Supported { .. } => {
                if !entry.host_verified {
                    errors.push(format!("{cell_id}: supported cell is not host_verified"));
                }
                if matches!(entry.target, Target::Ios | Target::Android)
                    && matches!(
                        entry.physical_device_status,
                        PhysicalDeviceStatus::HostWebRuntime
                            | PhysicalDeviceStatus::NotApplicableDeclaredRefusal
                    )
                {
                    errors.push(format!(
                        "{cell_id}: mobile target cannot use web or declared-refusal device status"
                    ));
                }
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

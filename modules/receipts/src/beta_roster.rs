//! Locked 13-package Public Beta roster verification and 1.0 decentralized package
//! SHA-256 digest pinning (`LLP 1209.003` D1, D3).

use crate::{HourlyModuleEvidence, SliceReceipt};
use exact_module_schema::support::{DeclaredSupportStatus, HostSupportTable};
use exact_module_schema::{ReceiptClass, Target};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Web target qualification requirement for a locked Beta package (`LLP 1209.003` D1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WebPolicy {
    /// Must pass an E7 qualification receipt on Web.
    E7Receipt,
    /// Must declare an explicit schema-level refusal on Web.
    SchemaDeclaredRefusal,
}

/// One row of the locked 13-package Public Beta roster (`LLP 1209.003` D1, amending `LLP 1207` D5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BetaPackageSpec {
    pub package_id: &'static str,
    pub receipt_class: ReceiptClass,
    pub web_policy: WebPolicy,
}

/// The exact 13 consumer-derived Beta packages (6 `Attended`, 7 `Unattended`).
pub const BETA_ROSTER: [BetaPackageSpec; 13] = [
    BetaPackageSpec {
        package_id: "@exact/auth-session",
        receipt_class: ReceiptClass::Attended,
        web_policy: WebPolicy::E7Receipt,
    },
    BetaPackageSpec {
        package_id: "@exact/oauth",
        receipt_class: ReceiptClass::Attended,
        web_policy: WebPolicy::E7Receipt,
    },
    BetaPackageSpec {
        package_id: "@exact/sign-in",
        receipt_class: ReceiptClass::Attended,
        web_policy: WebPolicy::E7Receipt,
    },
    BetaPackageSpec {
        package_id: "@exact/local-auth",
        receipt_class: ReceiptClass::Attended,
        web_policy: WebPolicy::SchemaDeclaredRefusal,
    },
    BetaPackageSpec {
        package_id: "@exact/local-server",
        receipt_class: ReceiptClass::Unattended,
        web_policy: WebPolicy::SchemaDeclaredRefusal,
    },
    BetaPackageSpec {
        package_id: "@exact/notifications",
        receipt_class: ReceiptClass::Unattended,
        web_policy: WebPolicy::E7Receipt,
    },
    BetaPackageSpec {
        package_id: "@exact/background",
        receipt_class: ReceiptClass::Unattended,
        web_policy: WebPolicy::SchemaDeclaredRefusal,
    },
    BetaPackageSpec {
        package_id: "@exact/webview",
        receipt_class: ReceiptClass::Unattended,
        web_policy: WebPolicy::E7Receipt,
    },
    BetaPackageSpec {
        package_id: "@exact/media",
        receipt_class: ReceiptClass::Attended,
        web_policy: WebPolicy::E7Receipt,
    },
    BetaPackageSpec {
        package_id: "@exact/photos",
        receipt_class: ReceiptClass::Attended,
        web_policy: WebPolicy::E7Receipt,
    },
    BetaPackageSpec {
        package_id: "@exact/clipboard",
        receipt_class: ReceiptClass::Unattended,
        web_policy: WebPolicy::E7Receipt,
    },
    BetaPackageSpec {
        package_id: "@exact/keyboard",
        receipt_class: ReceiptClass::Unattended,
        web_policy: WebPolicy::E7Receipt,
    },
    BetaPackageSpec {
        package_id: "@exact/device",
        receipt_class: ReceiptClass::Unattended,
        web_policy: WebPolicy::E7Receipt,
    },
];

/// Verdict of checking the Beta roster against declared support and E7 receipts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BetaRosterVerdict {
    pub qualified: bool,
    pub missing_packages: Vec<String>,
    pub unwaived_extra_packages: Vec<String>,
    pub failures: Vec<String>,
}

/// Verifies that `shipped_packages` matches `BETA_ROSTER` (refusing unwaived scope creep)
/// and that every Beta package passes E7 receipts on iOS & Android and obeys `web_policy` on Web.
pub fn verify_beta_roster(
    shipped_packages: &[&str],
    support_table: &HostSupportTable,
    evidence: &HourlyModuleEvidence,
) -> BetaRosterVerdict {
    let locked: BTreeSet<&str> = BETA_ROSTER.iter().map(|p| p.package_id).collect();
    let shipped: BTreeSet<&str> = shipped_packages.iter().copied().collect();
    let missing_packages: Vec<String> = locked
        .difference(&shipped)
        .map(|s| (*s).to_string())
        .collect();
    let unwaived_extra_packages: Vec<String> = shipped
        .difference(&locked)
        .map(|s| (*s).to_string())
        .collect();
    let mut failures = Vec::new();
    if !evidence.single_signer_verified {
        failures.push("hourly module evidence failed single-signer verification".into());
    }
    for spec in &BETA_ROSTER {
        for target in [Target::Ios, Target::Android, Target::Web] {
            let matching_rows: Vec<_> = support_table
                .rows
                .iter()
                .filter(|r| r.package_id == spec.package_id && r.target == target)
                .collect();
            if matching_rows.is_empty() {
                failures.push(format!(
                    "{} missing support row for {}",
                    spec.package_id,
                    target.as_str()
                ));
                continue;
            }
            if target == Target::Web && spec.web_policy == WebPolicy::SchemaDeclaredRefusal {
                let all_refused = matching_rows
                    .iter()
                    .all(|r| matches!(r.status, DeclaredSupportStatus::DeclaredRefusal { .. }));
                if !all_refused {
                    failures.push(format!(
                        "{} must declare a schema-level Web refusal (LLP 1209.003 D1)",
                        spec.package_id
                    ));
                }
                continue;
            }
            let has_receipt = |r: &SliceReceipt| {
                r.package_id == spec.package_id && r.key.target == target && r.satisfies_bar()
            };
            let ok = evidence.unattended_receipts.iter().any(has_receipt)
                || evidence.verified_attestations.iter().any(has_receipt);
            if !ok {
                failures.push(format!(
                    "{} lacks a passing E7 qualification receipt on {}",
                    spec.package_id,
                    target.as_str()
                ));
            }
        }
    }
    let qualified =
        missing_packages.is_empty() && unwaived_extra_packages.is_empty() && failures.is_empty();
    BetaRosterVerdict {
        qualified,
        missing_packages,
        unwaived_extra_packages,
        failures,
    }
}

/// Decentralized external package pin (`LLP 1209.003` D3): mandatory app-pinned SHA-256
/// digest plus optional additive publisher signature.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalPackagePin {
    pub package_id: String,
    pub source_registry: String,
    pub pinned_sha256: String,
    pub publisher_signature: Option<String>,
}

/// Enforces mandatory app-pinned SHA-256 digest matching fail-closed at build time (`LLP 1209.003` D3).
pub fn verify_decentralized_digest_pin(
    pin: &ExternalPackagePin,
    actual_sha256: &str,
) -> Result<(), String> {
    if pin.pinned_sha256.len() != 64
        || !pin
            .pinned_sha256
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(format!(
            "{}: pinned_sha256 must be 64 lowercase hex characters",
            pin.package_id
        ));
    }
    if pin.pinned_sha256 != actual_sha256 {
        return Err(format!(
            "{}: digest mismatch (pinned {}, got {actual_sha256})",
            pin.package_id, pin.pinned_sha256
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "beta_roster_tests.rs"]
mod beta_roster_tests;

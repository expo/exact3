use super::*;
use crate::QualificationKey;
use exact_module_schema::support::SupportRow;

fn hex64(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

fn full_support_and_evidence() -> (HostSupportTable, HourlyModuleEvidence) {
    let mut rows = Vec::new();
    let mut unattended = Vec::new();
    let mut attended = Vec::new();
    for spec in &BETA_ROSTER {
        for target in [Target::Ios, Target::Android, Target::Web] {
            let status =
                if target == Target::Web && spec.web_policy == WebPolicy::SchemaDeclaredRefusal {
                    DeclaredSupportStatus::DeclaredRefusal {
                        reason: "schema-declared refusal".into(),
                    }
                } else {
                    DeclaredSupportStatus::Supported {
                        binding: "native".into(),
                    }
                };
            rows.push(SupportRow {
                package_id: spec.package_id.into(),
                provider: "default".into(),
                slice: "core".into(),
                target,
                min_os: None,
                status: status.clone(),
                predicates: vec![],
                receipt_class: spec.receipt_class,
                target_schema_digest: hex64('a'),
            });
            if matches!(status, DeclaredSupportStatus::Supported { .. }) {
                let receipt = SliceReceipt {
                    package_id: spec.package_id.into(),
                    key: QualificationKey {
                        target_schema_digest: hex64('a'),
                        target_impl_digest: hex64('b'),
                        provider: "default".into(),
                        capability_slice: "core".into(),
                        target,
                        os_version: "18.0".into(),
                        suite_version: "1".into(),
                        receipt_class: spec.receipt_class,
                    },
                    passed: true,
                    baked_release_driven_externally: true,
                    destroy_verified: true,
                    two_session_isolated: true,
                    trace_parity_passed: true,
                };
                match spec.receipt_class {
                    ReceiptClass::Unattended => unattended.push(receipt),
                    ReceiptClass::Attended | ReceiptClass::PeripheralRig => attended.push(receipt),
                }
            }
        }
    }
    (
        HostSupportTable { rows },
        HourlyModuleEvidence {
            commit: hex64('c'),
            record_sha256: hex64('d'),
            single_signer_verified: true,
            unattended_receipts: unattended,
            verified_attestations: attended,
        },
    )
}

#[test]
fn locked_13_package_beta_roster_passes_with_six_attended_and_seven_unattended() {
    assert_eq!(BETA_ROSTER.len(), 13);
    assert_eq!(
        BETA_ROSTER
            .iter()
            .filter(|p| p.receipt_class == ReceiptClass::Attended)
            .count(),
        6
    );
    assert_eq!(
        BETA_ROSTER
            .iter()
            .filter(|p| p.receipt_class == ReceiptClass::Unattended)
            .count(),
        7
    );
    let (table, evidence) = full_support_and_evidence();
    let shipped: Vec<&str> = BETA_ROSTER.iter().map(|p| p.package_id).collect();
    let verdict = verify_beta_roster(&shipped, &table, &evidence);
    assert!(
        verdict.qualified,
        "unexpected failures: {:?}",
        verdict.failures
    );
}

#[test]
fn seeded_unwaived_extra_package_or_missing_web_refusal_is_refused() {
    let (mut table, evidence) = full_support_and_evidence();
    let mut shipped: Vec<&str> = BETA_ROSTER.iter().map(|p| p.package_id).collect();
    shipped.push("@exact/purchases");
    let extra = verify_beta_roster(&shipped, &table, &evidence);
    assert!(!extra.qualified);
    assert_eq!(
        extra.unwaived_extra_packages,
        vec!["@exact/purchases".to_string()]
    );

    // Seeded: remove @exact/background's schema-declared Web refusal.
    for row in &mut table.rows {
        if row.package_id == "@exact/background" && row.target == Target::Web {
            row.status = DeclaredSupportStatus::Supported {
                binding: "web".into(),
            };
        }
    }
    let clean_shipped: Vec<&str> = BETA_ROSTER.iter().map(|p| p.package_id).collect();
    let bad = verify_beta_roster(&clean_shipped, &table, &evidence);
    assert!(!bad.qualified);
    assert!(bad
        .failures
        .iter()
        .any(|f| f.contains("@exact/background") && f.contains("Web refusal")));
}

#[test]
fn seeded_decentralized_digest_pin_refuses_tampered_or_malformed_sha256() {
    let pin = ExternalPackagePin {
        package_id: "acme-map-view".into(),
        source_registry: "npm".into(),
        pinned_sha256: hex64('a'),
        publisher_signature: None,
    };
    assert!(verify_decentralized_digest_pin(&pin, &hex64('a')).is_ok());
    assert!(verify_decentralized_digest_pin(&pin, &hex64('b')).is_err());
    let bad_pin = ExternalPackagePin {
        pinned_sha256: "not-a-sha256".into(),
        ..pin
    };
    assert!(verify_decentralized_digest_pin(&bad_pin, "not-a-sha256").is_err());
}

use crate::*;
use exact_module_schema::digest::target_schema_digest;
use exact_module_schema::support::HostSupportTable;
use exact_module_schema::*;

fn sample_schema() -> ModuleSchema {
    ModuleSchema {
        package_id: "@exact/demo".into(),
        kind: ModuleKind::FirstParty,
        version: "0.1.0".into(),
        doc: "Receipt test schema.".into(),
        allowed_profiles: vec![],
        coordinators: vec![],
        shapes: vec![],
        enums: vec![],
        slices: vec![SliceDecl {
            name: "core".into(),
            link_unit: "demo_core".into(),
            shared_rust_core: None,
            host_services: vec![],
            grants: vec![],
            contributions: vec![],
            required_config_keys: vec![],
            doc: "".into(),
        }],
        providers: vec![ProviderDecl {
            name: "default".into(),
            default_for_targets: vec![Target::Ios, Target::Android],
            targets: Target::ALL
                .into_iter()
                .map(|t| TargetSupport {
                    target: t,
                    supported: matches!(t, Target::Ios | Target::Android),
                    min_os: Some("16.0".into()),
                    refusal_reason: (!matches!(t, Target::Ios | Target::Android))
                        .then(|| "excluded".into()),
                    binding: matches!(t, Target::Ios | Target::Android)
                        .then(|| format!("impl_{}", t.as_str())),
                    predicates: vec![],
                    receipt_class: if t == Target::Android {
                        ReceiptClass::Attended
                    } else {
                        ReceiptClass::Unattended
                    },
                })
                .collect(),
            contributions: vec![],
            required_config_keys: vec![],
        }],
        operations: vec![],
        published_values: vec![],
        streams: vec![],
        views: vec![],
        activation_roots: vec![],
    }
}

#[test]
fn b1_promotion_verifies_unattended_and_attended_digests_without_mutating_support_table() {
    let mut schema = sample_schema();
    let table_before = HostSupportTable::generate(&[&schema]).unwrap();
    let ios_digest = target_schema_digest(&schema, "default", "core", Target::Ios).unwrap();
    let android_digest = target_schema_digest(&schema, "default", "core", Target::Android).unwrap();
    let impl_ios = "a".repeat(64);
    let impl_android = "b".repeat(64);

    let required = vec![
        RequiredSliceCell {
            package_id: "@exact/demo".into(),
            provider: "default".into(),
            slice: "core".into(),
            target: Target::Ios,
            expected_impl_digest: impl_ios.clone(),
        },
        RequiredSliceCell {
            package_id: "@exact/demo".into(),
            provider: "default".into(),
            slice: "core".into(),
            target: Target::Android,
            expected_impl_digest: impl_android.clone(),
        },
    ];

    let evidence = HourlyModuleEvidence {
        commit: "12345678".into(),
        record_sha256: "c".repeat(64),
        single_signer_verified: true,
        unattended_receipts: vec![SliceReceipt {
            package_id: "@exact/demo".into(),
            key: QualificationKey {
                target_schema_digest: ios_digest.clone(),
                target_impl_digest: impl_ios.clone(),
                provider: "default".into(),
                capability_slice: "core".into(),
                target: Target::Ios,
                os_version: "26.0".into(),
                suite_version: "1".into(),
                receipt_class: ReceiptClass::Unattended,
            },
            passed: true,
            baked_release_driven_externally: true,
            destroy_verified: true,
            two_session_isolated: true,
            trace_parity_passed: true,
        }],
        verified_attestations: vec![SliceReceipt {
            package_id: "@exact/demo".into(),
            key: QualificationKey {
                target_schema_digest: android_digest,
                target_impl_digest: impl_android,
                provider: "default".into(),
                capability_slice: "core".into(),
                target: Target::Android,
                os_version: "15".into(),
                suite_version: "1".into(),
                receipt_class: ReceiptClass::Attended,
            },
            passed: true,
            baked_release_driven_externally: true,
            destroy_verified: true,
            two_session_isolated: true,
            trace_parity_passed: true,
        }],
    };

    let verdict = verify_b1_promotion(&table_before, &required, &evidence);
    assert!(verdict.admit_head_advance, "{verdict:?}");

    // Mutate Android binding: iOS receipt MUST remain valid while Android attestation goes stale!
    schema.providers[0]
        .targets
        .iter_mut()
        .find(|t| t.target == Target::Android)
        .unwrap()
        .binding = Some("impl_android_v2".into());
    let table_after = HostSupportTable::generate(&[&schema]).unwrap();
    let verdict_after = verify_b1_promotion(&table_after, &required, &evidence);
    assert!(!verdict_after.admit_head_advance);
    assert!(matches!(
        verdict_after.statuses["@exact/demo:default:core:ios"],
        SliceQualificationStatus::Qualified { .. }
    ));
    assert!(matches!(
        verdict_after.statuses["@exact/demo:default:core:android"],
        SliceQualificationStatus::DeclaredOnly { .. }
    ));
}

#[test]
fn seeded_unverified_signer_or_non_baked_receipt_holds_head_promotion() {
    let schema = sample_schema();
    let table = HostSupportTable::generate(&[&schema]).unwrap();
    let ios_digest = target_schema_digest(&schema, "default", "core", Target::Ios).unwrap();
    let impl_ios = "a".repeat(64);
    let required = vec![RequiredSliceCell {
        package_id: "@exact/demo".into(),
        provider: "default".into(),
        slice: "core".into(),
        target: Target::Ios,
        expected_impl_digest: impl_ios.clone(),
    }];

    // Seed: receipt was NOT from a baked release-linked externally driven conformance app.
    let bad_evidence = HourlyModuleEvidence {
        commit: "12345678".into(),
        record_sha256: "c".repeat(64),
        single_signer_verified: true,
        unattended_receipts: vec![SliceReceipt {
            package_id: "@exact/demo".into(),
            key: QualificationKey {
                target_schema_digest: ios_digest,
                target_impl_digest: impl_ios,
                provider: "default".into(),
                capability_slice: "core".into(),
                target: Target::Ios,
                os_version: "26.0".into(),
                suite_version: "1".into(),
                receipt_class: ReceiptClass::Unattended,
            },
            passed: true,
            baked_release_driven_externally: false,
            destroy_verified: true,
            two_session_isolated: true,
            trace_parity_passed: true,
        }],
        verified_attestations: vec![],
    };
    let verdict = verify_b1_promotion(&table, &required, &bad_evidence);
    assert!(!verdict.admit_head_advance);
}

#[test]
fn seeded_release_link_map_scanner_rejects_doubles_fixtures_agent_types_and_fixture_media() {
    let clean_syms = ["_exact_media_audio_start", "_exact_door_admit"];
    let clean_assets = ["Assets.car", "PrivacyInfo.xcprivacy"];
    assert!(scan_release_artifacts(&clean_syms, &clean_assets).is_ok());

    let leaky_syms = [
        "_exact_media_audio_start",
        "_exact_module_doubles_l1_step",
        "_ExactPkg_AgentStore_purchase",
        "_MediaCapture_FixtureEdgeAdapter_frame",
    ];
    let leaky_assets = ["Assets.car", "fixture-media/test-clip.mp4"];
    let leaks = scan_release_artifacts(&leaky_syms, &leaky_assets).unwrap_err();
    let kinds: BTreeSet<&str> = leaks.iter().map(|l| l.kind).collect();
    assert!(kinds.contains("test-double"));
    assert!(kinds.contains("agent-simulator"));
    assert!(kinds.contains("fixture-adapter"));
    assert!(kinds.contains("fixture-media"));
}

#[test]
fn seeded_wave_ledger_rejects_digest_drift_and_dishonest_device_status() {
    let schema = sample_schema();
    let table = HostSupportTable::generate(&[&schema]).unwrap();
    let ios_digest = target_schema_digest(&schema, "default", "core", Target::Ios).unwrap();
    let web_digest = target_schema_digest(&schema, "default", "core", Target::Web).unwrap();

    let valid = WaveVerificationLedger {
        schema_version: 1,
        wave: "wave-a".into(),
        entries: vec![
            WaveHostVerificationEntry {
                package_id: "@exact/demo".into(),
                provider: "default".into(),
                slice: "core".into(),
                target: Target::Ios,
                link_symbol: "demo_core".into(),
                host_file: "modules/packages/demo/ios/DemoModule.swift".into(),
                target_schema_digest: ios_digest.clone(),
                host_file_sha256: "a".repeat(64),
                host_verification: HostVerificationKind::IosSimulatorSwift6Symbol,
                host_verified: true,
                physical_device_status: PhysicalDeviceStatus::PendingUsbHardware,
                notes: "Compiled with swiftc -swift-version 6 against iPhoneSimulator SDK.".into(),
            },
            WaveHostVerificationEntry {
                package_id: "@exact/demo".into(),
                provider: "default".into(),
                slice: "core".into(),
                target: Target::Web,
                link_symbol: "demo_core".into(),
                host_file: "modules/packages/demo/web/index.mjs".into(),
                target_schema_digest: web_digest,
                host_file_sha256: "b".repeat(64),
                host_verification: HostVerificationKind::WebDeclaredRefusal,
                host_verified: true,
                physical_device_status: PhysicalDeviceStatus::NotApplicableDeclaredRefusal,
                notes: "Declared refusal verified.".into(),
            },
        ],
    };
    validate_wave_ledger(&table, &valid).unwrap();

    // Seed 1: schema digest drift fails closed.
    let mut drifted = valid.clone();
    drifted.entries[0].target_schema_digest = "f".repeat(64);
    assert!(validate_wave_ledger(&table, &drifted).is_err());

    // Seed 2: mobile target claiming host-web-runtime fails closed.
    let mut dishonest = valid;
    dishonest.entries[0].physical_device_status = PhysicalDeviceStatus::HostWebRuntime;
    assert!(validate_wave_ledger(&table, &dishonest).is_err());
}

#[test]
fn wave_b_verification_ledger_json_parses_and_covers_all_42_cells() {
    let raw = include_str!("../wave-b-verification.json");
    let ledger: WaveVerificationLedger =
        serde_json::from_str(raw).expect("wave-b-verification.json must deserialize");
    assert_eq!(ledger.schema_version, 1);
    assert_eq!(ledger.wave, "wave-b");
    assert_eq!(
        ledger.entries.len(),
        42,
        "Wave B has 14 slices across Web, iOS, and Android (42 cells)"
    );
    let mut unique = BTreeSet::new();
    for entry in &ledger.entries {
        assert!(is_hex64(&entry.target_schema_digest));
        assert!(is_hex64(&entry.host_file_sha256));
        assert!(entry.host_verified);
        assert!(unique.insert((entry.package_id.clone(), entry.slice.clone(), entry.target)));
        if matches!(entry.target, Target::Ios | Target::Android) {
            assert_eq!(
                entry.physical_device_status,
                PhysicalDeviceStatus::PendingUsbHardware
            );
        }
    }
}

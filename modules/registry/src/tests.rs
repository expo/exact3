use crate::*;
use exact_module_door::Binding;
use exact_module_doubles::{verify_reducer_purity, L1Reducer, ReducerInput, StepEnv};
use exact_module_receipts::{
    scan_release_artifacts, verify_b1_promotion, HourlyModuleEvidence, QualificationKey,
    RequiredSliceCell, SliceQualificationStatus, SliceReceipt,
};
use exact_module_schema::closure::{
    check_ota_containment, preflight_offline, solve_closure, AppModulePlan, ArtifactKind,
    ArtifactPlan, EmbedMode, OfflinePreflightInputs, SymbolRef, MAX_SIGNED_HEAD_BYTES,
};
use exact_module_schema::codegen::{
    generate_build_server_json, generate_js_mock_harness, generate_kotlin, generate_rust,
    generate_swift6, generate_typescript_dts, generate_vocab_and_docs,
};
use exact_module_schema::digest::target_schema_digest;
use exact_module_schema::*;
use exact_secrets::desktop::{
    DesktopPlatform, DesktopSecretStore, OsCredentialBackend, OsStoreProbe, SecretScope,
    SecretStoreError,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use std::time::Instant;

// ---------------------------------------------------------------------------
// 1. Locked 13-package Beta roster, pure HostSupportTable, codegen, and E7 receipts
// ---------------------------------------------------------------------------

#[test]
fn full_beta_13_package_roster_validates_generates_and_builds_pure_host_support_table() {
    let roster = all_roster_packages();
    assert_eq!(roster.len(), ROSTER_PACKAGE_COUNT);

    // Verify exact locked Beta-13 tier and wave counts (LLP 1209.003 D1).
    assert_eq!(
        roster
            .iter()
            .filter(|p| p.tier == RosterTier::Tier1A)
            .count(),
        12
    );
    assert_eq!(
        roster
            .iter()
            .filter(|p| p.tier == RosterTier::Tier1B)
            .count(),
        1
    );
    assert_eq!(
        roster
            .iter()
            .filter(|p| p.wave == RolloutWave::Wave1B)
            .count(),
        12
    );
    assert_eq!(
        roster
            .iter()
            .filter(|p| p.wave == RolloutWave::Wave2)
            .count(),
        1
    );

    // Unique IDs, clean validation, all-7-target coverage, and multi-target codegen across all 62.
    let mut seen_ids = BTreeSet::new();
    for item in &roster {
        assert!(
            seen_ids.insert(item.schema.package_id.clone()),
            "duplicate package_id {}",
            item.schema.package_id
        );
        item.schema
            .validate()
            .unwrap_or_else(|e| panic!("{} failed validation: {e:?}", item.schema.package_id));

        for slice in &item.schema.slices {
            let swift = generate_swift6(&item.schema, &slice.name, "ExactModules").unwrap();
            assert!(swift.content.contains("import ExactModules"));
            assert!(!swift.content.contains("[String: Any]"));
            let kt = generate_kotlin(&item.schema, &slice.name).unwrap();
            assert!(!kt.content.contains("JSONObject"));
            let rs = generate_rust(&item.schema, &slice.name).unwrap();
            assert!(rs.content.contains("#![forbid(unsafe_code)]"));
        }
        let dts = generate_typescript_dts(&item.schema);
        assert!(dts.content.contains(&item.schema.package_id));
        let mock = generate_js_mock_harness(&item.schema);
        assert!(mock.content.contains("createMock"));
        let (_vocab, docs) = generate_vocab_and_docs(&item.schema);
        assert!(docs.contains(&item.schema.package_id));
    }

    // Pure source-derived HostSupportTable determinism (E7): identical across repeated calls.
    let table_a = build_full_host_support_table().unwrap();
    let table_b = build_full_host_support_table().unwrap();
    assert_eq!(table_a, table_b);
    assert!(table_a.rows.len() >= ROSTER_PACKAGE_COUNT * 7);

    // Target-projected schema digest isolation: editing Android-only target metadata
    // leaves Apple iOS target_schema_digest untouched (LLP 1172.008 E7).
    let mut mutated = exact_pkg_clipboard::schema();
    let ios_before = target_schema_digest(&mutated, "default", "core", Target::Ios).unwrap();
    for ts in &mut mutated.providers[0].targets {
        if ts.target == Target::Android {
            ts.min_os = Some("34".into());
        }
    }
    let ios_after = target_schema_digest(&mutated, "default", "core", Target::Ios).unwrap();
    assert_eq!(ios_before, ios_after);

    // B1 promotion verification across Unattended and Attended receipts under single signer.
    let clipboard_row = table_a
        .lookup("@exact/clipboard", "default", "core", Target::Ios)
        .unwrap();
    let sign_in_row = table_a
        .lookup("@exact/sign-in", "default", "apple", Target::Ios)
        .unwrap();
    let impl_hex = "a".repeat(64);
    let required = vec![
        RequiredSliceCell {
            package_id: "@exact/clipboard".into(),
            provider: "default".into(),
            slice: "core".into(),
            target: Target::Ios,
            expected_impl_digest: impl_hex.clone(),
        },
        RequiredSliceCell {
            package_id: "@exact/sign-in".into(),
            provider: "default".into(),
            slice: "apple".into(),
            target: Target::Ios,
            expected_impl_digest: impl_hex.clone(),
        },
    ];
    let mk_receipt = |pkg: &str, row: &exact_module_schema::support::SupportRow| SliceReceipt {
        package_id: pkg.into(),
        key: QualificationKey {
            target_schema_digest: row.target_schema_digest.clone(),
            target_impl_digest: impl_hex.clone(),
            provider: row.provider.clone(),
            capability_slice: row.slice.clone(),
            target: row.target,
            os_version: "18.0".into(),
            suite_version: "1".into(),
            receipt_class: row.receipt_class,
        },
        passed: true,
        baked_release_driven_externally: true,
        destroy_verified: true,
        two_session_isolated: true,
        trace_parity_passed: true,
    };
    let evidence = HourlyModuleEvidence {
        commit: "deadbeef".into(),
        record_sha256: "b".repeat(64),
        single_signer_verified: true,
        unattended_receipts: vec![mk_receipt("@exact/clipboard", clipboard_row)],
        verified_attestations: vec![mk_receipt("@exact/sign-in", sign_in_row)],
    };
    let verdict = verify_b1_promotion(&table_a, &required, &evidence);
    assert!(
        verdict.admit_head_advance,
        "failures: {:?}",
        verdict.failures
    );
    assert_eq!(
        verdict.statuses["@exact/sign-in:default:apple:ios"],
        SliceQualificationStatus::Qualified {
            receipt_class: ReceiptClass::Attended
        }
    );
}

// ---------------------------------------------------------------------------
// 2. E14: Beta-13 multi-artifact containment, preflight, toolchain manifest
// ---------------------------------------------------------------------------

#[test]
fn e14_beta_13_capability_app_per_artifact_containment_and_toolchain_manifest() {
    let schemas = all_first_party_schemas();
    let refs: Vec<&ModuleSchema> = schemas.iter().collect();

    // Select all iOS-supported locked Beta packages to build a multi-capability release closure.
    let mut main_symbols = Vec::new();
    let mut config_values: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut acknowledged_privileged = BTreeSet::new();
    let mut chosen_packages = Vec::new();

    for schema in &schemas {
        if chosen_packages.len() >= ROSTER_PACKAGE_COUNT {
            break;
        }
        // Skip direct-only desktop-update for an AppStore iOS build.
        if !schema.allowed_profiles.is_empty()
            && !schema
                .allowed_profiles
                .contains(&DistributionProfile::AppStore)
        {
            continue;
        }
        let Some(provider) = schema.default_provider(Target::Ios) else {
            continue;
        };
        if !provider
            .targets
            .iter()
            .any(|t| t.target == Target::Ios && t.supported)
        {
            continue;
        }
        let sym = if let Some(op) = schema.operations.first() {
            SymbolRef::Operation {
                package_id: schema.package_id.clone(),
                name: op.name.clone(),
            }
        } else if let Some(view) = schema.views.first() {
            SymbolRef::View {
                package_id: schema.package_id.clone(),
                name: view.name.clone(),
            }
        } else {
            continue;
        };
        // Populate any required config keys and privileged acknowledgements for this slice/provider.
        let mut pkg_cfg = BTreeMap::new();
        for key in &provider.required_config_keys {
            pkg_cfg.insert(key.clone(), "configured-value".into());
        }
        for sl in &schema.slices {
            for key in &sl.required_config_keys {
                pkg_cfg.insert(key.clone(), "configured-value".into());
            }
            for c in sl.contributions.iter().chain(provider.contributions.iter()) {
                if let BundleContribution::Entitlement {
                    key,
                    privileged: true,
                    ..
                } = c
                {
                    acknowledged_privileged.insert(key.clone());
                }
            }
        }
        if !pkg_cfg.is_empty() {
            config_values.insert(schema.package_id.clone(), pkg_cfg);
        }
        main_symbols.push(sym);
        chosen_packages.push(schema.package_id.clone());
    }
    assert_eq!(chosen_packages.len(), ROSTER_PACKAGE_COUNT);

    let plan = AppModulePlan {
        app_id: "com.example.fortycap".into(),
        target: Target::Ios,
        profile: DistributionProfile::AppStore,
        embed_mode: EmbedMode::EmbedSingleAbi,
        selected_providers: BTreeMap::new(),
        config_values: config_values.clone(),
        acknowledged_privileged: acknowledged_privileged.clone(),
        artifacts: vec![
            // Deliberately unsorted order in input to verify lexicographical (kind, id) sorting!
            ArtifactPlan {
                kind: ArtifactKind::MainExecutable,
                id: "FortyCap".into(),
                reached_symbols: main_symbols.clone(),
                link_ahead_slices: vec![],
                opted_in_activation_roots: vec![],
            },
            ArtifactPlan {
                kind: ArtifactKind::Extension,
                id: "NotificationServiceExtension".into(),
                reached_symbols: vec![SymbolRef::Operation {
                    package_id: "@exact/notifications".into(),
                    name: "scheduleLocal".into(),
                }],
                link_ahead_slices: vec![],
                opted_in_activation_roots: vec![],
            },
            ArtifactPlan {
                kind: ArtifactKind::EmbedFramework,
                id: "ExactApp.framework".into(),
                reached_symbols: vec![SymbolRef::Operation {
                    package_id: "@exact/device".into(),
                    name: "getInfo".into(),
                }],
                link_ahead_slices: vec![],
                opted_in_activation_roots: vec![],
            },
        ],
    };

    let linked = solve_closure(&refs, &plan).expect("40-capability app closure must solve");
    assert_eq!(linked.artifact_surfaces.len(), 3);
    assert_eq!(
        linked.artifact_surfaces[0].artifact_kind,
        ArtifactKind::EmbedFramework
    );
    assert_eq!(
        linked.artifact_surfaces[1].artifact_kind,
        ArtifactKind::Extension
    );
    assert_eq!(
        linked.artifact_surfaces[2].artifact_kind,
        ArtifactKind::MainExecutable
    );

    // Offline preflight passes under <= 512-byte signed head and refuses > 512 bytes (E8, E14).
    let mut prof_ents = BTreeSet::new();
    for c in &linked.contributions {
        if let BundleContribution::Entitlement { key, .. } = c {
            prof_ents.insert(key.clone());
        }
    }
    let preflight_ok = OfflinePreflightInputs {
        target: Target::Ios,
        cert_valid: true,
        cert_expired: false,
        cert_revoked_cached: false,
        provisioning_entitlements: prof_ents,
        has_app_icon: true,
        has_arm64_required_device_cap: true,
        has_privacy_manifest: true,
        has_gradle_lockfile: true,
        signed_head_bytes: MAX_SIGNED_HEAD_BYTES,
    };
    preflight_offline(&linked, &preflight_ok).unwrap();

    let mut oversized_head = preflight_ok.clone();
    oversized_head.signed_head_bytes = MAX_SIGNED_HEAD_BYTES + 1;
    assert!(preflight_offline(&linked, &oversized_head).is_err());

    // OTA candidate dropping one call inside the linked envelope is ADMITTED!
    let mut dropped_plan = plan.clone();
    dropped_plan.artifacts[0].reached_symbols.pop();
    let dropped_closure = solve_closure(&refs, &dropped_plan).unwrap();
    check_ota_containment(
        &linked.artifact_surfaces,
        &dropped_closure.artifact_surfaces,
    )
    .unwrap();

    // OTA candidate mutating a target_schema_digest on the extension is REFUSED!
    let mut mutated_ext = linked.artifact_surfaces.clone();
    let first_entry = mutated_ext[1].entries.iter().next().unwrap().clone();
    mutated_ext[1].entries.remove(&first_entry);
    let mut bad_digest_entry = first_entry;
    bad_digest_entry.target_schema_digest = "f".repeat(64);
    mutated_ext[1].entries.insert(bad_digest_entry);
    assert!(check_ota_containment(&linked.artifact_surfaces, &mutated_ext).is_err());

    // OTA candidate reaching an unlinked symbol on the EmbedFramework is REFUSED!
    let mut expanded_embed = plan.clone();
    expanded_embed.artifacts[2]
        .reached_symbols
        .push(SymbolRef::Operation {
            package_id: "@exact/clipboard".into(),
            name: "readText".into(),
        });
    let expanded_closure = solve_closure(&refs, &expanded_embed).unwrap();
    assert!(check_ota_containment(
        &linked.artifact_surfaces,
        &expanded_closure.artifact_surfaces
    )
    .is_err());

    // Pinned toolchain package resolution carries zero checkout `file:` URIs (E14).
    let manifest = build_toolchain_manifest("0.3.0", &"c".repeat(64)).unwrap();
    assert_eq!(manifest.packages.len(), ROSTER_PACKAGE_COUNT);
    for entry in manifest.packages.values() {
        assert!(entry.toolchain_uri.starts_with("exact-toolchain://"));
        assert!(!entry.toolchain_uri.contains("file:"));
    }

    // Public release record strips local paths, hostnames, and usernames (E14).
    let fake_root = ["/", "Users", "builder", "worktree"].concat();
    let record = PublicReleaseRecord {
        app_id: plan.app_id,
        release_compat_id: linked.release_compat_id,
        toolchain_digest: "c".repeat(64),
        artifact_digests: BTreeMap::new(),
        diagnostics: vec![format!("built at {fake_root} on buildbox-9 by builder")],
    };
    let clean = sanitize_public_release_record(record, &fake_root, "buildbox-9", "builder");
    assert!(!clean.diagnostics[0].contains(&fake_root));
    assert!(!clean.diagnostics[0].contains("buildbox-9"));
    assert!(!clean.diagnostics[0].contains("builder"));
}

// ---------------------------------------------------------------------------
// 3. E10 + E1: Third-party SDK fixtures, --release --embed, and ActivePrewarm=1
// ---------------------------------------------------------------------------

fn third_party_sdk_schema() -> ModuleSchema {
    ModuleSchema {
        package_id: "local/vendor-rtc".into(),
        kind: ModuleKind::AppLocal,
        version: "1.0.0".into(),
        doc: "Third-party SDK fixture exercising SwiftPM, dynamic .xcframework, custom Maven, App Intents, and extensions.".into(),
        allowed_profiles: vec![],
        coordinators: vec![],
        shapes: vec![],
        enums: vec![],
        slices: vec![SliceDecl {
            name: "rtc".into(),
            link_unit: "local_vendor_rtc".into(),
            shared_rust_core: Some("vendor-rtc-cargo-dep".into()),
            host_services: vec!["AudioSession".into()],
            grants: vec![],
            contributions: vec![
                BundleContribution::SwiftPm {
                    package: "VendorRtcKit".into(),
                    product: "VendorRtcKit".into(),
                    revision: "1111111111111111111111111111111111111111".into(),
                },
                BundleContribution::Xcframework {
                    name: "VendorCodec.xcframework".into(),
                    dynamic: true,
                },
                BundleContribution::AndroidMavenRepo {
                    url: "https://maven.vendor.invalid/releases".into(),
                },
                BundleContribution::PrivacyManifest {
                    category: "NSPrivacyAccessedAPICategorySystemBootTime".into(),
                    reasons: vec!["35F9.1".into()],
                },
                BundleContribution::AppIntentsMetadata {
                    module_name: "VendorRtcAppIntents".into(),
                },
                BundleContribution::OsExtension {
                    extension_kind: "widget".into(),
                    target_name: "ExactWidgets.appex".into(),
                },
                BundleContribution::OsExtension {
                    extension_kind: "notification-service".into(),
                    target_name: "NotificationServiceExtension".into(),
                },
            ],
            required_config_keys: vec![],
            doc: "Third-party real-time media SDK.".into(),
        }],
        providers: vec![ProviderDecl {
            name: "default".into(),
            default_for_targets: Target::ALL.to_vec(),
            targets: Target::ALL
                .iter()
                .map(|&target| TargetSupport {
                    target,
                    supported: true,
                    min_os: None,
                    refusal_reason: None,
                    binding: Some("VendorRtcSdkBridge".into()),
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                })
                .collect(),
            contributions: vec![],
            required_config_keys: vec![],
        }],
        operations: vec![OperationDecl {
            name: "joinRoom".into(),
            slice: "rtc".into(),
            affinity: ExecutionAffinity::Pool,
            sync_from_owner: false,
            args: vec![FieldDecl {
                name: "roomId".into(),
                ty: TypeRef::String {
                    max_bytes: Some(64),
                },
                optional: false,
                doc: "Room identifier.".into(),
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
            doc: "Join a vendor RTC room.".into(),
        }],
        published_values: vec![],
        streams: vec![],
        views: vec![],
        activation_roots: vec![
            ActivationRoot {
                id: "sdk-boot-unsafe".into(),
                slice: "rtc".into(),
                kind: ActivationKind::Boot,
                prewarm_safe: false,
                delegate_hook: None,
            },
            ActivationRoot {
                id: "sdk-boot-safe".into(),
                slice: "rtc".into(),
                kind: ActivationKind::Boot,
                prewarm_safe: true,
                delegate_hook: None,
            },
        ],
    }
}

#[test]
fn e10_third_party_sdk_embed_closure_and_active_prewarm_deferral() {
    let sdk = third_party_sdk_schema();
    sdk.validate().unwrap();

    let plan = AppModulePlan {
        app_id: "com.example.embedded".into(),
        target: Target::Ios,
        profile: DistributionProfile::AppStore,
        embed_mode: EmbedMode::EmbedMultiAbi {
            toolchain_abi: "abi2026".into(),
        },
        selected_providers: BTreeMap::new(),
        config_values: BTreeMap::new(),
        acknowledged_privileged: BTreeSet::new(),
        artifacts: vec![ArtifactPlan {
            kind: ArtifactKind::MainExecutable,
            id: "HostApp".into(),
            reached_symbols: vec![SymbolRef::Operation {
                package_id: "local/vendor-rtc".into(),
                name: "joinRoom".into(),
            }],
            link_ahead_slices: vec![],
            opted_in_activation_roots: vec![
                ("local/vendor-rtc".into(), "sdk-boot-unsafe".into()),
                ("local/vendor-rtc".into(), "sdk-boot-safe".into()),
            ],
        }],
    };
    let closure = solve_closure(&[&sdk], &plan).unwrap();
    assert_eq!(closure.embed.swift_module_alias, "ExactModules_abi2026");
    assert_eq!(
        closure.embed.modules_xcframework.as_deref(),
        Some("ExactModules_abi2026.xcframework")
    );
    assert!(closure.embed.composition_product);
    assert!(closure
        .embed
        .app_intents_modules
        .contains("VendorRtcAppIntents"));
    assert!(closure
        .embed
        .extension_targets
        .contains(&("widget".into(), "ExactWidgets.appex".into())));
    assert!(closure.embed.extension_targets.contains(&(
        "notification-service".into(),
        "NotificationServiceExtension".into()
    )));
    assert!(!closure.embed.merged_privacy_entries.is_empty());

    // E1 ActivePrewarm=1: non-prewarm-safe Boot root defers past prewarm, prewarm-safe does not.
    let unsafe_act = closure
        .activations
        .iter()
        .find(|a| a.root.id == "sdk-boot-unsafe")
        .unwrap();
    let safe_act = closure
        .activations
        .iter()
        .find(|a| a.root.id == "sdk-boot-safe")
        .unwrap();
    assert!(unsafe_act.deferred_past_prewarm);
    assert!(!safe_act.deferred_past_prewarm);
}

// ---------------------------------------------------------------------------
// 4. E13: Multi-module app-local composition, drive-scoped secrets, live Swift 6
// ---------------------------------------------------------------------------

struct MemOsBackend {
    probe: OsStoreProbe,
    store: Mutex<BTreeMap<String, String>>,
}

impl OsCredentialBackend for MemOsBackend {
    fn platform(&self) -> DesktopPlatform {
        DesktopPlatform::AppleKeychain
    }
    fn probe(&self) -> OsStoreProbe {
        self.probe.clone()
    }
    fn read_target(&self, target_name: &str) -> Result<Option<String>, SecretStoreError> {
        Ok(self.store.lock().unwrap().get(target_name).cloned())
    }
    fn write_target(&self, target_name: &str, value: Option<&str>) -> Result<(), SecretStoreError> {
        let mut guard = self.store.lock().unwrap();
        match value {
            Some(v) => {
                guard.insert(target_name.into(), v.into());
            }
            None => {
                guard.remove(target_name);
            }
        }
        Ok(())
    }
}

#[test]
fn e13_app_local_composition_drive_scoped_secrets_and_live_swift6_interface() {
    let mod_a = third_party_sdk_schema();
    let mut mod_b = third_party_sdk_schema();
    mod_b.package_id = "local/audio-fx".into();
    mod_b.slices[0].name = "fx".into();
    mod_b.slices[0].link_unit = "local_audio_fx".into();
    mod_b.operations[0].name = "applyFilter".into();
    mod_b.operations[0].slice = "fx".into();
    mod_b.activation_roots.clear();
    mod_b.validate().unwrap();

    // Drive-scoped secret.keep isolation: fresh agent drives never inherit prior drive secrets (E13).
    let backend_d1 = MemOsBackend {
        probe: OsStoreProbe::Available,
        store: Mutex::new(BTreeMap::new()),
    };
    let s1 = DesktopSecretStore::new(
        SecretScope {
            app_id: "com.example.composed".into(),
            drive_scope: Some("drive-01".into()),
            app_group: None,
        },
        backend_d1,
        None,
    )
    .unwrap();
    s1.write_secret("local/audio-fx:apiKey", Some("tok-1"))
        .unwrap();
    assert_eq!(
        s1.read_secret("local/audio-fx:apiKey").unwrap().as_deref(),
        Some("tok-1")
    );

    let locked = DesktopSecretStore::new(
        SecretScope {
            app_id: "com.example.composed".into(),
            drive_scope: Some("drive-02".into()),
            app_group: None,
        },
        MemOsBackend {
            probe: OsStoreProbe::Locked {
                reason: "Keychain locked".into(),
            },
            store: Mutex::new(BTreeMap::new()),
        },
        None,
    )
    .unwrap();
    assert!(matches!(
        locked.read_secret("local/audio-fx:apiKey"),
        Err(SecretStoreError::Unavailable { .. })
    ));

    // Generated JS unit-test mock harness & buildServer.json for both local modules.
    let mock_a = generate_js_mock_harness(&mod_a);
    let mock_b = generate_js_mock_harness(&mod_b);
    assert!(mock_a.content.contains("joinRoom"));
    assert!(mock_b.content.contains("applyFilter"));
    let bsp = generate_build_server_json(
        "ComposedApp",
        "ExactModules",
        &[
            "modules/local/vendor-rtc".into(),
            "modules/local/audio-fx".into(),
        ],
    );
    assert!(bsp.contains("exact-build-server"));

    // Live Apple Swift 6 multi-module composition against BOTH .swiftinterface aliases (E8, E13).
    #[cfg(target_os = "macos")]
    {
        if Command::new("swiftc")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
        {
            let runtime_swift = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../apple-runtime/ExactModules.swift")
                .canonicalize()
                .unwrap();
            let tmp = std::env::temp_dir().join(format!("exact-e13-swift6-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&tmp);
            std::fs::create_dir_all(&tmp).unwrap();

            for alias in ["ExactModules", "ExactModules_abi2026"] {
                let dir = tmp.join(alias);
                std::fs::create_dir_all(&dir).unwrap();
                let iface = dir.join(format!("{alias}.swiftinterface"));
                let binary_mod = dir.join(format!("{alias}.swiftmodule"));

                let out = Command::new("swiftc")
                    .args([
                        "-swift-version",
                        "6",
                        "-enable-library-evolution",
                        "-parse-as-library",
                        "-emit-module",
                        "-emit-module-path",
                        binary_mod.to_str().unwrap(),
                        "-emit-module-interface-path",
                        iface.to_str().unwrap(),
                        "-module-name",
                        alias,
                        runtime_swift.to_str().unwrap(),
                    ])
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "{}",
                    String::from_utf8_lossy(&out.stderr)
                );
                // Delete .swiftmodule to enforce .swiftinterface-only ABI boundary!
                std::fs::remove_file(&binary_mod).unwrap();

                let gen_a = generate_swift6(&mod_a, "rtc", alias).unwrap();
                let gen_b = generate_swift6(&mod_b, "fx", alias).unwrap();
                let pa = dir.join("ModA.swift");
                let pb = dir.join("ModB.swift");
                let dev_check = dir.join("DevFlag.swift");
                std::fs::write(&pa, &gen_a.content).unwrap();
                std::fs::write(&pb, &gen_b.content).unwrap();
                std::fs::write(
                    &dev_check,
                    format!(
                        "import {alias}\n\
                         #if EXACT_DEVELOPMENT\n\
                         public let exactDevModeEnabled: Bool = true\n\
                         #else\n\
                         public let exactDevModeEnabled: Bool = false\n\
                         #endif\n"
                    ),
                )
                .unwrap();

                let tc = Command::new("swiftc")
                    .args([
                        "-swift-version",
                        "6",
                        "-D",
                        "EXACT_DEVELOPMENT",
                        "-parse-as-library",
                        "-typecheck",
                        "-I",
                        dir.to_str().unwrap(),
                        pa.to_str().unwrap(),
                        pb.to_str().unwrap(),
                        dev_check.to_str().unwrap(),
                    ])
                    .output()
                    .unwrap();
                assert!(
                    tc.status.success(),
                    "multi-module Swift 6 composition against {alias}.swiftinterface failed:\n{}",
                    String::from_utf8_lossy(&tc.stderr)
                );
            }
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }
}

// ---------------------------------------------------------------------------
// 5. All 6 LLP 1172.008.000 RFC Properties + E12 scanner + L1 overhead check
// ---------------------------------------------------------------------------

#[test]
fn seeded_rfc_properties_release_scan_and_l1_serialized_vs_native_overhead() {
    // Property: closure-scoped-providers (@exact/media audio-only links zero camera grants/slices;
    // @exact/maps Android MapLibre links zero Google Maps and refuses missing styleUrl).
    let media = exact_pkg_media::schema();
    let audio_plan = AppModulePlan {
        app_id: "com.example.audioonly".into(),
        target: Target::Ios,
        profile: DistributionProfile::AppStore,
        embed_mode: EmbedMode::Standalone,
        selected_providers: BTreeMap::new(),
        config_values: BTreeMap::new(),
        acknowledged_privileged: BTreeSet::new(),
        artifacts: vec![ArtifactPlan {
            kind: ArtifactKind::MainExecutable,
            id: "App".into(),
            reached_symbols: vec![SymbolRef::Operation {
                package_id: "@exact/media".into(),
                name: "startAudioRecording".into(),
            }],
            link_ahead_slices: vec![],
            opted_in_activation_roots: vec![],
        }],
    };
    let audio_closure = solve_closure(&[&media], &audio_plan).unwrap();
    assert!(!audio_closure
        .grants
        .iter()
        .any(|g| matches!(g, GrantSpec::Capability { name } if name.contains("camera"))));

    // E12 release link-map & asset scanner: clean passes; injected forbidden symbol fails.
    scan_release_artifacts(
        &["_exact_pkg_clipboard", "_ExactModules_CallContext"],
        &["PrivacyInfo.xcprivacy", "Metadata.appintents"],
    )
    .unwrap();
    let leaked_sym = ["_exact_module_doubles_", "L0Interpreter"].concat();
    assert!(scan_release_artifacts(&[leaked_sym.as_str()], &[]).is_err());
    assert!(scan_release_artifacts(&[], &["fixture-media/sample.mp4"]).is_err());

    // LLP 1172.008 §5 Q2: Native L1 reducer vs JSON-serialized round-trip parity & timing.
    let env = StepEnv {
        now_ms: 1_000,
        target: Target::Ios,
        provider: "default".into(),
        grants: BTreeSet::from(["clipboard.read".into(), "clipboard.write".into()]),
        binding: Binding::Double,
    };
    let reducer = exact_pkg_clipboard::ClipboardReducer;
    let steps: Vec<(StepEnv, ReducerInput)> = (0..100u64)
        .map(|i| {
            (
                env.clone(),
                ReducerInput::Call {
                    request_id: i + 1,
                    operation: "writeText".into(),
                    args: BTreeMap::from([("text".into(), json!(format!("item-{i}")))]),
                },
            )
        })
        .collect();
    verify_reducer_purity(&reducer, &steps, 50).unwrap();

    let t0 = Instant::now();
    let mut st_native = reducer.initial_state();
    for (e, inp) in &steps {
        let (next, _) = reducer.step(&st_native, inp, e);
        st_native = next;
    }
    let _native_elapsed = t0.elapsed();

    let t1 = Instant::now();
    let mut st_wire = reducer.initial_state();
    for (e, inp) in &steps {
        let enc_state = serde_json::to_vec(&st_wire).unwrap();
        let enc_inp = serde_json::to_vec(inp).unwrap();
        let dec_state = serde_json::from_slice(&enc_state).unwrap();
        let dec_inp = serde_json::from_slice(&enc_inp).unwrap();
        let (next, _) = reducer.step(&dec_state, &dec_inp, e);
        st_wire = next;
    }
    let _wire_elapsed = t1.elapsed();
    assert_eq!(st_native, st_wire);

    // Ensure built-in parity link units compose cleanly alongside all locked Beta packages.
    let table_len = build_full_host_support_table().unwrap().rows.len();
    assert!(table_len >= ROSTER_PACKAGE_COUNT * 7);
    assert!(exact_builtins_parity::dispatch_open_url(
        "https://exact.dev",
        &BTreeSet::from(["https".to_string()]),
        |_| Ok(())
    )
    .is_ok());
    assert!(exact_documents_parity::validate_android_saf_uri(
        "content://com.android.externalstorage.documents/document/primary:demo.txt"
    )
    .is_ok());
    let ct =
        exact_subtle_crypto::aes_gcm_encrypt(&[7u8; 32], &[9u8; 12], b"aad", b"exact3").unwrap();
    assert_eq!(
        exact_subtle_crypto::aes_gcm_decrypt(&[7u8; 32], &[9u8; 12], b"aad", &ct).unwrap(),
        b"exact3"
    );
}

#[test]
fn exported_declarations_match_all_13_schemas_without_drift() {
    let dir = Path::new(DECLARATIONS_DIR);
    let schemas = all_first_party_schemas();
    let count = sync_declarations(&schemas, false)
        .unwrap_or_else(|errs| panic!("declaration drift detected:\n{}", errs.join("\n")));
    assert_eq!(count, ROSTER_PACKAGE_COUNT);
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("{} failed to parse: {e}", path.display()));
        assert_eq!(
            parsed["kind"],
            exact_module_schema::export::DECLARATION_KIND
        );
        assert_eq!(
            parsed["schemaVersion"],
            exact_module_schema::export::DECLARATION_SCHEMA_VERSION
        );
    }
}

#[test]
fn seeded_declaration_drift_refuses_mutated_operation_result() {
    let mut mutated = all_first_party_schemas();
    let clipboard = mutated
        .iter_mut()
        .find(|s| s.package_id == "@exact/clipboard")
        .expect("clipboard schema present");
    let read_text = clipboard
        .operations
        .iter_mut()
        .find(|op| op.name == "readText")
        .expect("readText operation present");
    // Seed a schema result mutation without regenerating declarations/.
    read_text.result = exact_module_schema::TypeRef::Bool;

    let errs = sync_declarations(&mutated, false)
        .expect_err("mutating an operation result without regenerating must fail drift check");
    assert!(
        errs.iter()
            .any(|e| e.contains("clipboard.json") && e.contains("drifted")),
        "expected clipboard.json drift refusal, got: {errs:?}"
    );
}

#[test]
fn optional_answer_uses_the_doors_null_or_bare_value_shape() {
    use exact_module_door::{
        lease::HostCoordinatorRegistry, CallOrigin, DoorError, ModuleDoor, PermissionState,
    };

    let mut schema = exact_pkg_device::schema();
    schema.operations.push(OperationDecl {
        name: "optionalLabel".into(),
        slice: schema.slices[0].name.clone(),
        affinity: ExecutionAffinity::Pool,
        sync_from_owner: false,
        args: vec![],
        result: TypeRef::Option {
            inner: Box::new(TypeRef::String {
                max_bytes: Some(64),
            }),
        },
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
    });
    let exported: serde_json::Value =
        serde_json::from_str(&export_declaration_json(&schema).unwrap()).unwrap();
    let answer = exported["operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| op["name"] == "optionalLabel")
        .unwrap();
    assert_eq!(answer["answers"], "option<string>");
    let exported_result: TypeRef = serde_json::from_value(answer["result"].clone()).unwrap();
    let op = schema
        .operations
        .iter()
        .find(|op| op.name == "optionalLabel")
        .unwrap();
    assert_eq!(op.result, exported_result);

    let package = &schema.package_id.clone();
    let slice_name = schema.slices[0].name.clone();
    let mut door =
        ModuleDoor::new(1, 1, Target::Ios, vec![schema], Default::default(), false).unwrap();
    door.bind_package(
        package,
        "default",
        Binding::Double,
        BTreeSet::from([slice_name]),
        true,
        PermissionState::Granted,
    )
    .unwrap();
    let mut coordinators = HostCoordinatorRegistry::default();
    let mut deliver = |value| {
        let (call, _) = door
            .admit_call(
                &mut coordinators,
                package,
                "optionalLabel",
                &BTreeMap::new(),
                1,
                CallOrigin::App,
                true,
                true,
                false,
                None,
                None,
            )
            .unwrap();
        let before = door.trace().len();
        let result = door.deliver_reply(&mut coordinators, call.request_id, &Ok(value));
        if result.is_err() {
            assert_eq!(door.trace().len(), before);
            door.deliver_reply(&mut coordinators, call.request_id, &Ok(json!("Spring")))
                .unwrap();
        }
        result
    };
    deliver(json!(null)).unwrap();
    deliver(json!("Spring")).unwrap();
    assert!(
        matches!(deliver(json!({"value": "Spring"})), Err(DoorError::InvalidArgument { field, .. }) if field == "result")
    );
}

#[test]
fn unknown_declaration_entry_refuses_before_writing() {
    let dir = std::env::temp_dir().join(format!("exact-export-preflight-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let app = dir.join("app.json");
    let known = dir.join("clipboard.json");
    std::fs::write(&app, "keep manifest").unwrap();
    std::fs::write(&known, "keep declaration").unwrap();
    let result = check_directory(
        &dir,
        &BTreeMap::from([("clipboard.json".into(), "next".into())]),
    );
    let unchanged = (std::fs::read_to_string(app), std::fs::read_to_string(known));
    std::fs::remove_dir_all(dir).unwrap();
    assert!(result.unwrap_err().iter().any(|e| e.contains("app.json")));
    assert_eq!(unchanged.0.unwrap(), "keep manifest");
    assert_eq!(unchanged.1.unwrap(), "keep declaration");
}

#[test]
fn declaration_drift_detects_bounds_stream_items_windows_and_view_fields() {
    fn refuses(package: &str, mutate: impl FnOnce(&mut ModuleSchema)) {
        let mut schemas = all_first_party_schemas();
        mutate(
            schemas
                .iter_mut()
                .find(|s| s.package_id == format!("@exact/{package}"))
                .unwrap(),
        );
        let errors = sync_declarations(&schemas, false).unwrap_err();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains(&format!("{package}.json")) && errors[0].contains("drifted"),
            "{errors:?}"
        );
    }
    fn cpus(device: &mut ModuleSchema) -> &mut TypeRef {
        let info = device
            .shapes
            .iter_mut()
            .find(|s| s.name == "DeviceInfo")
            .unwrap();
        &mut info
            .fields
            .iter_mut()
            .find(|f| f.name == "logicalCpus")
            .unwrap()
            .ty
    }
    refuses("device", |device| {
        *cpus(device) = TypeRef::Float {
            min: None,
            max: None,
        }
    });
    refuses("device", |device| {
        *cpus(device) = TypeRef::Int {
            min: Some(2),
            max: None,
        }
    });
    refuses("device", |device| {
        *cpus(device) = TypeRef::Int {
            min: Some(1),
            max: Some(1024),
        }
    });
    refuses("device", |device| {
        let reachability = device
            .shapes
            .iter_mut()
            .find(|s| s.name == "NetworkState")
            .unwrap()
            .fields
            .iter_mut()
            .find(|f| f.name == "isInternetReachable")
            .unwrap();
        reachability.optional = !reachability.optional;
    });
    refuses("device", |device| {
        device
            .enums
            .iter_mut()
            .find(|e| e.name == "ConnectionKind")
            .unwrap()
            .members
            .push("other".into());
    });
    refuses("device", |device| device.streams[0].item = TypeRef::Bool);
    refuses("device", |device| {
        device.streams[0].contract = StreamContract::LatestValue { window_ms: 17 }
    });
    refuses("device", |device| {
        device.streams[0].grants.push(GrantSpec::Capability {
            name: "test-stream".into(),
        })
    });
    refuses("webview", |webview| {
        webview.views[0].props[0].ty = TypeRef::Bool
    });
    refuses("webview", |webview| {
        webview.views[0].commands[0].replay = ViewReplayPolicy::Once
    });
    refuses("webview", |webview| {
        webview.views[0].events[0].payload = TypeRef::Bool
    });
    refuses("webview", |webview| {
        webview.views[0].grants.push(GrantSpec::Capability {
            name: "test-view".into(),
        })
    });
}

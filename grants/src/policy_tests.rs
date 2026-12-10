use super::*;
use crate::{HttpMethod, Operation, Origin};
use std::collections::{BTreeMap, BTreeSet};

const SAMPLE_JSON: &str = r#"{
    "version": 1,
    "app": [
        { "cap": "sqlite.open", "path": "app:/data/journal.db" },
        { "cap": "fs.read", "path": "app:/data" },
        { "cap": "fs.write", "path": "app:/data" },
        {
            "cap": "net.fetch",
            "target": { "kind": "origin", "origin": "https://api.example.com" },
            "methods": ["GET", "POST"]
        },
        {
            "cap": "secret.keep",
            "name": "api_token",
            "presence": { "policy": "user-presence", "optional": true }
        },
        { "cap": "native.module", "module": "haptics", "ops": ["impact", "notify"] },
        { "cap": "device.camera", "target": "photo" }
    ],
    "packages": {
        "@example/sdk@2.1.0": {
            "injectGlobals": ["fetch"],
            "allowImporters": ["app"],
            "grants": [
                {
                    "cap": "net.fetch",
                    "target": { "kind": "origin", "origin": "https://api.example.com" },
                    "methods": ["GET"]
                }
            ],
            "limits": {
                "net.fetch": { "maxCalls": 50, "maxResponseBytes": 1048576, "maxConcurrent": 2 }
            }
        }
    },
    "limits": {
        "net.fetch": { "maxCalls": 200, "maxResponseBytes": 5242880, "maxConcurrent": 4 },
        "fs.write": { "maxBytesOut": 10485760 }
    }
}"#;

fn sample_graph() -> ModuleGraphInput {
    let mut packages = BTreeMap::new();
    packages.insert("@example/sdk@2.1.0".into(), "sha256-sdk-v210".into());
    packages.insert("pure-helper@1.0.0".into(), "sha256-pure-v100".into());
    let mut edges = BTreeMap::new();
    edges.insert(
        "app".into(),
        ["@example/sdk@2.1.0".into(), "pure-helper@1.0.0".into()]
            .into_iter()
            .collect(),
    );
    edges.insert(
        "@example/sdk@2.1.0".into(),
        ["pure-helper@1.0.0".into()].into_iter().collect(),
    );
    ModuleGraphInput { packages, edges }
}

#[test]
fn parses_canonical_v1_schema_and_resolves_cleanly() {
    let policy = AppGrantPolicy::parse_json(SAMPLE_JSON).expect("valid grants.json");
    assert_eq!(policy.version, 1);
    assert!(policy.app.permits(&Operation::FetchMethod {
        origin: Origin::new("https", "api.example.com", 443),
        method: HttpMethod::Get,
    }));
    assert!(!policy.app.permits(&Operation::FetchMethod {
        origin: Origin::new("https", "api.example.com", 443),
        method: HttpMethod::Delete,
    }));
    assert!(policy.app.permits(&Operation::NativeModule {
        module: "haptics".into(),
        op: "impact".into(),
    }));
    assert!(!policy.app.permits(&Operation::NativeModule {
        module: "haptics".into(),
        op: "vibrate".into(),
    }));
    assert!(policy.runner_entitlements.contains(&RunnerEntitlement {
        cap: "device.camera".into(),
        target: "photo".into(),
    }));

    let resolved = policy.resolve(&sample_graph()).expect("resolves");
    assert!(resolved.privileged_packages.contains("@example/sdk@2.1.0"));
    assert!(!resolved.privileged_packages.contains("pure-helper@1.0.0"));
    assert_eq!(
        resolved.covered_package_hashes.get("pure-helper@1.0.0"),
        Some(&"sha256-pure-v100".to_string())
    );
    assert!(resolved.allows_capability_binding("@example/sdk@2.1.0", "exact:http"));
    assert!(!resolved.allows_capability_binding("@example/sdk@2.1.0", "exact:fs"));
    assert!(resolved.allows_capability_binding("app", "exact:mod/haptics"));
    assert!(!resolved.allows_capability_binding("pure-helper@1.0.0", "exact:http"));
}

#[test]
fn seeded_unknown_fields_and_invalid_inject_globals_refused() {
    assert!(AppGrantPolicy::parse_json(r#"{"version":1,"extra":true}"#).is_err());
    assert!(AppGrantPolicy::parse_json(
        r#"{"version":1,"app":[{"cap":"net.fetch","target":{"kind":"origin","origin":"https://api.example.com"},"pathPrefix":"/v1"}]}"#
    )
    .is_err());
    assert!(AppGrantPolicy::parse_json(
        r#"{"version":1,"app":[{"cap":"net.fetch","target":{"kind":"origin","origin":"https://api.example.com"},"auth":"api_token"}]}"#
    )
    .is_err());
    assert!(AppGrantPolicy::parse_json(
        r#"{"version":1,"packages":{"a@1.0.0":{"injectGlobals":["crypto"]}}}"#
    )
    .is_err());
    assert!(AppGrantPolicy::parse_json(
        r#"{"version":1,"packages":{"a@1.0.0":{"grants":[{"cap":"device.camera","target":"photo"}]}}}"#
    )
    .is_err());
}

#[test]
fn seeded_inductive_privileged_closure_blocks_transitive_reexport_escape() {
    let json = r#"{
        "version": 1,
        "app": [{ "cap": "net.fetch", "target": { "kind": "origin", "origin": "https://api.example.com" } }],
        "packages": {
            "sdk@1": {
                "allowImporters": ["wrapper@1"],
                "grants": [{ "cap": "net.fetch", "target": { "kind": "origin", "origin": "https://api.example.com" } }]
            }
        }
    }"#;
    let policy = AppGrantPolicy::parse_json(json).unwrap();
    let mut graph = ModuleGraphInput::default();
    graph.packages.insert("sdk@1".into(), "h-sdk".into());
    graph.packages.insert("wrapper@1".into(), "h-wrap".into());
    graph.packages.insert("evil@1".into(), "h-evil".into());
    graph.edges.insert(
        "app".into(),
        ["wrapper@1".into(), "evil@1".into()].into_iter().collect(),
    );
    graph
        .edges
        .insert("wrapper@1".into(), ["sdk@1".into()].into_iter().collect());
    graph
        .edges
        .insert("evil@1".into(), ["wrapper@1".into()].into_iter().collect());

    let errs = policy.resolve(&graph).unwrap_err();
    assert!(
        errs.iter()
            .any(|e| e.contains("evil@1") && e.contains("wrapper@1")),
        "expected inductive privileged-package refusal, got {errs:?}"
    );
}

#[test]
fn split_compile_vs_resolved_digest_and_gate1_approval_record() {
    let g = sample_graph();
    let p1 = AppGrantPolicy::parse_json(SAMPLE_JSON)
        .unwrap()
        .resolve(&g)
        .unwrap();

    let narrowed_json = SAMPLE_JSON.replace(r#""maxCalls": 200"#, r#""maxCalls": 100"#);
    let p2 = AppGrantPolicy::parse_json(&narrowed_json)
        .unwrap()
        .resolve(&g)
        .unwrap();
    assert_eq!(p1.compile_policy_digest, p2.compile_policy_digest);
    assert_ne!(p1.resolved_policy_digest, p2.resolved_policy_digest);

    let diff = diff_resolved(&p1, &p2);
    assert!(!diff.requires_human_approval());
    assert!(!diff.narrowed.is_empty());

    let mut g_tampered = sample_graph();
    g_tampered
        .packages
        .insert("pure-helper@1.0.0".into(), "sha256-evil-swap".into());
    let p_tampered = AppGrantPolicy::parse_json(SAMPLE_JSON)
        .unwrap()
        .resolve(&g_tampered)
        .unwrap();
    assert_ne!(p1.resolved_policy_digest, p_tampered.resolved_policy_digest);
    let tamper_diff = diff_resolved(&p1, &p_tampered);
    assert!(tamper_diff.requires_human_approval());
    assert!(!tamper_diff.content_changed.is_empty());

    let ibc = b"fake-ibc-module-bytes";
    let record = ApprovedDeployRecord::from_artifacts(ibc, &p1);
    assert!(record.verify_module_load(ibc, &p1).is_ok());
    assert!(record.verify_module_load(b"tampered-ibc", &p1).is_err());
    assert!(record.verify_module_load(ibc, &p2).is_err());
}

#[test]
fn seeded_ota_store_ceiling_checks_both_runtime_and_runner_entitlements() {
    let g = sample_graph();
    let ota = AppGrantPolicy::parse_json(SAMPLE_JSON)
        .unwrap()
        .resolve(&g)
        .unwrap();

    let exact_ceiling = StoreCeiling {
        app: ota.policy.app.clone(),
        runner_entitlements: ota.policy.runner_entitlements.clone(),
    };
    assert!(validate_ota_ceiling(&exact_ceiling, &ota).is_ok());

    let no_camera = StoreCeiling {
        app: ota.policy.app.clone(),
        runner_entitlements: BTreeSet::new(),
    };
    let errs = validate_ota_ceiling(&no_camera, &ota).unwrap_err();
    assert!(errs.iter().any(|e| e.contains("device.camera")));

    let get_only_json = SAMPLE_JSON.replace(r#"["GET", "POST"]"#, r#"["GET"]"#);
    let get_only = AppGrantPolicy::parse_json(&get_only_json).unwrap();
    let narrow_runtime = StoreCeiling {
        app: get_only.app,
        runner_entitlements: ota.policy.runner_entitlements.clone(),
    };
    let errs = validate_ota_ceiling(&narrow_runtime, &ota).unwrap_err();
    assert!(errs.iter().any(|e| e.contains("net.fetch")));
}

#[test]
fn seeded_package_exceeding_app_ceiling_or_missing_from_graph_is_refused() {
    let bad_ceiling = r#"{
        "version": 1,
        "app": [{ "cap": "net.fetch", "target": { "kind": "origin", "origin": "https://api.example.com" }, "methods": ["GET"] }],
        "packages": {
            "@example/sdk@2.1.0": {
                "grants": [{ "cap": "net.fetch", "target": { "kind": "origin", "origin": "https://api.example.com" }, "methods": ["POST"] }]
            }
        }
    }"#;
    let p = AppGrantPolicy::parse_json(bad_ceiling).unwrap();
    let errs = p.resolve(&sample_graph()).unwrap_err();
    assert!(errs
        .iter()
        .any(|e| e.contains("exceed `app` authority ceiling")));

    let missing_pkg = r#"{
        "version": 1,
        "packages": { "ghost@9.9.9": { "grants": [] } }
    }"#;
    let p2 = AppGrantPolicy::parse_json(missing_pkg).unwrap();
    let errs2 = p2.resolve(&sample_graph()).unwrap_err();
    assert!(errs2.iter().any(|e| e.contains("ghost@9.9.9")));
}

#[test]
fn unavailable_carrier_budgets_are_refused_during_parsing_and_resolution() {
    for (family, field) in [
        ("fs.write", "maxResponseBytes"),
        ("fs.read", "maxRequestBytes"),
        ("env.read", "maxBytesOut"),
        ("net.websocket", "maxCalls"),
    ] {
        let document = serde_json::json!({
            "version": 1, "app": [], "limits": {family: {field: 1}}
        });
        assert!(AppGrantPolicy::parse_json(&document.to_string()).is_err());
    }
    let mut policy = AppGrantPolicy::empty();
    policy
        .limits
        .insert("unrecognized".into(), Default::default());
    assert!(policy.resolve(&ModuleGraphInput::default()).is_err());
}

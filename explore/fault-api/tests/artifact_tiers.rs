//! W1 seeded-fault qualification tests for `1201/tier-derived` (LLP 1201 D2 & Decision A).
#![forbid(unsafe_code)]

use exact_explore_fault_api::{
    audit_js_module, audit_native_rust_crate, audit_pure_wasm_bytes,
    js_determinism_envelope_prelude, ArtifactTier,
};
use exact_session_verify_api::{
    ActorLanguage, ActorProvenance, Claim, CoverageOutcome, EffectTier, Evidence, Fact,
    GeometryOracle, JsEngineKind, JsTarget, Merge, Provenance, Receipt, RustArtifactKind,
    StorageModelKind, UiEngineKind, Walked,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

fn temp_dir(label: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("exact3-tiers-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).expect("create temp crate dir");
    dir
}

#[test]
fn native_rust_audit_passes_exact_core_and_refuses_seeded_ambient_constructs() {
    // 1. Real in-repo `engine/core` qualifies as `NativeAudited`.
    let core_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../engine/core");
    let core_report =
        audit_native_rust_crate(&core_dir, ArtifactTier::DeterministicActor).expect("audit core");
    assert!(
        core_report.qualified,
        "engine/core should qualify as NativeAudited, got: {:?}",
        core_report.violations
    );

    // 2. Seeded `HashMap` + `std::time` + forbidden dependency are refused.
    let bad = temp_dir("seeded-ambient");
    fs::write(
        bad.join("Cargo.toml"),
        "[package]\nname = \"bad-actor\"\nversion = \"0.1.0\"\n[dependencies]\nrand = \"0.8\"\n",
    )
    .unwrap();
    fs::write(
        bad.join("src/lib.rs"),
        "#![no_std]\n#![forbid(unsafe_code)]\nuse std::collections::HashMap;\npub fn now() { let _ = std::time::SystemTime::now(); }\n",
    )
    .unwrap();
    let bad_report =
        audit_native_rust_crate(&bad, ArtifactTier::DeterministicActor).expect("audit bad");
    assert!(!bad_report.qualified);
    let codes: Vec<&str> = bad_report
        .violations
        .iter()
        .map(|v| v.code.as_str())
        .collect();
    assert!(codes.contains(&"native-forbidden-hashmap"), "{codes:?}");
    assert!(codes.contains(&"native-forbidden-std-time"), "{codes:?}");
    assert!(codes.contains(&"native-forbidden-dependency"), "{codes:?}");
    let _ = fs::remove_dir_all(&bad);
}

#[test]
fn pure_wasm_audit_accepts_zero_import_module_and_refuses_seeded_import() {
    // Minimal valid WebAssembly v1 binary with zero sections (0 imports).
    let pure_wasm: &[u8] = b"\0asm\x01\0\0\0";
    let ok = audit_pure_wasm_bytes(pure_wasm);
    assert!(ok.qualified, "{:?}", ok.violations);

    // Minimal WebAssembly v1 binary with an Import section (section id = 2, 1 import: env.clock).
    let import_section: &[u8] = &[
        0x01, // 1 import
        0x03, b'e', b'n', b'v', // module "env"
        0x05, b'c', b'l', b'o', b'c', b'k', // field "clock"
        0x00, 0x00, // func index 0
    ];
    let mut with_import = Vec::from(pure_wasm);
    with_import.push(0x02); // Import section id
    with_import.push(import_section.len() as u8);
    with_import.extend_from_slice(import_section);
    let bad = audit_pure_wasm_bytes(&with_import);
    assert!(!bad.qualified);
    assert_eq!(bad.violations[0].code, "wasm-nonzero-imports");
}

#[test]
fn js_determinism_envelope_is_reproducible_and_refuses_weakref_and_pure_mutation() {
    // 1. Static JS admission checks.
    let pure_ok = audit_js_module(
        "export function double(x) { const out = x * 2; return out; }\n",
        ArtifactTier::Pure,
    );
    assert!(pure_ok.qualified, "{:?}", pure_ok.violations);

    let pure_bad = audit_js_module(
        "let hiddenCounter = 0;\nexport function bump() { hiddenCounter += 1; return hiddenCounter; }\n",
        ArtifactTier::Pure,
    );
    assert!(!pure_bad.qualified);
    assert_eq!(pure_bad.violations[0].code, "js-pure-top-level-mutable");

    let weakref_bad = audit_js_module(
        "export function watch(o) { return new WeakRef(o); }\n",
        ArtifactTier::DeterministicActor,
    );
    assert!(!weakref_bad.qualified);
    assert_eq!(weakref_bad.violations[0].code, "js-forbidden-weakref");

    // 2. Live execution of determinism envelope prelude in Bun proves identical outputs across runs.
    let prelude = js_determinism_envelope_prelude(42, 1_700_000_000_000);
    let probe = format!(
        r#"{prelude}
const out = {{
  now: Date.now(),
  iso: new Date().toISOString(),
  r1: Math.random(),
  r2: Math.random(),
  uuid: crypto.randomUUID(),
  weakRefBlocked: (() => {{ try {{ new WeakRef({{}}); return false; }} catch {{ return true; }} }})(),
}};
console.log(JSON.stringify(out));
"#
    );
    let run_bun = || {
        let out = Command::new("bun")
            .args(["-e", &probe])
            .output()
            .expect("run bun determinism envelope");
        assert!(
            out.status.success(),
            "bun probe failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let run1 = run_bun();
    let run2 = run_bun();
    assert_eq!(
        run1, run2,
        "determinism envelope must produce bit-identical JS outputs"
    );
    let parsed: serde_json::Value = serde_json::from_str(run1.trim()).unwrap();
    assert_eq!(parsed["now"], 1_700_000_000_000u64);
    assert_eq!(parsed["weakRefBlocked"], true);

    // 3. Unqualified envelope forces CoverageOutcome::Incomplete in session/verify/api.
    let walked = Walked {
        roots: vec!["/".into()],
        depth: 1,
        budget: 10,
        states: 1,
        deepest: 0,
        events: 0,
        cut: 0,
        merge: Merge::Path,
        exact_degraded: vec![],
        varied: vec![],
        fixed: vec![],
        elapsed_ms: 1,
    };
    let claims: Vec<Claim> = Fact::ALL
        .into_iter()
        .map(|f| Claim::held(f, Evidence::of(walked.clone()), "held".into(), vec![]))
        .collect();
    let prov = Provenance {
        ui_engine: UiEngineKind::Interim,
        rust_verified_on: RustArtifactKind::None,
        rust_shipped_targets: vec![],
        js_verified_on: JsEngineKind::ShippedNative {
            name: "shipped-js".into(),
            deterministic_envelope: false,
        },
        js_shipped_targets: vec![JsTarget::NativeShipped],
        storage_model: StorageModelKind::None,
        geometry_oracle: GeometryOracle::InterimMonospace,
        actors: vec![ActorProvenance {
            name: "actor".into(),
            tier: EffectTier::DeterministicActor,
            language: ActorLanguage::TypeScript,
            qualified_determinism: false,
            assumed_protocols: vec![],
        }],
        external_sim: None,
        sampled_parity_held: false,
        all_paths_replayed_on_targets: false,
    };
    let receipt =
        Receipt::with_provenance("tier-test".into(), vec![], claims, vec![], prov).unwrap();
    assert_eq!(receipt.coverage(), CoverageOutcome::Incomplete);
}

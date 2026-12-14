//! E7 qualification inputs for Beta Packages Slice 1: `@exact/device`, `@exact/clipboard`,
//! `@exact/keyboard` and `@exact/local-server` (LLP 1209.003 D1, LLP 1172.008 E7).
//!
//! What this establishes without a device: each cell's schema and implementation digests
//! are deterministic, cover every input (sources, generated bindings, `Cargo.lock`, the
//! toolchain tuple) and change when any of them changes; `@exact/local-server` refuses the
//! Web cell as declared; and every required cell stays `DeclaredOnly` until an externally
//! driven baked run returns a signed receipt. No receipt is synthesized here.
#![forbid(unsafe_code)]

use exact_module_door::lease::HostCoordinatorRegistry;
use exact_module_door::{Binding, CallOrigin, DoorError, ModuleDoor, PermissionState};
use exact_module_door::{DoorTraceEvent, SessionGrants};
use exact_module_receipts::{
    verify_b1_promotion, HourlyModuleEvidence, QualificationKey, RequiredSliceCell,
    SliceQualificationStatus, SliceReceipt, WebPolicy, BETA_ROSTER,
};
use exact_module_schema::codegen::{
    generate_kotlin, generate_rust, generate_swift6, generate_typescript_dts,
};
use exact_module_schema::digest::{target_impl_digest, target_schema_digest, TargetImplInputs};
use exact_module_schema::support::{DeclaredSupportStatus, HostSupportTable};
use exact_module_schema::{ModuleSchema, ReceiptClass, Target, TypeRef};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

struct BetaPackageSpec {
    package_id: &'static str,
    dir: &'static str,
    slice: &'static str,
    rust_files: &'static [&'static str],
    swift: &'static [&'static str],
    kotlin: &'static [&'static str],
    web: &'static [&'static str],
    targets: &'static [Target],
    schema: fn() -> ModuleSchema,
}

const SPECS: &[BetaPackageSpec] = &[
    BetaPackageSpec {
        package_id: "@exact/device",
        dir: "device",
        slice: "core",
        rust_files: &["src/lib.rs", "src/native.rs"],
        swift: &["swift/ExactDevice.swift"],
        kotlin: &["android/ExactDevice.kt"],
        web: &["web/device.mjs"],
        targets: &[Target::Ios, Target::Android, Target::Web],
        schema: exact_pkg_device::schema,
    },
    BetaPackageSpec {
        package_id: "@exact/clipboard",
        dir: "clipboard",
        slice: "core",
        rust_files: &[
            "src/lib.rs",
            "src/native.rs",
            "src/sanitize.rs",
            "src/writer.rs",
            "src/apple_writer.rs",
            "src/ffi.rs",
        ],
        swift: &[
            "swift/ExactClipboard.swift",
            "swift/include/exact_clipboard.h",
            "swift/include/module.modulemap",
        ],
        kotlin: &["android/ExactClipboard.kt", "android/ClipboardText.kt"],
        web: &["web/clipboard.mjs"],
        targets: &[Target::Ios, Target::Android, Target::Web],
        schema: exact_pkg_clipboard::schema,
    },
    BetaPackageSpec {
        package_id: "@exact/keyboard",
        dir: "keyboard",
        slice: "core",
        rust_files: &["src/lib.rs", "src/native.rs"],
        swift: &["swift/ExactKeyboard.swift"],
        kotlin: &["android/ExactKeyboard.kt"],
        web: &["web/keyboard.mjs"],
        targets: &[Target::Ios, Target::Android, Target::Web],
        schema: exact_pkg_keyboard::schema,
    },
    BetaPackageSpec {
        package_id: "@exact/local-server",
        dir: "local-server",
        slice: "loopback",
        rust_files: &[
            "src/lib.rs",
            "src/server.rs",
            "src/callback.rs",
            "src/wake.rs",
            "src/ffi.rs",
        ],
        swift: &[
            "swift/ExactLocalServer.swift",
            "swift/include/exact_local_server.h",
            "swift/include/module.modulemap",
        ],
        kotlin: &["android/ExactLocalServer.kt"],
        web: &["web/local-server.mjs"],
        targets: &[Target::Ios, Target::Android],
        schema: exact_pkg_local_server::schema,
    },
];

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("workspace root")
        .to_path_buf()
}

fn read(path: &Path) -> Vec<u8> {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert!(!bytes.is_empty(), "{} is empty", path.display());
    bytes
}

fn files(dir: &Path, rels: &[&str]) -> BTreeMap<String, Vec<u8>> {
    rels.iter()
        .map(|rel| (rel.to_string(), read(&dir.join(rel))))
        .collect()
}

/// Every input of one cell's implementation digest, read from the tree.
fn impl_inputs(spec: &BetaPackageSpec, target: Target) -> TargetImplInputs {
    let pkg = workspace_root().join("modules/packages").join(spec.dir);
    let schema = (spec.schema)();
    let (impl_files, binding, tuple) = match target {
        Target::Ios => (
            files(&pkg, spec.swift),
            generate_swift6(&schema, spec.slice, "ExactModules").unwrap(),
            "swift6-ios17-simulator-arm64",
        ),
        Target::Android => (
            files(&pkg, spec.kotlin),
            generate_kotlin(&schema, spec.slice).unwrap(),
            "kotlin-android-api35",
        ),
        Target::Web => (
            files(&pkg, spec.web),
            generate_typescript_dts(&schema),
            "web-esmodule-v1",
        ),
        other => panic!("{other:?} is not a Slice 1 cell"),
    };
    let rust = generate_rust(&schema, spec.slice).unwrap();
    TargetImplInputs {
        impl_files,
        rust_core_files: files(&pkg, spec.rust_files),
        generated_bindings: BTreeMap::from([
            (binding.relative_path, binding.content.into_bytes()),
            (rust.relative_path, rust.content.into_bytes()),
        ]),
        vendor_lockfiles: BTreeMap::from([(
            "Cargo.lock".to_string(),
            read(&workspace_root().join("Cargo.lock")),
        )]),
        compiler_sdk_tuple: tuple.into(),
    }
}

fn cells() -> Vec<(&'static BetaPackageSpec, Target)> {
    SPECS
        .iter()
        .flat_map(|spec| spec.targets.iter().map(move |&t| (spec, t)))
        .collect()
}

/// Each section's entries with one byte flipped, one input at a time.
fn single_input_mutations(inputs: &TargetImplInputs) -> Vec<(String, TargetImplInputs)> {
    type Section = fn(&mut TargetImplInputs) -> &mut BTreeMap<String, Vec<u8>>;
    let sections: [(&str, Section); 4] = [
        ("impl", |i| &mut i.impl_files),
        ("rust-core", |i| &mut i.rust_core_files),
        ("generated", |i| &mut i.generated_bindings),
        ("lockfile", |i| &mut i.vendor_lockfiles),
    ];
    let mut out = Vec::new();
    for (label, section) in sections {
        let mut probe = inputs.clone();
        let names: Vec<String> = section(&mut probe).keys().cloned().collect();
        for name in names {
            let mut mutated = inputs.clone();
            let bytes = section(&mut mutated).get_mut(&name).unwrap();
            let mid = bytes.len() / 2;
            bytes[mid] ^= 0x01;
            out.push((format!("{label}:{name}"), mutated));
        }
    }
    let mut tuple = inputs.clone();
    tuple.compiler_sdk_tuple.push_str("-other");
    out.push(("toolchain tuple".into(), tuple));
    out
}

#[test]
fn impl_digests_are_deterministic_and_cover_every_input() {
    let mut checked = 0;
    for (spec, target) in cells() {
        let inputs = impl_inputs(spec, target);
        assert!(
            inputs.vendor_lockfiles.contains_key("Cargo.lock"),
            "lockfile hashed"
        );
        let digest = target_impl_digest(&inputs);
        assert_eq!(
            digest,
            target_impl_digest(&impl_inputs(spec, target)),
            "{}:{target:?} digest is not deterministic",
            spec.package_id
        );
        for (what, mutated) in single_input_mutations(&inputs) {
            assert_ne!(
                digest,
                target_impl_digest(&mutated),
                "{}:{target:?}: changing {what} left the digest unchanged",
                spec.package_id
            );
            checked += 1;
        }
    }
    // 11 cells; each has at least one adapter file, two Rust files, two generated
    // bindings, the lockfile and the tuple.
    assert!(checked >= 11 * 7, "only {checked} mutations checked");
}

/// Seed: a digest that leaves out the lockfile does not see a dependency change, which is
/// what the lockfile clause of the check above refuses.
#[test]
fn seeded_digest_without_lockfile_misses_a_dependency_change() {
    let (spec, target) = cells()[0];
    let mut without = impl_inputs(spec, target);
    without.vendor_lockfiles.clear();
    let mut changed = impl_inputs(spec, target);
    let lock = changed.vendor_lockfiles.get_mut("Cargo.lock").unwrap();
    lock.extend_from_slice(b"\n# another dependency\n");
    let mut changed_without = changed.clone();
    changed_without.vendor_lockfiles.clear();
    assert_eq!(
        target_impl_digest(&without),
        target_impl_digest(&changed_without),
        "a digest without the lockfile is blind to it"
    );
    assert_ne!(
        target_impl_digest(&impl_inputs(spec, target)),
        target_impl_digest(&changed)
    );
}

#[test]
fn schema_digests_are_deterministic_and_change_with_the_slice() {
    for (spec, target) in cells() {
        let schema = (spec.schema)();
        let digest = target_schema_digest(&schema, "default", spec.slice, target).unwrap();
        assert_eq!(
            digest,
            target_schema_digest(&(spec.schema)(), "default", spec.slice, target).unwrap()
        );
        let mut mutated = schema.clone();
        let op = mutated
            .operations
            .iter_mut()
            .find(|op| op.slice == spec.slice)
            .expect("an operation in the slice");
        op.result = TypeRef::Bool;
        assert_ne!(
            digest,
            target_schema_digest(&mutated, "default", spec.slice, target).unwrap(),
            "{}:{target:?}: a changed result type left the schema digest unchanged",
            spec.package_id
        );
    }
}

fn support_table() -> HostSupportTable {
    let schemas: Vec<ModuleSchema> = SPECS.iter().map(|s| (s.schema)()).collect();
    let refs: Vec<&ModuleSchema> = schemas.iter().collect();
    HostSupportTable::generate(&refs).unwrap()
}

/// Where the harness's cells disagree with the locked Beta roster: each package is on the
/// roster, its support rows carry the roster's receipt class, and it has a Web cell exactly
/// when the roster asks for a Web receipt (otherwise its Web row is a declared refusal).
fn roster_disagreements(cells: &[(&str, &[Target])], table: &HostSupportTable) -> Vec<String> {
    let mut out = Vec::new();
    for &(package_id, targets) in cells {
        let Some(row) = BETA_ROSTER.iter().find(|r| r.package_id == package_id) else {
            out.push(format!("{package_id} is not on the Beta roster"));
            continue;
        };
        let mut expected = vec![Target::Ios, Target::Android];
        if row.web_policy == WebPolicy::E7Receipt {
            expected.push(Target::Web);
        }
        if targets != expected.as_slice() {
            out.push(format!(
                "{package_id}: cells {targets:?}, roster {expected:?}"
            ));
        }
        for support in table.rows.iter().filter(|r| r.package_id == package_id) {
            if support.receipt_class != row.receipt_class {
                out.push(format!("{package_id}:{:?} receipt class", support.target));
            }
            let refused = matches!(
                support.status,
                DeclaredSupportStatus::DeclaredRefusal { .. }
            );
            let web_refusal = row.web_policy == WebPolicy::SchemaDeclaredRefusal;
            if support.target == Target::Web && refused != web_refusal {
                out.push(format!("{package_id}: Web row {:?}", support.status));
            }
        }
    }
    out
}

#[test]
fn slice_one_cells_follow_the_locked_beta_roster() {
    let table = support_table();
    let cells: Vec<(&str, &[Target])> = SPECS.iter().map(|s| (s.package_id, s.targets)).collect();
    assert_eq!(roster_disagreements(&cells, &table), Vec::<String>::new());

    // Seed: a Web cell for `@exact/local-server`, whose roster row asks for a refusal.
    let mut seeded = cells.clone();
    seeded[3].1 = &[Target::Ios, Target::Android, Target::Web];
    let found = roster_disagreements(&seeded, &table);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].starts_with("@exact/local-server: cells"),
        "{found:?}"
    );
}

fn required_cells() -> Vec<RequiredSliceCell> {
    cells()
        .into_iter()
        .map(|(spec, target)| RequiredSliceCell {
            package_id: spec.package_id.into(),
            provider: "default".into(),
            slice: spec.slice.into(),
            target,
            expected_impl_digest: target_impl_digest(&impl_inputs(spec, target)),
        })
        .collect()
}

/// What runs without a device: hostless door parity and `destroy()`; no baked run, no
/// signature, no two-session evidence from this harness.
fn hostless_receipt(spec: &BetaPackageSpec, target: Target) -> SliceReceipt {
    SliceReceipt {
        package_id: spec.package_id.into(),
        key: QualificationKey {
            target_schema_digest: target_schema_digest(
                &(spec.schema)(),
                "default",
                spec.slice,
                target,
            )
            .unwrap(),
            target_impl_digest: target_impl_digest(&impl_inputs(spec, target)),
            provider: "default".into(),
            capability_slice: spec.slice.into(),
            target,
            os_version: "hostless".into(),
            suite_version: "1".into(),
            receipt_class: ReceiptClass::Unattended,
        },
        passed: true,
        baked_release_driven_externally: false,
        destroy_verified: true,
        two_session_isolated: false,
        trace_parity_passed: true,
    }
}

fn assert_all_declared_only(evidence: &HourlyModuleEvidence) {
    let required = required_cells();
    assert_eq!(required.len(), 11, "3 + 3 + 3 + 2 Slice 1 cells");
    let verdict = verify_b1_promotion(&support_table(), &required, evidence);
    assert!(!verdict.admit_head_advance, "promoted without a baked run");
    assert_eq!(verdict.statuses.len(), 11);
    for (cell, status) in &verdict.statuses {
        assert!(
            matches!(status, SliceQualificationStatus::DeclaredOnly { .. }),
            "{cell}: {status:?}"
        );
    }
}

#[test]
fn every_cell_is_declared_only_until_a_signed_baked_receipt_exists() {
    let unsigned = HourlyModuleEvidence {
        commit: "working-tree".into(),
        record_sha256: String::new(),
        single_signer_verified: false,
        unattended_receipts: vec![],
        verified_attestations: vec![],
    };
    assert_all_declared_only(&unsigned);
    let hostless = HourlyModuleEvidence {
        unattended_receipts: cells()
            .into_iter()
            .map(|(spec, target)| hostless_receipt(spec, target))
            .collect(),
        ..unsigned
    };
    assert_all_declared_only(&hostless);
}

fn door(target: Target, schema: ModuleSchema, grants: SessionGrants) -> ModuleDoor {
    ModuleDoor::new(1, 1, target, vec![schema], grants, false).unwrap()
}

#[test]
fn local_server_web_cell_is_a_declared_refusal() {
    let spec = &SPECS[3];
    let table = support_table();
    let row = table
        .lookup(spec.package_id, "default", spec.slice, Target::Web)
        .expect("web row");
    let DeclaredSupportStatus::DeclaredRefusal { reason } = row.status.clone() else {
        panic!("web row is {:?}", row.status);
    };
    assert_eq!(reason, "local socket listening is unavailable on web");

    // A real binding on the Web is refused at session open, without a fallback.
    let mut grants = SessionGrants::default();
    grants.allow_capability("net.listen.loopback");
    let mut real = door(Target::Web, (spec.schema)(), grants.clone());
    let refused = real.bind_package(
        spec.package_id,
        "default",
        Binding::Real,
        BTreeSet::from([spec.slice.to_string()]),
        true,
        PermissionState::Granted,
    );
    assert!(
        matches!(refused, Err(DoorError::ProviderFallbackRefused { .. })),
        "{refused:?}"
    );

    // A double cannot widen the declared support either: the call is refused by the door.
    let mut double = door(Target::Web, (spec.schema)(), grants);
    double
        .bind_package(
            spec.package_id,
            "default",
            Binding::Double,
            BTreeSet::from([spec.slice.to_string()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
    let args = BTreeMap::from([
        ("host".into(), json!("127.0.0.1")),
        ("port".into(), json!(0)),
    ]);
    let call = double.admit_call(
        &mut HostCoordinatorRegistry::default(),
        spec.package_id,
        "bindLoopback",
        &args,
        1,
        CallOrigin::App,
        false,
        true,
        false,
        None,
        None,
    );
    match call {
        Err(DoorError::DeclaredRefusal {
            package_id,
            reason: refused,
        }) => {
            assert_eq!(package_id, spec.package_id);
            assert!(refused.ends_with(&reason), "{refused}");
        }
        other => panic!("bindLoopback on the Web: {other:?}"),
    }
    assert!(double
        .trace()
        .iter()
        .any(|e| matches!(e, DoorTraceEvent::CallRefused { .. })));

    // Required as a B1 cell, it reports the refusal and holds promotion.
    let web_cell = RequiredSliceCell {
        package_id: spec.package_id.into(),
        provider: "default".into(),
        slice: spec.slice.into(),
        target: Target::Web,
        expected_impl_digest: target_impl_digest(&impl_inputs(spec, Target::Ios)),
    };
    let evidence = HourlyModuleEvidence {
        commit: "working-tree".into(),
        record_sha256: String::new(),
        single_signer_verified: false,
        unattended_receipts: vec![],
        verified_attestations: vec![],
    };
    let verdict = verify_b1_promotion(&support_table(), &[web_cell], &evidence);
    assert!(!verdict.admit_head_advance);
    assert_eq!(
        verdict.statuses["@exact/local-server:default:loopback:web"],
        SliceQualificationStatus::DeclaredRefusal { reason }
    );
}

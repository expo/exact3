//! Shipped binary IR and `#![no_std]` + `alloc` link-closure checks (LLP 1190/shipped-ir, LLP 1210.000 D2).
use exact_core::{
    codec::{BinaryCodec, FieldDesc, FieldValue, TypeDesc, WireKind},
    layout_seam::Constraints,
    CoreFault,
};
use exact_core_plan::{boot_product, Links, Product, StyleColumn};
use exact_plan::{Plan, PlanError, EXTENDED_FORMAT_DIGEST, FORMAT_DIGEST, FORMAT_VERSION};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const SHIPPED_HELLO_LINKS: Links = Links {
    product: Some(&Product {
        flex: false,
        grid: false,
        buttons: false,
        bound_edges: &[],
    }),
    style_column: Some(StyleColumn::Web),
    property_mask: 0,
    body: |_| Err("shipped hello links no runtime bytecode lowerer".into()),
    opcodes: |_| true,
    layout: Some(exact_core_layout::driver_block_without_inline),
    run: None,
    styles: None,
    routes: None,
    regions: None,
    clips: None,
    data: None,
    fetches: None,
    theme: None,
    columns: None,
};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("resolve workspace root")
}

fn cargo_tree_no_std(packages: &[&str]) -> String {
    let mut cmd = Command::new(env!("CARGO"));
    cmd.current_dir(repo_root()).args([
        "tree",
        "--offline",
        "--edges",
        "normal",
        "--no-default-features",
        "--prefix",
        "none",
        "--format",
        "{p} [{f}]",
    ]);
    for pkg in packages {
        cmd.args(["-p", pkg]);
    }
    let output = cmd.output().expect("run cargo tree");
    assert!(
        output.status.success(),
        "cargo tree failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf-8 cargo tree output")
}

#[test]
fn shipped_apps_compile_to_validated_binary_plan_descriptors_without_runtime_parsers() {
    let root = repo_root();
    let apps = [
        ("hello", "apps/hello/app.contract"),
        ("notes", "apps/notes/app.contract"),
        ("shop", "apps/shop/app.contract"),
    ];
    let mut hello_bytes = Vec::new();
    for (name, rel) in apps {
        let source = root.join(rel);
        let compiled = contract::compile_path(&source)
            .unwrap_or_else(|err| panic!("compile {name} ({rel}): {err:?}"));
        let bytes = compiled.encode();
        assert!(bytes.len() >= 16, "{name}: binary plan header truncated");
        assert_eq!(&bytes[0..4], b"EXPL", "{name}: binary magic header");
        let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        assert_eq!(version, FORMAT_VERSION, "{name}: format version");
        let digest = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
        assert!(
            digest == FORMAT_DIGEST || digest == EXTENDED_FORMAT_DIGEST,
            "{name}: unexpected format digest {digest:#x}"
        );

        let decoded = Plan::decode(&bytes)
            .unwrap_or_else(|err| panic!("decode validated binary plan for {name}: {err}"));
        assert_eq!(
            decoded.encode(),
            bytes,
            "{name}: canonical binary round-trip"
        );
        assert!(
            !decoded.nodes.is_empty(),
            "{name}: decoded binary descriptor must carry nodes"
        );
        assert!(
            !decoded.strings.is_empty(),
            "{name}: decoded binary descriptor must carry string pool"
        );
        if name == "hello" {
            hello_bytes = bytes;
        }
    }

    // Boot `apps/hello` directly from its validated binary descriptor with zero CSS/JSON
    // parser links (`styles: None`, `fetches: None`, `run: None`).
    let hello_plan = Plan::decode(&hello_bytes).expect("decode hello binary plan");
    let mut session = boot_product::<false>(
        &hello_plan,
        1,
        Constraints::new(320 * 64, 640 * 64),
        "/",
        0.0,
        SHIPPED_HELLO_LINKS,
    )
    .expect("boot hello with shipped-IR zero-parser links");
    let reader = session.reader();
    assert_eq!(reader.len(), 1);
    assert_eq!(reader.node_at(0).unwrap().text, "Hello world");
    let rev = session.take_revision().expect("initial revision");
    assert!(!rev.delta.encode().unwrap().is_empty());

    // Confirm zero runtime JSON/CSS parsers or legacy engine crates enter the no_std lib graph.
    let tree = cargo_tree_no_std(&[
        "exact-core-plan",
        "exact-core-layout",
        "exact-core",
        "exact-plan",
    ]);
    for forbidden in [
        "serde_json",
        "cssparser",
        "exact-kernel",
        "exact-runner",
        "exact-engine-interim",
        "taffy",
    ] {
        assert!(
            !tree
                .lines()
                .any(|line| line.starts_with(&format!("{forbidden} "))),
            "forbidden crate `{forbidden}` appeared in no_std shipped-IR lib graph:\n{tree}"
        );
    }
}

#[test]
fn no_std_core_plan_layout_core_and_plan_have_zero_std_feature_in_lib_graph() {
    let root = repo_root();

    // Every crate in the converted core link closure declares `#![no_std]` or
    // `#![cfg_attr(not(feature = "std"), no_std)]` at its crate root.
    let crate_roots = [
        "plan/src/lib.rs",
        "engine/core/src/lib.rs",
        "engine/core-layout/src/lib.rs",
        "engine/core-eval/src/lib.rs",
        "engine/core-route/src/lib.rs",
        "engine/core-regions/src/lib.rs",
        "engine/core-http/src/lib.rs",
        "engine/core-fetch/src/lib.rs",
        "engine/core-data/src/lib.rs",
        "engine/core-plan/src/lib.rs",
        "engine/core-engine/src/lib.rs",
    ];
    for rel in crate_roots {
        let src =
            fs::read_to_string(root.join(rel)).unwrap_or_else(|err| panic!("read {rel}: {err}"));
        assert!(
            src.contains("#![no_std]")
                || src.contains(r#"#![cfg_attr(not(feature = "std"), no_std)]"#),
            "{rel} is missing a no_std crate attribute"
        );
    }

    // Verify `exact-core-plan`, `exact-core-layout`, `exact-core`, and `exact-plan`
    // resolve under `--no-default-features` without enabling `std` on any converted crate.
    let tree = cargo_tree_no_std(&[
        "exact-core-plan",
        "exact-core-layout",
        "exact-core",
        "exact-plan",
    ]);
    let must_be_no_std = [
        "exact-core-plan",
        "exact-core-layout",
        "exact-core",
        "exact-plan",
        "exact-core-data",
        "exact-core-eval",
        "exact-core-regions",
        "exact-core-route",
        "exact-route",
        "exact-location",
        "exact-scene-schema",
        "exact-style-api",
        "exact-layout",
        "exact-layout-unit",
        "exact-layout-block",
        "exact-layout-flex",
        "exact-layout-grid",
        "exact-text",
        "exact-text-tables",
        "serde",
        "form_urlencoded",
        "arcstr",
        "triomphe",
    ];
    for line in tree.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let crate_name = trimmed.split_whitespace().next().unwrap_or("");
        if must_be_no_std.contains(&crate_name) {
            let features = trimmed
                .rsplit_once('[')
                .and_then(|(_, rest)| rest.strip_suffix(']'))
                .unwrap_or("");
            let has_std = features.split(',').any(|f| f.trim() == "std");
            assert!(
                !has_std,
                "crate `{crate_name}` enabled `std` feature under --no-default-features: {trimmed}"
            );
        }
    }
}

/// W1 seeded failure: mutating the binary plan header, digest, length, or wire descriptor
/// must fail loudly before any session mounts or delivers a single field.
#[test]
fn seeded_malformed_descriptor_and_binary_header_refused_before_mount() {
    let source = repo_root().join("apps/hello/app.contract");
    let valid_bytes = contract::compile_path(&source).unwrap().encode();
    let valid_plan = Plan::decode(&valid_bytes).expect("control binary plan decodes");
    let mounted = boot_product::<false>(
        &valid_plan,
        1,
        Constraints::new(320 * 64, 640 * 64),
        "/",
        0.0,
        SHIPPED_HELLO_LINKS,
    );
    assert!(mounted.is_ok(), "control hello plan must boot");

    // Seed 1: corrupted binary magic header (`EXPN` -> `EXPM`).
    let mut bad_magic = valid_bytes.clone();
    bad_magic[3] ^= 0x01;
    assert_eq!(Plan::decode(&bad_magic), Err(PlanError::BadMagic));

    // Seed 2: unsupported format version in header.
    let mut bad_version = valid_bytes.clone();
    let bogus_version = FORMAT_VERSION.wrapping_add(1);
    bad_version[4..8].copy_from_slice(&bogus_version.to_le_bytes());
    assert_eq!(
        Plan::decode(&bad_version),
        Err(PlanError::UnsupportedVersion(bogus_version))
    );

    // Seed 3: corrupted schema digest in header.
    let mut bad_digest = valid_bytes.clone();
    bad_digest[8] ^= 0xff;
    assert!(matches!(
        Plan::decode(&bad_digest),
        Err(PlanError::FormatDigestMismatch { .. })
    ));

    // Seed 4: truncated binary descriptor refused before mount.
    for cut in [0usize, 3, 7, 15, valid_bytes.len() - 1] {
        assert!(
            Plan::decode(&valid_bytes[..cut]).is_err(),
            "truncated binary plan of length {cut} must be refused"
        );
    }

    // Seed 5: trailing garbage bytes after a valid descriptor refused before mount.
    let mut trailing = valid_bytes.clone();
    trailing.push(0xAA);
    assert!(
        Plan::decode(&trailing).is_err(),
        "trailing garbage byte after valid binary descriptor must be refused"
    );

    // Seed 6: malformed binary wire descriptor (`exact_core::codec`) delivers zero fields.
    static FIELDS: &[FieldDesc] = &[
        FieldDesc {
            id: 1,
            wire_kind: WireKind::Bool,
            offset: 0,
            max_len: 1,
        },
        FieldDesc {
            id: 2,
            wire_kind: WireKind::Utf8,
            offset: 4,
            max_len: 32,
        },
    ];
    const DESC: TypeDesc = TypeDesc {
        tag: 11,
        version: 1,
        fields: FIELDS,
    };
    let mut codec = BinaryCodec::default();
    let wire = codec
        .encode(&DESC, &[FieldValue::Bool(true), FieldValue::Utf8("hello")])
        .expect("encode control descriptor");
    let before = codec.fields_decoded();
    let mut bad_wire = wire.clone();
    bad_wire[2] ^= 0x01; // Corrupt descriptor tag/version header.
    assert_eq!(
        codec.decode(&DESC, &bad_wire),
        Err(CoreFault::MalformedRecord)
    );
    assert_eq!(
        codec.fields_decoded(),
        before,
        "malformed wire header must not deliver any field"
    );

    // Seed 7: unlinked plan capability (styles/routes required by `apps/notes`) refused loudly
    // before mount when booted with `SHIPPED_HELLO_LINKS`.
    let notes_source = repo_root().join("apps/notes/app.contract");
    let notes_bytes = contract::compile_path(&notes_source).unwrap().encode();
    let notes_plan = Plan::decode(&notes_bytes).unwrap();
    let refused = boot_product::<false>(
        &notes_plan,
        2,
        Constraints::new(320 * 64, 640 * 64),
        "/",
        0.0,
        SHIPPED_HELLO_LINKS,
    );
    assert!(
        refused.is_err(),
        "unlinked capabilities must be refused loudly before mount"
    );
}

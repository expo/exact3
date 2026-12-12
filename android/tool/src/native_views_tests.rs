//! Hostless unit and W1 seeded tests for Android app-owned native-view discovery, confined
//! staging, reserved-package refusal, isolated module entry generation, CLI flag conflicts, and
//! P9/P13 `verify-hybrid` DEX/Plan/shipped-`.so` enforcement (`LLP 1024`).

use crate::hybrid_verify::{
    parse_verify_hybrid_args, verify_hybrid_with, HybridExpectation, HybridVerifyOptions,
};
use crate::hybrid_verify_tests::{build_zip, minimal_dex, MockTools};
use crate::native_views::{select_android_native_views, stage_android_native_views};
use crate::tests::elf;
use crate::PAGE;
use std::ffi::OsString;

fn compile_app(
    manifest_json: &str,
    source: &str,
) -> (tempfile::TempDir, exact_plan::Plan, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(app.join("app.json"), manifest_json).unwrap();
    std::fs::write(app.join("app.contract"), source).unwrap();
    let bytes = contract::compile_path(&app.join("app.contract"))
        .expect("compile contract")
        .encode();
    let plan = exact_plan::Plan::decode(&bytes).expect("decode plan");
    (dir, plan, bytes)
}

fn multi_class_dex(descriptors: &[&str]) -> Vec<u8> {
    let n = descriptors.len() as u32;
    let string_ids_off = 0x70usize;
    let type_ids_off = string_ids_off + descriptors.len() * 4;
    let class_defs_off = type_ids_off + descriptors.len() * 4;
    let mut data_off = class_defs_off + descriptors.len() * 32;
    let mut string_offsets = Vec::with_capacity(descriptors.len());
    let mut strings_blob = Vec::new();
    for desc in descriptors {
        string_offsets.push(data_off as u32);
        strings_blob.push(desc.len() as u8);
        strings_blob.extend_from_slice(desc.as_bytes());
        strings_blob.push(0);
        data_off += 1 + desc.len() + 1;
    }
    let mut dex = vec![0u8; data_off.max(256)];
    dex[..8].copy_from_slice(b"dex\n039\0");
    let dex_len = dex.len() as u32;
    dex[0x20..0x24].copy_from_slice(&dex_len.to_le_bytes());
    dex[0x24..0x28].copy_from_slice(&0x70u32.to_le_bytes());
    dex[0x28..0x2c].copy_from_slice(&0x1234_5678u32.to_le_bytes());
    dex[0x38..0x3c].copy_from_slice(&n.to_le_bytes());
    dex[0x3c..0x40].copy_from_slice(&(string_ids_off as u32).to_le_bytes());
    dex[0x40..0x44].copy_from_slice(&n.to_le_bytes());
    dex[0x44..0x48].copy_from_slice(&(type_ids_off as u32).to_le_bytes());
    dex[0x60..0x64].copy_from_slice(&n.to_le_bytes());
    dex[0x64..0x68].copy_from_slice(&(class_defs_off as u32).to_le_bytes());
    for (i, off) in string_offsets.iter().enumerate() {
        let s = string_ids_off + i * 4;
        dex[s..s + 4].copy_from_slice(&off.to_le_bytes());
        let t = type_ids_off + i * 4;
        dex[t..t + 4].copy_from_slice(&(i as u32).to_le_bytes());
        let c = class_defs_off + i * 32;
        dex[c..c + 4].copy_from_slice(&(i as u32).to_le_bytes());
    }
    let blob_start = class_defs_off + descriptors.len() * 32;
    dex[blob_start..blob_start + strings_blob.len()].copy_from_slice(&strings_blob);
    dex
}

#[test]
fn seeded_parse_verify_hybrid_args_refuses_conflicting_native_view_flags() {
    let args = |xs: &[&str]| xs.iter().map(OsString::from).collect::<Vec<_>>();
    let err = parse_verify_hybrid_args(
        &args(&["app.apk", "--expect-native-views", "--no-native-views"]),
        "usage",
    )
    .unwrap_err();
    assert!(err.contains("conflicting"), "{err}");
    let err = parse_verify_hybrid_args(
        &args(&["app.apk", "--no-native-views", "--expect-native-views"]),
        "usage",
    )
    .unwrap_err();
    assert!(err.contains("conflicting"), "{err}");
    assert_eq!(
        parse_verify_hybrid_args(&args(&["app.apk", "--expect-native-views"]), "usage")
            .unwrap()
            .expect_native_views,
        Some(true)
    );
}

#[test]
fn select_and_stage_android_native_views_enforces_p9_p13_and_module_isolation() {
    // Plain plan skips modules/android even if directory exists (P9).
    let (plain_dir, plain_plan, _) = compile_app(
        r#"{"name":"Plain","app":{"id":"dev.exact.plain","name":"Plain"}}"#,
        "component App\n  view\n    text \"Hello\"\n",
    );
    let plain_app = plain_dir.path().join("app");
    std::fs::create_dir_all(plain_app.join("modules/android")).unwrap();
    std::fs::write(
        plain_app.join("modules/android/Unused.kt"),
        "package myapp.unused\nfun exactModule(context: ExactModuleContext): ExactModule = TODO()\n",
    )
    .unwrap();
    let (enabled, files) = select_android_native_views(&plain_plan, &plain_app).unwrap();
    assert!(!enabled);
    assert!(files.is_empty());
    let plain_stage = plain_dir.path().join("staged");
    assert_eq!(
        stage_android_native_views(&plain_plan, &plain_app, &plain_stage).unwrap(),
        0
    );
    assert!(!plain_stage.exists());

    // Native-view plan without modules/android/*.kt fails closed (P13).
    let (nv_dir, nv_plan, _) = compile_app(
        r#"{"name":"MapApp","app":{"id":"dev.exact.mapapp","name":"MapApp"},"modules":["map-box"]}"#,
        "component App\n  view\n    map-box city=\"sf\" width=200 height=120\n",
    );
    let nv_app = nv_dir.path().join("app");
    let err = select_android_native_views(&nv_plan, &nv_app).unwrap_err();
    assert!(err.contains("modules/android/*.kt"), "{err}");

    // Seed: out_dir overlapping app_dir is refused without deleting anything.
    let err =
        stage_android_native_views(&nv_plan, &nv_app, &nv_app.join("staged-inside")).unwrap_err();
    assert!(err.contains("must not overlap"), "{err}");

    // Pre-populate out_dir with a sentinel file: failed validation must NOT destroy out_dir.
    let nv_stage = nv_dir.path().join("staged");
    std::fs::create_dir_all(&nv_stage).unwrap();
    std::fs::write(nv_stage.join("keep.txt"), "keep").unwrap();

    // Seed: missing `fun exactModule(` refused and out_dir sentinel preserved.
    std::fs::create_dir_all(nv_app.join("modules/android")).unwrap();
    std::fs::write(
        nv_app.join("modules/android/MapModule.kt"),
        "package com.acme.maps\nimport exact.android.*\nclass MapModule(c: ExactModuleContext) : ExactModule(c)\n",
    )
    .unwrap();
    let err = stage_android_native_views(&nv_plan, &nv_app, &nv_stage).unwrap_err();
    assert!(err.contains("exactModule"), "{err}");
    assert!(nv_stage.join("keep.txt").is_file());

    // Seed: reserved host/platform packages (including bypass forms) refused.
    for (label, header) in [
        ("exact.android", "package exact.android\n"),
        ("exact.android.app", "package exact.android.app\n"),
        ("dev.exact.shell", "package dev.exact.shell\n"),
        ("android.widget", "package android.widget\n"),
        ("backtick", "package `exact`.android\n"),
        (
            "file-annotation",
            "@file:Suppress(\"UNUSED\") package exact.android\n",
        ),
        (
            "semicolon-no-space",
            "package exact.android;import android.view.View\n",
        ),
        ("newline", "package\nexact.android\n"),
        ("spaced-dots", "package dev . exact.shell\n"),
        ("utf8-bom", "\u{FEFF}package exact.android\n"),
        ("cr-comment", "// comment\rpackage exact.android\n"),
        ("nbsp-ws", "package\u{00A0}exact.android\n"),
        (
            "backtick-file-ann",
            "@file:myapp.`a'b`\npackage exact.android\n",
        ),
        (
            "closing-backtick-no-ws",
            "@file:kotlin.jvm.`JvmMultifileClass`package exact.android\n",
        ),
        ("dalvik-boot-pkg", "package dalvik.system\n"),
        (
            "multi-dollar-string-ann",
            "@file:Suppress($$\"${\")\npackage exact.android\n",
        ),
        (
            "multi-dollar-raw-ann",
            "@file:Suppress($$\"\"\"${\"\"\")\npackage exact.android\n",
        ),
    ] {
        // Test in a secondary helper file alongside a valid entry so helper bypasses are caught too.
        std::fs::write(
            nv_app.join("modules/android/MapModule.kt"),
            "package com.acme.maps\nfun exactModule(context: ExactModuleContext): ExactModule = TODO()\n",
        )
        .unwrap();
        std::fs::write(
            nv_app.join("modules/android/Helper.kt"),
            format!("{header}class Helper\n"),
        )
        .unwrap();
        let err = stage_android_native_views(&nv_plan, &nv_app, &nv_stage).unwrap_err();
        assert!(err.contains("reserved package"), "for {label}: {err}");
    }
    let _ = std::fs::remove_file(nv_app.join("modules/android/Helper.kt"));

    // Seed: symlinked intermediate `modules/` directory refused (O_NOFOLLOW from app_dir fd).
    #[cfg(unix)]
    {
        let root_tmp = nv_app.parent().unwrap();
        let sym_app = root_tmp.join("sym-modules-app");
        let outside = root_tmp.join("outside-modules");
        std::fs::create_dir_all(outside.join("android")).unwrap();
        std::fs::write(
            outside.join("android/MapModule.kt"),
            "package com.acme.maps\nfun exactModule(context: ExactModuleContext): ExactModule = TODO()\n",
        )
        .unwrap();
        std::fs::create_dir_all(&sym_app).unwrap();
        std::os::unix::fs::symlink(&outside, sym_app.join("modules")).unwrap();
        let err = stage_android_native_views(&nv_plan, &sym_app, &nv_stage).unwrap_err();
        assert!(err.contains("escapes the app directory"), "{err}");
    }

    // Valid backtick-quoted Kotlin keyword segment and `context.*` package prefix both generate
    // root-resolved aliased imports that never shadow `create(context: ExactModuleContext)`.
    let kw_stage = nv_dir.path().join("nv-stage-kw");
    std::fs::write(
        nv_app.join("modules/android/MapModule.kt"),
        "\u{FEFF}package context.`when`\nfun `don't click`() {}\nfun `a{b`() {}\nval `fun exactModule(` = 1\n@myapp.`Ann`fun exactModule(context: ExactModuleContext): ExactModule = TODO()\n",
    )
    .unwrap();
    assert_eq!(
        stage_android_native_views(&nv_plan, &nv_app, &kw_stage).unwrap(),
        1
    );
    let kw_entry = std::fs::read_to_string(kw_stage.join("nv_entry.kt")).unwrap();
    assert!(
        kw_entry.contains("import context.`when`.exactModule as exactAppModuleEntry"),
        "{kw_entry}"
    );
    assert!(
        kw_entry.contains("exactAppModuleEntry(context)"),
        "{kw_entry}"
    );

    // Seed: existing non-empty output directory is refused without deleting unrelated sentinel files.
    let sentinel_dir = nv_dir.path().join("unrelated-user-dir");
    std::fs::create_dir_all(&sentinel_dir).unwrap();
    let sentinel_file = sentinel_dir.join("keep.txt");
    std::fs::write(&sentinel_file, "do-not-delete").unwrap();
    let err = stage_android_native_views(&nv_plan, &nv_app, &sentinel_dir).unwrap_err();
    assert!(err.contains("not empty"), "{err}");
    assert_eq!(
        std::fs::read_to_string(&sentinel_file).unwrap(),
        "do-not-delete"
    );

    // Seed: non-existent parent traversal `missing/../<app>` overlapping app_dir refused.
    let traversal_stage = nv_app
        .parent()
        .unwrap()
        .join("does-not-exist")
        .join("..")
        .join(nv_app.file_name().unwrap());
    let err = stage_android_native_views(&nv_plan, &nv_app, &traversal_stage).unwrap_err();
    assert!(err.contains("must not overlap"), "{err}");

    // Seed: missing `package` declaration refused.
    std::fs::write(
        nv_app.join("modules/android/MapModule.kt"),
        "import exact.android.*\nfun exactModule(context: ExactModuleContext): ExactModule = TODO()\n",
    )
    .unwrap();
    let err = stage_android_native_views(&nv_plan, &nv_app, &nv_stage).unwrap_err();
    assert!(err.contains("package"), "{err}");

    // Valid custom-package module stages into an existing empty directory (ASCII nv_0000.kt + entry).
    let ok_stage = nv_dir.path().join("staged-ok");
    std::fs::create_dir_all(&ok_stage).unwrap();
    std::fs::write(
        nv_app.join("modules/android/MapModule.kt"),
        "package com.acme.maps\nimport exact.android.*\nclass MapModule(c: ExactModuleContext) : ExactModule(c)\nfun exactModule(context: ExactModuleContext): ExactModule = MapModule(context)\n",
    )
    .unwrap();
    let count = stage_android_native_views(&nv_plan, &nv_app, &ok_stage).unwrap();
    assert_eq!(count, 1);
    assert!(ok_stage.join("nv_0000.kt").is_file());
    let entry = std::fs::read_to_string(ok_stage.join("nv_entry.kt")).unwrap();
    assert!(entry.contains("package exact.android.app"), "{entry}");
    assert!(
        entry.contains("import com.acme.maps.exactModule as exactAppModuleEntry"),
        "{entry}"
    );
    assert!(entry.contains("exactAppModuleEntry(context)"), "{entry}");

    // Seed: duplicate `fun exactModule(` across two files refused without wiping staged entry.
    std::fs::write(
        nv_app.join("modules/android/Dup.kt"),
        "package com.acme.maps\nfun exactModule(context: ExactModuleContext): ExactModule = TODO()\n",
    )
    .unwrap();
    let err = stage_android_native_views(&nv_plan, &nv_app, &ok_stage).unwrap_err();
    assert!(err.contains("multiple"), "{err}");
    assert!(ok_stage.join("nv_entry.kt").is_file());
}

#[test]
fn seeded_hybrid_verify_enforces_native_view_p9_isolation_and_presence() {
    let so = elf(PAGE);
    let exp = HybridExpectation {
        package: "dev.exact.mapapp".into(),
        world: None,
        min_sdk: 29,
        allow_cleartext: false,
    };

    let (_, _, plain_plan_bytes) = compile_app(
        r#"{"name":"Plain","app":{"id":"dev.exact.mapapp","name":"Plain"}}"#,
        "component App\n  view\n    text \"Hello\"\n",
    );
    let (_, _, nv_plan_bytes) = compile_app(
        r#"{"name":"MapApp","app":{"id":"dev.exact.mapapp","name":"MapApp"},"modules":["map-box"]}"#,
        "component App\n  view\n    map-box city=\"sf\" width=200 height=120\n",
    );

    let mut nv_so_tools = MockTools::plain("dev.exact.mapapp", false);
    nv_so_tools
        .android_dynamic_symbols
        .push_str("0000000000001100 T Java_exact_android_ExactNativeViewHost_nativeCapability\n");
    nv_so_tools
        .android_symbols
        .push_str("0000000000002000 t exact_android::native_views::encode_native_views_tail\n");

    // Seed 1: Non-native-view APK leaking any native-view class in DEX refused (P9).
    for leaked_desc in [
        "Lexact/android/ExactModule;",
        "Lexact/android/ExactNativeInstance;",
        "Lexact/android/ExactNativeEvents;",
        "Lexact/android/app/GeneratedExactModuleEntry;",
    ] {
        let leaked_dex = minimal_dex(leaked_desc);
        let apk = build_zip(
            &[
                ("AndroidManifest.xml", b"manifest", 0),
                ("resources.arsc", b"res", 0),
                ("classes.dex", &leaked_dex, 0),
                ("assets/app.plan", &plain_plan_bytes, 0),
                ("lib/arm64-v8a/libexact_android.so", &so, 0),
            ],
            true,
        );
        let err = verify_hybrid_with(
            &apk,
            &HybridVerifyOptions::default(),
            &exp,
            &MockTools::plain("dev.exact.mapapp", false),
        )
        .unwrap_err();
        assert!(
            err.contains("zero-native-view isolation"),
            "expected P9 refusal for {leaked_desc}, got: {err}"
        );
    }

    // Seed 2: Non-native-view APK leaking capability export in shipped .so refused even without --unstripped-android.
    let plain_dex = minimal_dex("Lexact/android/ExactActivity;");
    let plain_apk = build_zip(
        &[
            ("AndroidManifest.xml", b"manifest", 0),
            ("resources.arsc", b"res", 0),
            ("classes.dex", &plain_dex, 0),
            ("assets/app.plan", &plain_plan_bytes, 0),
            ("lib/arm64-v8a/libexact_android.so", &so, 0),
        ],
        true,
    );
    let err = verify_hybrid_with(
        &plain_apk,
        &HybridVerifyOptions::default(),
        &exp,
        &nv_so_tools,
    )
    .unwrap_err();
    assert!(err.contains("zero-native-view isolation"), "{err}");

    // Seed 3: Non-native-view APK leaking exact_android::native_views symbols in unstripped .so refused.
    let mut leaked_unstripped_only = MockTools::plain("dev.exact.mapapp", false);
    leaked_unstripped_only
        .android_symbols
        .push_str("0000000000002000 t exact_android::native_views::encode_native_views_tail\n");
    let err = verify_hybrid_with(
        &plain_apk,
        &HybridVerifyOptions {
            unstripped_android: Some("android.so".into()),
            ..Default::default()
        },
        &exp,
        &leaked_unstripped_only,
    )
    .unwrap_err();
    assert!(err.contains("zero-native-view isolation"), "{err}");

    // Seed 4: Corrupt assets/app.plan fails closed (P13).
    let corrupt_plan_apk = build_zip(
        &[
            ("AndroidManifest.xml", b"manifest", 0),
            ("resources.arsc", b"res", 0),
            ("classes.dex", &plain_dex, 0),
            ("assets/app.plan", b"NOT-A-VALID-PLAN", 0),
            ("lib/arm64-v8a/libexact_android.so", &so, 0),
        ],
        true,
    );
    let err = verify_hybrid_with(
        &corrupt_plan_apk,
        &HybridVerifyOptions::default(),
        &exp,
        &MockTools::plain("dev.exact.mapapp", false),
    )
    .unwrap_err();
    assert!(err.contains("assets/app.plan decode failed"), "{err}");

    // Seed 5: Malformed DEX header, unsupported version, trailing bytes, non-descriptor class,
    // missing primary classes.dex, and numbering gap all fail closed (P13).
    let mut bad_header_dex = plain_dex.clone();
    bad_header_dex[0x24..0x28].copy_from_slice(&0x50u32.to_le_bytes());
    let mut bad_version_dex = plain_dex.clone();
    bad_version_dex[4..7].copy_from_slice(b"099");
    let mut v041_legacy_dex = plain_dex.clone();
    v041_legacy_dex[4..7].copy_from_slice(b"041");
    let mut trailing_dex = plain_dex.clone();
    trailing_dex.extend_from_slice(&[0u8; 4]);
    let bad_desc_dex = minimal_dex("NOT_A_DESCRIPTOR");
    for bad_dex in [
        b"NOT-A-DEX".as_slice(),
        &bad_header_dex,
        &bad_version_dex,
        &v041_legacy_dex,
        &trailing_dex,
        &bad_desc_dex,
    ] {
        let apk = build_zip(
            &[
                ("AndroidManifest.xml", b"manifest", 0),
                ("resources.arsc", b"res", 0),
                ("classes.dex", bad_dex, 0),
                ("assets/app.plan", &plain_plan_bytes, 0),
                ("lib/arm64-v8a/libexact_android.so", &so, 0),
            ],
            true,
        );
        let err = verify_hybrid_with(
            &apk,
            &HybridVerifyOptions::default(),
            &exp,
            &MockTools::plain("dev.exact.mapapp", false),
        )
        .unwrap_err();
        assert!(err.contains("malformed DEX"), "{err}");
    }
    let only_classes2 = build_zip(
        &[
            ("AndroidManifest.xml", b"manifest", 0),
            ("resources.arsc", b"res", 0),
            ("classes2.dex", &plain_dex, 0),
            ("assets/app.plan", &plain_plan_bytes, 0),
            ("lib/arm64-v8a/libexact_android.so", &so, 0),
        ],
        true,
    );
    let err = verify_hybrid_with(
        &only_classes2,
        &HybridVerifyOptions::default(),
        &exp,
        &MockTools::plain("dev.exact.mapapp", false),
    )
    .unwrap_err();
    assert!(err.contains("canonical contiguous"), "{err}");

    let gap_dex_apk = build_zip(
        &[
            ("AndroidManifest.xml", b"manifest", 0),
            ("resources.arsc", b"res", 0),
            ("classes.dex", &plain_dex, 0),
            ("classes3.dex", &plain_dex, 0),
            ("assets/app.plan", &plain_plan_bytes, 0),
            ("lib/arm64-v8a/libexact_android.so", &so, 0),
        ],
        true,
    );
    let err = verify_hybrid_with(
        &gap_dex_apk,
        &HybridVerifyOptions::default(),
        &exp,
        &MockTools::plain("dev.exact.mapapp", false),
    )
    .unwrap_err();
    assert!(err.contains("canonical contiguous"), "{err}");

    // Seed 5b: Duplicate class definitions across DEX files are refused (P13).
    let dup_dex_apk = build_zip(
        &[
            ("AndroidManifest.xml", b"manifest", 0),
            ("resources.arsc", b"res", 0),
            ("classes.dex", &plain_dex, 0),
            ("classes2.dex", &plain_dex, 0),
            ("assets/app.plan", &plain_plan_bytes, 0),
            ("lib/arm64-v8a/libexact_android.so", &so, 0),
        ],
        true,
    );
    let err = verify_hybrid_with(
        &dup_dex_apk,
        &HybridVerifyOptions::default(),
        &exp,
        &MockTools::plain("dev.exact.mapapp", false),
    )
    .unwrap_err();
    assert!(err.contains("duplicate DEX class definitions"), "{err}");

    // Seed 6: Native-view APK missing any one of the 4 required DEX classes refused (P13).
    let all_nv_descs = [
        ("Lexact/android/ExactModule;", "ExactModule"),
        ("Lexact/android/ExactNativeInstance;", "ExactNativeInstance"),
        ("Lexact/android/ExactNativeEvents;", "ExactNativeEvents"),
        (
            "Lexact/android/app/GeneratedExactModuleEntry;",
            "GeneratedExactModuleEntry",
        ),
    ];
    for (omit_idx, (_, expected_name)) in all_nv_descs.iter().enumerate() {
        let mut descs = vec!["Lexact/android/ExactActivity;"];
        for (i, (desc, _)) in all_nv_descs.iter().enumerate() {
            if i != omit_idx {
                descs.push(desc);
            }
        }
        let partial_dex = multi_class_dex(&descs);
        let apk = build_zip(
            &[
                ("AndroidManifest.xml", b"manifest", 0),
                ("resources.arsc", b"res", 0),
                ("classes.dex", &partial_dex, 0),
                ("assets/app.plan", &nv_plan_bytes, 0),
                ("lib/arm64-v8a/libexact_android.so", &so, 0),
            ],
            true,
        );
        let err = verify_hybrid_with(&apk, &HybridVerifyOptions::default(), &exp, &nv_so_tools)
            .unwrap_err();
        assert!(
            err.contains(expected_name),
            "omitting {expected_name} must fail closed, got: {err}"
        );
    }

    // Seed 7: Native-view APK whose shipped .so lacks dynamic capability export refused even without --unstripped-android.
    let nv_dex = multi_class_dex(&[
        "Lexact/android/ExactActivity;",
        "Lexact/android/ExactModule;",
        "Lexact/android/ExactNativeInstance;",
        "Lexact/android/ExactNativeEvents;",
        "Lexact/android/app/GeneratedExactModuleEntry;",
    ]);
    let valid_nv_apk = build_zip(
        &[
            ("AndroidManifest.xml", b"manifest", 0),
            ("resources.arsc", b"res", 0),
            ("classes.dex", &nv_dex, 0),
            ("assets/app.plan", &nv_plan_bytes, 0),
            ("lib/arm64-v8a/libexact_android.so", &so, 0),
        ],
        true,
    );
    let err = verify_hybrid_with(
        &valid_nv_apk,
        &HybridVerifyOptions {
            expect_native_views: Some(true),
            ..Default::default()
        },
        &exp,
        &MockTools::plain("dev.exact.mapapp", false),
    )
    .unwrap_err();
    assert!(
        err.contains("Java_exact_android_ExactNativeViewHost_nativeCapability"),
        "{err}"
    );

    // Seed 8: Expectation flag mismatch against assets/app.plan refused (P13).
    let err = verify_hybrid_with(
        &valid_nv_apk,
        &HybridVerifyOptions {
            expect_native_views: Some(false),
            ..Default::default()
        },
        &exp,
        &nv_so_tools,
    )
    .unwrap_err();
    assert!(err.contains("disagrees"), "{err}");

    // Seed 9: DEX MUTF-8 decodes supplementary Unicode surrogate pairs and rejects wrong utf16_size.
    let mut mutf8_dex = vec![0u8; 256];
    mutf8_dex[..8].copy_from_slice(b"dex\n039\0");
    let mutf8_len = mutf8_dex.len() as u32;
    mutf8_dex[0x20..0x24].copy_from_slice(&mutf8_len.to_le_bytes());
    mutf8_dex[0x24..0x28].copy_from_slice(&0x70u32.to_le_bytes());
    mutf8_dex[0x28..0x2c].copy_from_slice(&0x1234_5678u32.to_le_bytes());
    mutf8_dex[0x38..0x3c].copy_from_slice(&1u32.to_le_bytes());
    mutf8_dex[0x3c..0x40].copy_from_slice(&0x70u32.to_le_bytes());
    mutf8_dex[0x40..0x44].copy_from_slice(&1u32.to_le_bytes());
    mutf8_dex[0x44..0x48].copy_from_slice(&0x74u32.to_le_bytes());
    mutf8_dex[0x60..0x64].copy_from_slice(&1u32.to_le_bytes());
    mutf8_dex[0x64..0x68].copy_from_slice(&0x80u32.to_le_bytes());
    mutf8_dex[0x70..0x74].copy_from_slice(&0xa0u32.to_le_bytes());
    mutf8_dex[0x74..0x78].copy_from_slice(&0u32.to_le_bytes());
    // "Lmyapp/V" (8) + U+1F600 as MUTF-8 surrogate pair (2 UTF-16 units, 6 bytes) + ";" (1) = 11 UTF-16 units.
    let mutf8_bytes: &[u8] = &[
        b'L', b'm', b'y', b'a', b'p', b'p', b'/', b'V', 0xED, 0xA0, 0xBD, 0xED, 0xB8, 0x80, b';',
    ];
    mutf8_dex[0xa0] = 11;
    mutf8_dex[0xa1..0xa1 + mutf8_bytes.len()].copy_from_slice(mutf8_bytes);
    mutf8_dex[0xa1 + mutf8_bytes.len()] = 0;
    let mutf8_ok_apk = build_zip(
        &[
            ("AndroidManifest.xml", b"manifest", 0),
            ("resources.arsc", b"res", 0),
            ("classes.dex", &mutf8_dex, 0),
            ("assets/app.plan", &plain_plan_bytes, 0),
            ("lib/arm64-v8a/libexact_android.so", &so, 0),
        ],
        true,
    );
    verify_hybrid_with(
        &mutf8_ok_apk,
        &HybridVerifyOptions::default(),
        &exp,
        &MockTools::plain("dev.exact.mapapp", false),
    )
    .expect("valid MUTF-8 supplementary Unicode DEX class descriptor must pass");

    mutf8_dex[0xa0] = 10; // wrong declared UTF-16 code-unit length
    let mutf8_bad_apk = build_zip(
        &[
            ("AndroidManifest.xml", b"manifest", 0),
            ("resources.arsc", b"res", 0),
            ("classes.dex", &mutf8_dex, 0),
            ("assets/app.plan", &plain_plan_bytes, 0),
            ("lib/arm64-v8a/libexact_android.so", &so, 0),
        ],
        true,
    );
    let err = verify_hybrid_with(
        &mutf8_bad_apk,
        &HybridVerifyOptions::default(),
        &exp,
        &MockTools::plain("dev.exact.mapapp", false),
    )
    .unwrap_err();
    assert!(err.contains("malformed DEX"), "{err}");

    // Valid native-view APK passes when plan, all 4 DEX classes, and shipped + unstripped .so match.
    verify_hybrid_with(
        &valid_nv_apk,
        &HybridVerifyOptions {
            expect_native_views: Some(true),
            unstripped_android: Some("android.so".into()),
            ..Default::default()
        },
        &exp,
        &nv_so_tools,
    )
    .expect("valid native-view APK must pass");
}

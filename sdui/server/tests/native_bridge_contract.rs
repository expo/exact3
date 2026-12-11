//! Cross-language native bridge contract tests (`LLP 1210.000`, `LLP 1020`, `P9`, `W1`).
//!
//! Verifies 1-to-1 symbol parity across:
//! - `sdui/include/exact_sdui.h` <-> `sdui/host/src/ffi.rs` <-> `sdui/apple/SduiBridge.swift`
//! - `sdui/android/ExactSduiBridge.kt` <-> `sdui/host/src/jni.rs` <-> `sdui/host/examples/sdui_android.rs`
//! - Mandatory `LLP 1020` Tier 2b WebView security jail invariants on iOS and Android.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("repo root")
        .to_path_buf()
}

fn extract_ident_after(src: &str, prefix: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let bytes = src.as_bytes();
    let mut pos = 0;
    while let Some(rel) = src[pos..].find(prefix) {
        let start = pos + rel + prefix.len();
        let mut end = start;
        while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
            end += 1;
        }
        if end > start && end < bytes.len() && bytes[end] == b'(' {
            out.insert(src[start..end].to_owned());
        }
        pos = end.max(pos + rel + 1);
    }
    out
}

fn extract_c_sdui_symbols(src: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let prefix = "exact_sdui_";
    let bytes = src.as_bytes();
    let mut pos = 0;
    while let Some(rel) = src[pos..].find(prefix) {
        let start = pos + rel;
        let mut end = start + prefix.len();
        while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
            end += 1;
        }
        if end < bytes.len() && bytes[end] == b'(' {
            out.insert(src[start..end].to_owned());
        }
        pos = end;
    }
    out
}

fn check_symbol_parity(
    expected: &BTreeSet<String>,
    actual: &BTreeSet<String>,
) -> Result<(), String> {
    let missing: Vec<_> = expected.difference(actual).cloned().collect();
    let extra: Vec<_> = actual.difference(expected).cloned().collect();
    if missing.is_empty() && extra.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "symbol mismatch: missing={missing:?}, extra={extra:?}"
        ))
    }
}

fn check_android_jail_source(kt: &str) -> Result<(), String> {
    if kt.contains("@JavascriptInterface") {
        return Err(
            "Android Tier 2b artifact WebView must never expose @JavascriptInterface".into(),
        );
    }
    for required in [
        "RENDERER_PRIORITY_BOUND",
        "allowFileAccess = false",
        "allowContentAccess = false",
        "domStorageEnabled = false",
        "databaseEnabled = false",
        "setGeolocationEnabled(false)",
        "setSupportMultipleWindows(false)",
        "shouldOverrideUrlLoading",
        "shouldInterceptRequest",
        "403",
        "Content-Security-Policy",
        "default-src 'none'",
        "connect-src 'none'",
        "frame-src 'none'",
        "object-src 'none'",
        "base-uri 'none'",
        "form-action 'none'",
        "WebViewCompat.addWebMessageListener",
        "exactArtifactBridge",
        "isMainFrame",
        "4096",
        "BottomSheetDialog",
        "webView.destroy()",
    ] {
        if !kt.contains(required) {
            return Err(format!(
                "ExactSduiBridge.kt missing Tier 2b invariant {required:?}"
            ));
        }
    }
    if kt.contains("data:image/svg+xml") {
        return Err("ExactSduiBridge.kt CSP must omit data:image/svg+xml".into());
    }
    Ok(())
}

#[test]
fn c_header_rust_ffi_and_swift_bridge_are_in_1_to_1_symbol_parity() {
    let root = repo_root();
    let header = fs::read_to_string(root.join("sdui/include/exact_sdui.h")).unwrap();
    let ffi = fs::read_to_string(root.join("sdui/host/src/ffi.rs")).unwrap();
    let swift = fs::read_to_string(root.join("sdui/apple/SduiBridge.swift")).unwrap();

    let header_syms = extract_c_sdui_symbols(&header);
    let ffi_syms = extract_c_sdui_symbols(&ffi);
    let swift_syms = extract_c_sdui_symbols(&swift);

    assert_eq!(
        header_syms.len(),
        28,
        "expected 28 exact_sdui_* C-ABI entry points"
    );
    check_symbol_parity(&header_syms, &ffi_syms).expect("exact_sdui.h <-> ffi.rs");
    check_symbol_parity(&header_syms, &swift_syms).expect("exact_sdui.h <-> SduiBridge.swift");
    assert!(header.contains("EXACT_SDUI_ERR_QUARANTINED = -6"));
    assert!(swift.contains("errQuarantined: Int32 = -6"));
}

#[test]
fn kotlin_bridge_and_rust_jni_are_in_1_to_1_symbol_parity() {
    let root = repo_root();
    let kt = fs::read_to_string(root.join("sdui/android/ExactSduiBridge.kt")).unwrap();
    let java =
        fs::read_to_string(root.join("apps/sdui-demo/android/ExactSduiBridge.java")).unwrap();
    let jni = fs::read_to_string(root.join("sdui/host/src/jni.rs")).unwrap();
    let example = fs::read_to_string(root.join("sdui/host/examples/sdui_android.rs")).unwrap();
    let cargo_toml = fs::read_to_string(root.join("sdui/host/Cargo.toml")).unwrap();

    let kotlin_natives = extract_ident_after(&kt, "external fun ");
    let java_natives: BTreeSet<String> = java
        .lines()
        .filter(|l| l.contains("public static native "))
        .filter_map(|l| {
            let before_paren = l.split('(').next()?;
            before_paren.split_whitespace().last().map(str::to_owned)
        })
        .collect();
    let jni_exports = extract_ident_after(&jni, "Java_dev_exact_sdui_ExactSduiBridge_");

    assert_eq!(
        kotlin_natives.len(),
        28,
        "expected 28 ExactSduiBridge JNI methods"
    );
    check_symbol_parity(&kotlin_natives, &jni_exports).expect("ExactSduiBridge.kt <-> jni.rs");
    check_symbol_parity(&kotlin_natives, &java_natives)
        .expect("ExactSduiBridge.kt <-> ExactSduiBridge.java");
    assert!(kt.contains("ERR_QUARANTINED: Int = -6"));
    assert!(java.contains("ERR_QUARANTINED = -6"));
    assert!(example.contains("exact_sdui_host::android_sdui_jni!()"));
    assert!(cargo_toml.contains("name = \"sdui_android\""));
    assert!(cargo_toml.contains("crate-type = [\"cdylib\"]"));
}

#[test]
fn apple_and_android_tier_2b_artifact_jails_enforce_llp_1020() {
    let root = repo_root();
    let swift = fs::read_to_string(root.join("sdui/apple/SduiBridge.swift")).unwrap();
    for required in [
        "WKWebsiteDataStore",
        ".nonPersistent()",
        "allowsInlineMediaPlayback = false",
        "mediaTypesRequiringUserActionForPlayback = .all",
        "javaScriptCanOpenWindowsAutomatically = false",
        "allowsLinkPreview = false",
        "WKContentRuleListStore.default().compileContentRuleList",
        "\"url-filter\":\".*\"",
        "Content-Security-Policy",
        "default-src 'none'",
        "connect-src 'none'",
        "frame-src 'none'",
        "object-src 'none'",
        "base-uri 'none'",
        "form-action 'none'",
        "WKContentWorld.world(",
        "WKScriptMessageHandler",
        "exactArtifactBridge",
        "frameInfo.isMainFrame",
        "4096",
        "removeScriptMessageHandler",
        "webViewWebContentProcessDidTerminate",
        "baseURL: nil",
    ] {
        // Match either explicit WKWebsiteDataStore or `.nonPersistent()` syntax.
        if required == "WKWebsiteDataStore" {
            assert!(swift.contains("websiteDataStore = .nonPersistent()"));
            continue;
        }
        assert!(
            swift.contains(required),
            "SduiBridge.swift missing Tier 2b invariant {required:?}"
        );
    }
    assert!(
        !swift.contains("data:image/svg+xml"),
        "SduiBridge.swift CSP must omit data:image/svg+xml"
    );

    let kt = fs::read_to_string(root.join("sdui/android/ExactSduiBridge.kt")).unwrap();
    check_android_jail_source(&kt).unwrap();
}

#[test]
fn hello_android_links_zero_sdui_host_bytes() {
    let root = repo_root();
    let android_cargo = fs::read_to_string(root.join("android/session/Cargo.toml")).unwrap();
    let hello_android =
        fs::read_to_string(root.join("android/session/tests/fixtures/hello_android.rs")).unwrap();
    assert!(!android_cargo.contains("exact-sdui"));
    assert!(!hello_android.contains("sdui"));
}

#[test]
fn seeded_native_bridge_contract_refuses_symbol_drift_and_javascript_interface() {
    let root = repo_root();
    let kt = fs::read_to_string(root.join("sdui/android/ExactSduiBridge.kt")).unwrap();
    let jni = fs::read_to_string(root.join("sdui/host/src/jni.rs")).unwrap();

    // Seeded mutation 1: drop one JNI export and verify parity fails closed.
    let broken_jni = jni.replace(
        "Java_dev_exact_sdui_ExactSduiBridge_nativePressNode",
        "removed",
    );
    let kotlin_natives = extract_ident_after(&kt, "external fun ");
    let broken_exports = extract_ident_after(&broken_jni, "Java_dev_exact_sdui_ExactSduiBridge_");
    assert!(check_symbol_parity(&kotlin_natives, &broken_exports).is_err());

    // Seeded mutation 2: drop one Swift C-ABI binding and verify parity fails closed.
    let header = fs::read_to_string(root.join("sdui/include/exact_sdui.h")).unwrap();
    let swift = fs::read_to_string(root.join("sdui/apple/SduiBridge.swift")).unwrap();
    let broken_swift = swift.replace("exact_sdui_copy_projected_scene_json", "removed");
    assert!(check_symbol_parity(
        &extract_c_sdui_symbols(&header),
        &extract_c_sdui_symbols(&broken_swift)
    )
    .is_err());

    // Seeded mutation 3: inject @JavascriptInterface in Kotlin and verify jail check fails closed.
    let unsafe_kt = format!("{kt}\n@JavascriptInterface fun leak() {{}}\n");
    assert!(check_android_jail_source(&unsafe_kt).is_err());
}

#[test]
fn native_tree_views_enforce_profile_split_ceilings_and_drive_sdui_demo() {
    let root = repo_root();
    let swift_tree = fs::read_to_string(root.join("sdui/apple/ExactSduiTreeView.swift")).unwrap();
    let android_tree =
        fs::read_to_string(root.join("sdui/android/ExactSduiTreeView.java")).unwrap();
    // Single canonical Android tree renderer (zero duplicate Kotlin/demo copies, LLP 1220.000 D5).
    assert!(
        !root.join("sdui/android/ExactSduiTreeView.kt").exists(),
        "duplicate ExactSduiTreeView.kt must remain deleted"
    );
    assert!(
        !root
            .join("apps/sdui-demo/android/ExactSduiTreeView.java")
            .exists(),
        "duplicate demo ExactSduiTreeView.java must remain deleted"
    );

    for (name, src) in [
        ("ExactSduiTreeView.swift", &swift_tree),
        ("ExactSduiTreeView.java", &android_tree),
    ] {
        for required in [
            "first_party",
            "sandboxed",
            "512",
            "4096",
            "16",
            "component-island",
            "Profile mismatch refused",
            "copyArenaProjectedSceneBin",
            "decodePrj1",
            "invokeServerAction",
            "takeWidgetEvent",
            "handleBridgeError",
            "errorBanner",
            "copyArenaLeafScene",
            "LeafVectorOverlayView",
        ] {
            assert!(
                src.contains(required),
                "{name} missing profile-split/ceiling/PRJ1/action/error guard {required:?}"
            );
        }
        // Reserved unrendered tags 10..=13 must NOT map to active tag names in PRJ1 decoders.
        for forbidden in ["\"select\"", "\"tabs\"", "\"table\"", "\"each\""] {
            assert!(
                !src.contains(forbidden),
                "{name} must refuse reserved unrendered tag {forbidden}"
            );
        }
    }
    assert!(swift_tree.contains("slider.isTracking"));
    assert!(swift_tree.contains("markedTextRange"));
    assert!(swift_tree.contains(".update(record:"));
    assert!(swift_tree.contains("case \"column\", \"row\", \"card\", \"grid\":"));
    assert!(swift_tree.contains("struct ChildKey"));
    assert!(swift_tree.contains("viewKey("));
    assert!(android_tree.contains("trackingSliders"));
    assert!(android_tree.contains("et.hasFocus()"));
    assert!(android_tree.contains("c.nodeIdx + \":\" + viewKey(c)"));

    // Verify single-source vocabulary alignment against exact_sdui_wire::vocab (`LLP 1222.000` D3).
    assert_eq!(exact_sdui_wire::vocab::SANDBOXED_RENDERED_KINDS.len(), 14);
    assert_eq!(exact_sdui_wire::vocab::CANONICAL_NUM_FMTS.len(), 10);
    assert!(exact_sdui_wire::vocab::CANONICAL_NUM_FMTS
        .iter()
        .all(|(_, name)| *name != "EUR" && *name != "GBP"));

    let vec_swift = fs::read_to_string(root.join("apple/vectors/swift/VectorView.swift")).unwrap();
    assert!(vec_swift.contains("private var record: VectorRecord"));
    assert!(vec_swift.contains("public func update(record newRecord: VectorRecord)"));

    let vec_java =
        fs::read_to_string(root.join("apps/sdui-demo/android/VectorChartView.java")).unwrap();
    assert!(vec_java.contains("cachedGradient"));

    // Both native demos must mount ExactSduiTreeView with live binary `/api/stream` push and zero hardcoded widgets.
    let ios_demo =
        fs::read_to_string(root.join("apps/sdui-demo/ios/SduiDemoViewController.swift")).unwrap();
    let android_demo =
        fs::read_to_string(root.join("apps/sdui-demo/android/SduiDemoMainActivity.java")).unwrap();
    assert!(ios_demo.contains("ExactSduiTreeView("));
    assert!(ios_demo.contains("remotePushBegin"));
    assert!(ios_demo.contains("remotePushFeed"));
    assert!(ios_demo.contains("remoteResumeCursor"));
    assert!(ios_demo.contains("X-Exact-Push-Epoch"));
    assert!(ios_demo.contains("unmountArena("));
    assert!(!ios_demo.contains("makeSlider("));
    assert!(!ios_demo.contains("Choose A"));
    assert!(android_demo.contains("new ExactSduiTreeView("));
    assert!(android_demo.contains("remotePushBegin"));
    assert!(android_demo.contains("remotePushFeed"));
    assert!(android_demo.contains("remoteResumeCursor"));
    assert!(android_demo.contains("X-Exact-Push-Epoch"));
    assert!(android_demo.contains("Long.toUnsignedString"));
    assert!(android_demo.contains("detachFromParent("));
    assert!(android_demo.contains("unmountArena("));
    assert!(!android_demo.contains("new SeekBar("));
    assert!(!android_demo.contains("Choose A"));
    assert!(root
        .join("sdui/apple/ExactSduiTreeViewTests.swift")
        .is_file());
    assert!(root
        .join("sdui/android/ExactSduiTreeViewTests.java")
        .is_file());
}

fn generate_native_ui_fixtures(dir: &Path) {
    use exact_sdui_server::JsonlCompiler;
    use exact_sdui_wire::{
        encode_frame, encode_stream_frame, CellDef, FormulaExpr, Frame, NodeAction, NodeAttr,
        NodeKind, Profile, ScalarValue, WireNode,
    };

    let digest: u64 = 0x1222_BEEF_CAFE;
    fs::create_dir_all(dir).unwrap();

    // 1. widget_text.x3wd: Column(0) -> Text("PlainText")(1) + Text(Cell(0))(2)
    let widget_text = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 9101,
            version: 1,
            cells: vec![CellDef {
                name: "n".into(),
                init: ScalarValue::Number(10.0),
            }],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![
                WireNode {
                    parent: u16::MAX,
                    kind: NodeKind::Column,
                    template_id: 1,
                    style_rule: 0,
                    attrs: vec![],
                    action: NodeAction::None,
                },
                WireNode {
                    parent: 0,
                    kind: NodeKind::Text,
                    template_id: 2,
                    style_rule: 0,
                    attrs: vec![NodeAttr::TextSink {
                        sink: 0,
                        expr: FormulaExpr::Lit(ScalarValue::Str("PlainText".into())),
                    }],
                    action: NodeAction::None,
                },
                WireNode {
                    parent: 0,
                    kind: NodeKind::Text,
                    template_id: 3,
                    style_rule: 0,
                    attrs: vec![NodeAttr::TextSink {
                        sink: 0,
                        expr: FormulaExpr::Cell(0),
                    }],
                    action: NodeAction::None,
                },
            ],
            style_ir: vec![],
        },
    );
    fs::write(dir.join("widget_text.x3wd"), &widget_text).unwrap();

    // 2. widget_button_row.x3wd: Row(0) -> Button("TapNow")(1) + Text("AfterSwap")(2)
    let widget_swap = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 9102,
            version: 1,
            cells: vec![],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![
                WireNode {
                    parent: u16::MAX,
                    kind: NodeKind::Row,
                    template_id: 1,
                    style_rule: 0,
                    attrs: vec![],
                    action: NodeAction::None,
                },
                WireNode {
                    parent: 0,
                    kind: NodeKind::Button,
                    template_id: 2,
                    style_rule: 0,
                    attrs: vec![NodeAttr::TextSink {
                        sink: 1,
                        expr: FormulaExpr::Lit(ScalarValue::Str("TapNow".into())),
                    }],
                    action: NodeAction::None,
                },
                WireNode {
                    parent: 0,
                    kind: NodeKind::Text,
                    template_id: 3,
                    style_rule: 0,
                    attrs: vec![NodeAttr::TextSink {
                        sink: 0,
                        expr: FormulaExpr::Lit(ScalarValue::Str("AfterSwap".into())),
                    }],
                    action: NodeAction::None,
                },
            ],
            style_ir: vec![],
        },
    );
    fs::write(dir.join("widget_button_row.x3wd"), &widget_swap).unwrap();

    // 3. widget_math_diag.x3wd: real JSONL-compiled quadratic math + flowchart diagram
    let jsonl = r#"
{"op":"init","id":"stem-ui","title":"Math & Diagram"}
{"op":"node","id":"root","kind":"column"}
{"op":"node","id":"m1","parent":"root","kind":"math","tex":"\\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}"}
{"op":"node","id":"d1","parent":"root","kind":"diagram","diagramKind":"flowchart","nodes":[{"id":"a","label":"Start"},{"id":"b","label":"End"}],"edges":[{"from":"a","to":"b","label":"next"}]}
{"op":"done"}
"#;
    let (frames, degraded) = JsonlCompiler::compile_document(jsonl).unwrap();
    assert_eq!(degraded, 0);
    let math_diag_skel = frames
        .iter()
        .find(|f| f.bytes.get(5) == Some(&2))
        .expect("sealed math/diagram Skeleton");
    fs::write(dir.join("widget_math_diag.x3wd"), &math_diag_skel.bytes).unwrap();

    // 4 & 5. remote_island_a.x3rs and remote_island_b.x3rs (same nodeIdx=1, different island!)
    let mk_remote = |skel_id: u64, comp: &str, slot: &str| -> Vec<u8> {
        let init = encode_frame(
            Profile::FirstParty,
            &Frame::Init {
                id: "isl".into(),
                title: "Islands".into(),
                envelope_digest: digest,
            },
        );
        let skel = encode_frame(
            Profile::FirstParty,
            &Frame::Skeleton {
                skeleton_id: skel_id,
                version: 1,
                cells: vec![],
                tables: vec![],
                calcs: vec![],
                series: vec![],
                nodes: vec![
                    WireNode {
                        parent: u16::MAX,
                        kind: NodeKind::Column,
                        template_id: 1,
                        style_rule: 0,
                        attrs: vec![],
                        action: NodeAction::None,
                    },
                    WireNode {
                        parent: 0,
                        kind: NodeKind::ComponentIsland,
                        template_id: 2,
                        style_rule: 0,
                        attrs: vec![NodeAttr::IslandRef {
                            component_id: comp.into(),
                            slot_name: slot.into(),
                            fallback_node: None,
                        }],
                        action: NodeAction::None,
                    },
                ],
                style_ir: vec![],
            },
        );
        let done = encode_frame(
            Profile::FirstParty,
            &Frame::Done {
                skeleton_id: skel_id,
            },
        );
        [
            encode_stream_frame(&init),
            encode_stream_frame(&skel),
            encode_stream_frame(&done),
        ]
        .concat()
    };
    fs::write(
        dir.join("remote_island_a.x3rs"),
        mk_remote(8101, "IslandA", "main"),
    )
    .unwrap();
    fs::write(
        dir.join("remote_island_b.x3rs"),
        mk_remote(8102, "IslandB", "alt"),
    )
    .unwrap();

    // 6. bad_reserved_tag.prj1: PRJ1 Full frame carrying reserved unrendered tag 10 (`select`)
    let mut bad_tag = Vec::new();
    bad_tag.extend_from_slice(b"PRJ1");
    bad_tag.push(1); // version
    bad_tag.push(1); // Full
    bad_tag.push(2); // Sandboxed
    bad_tag.extend_from_slice(&10u32.to_le_bytes()); // arena_id
    bad_tag.extend_from_slice(&9199u64.to_le_bytes()); // skeleton_id
    bad_tag.extend_from_slice(&99u32.to_le_bytes()); // revision
    bad_tag.extend_from_slice(&1u16.to_le_bytes()); // count = 1
    bad_tag.extend_from_slice(&0u16.to_le_bytes()); // nodeIdx
    bad_tag.extend_from_slice(&u16::MAX.to_le_bytes()); // parentIdx
    bad_tag.extend_from_slice(&1u32.to_le_bytes()); // slot
    bad_tag.push(10); // reserved unrendered `select` tag!
    bad_tag.extend_from_slice(&0u32.to_le_bytes()); // style
    bad_tag.extend_from_slice(&0u32.to_le_bytes()); // flags
    fs::write(dir.join("bad_reserved_tag.prj1"), &bad_tag).unwrap();

    // 7. bad_513_nodes.prj1: PRJ1 Full Sandboxed frame exceeding the 512-node ceiling
    let mut bad_513 = Vec::new();
    bad_513.extend_from_slice(b"PRJ1");
    bad_513.push(1); // version
    bad_513.push(1); // Full
    bad_513.push(2); // Sandboxed
    bad_513.extend_from_slice(&10u32.to_le_bytes());
    bad_513.extend_from_slice(&9200u64.to_le_bytes());
    bad_513.extend_from_slice(&100u32.to_le_bytes());
    bad_513.extend_from_slice(&513u16.to_le_bytes()); // > 512 ceiling!
    fs::write(dir.join("bad_513_nodes.prj1"), &bad_513).unwrap();
}

#[test]
fn native_ui_reconciliation_fixtures_and_optional_device_suites_pass() {
    use exact_sdui_host::decode_sdv1;
    use exact_sdui_host::ffi::{
        exact_sdui_copy_arena_leaf_scene, exact_sdui_copy_arena_projected_scene_bin,
        exact_sdui_deliver_x3rs_stream, exact_sdui_host_create, exact_sdui_host_destroy,
        exact_sdui_mount_x3wd_widget, exact_sdui_register_action, exact_sdui_register_component,
        exact_sdui_unmount_arena, exact_sdui_widget_set_number_cell, SDUI_ERR_BUFFER_TOO_SMALL,
        SDUI_OK,
    };
    use std::process::Command;

    let root = repo_root();
    let tmp = tempfile::tempdir().unwrap();
    let fx_dir = tmp.path().join("fixtures");
    generate_native_ui_fixtures(&fx_dir);

    // Always exercise every generated fixture in Rust via real C-ABI + PRJ1 + SDV1 (Linux + macOS).
    unsafe {
        let host = exact_sdui_host_create(4242, 0x1222_BEEF_CAFE, 844.0);
        assert!(!host.is_null());
        assert_eq!(
            exact_sdui_register_component(host, b"IslandA".as_ptr(), 7),
            SDUI_OK
        );
        assert_eq!(
            exact_sdui_register_component(host, b"IslandB".as_ptr(), 7),
            SDUI_OK
        );
        assert_eq!(
            exact_sdui_register_action(host, b"act_ok".as_ptr(), 6),
            SDUI_OK
        );

        let w_text = fs::read(fx_dir.join("widget_text.x3wd")).unwrap();
        for _ in 0..10 {
            assert_eq!(
                exact_sdui_mount_x3wd_widget(
                    host,
                    10,
                    100,
                    0xAA01,
                    w_text.as_ptr(),
                    w_text.len(),
                    b"fb".as_ptr(),
                    2
                ),
                SDUI_OK
            );
        }
        assert_eq!(
            exact_sdui_widget_set_number_cell(host, 10, 0, 42.0),
            SDUI_OK
        );

        let w_swap = fs::read(fx_dir.join("widget_button_row.x3wd")).unwrap();
        assert_eq!(
            exact_sdui_mount_x3wd_widget(
                host,
                10,
                101,
                0xAA02,
                w_swap.as_ptr(),
                w_swap.len(),
                b"fb".as_ptr(),
                2
            ),
            SDUI_OK
        );

        let r_a = fs::read(fx_dir.join("remote_island_a.x3rs")).unwrap();
        let r_b = fs::read(fx_dir.join("remote_island_b.x3rs")).unwrap();
        assert_eq!(
            exact_sdui_deliver_x3rs_stream(host, 20, 1, r_a.as_ptr(), r_a.len()),
            SDUI_OK
        );
        assert_eq!(
            exact_sdui_deliver_x3rs_stream(host, 20, 2, r_b.as_ptr(), r_b.len()),
            SDUI_OK
        );

        let w_stem = fs::read(fx_dir.join("widget_math_diag.x3wd")).unwrap();
        assert_eq!(
            exact_sdui_mount_x3wd_widget(
                host,
                30,
                300,
                0x3300,
                w_stem.as_ptr(),
                w_stem.len(),
                b"fb".as_ptr(),
                2
            ),
            SDUI_OK
        );
        for leaf_idx in [1u32, 2u32] {
            let mut len = 0usize;
            assert_eq!(
                exact_sdui_copy_arena_leaf_scene(
                    host,
                    30,
                    leaf_idx,
                    17.0,
                    std::ptr::null_mut(),
                    0,
                    &mut len
                ),
                SDUI_ERR_BUFFER_TOO_SMALL
            );
            let mut buf = vec![0u8; len];
            let mut written = 0usize;
            assert_eq!(
                exact_sdui_copy_arena_leaf_scene(
                    host,
                    30,
                    leaf_idx,
                    17.0,
                    buf.as_mut_ptr(),
                    buf.len(),
                    &mut written
                ),
                SDUI_OK
            );
            let sdv1 = decode_sdv1(&buf[..written]).expect("valid SDV1 fixture");
            assert!(!sdv1.runs.is_empty());
        }
        let mut prj_len = 0usize;
        assert_eq!(
            exact_sdui_copy_arena_projected_scene_bin(
                host,
                20,
                0,
                std::ptr::null_mut(),
                0,
                &mut prj_len
            ),
            SDUI_ERR_BUFFER_TOO_SMALL
        );
        assert!(prj_len >= 25);
        assert_eq!(exact_sdui_unmount_arena(host, 10), SDUI_OK);
        assert_eq!(exact_sdui_unmount_arena(host, 20), SDUI_OK);
        assert_eq!(exact_sdui_unmount_arena(host, 30), SDUI_OK);
        exact_sdui_host_destroy(host);
    }

    // Opt-in live iOS Simulator UIKit suite (executed on macOS hosts with EXACT_RUN_IOS_UI_TESTS=1).
    if std::env::var("EXACT_RUN_IOS_UI_TESTS").as_deref() == Ok("1") {
        let udid = std::env::var("EXACT_IOS_SIM_UDID").unwrap_or_else(|_| "booted".into());
        let out_dir = tmp.path().join("ios-ui-tests");
        let bundle = out_dir.join("SduiUiTests.app");
        let bundle_fx = bundle.join("fixtures");
        fs::create_dir_all(&bundle_fx).unwrap();
        for entry in fs::read_dir(&fx_dir).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), bundle_fx.join(entry.file_name())).unwrap();
        }
        let rust_target = root.join("target/sdui-demo-ios/rust-target");
        let st = Command::new("cargo")
            .args([
                "rustc",
                "--locked",
                "--manifest-path",
                root.join("Cargo.toml").to_str().unwrap(),
                "-p",
                "exact-sdui-host",
                "--release",
                "--lib",
                "--crate-type",
                "staticlib",
                "--target",
                "aarch64-apple-ios-sim",
                "--target-dir",
                rust_target.to_str().unwrap(),
            ])
            .status()
            .expect("cargo rustc ios");
        assert!(st.success(), "cargo rustc ios failed");
        let sdk = String::from_utf8(
            Command::new("xcrun")
                .args(["--sdk", "iphonesimulator", "--show-sdk-path"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_owned();
        let triple = "arm64-apple-ios16.0-simulator";
        let st_vec = Command::new("xcrun")
            .args([
                "--sdk",
                "iphonesimulator",
                "swiftc",
                "-parse-as-library",
                "-Osize",
                "-whole-module-optimization",
                "-swift-version",
                "5",
                "-module-name",
                "ExactVectors",
                "-sdk",
                &sdk,
                "-target",
                triple,
                "-emit-library",
                "-static",
                "-emit-module",
                "-emit-module-path",
                out_dir.join("ExactVectors.swiftmodule").to_str().unwrap(),
                root.join("apple/vectors/swift/VectorRecord.swift")
                    .to_str()
                    .unwrap(),
                root.join("apple/vectors/swift/VectorView.swift")
                    .to_str()
                    .unwrap(),
                "-o",
                out_dir.join("libExactVectors.a").to_str().unwrap(),
            ])
            .status()
            .expect("swiftc ExactVectors");
        assert!(st_vec.success(), "swiftc ExactVectors failed");

        let sdui_lib = rust_target.join("aarch64-apple-ios-sim/release/libexact_sdui_host.a");
        let st_app = Command::new("xcrun")
            .args([
                "--sdk",
                "iphonesimulator",
                "swiftc",
                "-parse-as-library",
                "-O",
                "-swift-version",
                "5",
                "-module-name",
                "SduiUiTests",
                "-sdk",
                &sdk,
                "-target",
                triple,
                "-import-objc-header",
                root.join("sdui/include/exact_sdui.h").to_str().unwrap(),
                "-I",
                out_dir.to_str().unwrap(),
                root.join("sdui/apple/SduiBridge.swift").to_str().unwrap(),
                root.join("sdui/apple/ExactSduiTreeView.swift")
                    .to_str()
                    .unwrap(),
                root.join("sdui/apple/ExactSduiTreeViewTests.swift")
                    .to_str()
                    .unwrap(),
                out_dir.join("libExactVectors.a").to_str().unwrap(),
                sdui_lib.to_str().unwrap(),
                "-framework",
                "UIKit",
                "-framework",
                "Foundation",
                "-framework",
                "CoreGraphics",
                "-framework",
                "QuartzCore",
                "-framework",
                "WebKit",
                "-liconv",
                "-o",
                bundle.join("SduiUiTests").to_str().unwrap(),
            ])
            .status()
            .expect("swiftc SduiUiTests");
        assert!(st_app.success(), "swiftc SduiUiTests failed");

        let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>SduiUiTests</string>
  <key>CFBundleIdentifier</key><string>com.exact.sduiuitests</string>
  <key>CFBundleName</key><string>SduiUiTests</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>LSRequiresIPhoneOS</key><true/>
  <key>UIApplicationSceneManifest</key>
  <dict>
    <key>UIApplicationSupportsMultipleScenes</key><false/>
    <key>UISceneConfigurations</key>
    <dict>
      <key>UIWindowSceneSessionRoleApplication</key>
      <array>
        <dict>
          <key>UISceneConfigurationName</key><string>Default Configuration</string>
        </dict>
      </array>
    </dict>
  </dict>
  <key>UILaunchScreen</key><dict/>
</dict></plist>"#;
        fs::write(bundle.join("Info.plist"), plist).unwrap();
        assert!(Command::new("codesign")
            .args(["--force", "--sign", "-", bundle.to_str().unwrap()])
            .status()
            .unwrap()
            .success());
        assert!(Command::new("xcrun")
            .args(["simctl", "install", &udid, bundle.to_str().unwrap()])
            .status()
            .unwrap()
            .success());
        let launch = Command::new("xcrun")
            .args([
                "simctl",
                "launch",
                "--console",
                &udid,
                "com.exact.sduiuitests",
            ])
            .output()
            .expect("simctl launch SduiUiTests");
        let stdout = String::from_utf8_lossy(&launch.stdout);
        let stderr = String::from_utf8_lossy(&launch.stderr);
        let _ = Command::new("xcrun")
            .args(["simctl", "uninstall", &udid, "com.exact.sduiuitests"])
            .status();
        assert!(
            launch.status.success() && stdout.contains("IOS_SDUI_TREE_VIEW_TESTS_PASSED"),
            "iOS UI reconciliation suite failed:\nstatus: {:?}\nstdout: {stdout}\nstderr: {stderr}",
            launch.status
        );
    }

    // Opt-in live Android Emulator View suite (executed when EXACT_RUN_ANDROID_UI_TESTS=1).
    if std::env::var("EXACT_RUN_ANDROID_UI_TESTS").as_deref() == Ok("1") {
        let sdk = std::env::var("ANDROID_HOME")
            .unwrap_or_else(|_| format!("{}/Library/Android/sdk", std::env::var("HOME").unwrap()));
        let latest_dir = |parent: &str| -> PathBuf {
            let mut dirs: Vec<_> = fs::read_dir(parent)
                .unwrap()
                .filter_map(|e| e.ok().map(|x| x.path()))
                .filter(|p| p.is_dir())
                .collect();
            dirs.sort();
            dirs.pop().expect("SDK dir")
        };
        let build_tools = latest_dir(&format!("{sdk}/build-tools"));
        let platform_jar = latest_dir(&format!("{sdk}/platforms")).join("android.jar");
        let ndk_dir = latest_dir(&format!("{sdk}/ndk"));
        let host_os = if cfg!(target_os = "macos") {
            "darwin"
        } else {
            "linux"
        };
        let cc_arm64 = ndk_dir.join(format!(
            "toolchains/llvm/prebuilt/{host_os}-x86_64/bin/aarch64-linux-android35-clang"
        ));
        let adb = PathBuf::from(&sdk).join("platform-tools/adb");

        let rust_target = root.join("target/sdui-demo-android/rust-target");
        assert!(Command::new("cargo")
            .env("CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER", &cc_arm64)
            .args([
                "build",
                "--locked",
                "--manifest-path",
                root.join("Cargo.toml").to_str().unwrap(),
                "-p",
                "exact-sdui-host",
                "--release",
                "--example",
                "sdui_android",
                "--target",
                "aarch64-linux-android",
                "--target-dir",
                rust_target.to_str().unwrap(),
            ])
            .status()
            .unwrap()
            .success());
        let stage = tmp.path().join("android-ui-tests");
        fs::create_dir_all(stage.join("src/dev/exact/sdui")).unwrap();
        fs::create_dir_all(stage.join("src/dev/exact/sduidemo")).unwrap();
        fs::create_dir_all(stage.join("classes")).unwrap();
        fs::create_dir_all(stage.join("apk/lib/arm64-v8a")).unwrap();
        fs::create_dir_all(stage.join("apk/assets/fixtures")).unwrap();
        fs::copy(
            rust_target.join("aarch64-linux-android/release/examples/libsdui_android.so"),
            stage.join("apk/lib/arm64-v8a/libsdui_android.so"),
        )
        .unwrap();
        for entry in fs::read_dir(&fx_dir).unwrap() {
            let entry = entry.unwrap();
            fs::copy(
                entry.path(),
                stage.join("apk/assets/fixtures").join(entry.file_name()),
            )
            .unwrap();
        }
        let manifest = r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="dev.exact.sduiuitests">
  <uses-sdk android:minSdkVersion="26" android:targetSdkVersion="35" />
  <application android:label="Exact SDUI UI Tests" android:extractNativeLibs="true">
    <activity android:name="dev.exact.sduidemo.ExactSduiTreeViewTests" android:exported="true" />
  </application>
</manifest>"#;
        fs::write(stage.join("AndroidManifest.xml"), manifest).unwrap();
        assert!(Command::new(build_tools.join("aapt2"))
            .args([
                "link",
                "-I",
                platform_jar.to_str().unwrap(),
                "--manifest",
                stage.join("AndroidManifest.xml").to_str().unwrap(),
                "-o",
                stage.join("unsigned.apk").to_str().unwrap(),
            ])
            .status()
            .unwrap()
            .success());
        fs::copy(
            root.join("apps/sdui-demo/android/ExactSduiBridge.java"),
            stage.join("src/dev/exact/sdui/ExactSduiBridge.java"),
        )
        .unwrap();
        fs::copy(
            root.join("sdui/android/ExactSduiTreeView.java"),
            stage.join("src/dev/exact/sdui/ExactSduiTreeView.java"),
        )
        .unwrap();
        fs::copy(
            root.join("apps/sdui-demo/android/VectorChartView.java"),
            stage.join("src/dev/exact/sduidemo/VectorChartView.java"),
        )
        .unwrap();
        fs::copy(
            root.join("sdui/android/ExactSduiTreeViewTests.java"),
            stage.join("src/dev/exact/sduidemo/ExactSduiTreeViewTests.java"),
        )
        .unwrap();
        let java_home = std::env::var("JAVA_HOME")
            .ok()
            .map(PathBuf::from)
            .filter(|p| p.join("bin/javac").is_file())
            .or_else(|| {
                let studio_jbr =
                    PathBuf::from("/Applications/Android Studio.app/Contents/jbr/Contents/Home");
                studio_jbr.join("bin/javac").is_file().then_some(studio_jbr)
            });
        let find_jdk_bin = |tool: &str| -> PathBuf {
            if let Some(ref jh) = java_home {
                let p = jh.join("bin").join(tool);
                if p.is_file() {
                    return p;
                }
            }
            PathBuf::from(tool)
        };
        let jdk_path_env = java_home.as_ref().map(|jh| {
            let existing = std::env::var("PATH").unwrap_or_default();
            format!("{}:{existing}", jh.join("bin").display())
        });
        assert!(Command::new(find_jdk_bin("javac"))
            .args([
                "--release",
                "11",
                "-classpath",
                platform_jar.to_str().unwrap(),
                "-d",
                stage.join("classes").to_str().unwrap(),
                stage
                    .join("src/dev/exact/sdui/ExactSduiBridge.java")
                    .to_str()
                    .unwrap(),
                stage
                    .join("src/dev/exact/sdui/ExactSduiTreeView.java")
                    .to_str()
                    .unwrap(),
                stage
                    .join("src/dev/exact/sduidemo/VectorChartView.java")
                    .to_str()
                    .unwrap(),
                stage
                    .join("src/dev/exact/sduidemo/ExactSduiTreeViewTests.java")
                    .to_str()
                    .unwrap(),
            ])
            .status()
            .unwrap()
            .success());
        let mut class_files = Vec::new();
        fn collect_classes(dir: &Path, out: &mut Vec<String>) {
            for e in fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    collect_classes(&p, out);
                } else if p.extension().and_then(|s| s.to_str()) == Some("class") {
                    out.push(p.to_str().unwrap().to_owned());
                }
            }
        }
        collect_classes(&stage.join("classes"), &mut class_files);
        let mut d8 = Command::new(build_tools.join("d8"));
        if let Some(ref jh) = java_home {
            d8.env("JAVA_HOME", jh);
        }
        if let Some(ref path_env) = jdk_path_env {
            d8.env("PATH", path_env);
        }
        d8.args([
            "--release",
            "--min-api",
            "26",
            "--lib",
            platform_jar.to_str().unwrap(),
            "--output",
            stage.join("apk").to_str().unwrap(),
        ]);
        for cf in &class_files {
            d8.arg(cf);
        }
        assert!(d8.status().unwrap().success());
        fs::copy(stage.join("unsigned.apk"), stage.join("raw.apk")).unwrap();
        assert!(Command::new("zip")
            .current_dir(stage.join("apk"))
            .args([
                "-q",
                "-r",
                stage.join("raw.apk").to_str().unwrap(),
                "classes.dex",
                "assets"
            ])
            .status()
            .unwrap()
            .success());
        assert!(Command::new("zip")
            .current_dir(stage.join("apk"))
            .args([
                "-q",
                "-0",
                "-r",
                stage.join("raw.apk").to_str().unwrap(),
                "lib"
            ])
            .status()
            .unwrap()
            .success());
        assert!(Command::new(build_tools.join("zipalign"))
            .args([
                "-f",
                "-p",
                "4",
                stage.join("raw.apk").to_str().unwrap(),
                stage.join("aligned.apk").to_str().unwrap(),
            ])
            .status()
            .unwrap()
            .success());
        let ks = stage.join("test.keystore");
        assert!(Command::new(find_jdk_bin("keytool"))
            .args([
                "-genkeypair",
                "-keystore",
                ks.to_str().unwrap(),
                "-storepass",
                "android",
                "-alias",
                "debug",
                "-keypass",
                "android",
                "-keyalg",
                "RSA",
                "-keysize",
                "2048",
                "-validity",
                "10000",
                "-dname",
                "CN=Exact SDUI Test,O=Exact,C=US",
            ])
            .status()
            .unwrap()
            .success());
        let mut apksigner = Command::new(build_tools.join("apksigner"));
        if let Some(ref jh) = java_home {
            apksigner.env("JAVA_HOME", jh);
        }
        if let Some(ref path_env) = jdk_path_env {
            apksigner.env("PATH", path_env);
        }
        assert!(apksigner
            .args([
                "sign",
                "--ks",
                ks.to_str().unwrap(),
                "--ks-pass",
                "pass:android",
                "--key-pass",
                "pass:android",
                "--out",
                stage.join("SduiUiTests.apk").to_str().unwrap(),
                stage.join("aligned.apk").to_str().unwrap(),
            ])
            .status()
            .unwrap()
            .success());
        let _ = Command::new(&adb)
            .args(["uninstall", "dev.exact.sduiuitests"])
            .status();
        let _ = Command::new(&adb).args(["logcat", "-c"]).status();
        assert!(Command::new(&adb)
            .args([
                "install",
                "-r",
                stage.join("SduiUiTests.apk").to_str().unwrap()
            ])
            .status()
            .unwrap()
            .success());
        assert!(Command::new(&adb)
            .args([
                "shell",
                "am",
                "start",
                "-W",
                "-n",
                "dev.exact.sduiuitests/dev.exact.sduidemo.ExactSduiTreeViewTests"
            ])
            .status()
            .unwrap()
            .success());
        let mut logs = String::new();
        for _ in 0..30 {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let out = Command::new(&adb)
                .args(["logcat", "-d", "-s", "ExactSduiUiTest", "AndroidRuntime:E"])
                .output()
                .unwrap();
            logs = String::from_utf8_lossy(&out.stdout).into_owned();
            if logs.contains("ANDROID_SDUI_TREE_VIEW_TESTS_PASSED")
                || logs.contains("ANDROID_SDUI_TREE_VIEW_TESTS_FAILED")
            {
                break;
            }
        }
        let _ = Command::new(&adb)
            .args(["uninstall", "dev.exact.sduiuitests"])
            .status();
        assert!(
            logs.contains("ANDROID_SDUI_TREE_VIEW_TESTS_PASSED")
                && !logs.contains("ANDROID_SDUI_TREE_VIEW_TESTS_FAILED")
                && !logs.contains("FATAL EXCEPTION"),
            "Android UI reconciliation suite failed:\n{logs}"
        );
    }
}

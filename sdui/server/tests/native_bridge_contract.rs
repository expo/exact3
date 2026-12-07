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
        20,
        "expected 20 exact_sdui_* C-ABI entry points"
    );
    check_symbol_parity(&header_syms, &ffi_syms).expect("exact_sdui.h <-> ffi.rs");
    check_symbol_parity(&header_syms, &swift_syms).expect("exact_sdui.h <-> SduiBridge.swift");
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
        20,
        "expected 20 ExactSduiBridge JNI methods"
    );
    check_symbol_parity(&kotlin_natives, &jni_exports).expect("ExactSduiBridge.kt <-> jni.rs");
    check_symbol_parity(&kotlin_natives, &java_natives)
        .expect("ExactSduiBridge.kt <-> ExactSduiBridge.java");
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
            "16",
            "component-island",
            "Profile mismatch refused",
            "copyArenaProjectedSceneBin",
            "decodePrj1",
        ] {
            assert!(
                src.contains(required),
                "{name} missing profile-split/ceiling/PRJ1 guard {required:?}"
            );
        }
    }
    assert!(swift_tree.contains("slider.isTracking"));
    assert!(swift_tree.contains("markedTextRange"));
    assert!(swift_tree.contains(".update(record:"));
    assert!(android_tree.contains("trackingSliders"));
    assert!(android_tree.contains("et.hasFocus()"));

    let vec_swift = fs::read_to_string(root.join("apple/vectors/swift/VectorView.swift")).unwrap();
    assert!(vec_swift.contains("private var record: VectorRecord"));
    assert!(vec_swift.contains("public func update(record newRecord: VectorRecord)"));

    let vec_java =
        fs::read_to_string(root.join("apps/sdui-demo/android/VectorChartView.java")).unwrap();
    assert!(vec_java.contains("cachedGradient"));

    // Both native demos must mount ExactSduiTreeView with zero hardcoded Mortgage sliders or Quiz buttons.
    let ios_demo =
        fs::read_to_string(root.join("apps/sdui-demo/ios/SduiDemoViewController.swift")).unwrap();
    let android_demo =
        fs::read_to_string(root.join("apps/sdui-demo/android/SduiDemoMainActivity.java")).unwrap();
    assert!(ios_demo.contains("ExactSduiTreeView("));
    assert!(!ios_demo.contains("makeSlider("));
    assert!(!ios_demo.contains("Choose A"));
    assert!(android_demo.contains("new ExactSduiTreeView("));
    assert!(!android_demo.contains("new SeekBar("));
    assert!(!android_demo.contains("Choose A"));
}

//! End-to-end web publication tests for package-declared `web.assets` (LLP 1203 D3).

use std::fs;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn build(app: &Path, out: &Path) -> exact_op::Envelope {
    exact_static_web::build(&exact_static_web::Build {
        app: app.into(),
        out: out.into(),
        development: false,
        fragment: None,
    })
}

fn app_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::copy(
        root().join("apps/hello/app.json"),
        dir.path().join("app.json"),
    )
    .unwrap();
    fs::write(
        dir.path().join("app.contract"),
        "component App\n  view\n    text \"hello\"\n",
    )
    .unwrap();
    dir
}

#[test]
fn package_web_assets_publish_under_package_prefix_and_affect_fingerprint() {
    let dir = app_dir();
    fs::write(
        dir.path().join("package.json"),
        r#"{"name":"fixture-app","dependencies":{"@fixture/backend-web":"1.0.0"}}"#,
    )
    .unwrap();
    let pkg = dir.path().join("node_modules/@fixture/backend-web");
    fs::create_dir_all(pkg.join("wasm")).unwrap();
    fs::create_dir_all(pkg.join("js")).unwrap();
    fs::write(
        pkg.join("package.json"),
        r#"{"name":"@fixture/backend-web","version":"1.0.0"}"#,
    )
    .unwrap();
    fs::write(
        pkg.join("exact.json"),
        r#"{"name":"@fixture/backend-web","web":{"assets":["wasm/engine.wasm","js/loader.js"]}}"#,
    )
    .unwrap();
    let wasm_v1 = b"\0asm\x01\0\0\0";
    let js_v1 = b"export function boot() { return 1; }\n";
    fs::write(pkg.join("wasm/engine.wasm"), wasm_v1).unwrap();
    fs::write(pkg.join("js/loader.js"), js_v1).unwrap();

    let out1 = dir.path().join("site1");
    let first = build(dir.path(), &out1);
    assert_eq!(first.exit_code, 0, "{:?}", first.findings);
    assert_eq!(
        fs::read(out1.join("assets/@fixture/backend-web/wasm/engine.wasm")).unwrap(),
        wasm_v1
    );
    assert_eq!(
        fs::read(out1.join("assets/@fixture/backend-web/js/loader.js")).unwrap(),
        js_v1
    );

    // Changing a package asset updates the build input fingerprint.
    let js_v2 = b"export function boot() { return 2; }\n";
    fs::write(pkg.join("js/loader.js"), js_v2).unwrap();
    let out2 = dir.path().join("site2");
    let second = build(dir.path(), &out2);
    assert_eq!(second.exit_code, 0, "{:?}", second.findings);
    assert_eq!(
        fs::read(out2.join("assets/@fixture/backend-web/js/loader.js")).unwrap(),
        js_v2
    );
    assert_ne!(
        first.receipt.input["inputs_sha256"],
        second.receipt.input["inputs_sha256"]
    );
}

#[test]
fn seeded_package_web_asset_refusals_block_publication_without_output() {
    for (label, assets_json, expected) in [
        ("traversal", r#"["../secret.txt"]"#, "../secret.txt"),
        ("absolute", r#"["/etc/passwd"]"#, "/etc/passwd"),
        ("missing", r#"["wasm/missing.wasm"]"#, "wasm/missing.wasm"),
    ] {
        let dir = app_dir();
        fs::write(
            dir.path().join("package.json"),
            r#"{"name":"fixture-app","dependencies":{"bad-pkg":"1.0.0"}}"#,
        )
        .unwrap();
        let pkg = dir.path().join("node_modules/bad-pkg");
        fs::create_dir_all(&pkg).unwrap();
        fs::write(
            pkg.join("package.json"),
            r#"{"name":"bad-pkg","version":"1.0.0"}"#,
        )
        .unwrap();
        fs::write(
            pkg.join("exact.json"),
            format!(r#"{{"name":"bad-pkg","web":{{"assets":{assets_json}}}}}"#),
        )
        .unwrap();
        let out = dir.path().join(format!("out-{label}"));
        let refused = build(dir.path(), &out);
        assert_ne!(refused.exit_code, 0, "seed `{label}` must fail loudly");
        assert!(
            refused.findings[0].message.contains(expected),
            "seed `{label}` expected `{expected}` in {:?}",
            refused.findings
        );
        assert!(!out.exists(), "seed `{label}` must not publish output");
    }
}

#[test]
fn apps_without_package_web_assets_emit_zero_extra_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("hello-site");
    let built = build(&root().join("apps/hello"), &out);
    assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    assert!(
        !out.join("assets").exists(),
        "hello must emit zero package assets (P9)"
    );
}

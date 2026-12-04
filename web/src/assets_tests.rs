//! Unit tests for package-declared `web.assets` collection and W1 refusals (LLP 1203 D3).

use super::{collect_package_assets, Collected};
use std::fs;

fn make_pkg(exact_json: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("exact.json"), exact_json).unwrap();
    dir
}

#[test]
fn package_web_assets_are_collected_fingerprinted_and_emitted() {
    let dir = make_pkg(
        r#"{"name":"@fixture/backend-web","web":{"assets":["wasm/engine.wasm","js/loader.js"]}}"#,
    );
    fs::create_dir_all(dir.path().join("wasm")).unwrap();
    fs::create_dir_all(dir.path().join("js")).unwrap();
    let wasm_bytes = b"\0asm\x01\0\0\0";
    let js_bytes = b"export const init = () => 1;\n";
    fs::write(dir.path().join("wasm/engine.wasm"), wasm_bytes).unwrap();
    fs::write(dir.path().join("js/loader.js"), js_bytes).unwrap();

    let mut collected = Collected::default();
    collect_package_assets(
        "@fixture/backend-web",
        dir.path(),
        None,
        true,
        &mut collected,
    )
    .unwrap();

    assert_eq!(collected.reads, 2);
    assert_eq!(collected.hashed, wasm_bytes.len() + js_bytes.len());
    assert_eq!(
        collected
            .files
            .get("assets/@fixture/backend-web/wasm/engine.wasm")
            .map(Vec::as_slice),
        Some(wasm_bytes.as_slice())
    );
    assert_eq!(
        collected
            .files
            .get("assets/@fixture/backend-web/js/loader.js")
            .map(Vec::as_slice),
        Some(js_bytes.as_slice())
    );
    assert!(collected
        .fingerprints
        .contains_key("assets/@fixture/backend-web/wasm/engine.wasm"));
    assert!(collected
        .fingerprints
        .contains_key("assets/@fixture/backend-web/js/loader.js"));
}

#[test]
fn package_without_web_assets_emits_zero_bytes() {
    let dir = make_pkg(r#"{"name":"plain-pkg"}"#);
    let mut collected = Collected::default();
    collect_package_assets("plain-pkg", dir.path(), None, true, &mut collected).unwrap();
    assert!(collected.files.is_empty());
    assert!(collected.fingerprints.is_empty());
    assert_eq!(collected.reads, 0);
    assert_eq!(collected.hashed, 0);
}

#[test]
fn seeded_invalid_package_names_are_refused() {
    let dir = make_pkg(r#"{"web":{"assets":["a.js"]}}"#);
    fs::write(dir.path().join("a.js"), b"1").unwrap();
    for bad in [
        "",
        "   ",
        ".",
        "..",
        "../escape",
        "/leading",
        "trailing/",
        "@",
        "@/",
        "@scope",
        "@scope/",
        "@scope/a/b",
        "a/b",
        "a\\b",
        "@../pkg",
        "@scope/..",
    ] {
        let mut collected = Collected::default();
        let err = collect_package_assets(bad, dir.path(), None, true, &mut collected)
            .expect_err(&format!("package name `{bad}` must be refused"));
        assert!(err.contains("Invalid package name"), "`{bad}`: {err}");
    }
}

#[test]
fn seeded_traversal_absolute_missing_and_malformed_web_assets_are_refused() {
    // Path traversal.
    let dir = make_pkg(r#"{"web":{"assets":["../secret.txt"]}}"#);
    let mut collected = Collected::default();
    let err =
        collect_package_assets("demo-pkg", dir.path(), None, true, &mut collected).unwrap_err();
    assert!(err.contains("../secret.txt"), "{err}");

    // Absolute path.
    let dir = make_pkg(r#"{"web":{"assets":["/etc/passwd"]}}"#);
    let mut collected = Collected::default();
    let err =
        collect_package_assets("demo-pkg", dir.path(), None, true, &mut collected).unwrap_err();
    assert!(err.contains("/etc/passwd"), "{err}");

    // Missing declared file.
    let dir = make_pkg(r#"{"web":{"assets":["wasm/missing.wasm"]}}"#);
    let mut collected = Collected::default();
    let err =
        collect_package_assets("demo-pkg", dir.path(), None, true, &mut collected).unwrap_err();
    assert!(err.contains("assets/demo-pkg/wasm/missing.wasm"), "{err}");

    // Duplicate entry in web.assets.
    let dir = make_pkg(r#"{"web":{"assets":["a.js","a.js"]}}"#);
    fs::write(dir.path().join("a.js"), b"1").unwrap();
    let mut collected = Collected::default();
    let err =
        collect_package_assets("demo-pkg", dir.path(), None, true, &mut collected).unwrap_err();
    assert!(err.contains("more than once"), "{err}");

    // Malformed `web.assets` (not an array).
    let dir = make_pkg(r#"{"web":{"assets":"a.js"}}"#);
    let mut collected = Collected::default();
    let err =
        collect_package_assets("demo-pkg", dir.path(), None, true, &mut collected).unwrap_err();
    assert!(err.contains("web.assets"), "{err}");
}

#[test]
#[cfg(unix)]
fn seeded_package_asset_symlink_escape_is_refused() {
    let dir = make_pkg(r#"{"web":{"assets":["escape.wasm"]}}"#);
    let outside = tempfile::NamedTempFile::new().unwrap();
    fs::write(outside.path(), b"\0asm\x01\0\0\0").unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("escape.wasm")).unwrap();

    let mut collected = Collected::default();
    let err =
        collect_package_assets("demo-pkg", dir.path(), None, true, &mut collected).unwrap_err();
    assert!(err.contains("escapes the package"), "{err}");
}

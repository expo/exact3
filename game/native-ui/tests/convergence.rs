//! LLP 1210.006 convergence invariants (D1, D2, D3).
//!
//! Keeps shipping game crates free of legacy UI dependencies (`exact-kernel`,
//! `exact-runner`, `vendor/taffy`), duplicate `FrameExecutor`/`BridgeWorld`
//! layers, and default `wgpu` links.

#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

const FORBIDDEN_MANIFEST_TOKENS: &[&str] = &["exact-kernel", "exact-runner", "vendor/taffy"];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("game/native-ui lives two levels below repo root")
        .to_path_buf()
}

fn collect_cargo_manifests(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).expect("read directory");
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if name == "target" || name == "node_modules" || name == ".git" {
            continue;
        }
        if path.is_dir() {
            collect_cargo_manifests(&path, out);
        } else if name == "Cargo.toml" {
            out.push(path);
        }
    }
}

fn scan_manifest(path: &Path, text: &str) -> Result<(), String> {
    for (index, line) in text.lines().enumerate() {
        for forbidden in FORBIDDEN_MANIFEST_TOKENS {
            if line.contains(forbidden) {
                return Err(format!(
                    "{}:{} references forbidden dependency `{forbidden}`",
                    path.display(),
                    index + 1
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn d1_no_legacy_ui_crates_in_game_and_app_manifests() {
    let root = repo_root();
    let mut manifests = Vec::new();
    collect_cargo_manifests(&root.join("game"), &mut manifests);
    for rel in [
        "apple/world/Cargo.toml",
        "apps/plant-life/Cargo.toml",
        "apps/chronobounce/Cargo.toml",
    ] {
        manifests.push(root.join(rel));
    }
    assert!(
        manifests.len() >= 10,
        "expected to inspect game and app Cargo.toml files"
    );

    let mut violations = Vec::new();
    for manifest in &manifests {
        let text = fs::read_to_string(manifest)
            .unwrap_or_else(|err| panic!("read {}: {err}", manifest.display()));
        if let Err(reason) = scan_manifest(manifest, &text) {
            violations.push(reason);
        }
    }
    assert!(
        violations.is_empty(),
        "forbidden legacy UI crate references found:\n{}",
        violations.join("\n")
    );
}

#[test]
fn seeded_d1_scanner_refuses_legacy_ui_manifest_tokens() {
    for token in FORBIDDEN_MANIFEST_TOKENS {
        let sample = format!("[dependencies]\nfoo = {{ path = \"../../{token}\" }}\n");
        let err = scan_manifest(Path::new("seeded/Cargo.toml"), &sample)
            .expect_err("seeded forbidden token must be refused");
        assert!(err.contains(token), "unexpected error: {err}");
    }
}

#[test]
fn d1_native_ui_gates_dev_hot_reload_and_dev_preview_off_by_default() {
    let root = repo_root();
    let manifest = fs::read_to_string(root.join("game/native-ui/Cargo.toml"))
        .expect("read game/native-ui/Cargo.toml");
    assert!(
        manifest.contains("default = []"),
        "game/native-ui must enable no dev features by default"
    );
    assert!(
        manifest.contains("dev-hot-reload = ["),
        "game/native-ui must gate compiler/hot-reload behind dev-hot-reload"
    );
    assert!(
        manifest.contains("dev-preview = ["),
        "game/native-ui must gate macOS AppKit preview behind dev-preview"
    );
    for dep in [
        "contract =",
        "exact-js-ibex-compile =",
        "exact-game-native =",
    ] {
        let line = manifest
            .lines()
            .find(|l| l.trim_start().starts_with(dep))
            .unwrap_or_else(|| panic!("missing dependency line `{dep}`"));
        assert!(
            line.contains("optional = true"),
            "`{dep}` must be optional in game/native-ui/Cargo.toml: {line}"
        );
    }
}

#[test]
fn d2_single_frame_executor_and_consolidated_apple_world() {
    let root = repo_root();
    assert!(
        !root.join("game/mount/src/executor.rs").exists(),
        "duplicate FrameExecutor in game/mount/src/executor.rs must stay deleted"
    );
    let mount_lib =
        fs::read_to_string(root.join("game/mount/src/lib.rs")).expect("read game/mount/src/lib.rs");
    assert!(
        mount_lib.contains("exact_gpu_device::pacing::"),
        "game/mount must consume exact_gpu_device::pacing::FrameExecutor directly"
    );
    for rel in ["apple/world/src/lib.rs", "apple/world/src/ffi.rs"] {
        let src = fs::read_to_string(root.join(rel)).expect("read apple/world source");
        assert!(
            !src.contains("struct BridgeWorld"),
            "{rel} must not define duplicate BridgeWorld"
        );
        assert!(
            !src.contains("struct WorldSession"),
            "{rel} must not define duplicate WorldSession"
        );
    }
}

#[test]
fn d3_wgpu_excluded_from_shipping_game_and_web_defaults() {
    let root = repo_root();
    let native_manifest = fs::read_to_string(root.join("game/native/Cargo.toml"))
        .expect("read game/native/Cargo.toml");
    assert!(
        native_manifest.contains("default = []"),
        "game/native/Cargo.toml must not enable wgpu in default features"
    );
    assert!(
        !native_manifest.contains("default = [\"wgpu\"]"),
        "game/native/Cargo.toml must not include wgpu in default features"
    );

    let web_manifest =
        fs::read_to_string(root.join("gpu/web/Cargo.toml")).expect("read gpu/web/Cargo.toml");
    assert!(
        web_manifest.contains("default = []"),
        "gpu/web/Cargo.toml must keep default features empty"
    );
    let wgpu_dep = web_manifest
        .lines()
        .find(|l| l.trim_start().starts_with("exact-gpu-wgpu ="))
        .expect("exact-gpu-wgpu dependency line in gpu/web/Cargo.toml");
    assert!(
        wgpu_dep.contains("optional = true"),
        "exact-gpu-wgpu must be optional in gpu/web/Cargo.toml: {wgpu_dep}"
    );
}

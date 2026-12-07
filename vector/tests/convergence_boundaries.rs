//! W1 checks for LLP 1221.000 compiled-artifact and graphics convergence
//! boundaries across the `gpu/`, `game/`, and root workspaces.

use std::path::Path;
use std::process::Command;

fn repo_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("workspace root")
}

fn metadata(manifest: &Path) -> serde_json::Value {
    let out = Command::new(env!("CARGO"))
        .args(["metadata", "--offline", "--no-deps", "--format-version", "1"])
        .arg("--manifest-path")
        .arg(manifest)
        .output()
        .expect("run cargo metadata");
    assert!(
        out.status.success(),
        "cargo metadata failed for {}: {}",
        manifest.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("parse cargo metadata")
}

fn check_gpu_leaf(meta: &serde_json::Value, gpu_dir: &str) -> Result<(), String> {
    for pkg in meta["packages"].as_array().expect("packages") {
        let name = pkg["name"].as_str().unwrap_or("");
        for dep in pkg["dependencies"].as_array().expect("deps") {
            let path = dep["path"].as_str().unwrap_or("");
            if !path.is_empty() && !path.starts_with(gpu_dir) {
                return Err(format!("{name} depends on non-gpu path {path}"));
            }
        }
    }
    Ok(())
}

fn check_root_isolation(meta: &serde_json::Value) -> Result<(), String> {
    const FORBIDDEN_CRATES: &[&str] = &["wgpu", "naga", "objc2-metal"];
    for pkg in meta["packages"].as_array().expect("packages") {
        let name = pkg["name"].as_str().unwrap_or("");
        for dep in pkg["dependencies"].as_array().expect("deps") {
            let dep_name = dep["name"].as_str().unwrap_or("");
            let path = dep["path"].as_str().unwrap_or("");
            if path.contains("/game/") || path.ends_with("/game") {
                return Err(format!("{name} depends on game path {path}"));
            }
            if FORBIDDEN_CRATES.contains(&dep_name) {
                return Err(format!("{name} depends on forbidden GPU crate {dep_name}"));
            }
            if matches!(name, "exact-vector" | "exact-svg-parse" | "exact-painted") && dep_name.contains("interim") {
                return Err(format!("{name} retains retiring interim dep {dep_name}"));
            }
        }
    }
    Ok(())
}

#[test]
fn llp_1221_workspace_boundaries_and_retirements_hold() {
    let root = repo_root();
    let gpu_dir = format!("{}/gpu/", root.display());
    check_gpu_leaf(&metadata(&root.join("gpu/Cargo.toml")), &gpu_dir).expect("gpu/ must remain a pure leaf workspace");
    check_root_isolation(&metadata(&root.join("Cargo.toml"))).expect("root must retain zero game/ or GPU crate edges");

    let game_meta = metadata(&root.join("game/Cargo.toml"));
    let rc = game_meta["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "exact-game-render-core")
        .expect("exact-game-render-core");
    let normal_naga: Vec<_> =
        rc["dependencies"].as_array().unwrap().iter().filter(|d| d["name"] == "naga" && d["kind"].is_null()).collect();
    assert!(normal_naga.is_empty(), "render-core normal naga deps: {normal_naga:?}");

    assert!(!root.join("game/native-ui").exists(), "game/native-ui must stay retired");
    assert!(root.join("game/fixtures/chronobounce/Cargo.toml").is_file());
    assert!(root.join("apps/chronobounce/app.contract").is_file());
}

#[test]
fn seeded_boundary_violations_are_refused() {
    let bad_gpu = serde_json::json!({
        "packages": [{"name": "exact-gpu-device", "dependencies": [{"name": "exact-game-core", "path": "/repo/game/core"}]}]
    });
    assert!(check_gpu_leaf(&bad_gpu, "/repo/gpu/").is_err());

    let bad_root = serde_json::json!({
        "packages": [{"name": "exact-apple-tool", "dependencies": [{"name": "wgpu", "path": null}]}]
    });
    assert!(check_root_isolation(&bad_root).is_err());
}

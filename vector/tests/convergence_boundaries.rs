//! W1 checks for LLP 1221.000 and LLP 1233.000 compiled-artifact and graphics
//! convergence boundaries across the `gpu/`, `game/`, and root workspaces.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::process::Command;

fn repo_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("workspace root")
}

fn metadata(manifest: &Path, no_deps: bool) -> serde_json::Value {
    let mut cmd = Command::new(env!("CARGO"));
    cmd.args(["metadata", "--offline", "--format-version", "1"]);
    if no_deps {
        cmd.arg("--no-deps");
    }
    let out = cmd.arg("--manifest-path").arg(manifest).output().expect("run cargo metadata");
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

/// Checks resolved normal (`kind: null`) dependencies in the root workspace:
/// - Only `exact-canvas-painter` and `exact-canvas-painter-dash` may reach
///   deferred `exact-canvas-painter` or `exact-gpu-painter` (directly or
///   transitively) along resolved normal edges (`LLP 1233.000` D2.2).
/// - No workspace member may depend on the deleted legacy crates
///   (`exact-textflow`, `exact-svg-filter`, `exact-engine-host`,
///   `exact-scene-focus`, `exact-runner`, `taffy`).
/// - Only `contract` may have an unconditional direct normal dependency on
///   `exact-kernel` (the remaining 4 crates — `exact-core-engine`, `exact-scene`,
///   `exact-scene-images`, `exact-svg-file` — keep `exact-kernel` strictly
///   optional behind opt-in features).
fn check_root_painter_allowlist(meta: &serde_json::Value) -> Result<(), String> {
    const PAINTER_TARGETS: &[&str] = &["exact-canvas-painter", "exact-gpu-painter"];
    const PAINTER_ALLOWLIST: &[&str] = &["exact-canvas-painter", "exact-canvas-painter-dash"];
    const RETIRED_CRATES: &[&str] =
        &["exact-textflow", "exact-svg-filter", "exact-engine-host", "exact-scene-focus", "exact-runner", "taffy"];
    const DIRECT_KERNEL_ALLOWLIST: &[&str] =
        &["contract", "exact-core-engine", "exact-scene", "exact-scene-images", "exact-svg-file"];

    let mut id_to_name: BTreeMap<&str, &str> = BTreeMap::new();
    for pkg in meta["packages"].as_array().expect("packages") {
        if let (Some(id), Some(name)) = (pkg["id"].as_str(), pkg["name"].as_str()) {
            id_to_name.insert(id, name);
        }
    }
    let workspace_members: BTreeSet<&str> =
        meta["workspace_members"].as_array().expect("workspace_members").iter().filter_map(|v| v.as_str()).collect();

    let mut normal_edges: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for node in meta["resolve"]["nodes"].as_array().expect("resolve.nodes") {
        let id = node["id"].as_str().expect("node.id");
        let mut deps = Vec::new();
        for dep in node["deps"].as_array().expect("node.deps") {
            let is_normal =
                dep["dep_kinds"].as_array().map(|kinds| kinds.iter().any(|k| k["kind"].is_null())).unwrap_or(false);
            if is_normal {
                if let Some(pkg_id) = dep["pkg"].as_str() {
                    deps.push(pkg_id);
                }
            }
        }
        normal_edges.insert(id, deps);
    }

    for &member_id in &workspace_members {
        let member_name = id_to_name.get(member_id).copied().unwrap_or(member_id);
        if let Some(direct) = normal_edges.get(member_id) {
            for &dep_id in direct {
                let dep_name = id_to_name.get(dep_id).copied().unwrap_or(dep_id);
                if RETIRED_CRATES.contains(&dep_name) {
                    return Err(format!("{member_name} has a direct normal dependency on retired crate {dep_name}"));
                }
                if dep_name == "exact-kernel" && !DIRECT_KERNEL_ALLOWLIST.contains(&member_name) {
                    return Err(format!("{member_name} has an unexpected direct normal dependency on exact-kernel"));
                }
            }
        }
        if PAINTER_ALLOWLIST.contains(&member_name) {
            continue;
        }
        let mut seen = BTreeSet::new();
        let mut queue = VecDeque::new();
        if let Some(direct) = normal_edges.get(member_id) {
            for &d in direct {
                if seen.insert(d) {
                    queue.push_back(d);
                }
            }
        }
        while let Some(curr) = queue.pop_front() {
            let curr_name = id_to_name.get(curr).copied().unwrap_or(curr);
            if PAINTER_TARGETS.contains(&curr_name) {
                return Err(format!(
                    "{member_name} reaches deferred painter crate {curr_name} along resolved normal deps"
                ));
            }
            if let Some(nexts) = normal_edges.get(curr) {
                for &n in nexts {
                    if seen.insert(n) {
                        queue.push_back(n);
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn llp_1221_workspace_boundaries_and_retirements_hold() {
    let root = repo_root();
    let gpu_dir = format!("{}/gpu/", root.display());
    check_gpu_leaf(&metadata(&root.join("gpu/Cargo.toml"), true), &gpu_dir)
        .expect("gpu/ must remain a pure leaf workspace");
    let root_meta = metadata(&root.join("Cargo.toml"), false);
    check_root_isolation(&root_meta).expect("root must retain zero game/ or GPU crate edges");
    check_root_painter_allowlist(&root_meta).expect("resolved root deferred painter allowlist must hold");

    let game_meta = metadata(&root.join("game/Cargo.toml"), true);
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

    // Seed (a): indirect transitive painter edge through an intermediary crate is refused.
    let indirect_painter = serde_json::json!({
        "packages": [
            {"id": "host#0.1.0", "name": "exact-host"},
            {"id": "mid#0.1.0", "name": "exact-mid"},
            {"id": "painter#0.1.0", "name": "exact-canvas-painter"}
        ],
        "workspace_members": ["host#0.1.0", "mid#0.1.0", "painter#0.1.0"],
        "resolve": {
            "nodes": [
                {"id": "host#0.1.0", "deps": [{"pkg": "mid#0.1.0", "dep_kinds": [{"kind": null}]}]},
                {"id": "mid#0.1.0", "deps": [{"pkg": "painter#0.1.0", "dep_kinds": [{"kind": null}]}]},
                {"id": "painter#0.1.0", "deps": []}
            ]
        }
    });
    assert!(check_root_painter_allowlist(&indirect_painter).is_err());

    // Seed (b): optional disabled dependency (listed in manifest dependencies, absent from resolve.nodes) is admitted.
    let optional_disabled = serde_json::json!({
        "packages": [
            {"id": "host#0.1.0", "name": "exact-host", "dependencies": [{"name": "exact-canvas-painter", "optional": true}]},
            {"id": "painter#0.1.0", "name": "exact-canvas-painter", "dependencies": []}
        ],
        "workspace_members": ["host#0.1.0", "painter#0.1.0"],
        "resolve": {
            "nodes": [
                {"id": "host#0.1.0", "deps": []},
                {"id": "painter#0.1.0", "deps": []}
            ]
        }
    });
    assert!(check_root_painter_allowlist(&optional_disabled).is_ok());

    // Seed (c): direct normal dependency on any retired crate (e.g. exact-textflow,
    // exact-svg-filter, exact-engine-host, exact-scene-focus) is refused even from exact-kernel.
    for retired in ["exact-textflow", "exact-svg-filter", "exact-engine-host", "exact-scene-focus"] {
        let seeded = serde_json::json!({
            "packages": [
                {"id": "k#0.1.0", "name": "exact-kernel"},
                {"id": "r#0.1.0", "name": retired}
            ],
            "workspace_members": ["k#0.1.0", "r#0.1.0"],
            "resolve": {
                "nodes": [
                    {"id": "k#0.1.0", "deps": [{"pkg": "r#0.1.0", "dep_kinds": [{"kind": null}]}]},
                    {"id": "r#0.1.0", "deps": []}
                ]
            }
        });
        assert!(check_root_painter_allowlist(&seeded).is_err(), "retired crate {retired} must be refused");
    }

    // Seed (d): adding a direct normal exact-kernel edge back to a decoupled crate
    // (e.g. exact-static-web or exact-plan-kernel-helpers) is refused, while allowlisted
    // remaining edges (e.g. contract) are admitted.
    let readded_kernel = serde_json::json!({
        "packages": [
            {"id": "web#0.1.0", "name": "exact-static-web"},
            {"id": "k#0.1.0", "name": "exact-kernel"}
        ],
        "workspace_members": ["web#0.1.0", "k#0.1.0"],
        "resolve": {
            "nodes": [
                {"id": "web#0.1.0", "deps": [{"pkg": "k#0.1.0", "dep_kinds": [{"kind": null}]}]},
                {"id": "k#0.1.0", "deps": []}
            ]
        }
    });
    assert!(check_root_painter_allowlist(&readded_kernel).is_err());

    let allowlisted_kernel = serde_json::json!({
        "packages": [
            {"id": "c#0.1.0", "name": "contract"},
            {"id": "k#0.1.0", "name": "exact-kernel"}
        ],
        "workspace_members": ["c#0.1.0", "k#0.1.0"],
        "resolve": {
            "nodes": [
                {"id": "c#0.1.0", "deps": [{"pkg": "k#0.1.0", "dep_kinds": [{"kind": null}]}]},
                {"id": "k#0.1.0", "deps": []}
            ]
        }
    });
    assert!(check_root_painter_allowlist(&allowlisted_kernel).is_ok());
}

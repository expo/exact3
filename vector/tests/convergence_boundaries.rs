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
/// - Only `exact-kernel` (and `exact-textflow` itself) may directly depend on
///   `exact-textflow` along resolved normal edges, and no non-`exact-kernel`
///   crate may reach `exact-textflow` without traversing `exact-kernel`.
fn check_root_painter_allowlist(meta: &serde_json::Value) -> Result<(), String> {
    const PAINTER_TARGETS: &[&str] = &["exact-canvas-painter", "exact-gpu-painter"];
    const PAINTER_ALLOWLIST: &[&str] = &["exact-canvas-painter", "exact-canvas-painter-dash"];
    const TEXTFLOW_ALLOWLIST: &[&str] = &["exact-kernel", "exact-textflow"];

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
        if !TEXTFLOW_ALLOWLIST.contains(&member_name) {
            for legacy in ["exact-textflow", "exact-svg-filter"] {
                if let Some(direct) = normal_edges.get(member_id) {
                    for &dep_id in direct {
                        if id_to_name.get(dep_id).copied() == Some(legacy) {
                            return Err(format!("{member_name} has a direct normal dependency on {legacy}"));
                        }
                    }
                }
                // Verify member cannot reach legacy textflow/svg-filter along resolved normal edges
                // without passing through exact-kernel.
                let mut tf_seen = BTreeSet::new();
                let mut tf_queue = VecDeque::new();
                if let Some(direct) = normal_edges.get(member_id) {
                    for &d in direct {
                        if id_to_name.get(d).copied() != Some("exact-kernel") && tf_seen.insert(d) {
                            tf_queue.push_back(d);
                        }
                    }
                }
                while let Some(curr) = tf_queue.pop_front() {
                    let curr_name = id_to_name.get(curr).copied().unwrap_or(curr);
                    if curr_name == legacy {
                        return Err(format!(
                            "{member_name} reaches {legacy} along resolved normal deps outside exact-kernel"
                        ));
                    }
                    if let Some(nexts) = normal_edges.get(curr) {
                        for &n in nexts {
                            if id_to_name.get(n).copied() != Some("exact-kernel") && tf_seen.insert(n) {
                                tf_queue.push_back(n);
                            }
                        }
                    }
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

    // Seed (c): direct normal dependency exact-core-engine -> exact-textflow is refused.
    let direct_textflow = serde_json::json!({
        "packages": [
            {"id": "ce#0.1.0", "name": "exact-core-engine"},
            {"id": "tf#0.1.0", "name": "exact-textflow"}
        ],
        "workspace_members": ["ce#0.1.0", "tf#0.1.0"],
        "resolve": {
            "nodes": [
                {"id": "ce#0.1.0", "deps": [{"pkg": "tf#0.1.0", "dep_kinds": [{"kind": null}]}]},
                {"id": "tf#0.1.0", "deps": []}
            ]
        }
    });
    assert!(check_root_painter_allowlist(&direct_textflow).is_err());

    // Seed (d): any non-exact-kernel crate (e.g. exact-kernel-style) directly or transitively
    // depending on exact-textflow outside exact-kernel is refused, while exact-kernel -> exact-textflow
    // is admitted.
    let style_textflow = serde_json::json!({
        "packages": [
            {"id": "lower#0.1.0", "name": "contract-lower"},
            {"id": "style#0.1.0", "name": "exact-kernel-style"},
            {"id": "tf#0.1.0", "name": "exact-textflow"}
        ],
        "workspace_members": ["lower#0.1.0", "style#0.1.0", "tf#0.1.0"],
        "resolve": {
            "nodes": [
                {"id": "lower#0.1.0", "deps": [{"pkg": "style#0.1.0", "dep_kinds": [{"kind": null}]}]},
                {"id": "style#0.1.0", "deps": [{"pkg": "tf#0.1.0", "dep_kinds": [{"kind": null}]}]},
                {"id": "tf#0.1.0", "deps": []}
            ]
        }
    });
    assert!(check_root_painter_allowlist(&style_textflow).is_err());

    let kernel_only_textflow = serde_json::json!({
        "packages": [
            {"id": "k#0.1.0", "name": "exact-kernel"},
            {"id": "c#0.1.0", "name": "contract"},
            {"id": "tf#0.1.0", "name": "exact-textflow"}
        ],
        "workspace_members": ["k#0.1.0", "c#0.1.0", "tf#0.1.0"],
        "resolve": {
            "nodes": [
                {"id": "c#0.1.0", "deps": [{"pkg": "k#0.1.0", "dep_kinds": [{"kind": null}]}]},
                {"id": "k#0.1.0", "deps": [{"pkg": "tf#0.1.0", "dep_kinds": [{"kind": null}]}]},
                {"id": "tf#0.1.0", "deps": []}
            ]
        }
    });
    assert!(check_root_painter_allowlist(&kernel_only_textflow).is_ok());

    // Seed (e): any non-exact-kernel crate (e.g. exact-kernel-style) reaching exact-svg-filter
    // outside exact-kernel is refused, while exact-kernel -> exact-svg-filter is admitted.
    let style_svg_filter = serde_json::json!({
        "packages": [
            {"id": "style#0.1.0", "name": "exact-kernel-style"},
            {"id": "sf#0.1.0", "name": "exact-svg-filter"}
        ],
        "workspace_members": ["style#0.1.0", "sf#0.1.0"],
        "resolve": {
            "nodes": [
                {"id": "style#0.1.0", "deps": [{"pkg": "sf#0.1.0", "dep_kinds": [{"kind": null}]}]},
                {"id": "sf#0.1.0", "deps": []}
            ]
        }
    });
    assert!(check_root_painter_allowlist(&style_svg_filter).is_err());
}

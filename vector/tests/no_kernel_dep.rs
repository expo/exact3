//! W1 dependency-isolation check for `exact-vector` and `exact-svg-parse`
//! (`LLP 1221.000` D2.1, `LLP 1210.000` D6).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::process::Command;

const FORBIDDEN: &[&str] = &["exact-kernel", "taffy", "exact-engine-interim", "exact-runner"];

fn normal_closure(root_manifest: &Path, package: &str) -> BTreeSet<String> {
    let out = Command::new("cargo")
        .args(["metadata", "--offline", "--format-version=1", "--manifest-path"])
        .arg(root_manifest)
        .output()
        .expect("run cargo metadata");
    assert!(out.status.success(), "cargo metadata failed: {}", String::from_utf8_lossy(&out.stderr));
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).expect("parse metadata JSON");
    let packages = meta["packages"].as_array().expect("packages");
    let id_to_name: BTreeMap<&str, &str> =
        packages.iter().map(|p| (p["id"].as_str().unwrap(), p["name"].as_str().unwrap())).collect();
    let root_id = packages
        .iter()
        .find(|p| p["name"].as_str() == Some(package))
        .unwrap_or_else(|| panic!("package {package} not found in metadata"))["id"]
        .as_str()
        .unwrap();

    let nodes = meta["resolve"]["nodes"].as_array().expect("resolve.nodes");
    let node_by_id: BTreeMap<&str, &serde_json::Value> = nodes.iter().map(|n| (n["id"].as_str().unwrap(), n)).collect();

    let mut seen = BTreeSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(root_id);
    while let Some(id) = queue.pop_front() {
        if !seen.insert(id) {
            continue;
        }
        if let Some(node) = node_by_id.get(id) {
            for dep in node["deps"].as_array().into_iter().flatten() {
                let is_normal =
                    dep["dep_kinds"].as_array().is_some_and(|kinds| kinds.iter().any(|k| k["kind"].is_null()));
                if is_normal {
                    if let Some(pkg) = dep["pkg"].as_str() {
                        queue.push_back(pkg);
                    }
                }
            }
        }
    }
    seen.into_iter().filter_map(|id| id_to_name.get(id).map(|name| (*name).to_owned())).collect()
}

fn check_no_forbidden(closure: &BTreeSet<String>) -> Result<(), String> {
    let hits: Vec<&str> = FORBIDDEN.iter().copied().filter(|name| closure.contains(*name)).collect();
    if hits.is_empty() {
        Ok(())
    } else {
        Err(format!("forbidden retiring dependencies reached runtime vector graph: {}", hits.join(", ")))
    }
}

#[test]
fn exact_vector_and_svg_parse_link_zero_kernel_or_layout() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.toml");
    let vec_closure = normal_closure(&root, "exact-vector");
    assert!(vec_closure.contains("exact-svg-parse"), "exact-vector must depend on exact-svg-parse");
    check_no_forbidden(&vec_closure).expect("exact-vector normal closure must be kernel-free");

    let parse_closure = normal_closure(&root, "exact-svg-parse");
    assert!(!parse_closure.contains("exact-plan"), "exact-svg-parse must remain a plan-free leaf");
    check_no_forbidden(&parse_closure).expect("exact-svg-parse normal closure must be kernel- and layout-free");
}

#[test]
fn seeded_exact_kernel_dependency_is_refused() {
    let mut closure = BTreeSet::new();
    closure.insert("exact-vector".to_owned());
    closure.insert("exact-svg-parse".to_owned());
    closure.insert("exact-kernel".to_owned());
    let err = check_no_forbidden(&closure).expect_err("seeded exact-kernel dep must be refused");
    assert!(err.contains("exact-kernel"), "diagnostic must name exact-kernel: {err}");
}

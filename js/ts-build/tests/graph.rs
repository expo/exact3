use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

#[test]
fn only_the_ios_simulator_builder_can_reach_the_build_driver() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--offline",
            "--no-deps",
            "--format-version=1",
            "--manifest-path",
        ])
        .arg(&root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
    let packages: BTreeMap<_, _> = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["name"].as_str().unwrap(), p))
        .collect();
    for (root, reaches_contract) in [
        // The development simulator builds app.ts through exact-apple-tool.
        // Check the actual device libraries independently of that host tool.
        ("exact-session-ios", true),
        ("exact-apple-session", true),
        ("exact-apple-images", true),
        ("exact-apple-shown", true),
        ("exact-session", true),
        ("caltrain", true),
        ("exact-session-host", false),
        ("exact-session-api", false),
        ("exact-studio-api", false),
    ] {
        assert!(packages.contains_key(root), "missing graph root {root}");
        let mut driver_users = BTreeSet::new();
        let mut pending = vec![root];
        let mut visited = BTreeSet::new();
        while let Some(name) = pending.pop() {
            if visited.insert(name) {
                if let Some(package) = packages.get(name) {
                    pending.extend(
                        package["dependencies"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter(|dependency| dependency["kind"].is_null())
                            .map(|dependency| dependency["name"].as_str().unwrap())
                            .inspect(|dep| {
                                if *dep == "exact-js-ts-build" {
                                    driver_users.insert(name);
                                }
                            }),
                    );
                }
            }
        }
        assert_eq!(
            visited.contains("contract"),
            reaches_contract,
            "{root} compiler dependency reachability changed"
        );
        let expected_users = if root == "exact-session-ios" {
            BTreeSet::from(["exact-apple-tool"])
        } else {
            BTreeSet::new()
        };
        assert_eq!(
            driver_users, expected_users,
            "{root} build driver dependencies"
        );
    }
}

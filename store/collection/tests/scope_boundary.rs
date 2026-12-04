//! Verify LLP 1203 D1 (`1203/pay-for-use`):
//! - `exact-collection` stays strictly scoped to Step 1 (`exact-collection-api` + `exact-store-api`),
//!   with zero sync engines, HTTP stacks, or external-backend crates.
//! - Apps that do not opt into `store/` (`exact-core`, `exact-apple-session`, `exact-static-web`)
//!   carry zero normal dependencies on `exact-store-*` or `exact-collection*` (P9 `0 B`).
#![forbid(unsafe_code)]

use std::path::Path;
use std::process::Command;

fn normal_tree(manifest_dir: &Path, package: &str, locked: bool) -> Vec<String> {
    let mut cmd = Command::new(env!("CARGO"));
    cmd.current_dir(manifest_dir).args([
        "tree",
        "--offline",
        "--edges",
        "normal",
        "--prefix",
        "none",
        "--format",
        "{p}",
        "-p",
        package,
    ]);
    if locked {
        cmd.arg("--locked");
    }
    let out = cmd.output().expect("run cargo tree");
    assert!(
        out.status.success(),
        "cargo tree failed for {package}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .expect("utf8 stdout")
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

fn check_no_store_deps(package: &str, deps: &[String]) -> Result<(), String> {
    let forbidden: Vec<&str> = deps
        .iter()
        .map(String::as_str)
        .filter(|name| name.starts_with("exact-store-") || name.starts_with("exact-collection"))
        .collect();
    if forbidden.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "package `{package}` violates 1203/pay-for-use (P9): unexpected store dependencies {forbidden:?}"
        ))
    }
}

#[test]
fn collection_stays_at_step1_and_non_store_targets_pay_zero_store_deps() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));

    // 1. `exact-collection` workspace normal dependency closure stays strictly at Step 1
    //    with zero SQLite, HTTP, or sync-engine crates.
    let collection_deps = normal_tree(root, "exact-collection", true);
    let mut exact_deps: Vec<String> = collection_deps
        .iter()
        .filter(|name| name.starts_with("exact-"))
        .cloned()
        .collect();
    exact_deps.sort();
    exact_deps.dedup();
    assert_eq!(
        exact_deps,
        vec![
            "exact-collection".to_owned(),
            "exact-collection-api".to_owned(),
            "exact-store-api".to_owned(),
        ],
        "exact-collection must remain strictly Step 1 with zero sync/HTTP/SQLite workspace deps"
    );
    for forbidden in [
        "rusqlite",
        "libsqlite3-sys",
        "reqwest",
        "hyper",
        "tokio",
        "ureq",
    ] {
        assert!(
            !collection_deps.iter().any(|d| d == forbidden),
            "exact-collection must not depend on {forbidden}: {collection_deps:?}"
        );
    }

    // 2. Core UI, Apple host, and static web targets pull zero `store/` crates (P9: 0 B).
    for pkg in ["exact-core", "exact-apple-session", "exact-static-web"] {
        let deps = normal_tree(root, pkg, true);
        check_no_store_deps(pkg, &deps).expect("zero store deps");
    }

    // 3. W1 seeded-fault check: a forbidden store edge is refused visibly.
    let seeded = vec!["exact-core".to_owned(), "exact-store-sqlite".to_owned()];
    let err = check_no_store_deps("exact-core", &seeded).expect_err("seeded dep must fail");
    assert!(
        err.contains("exact-store-sqlite"),
        "unexpected error: {err}"
    );
}

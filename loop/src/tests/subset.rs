use super::Repo;
use crate::{
    hourly::{commands_for, hourly_on, planned_private_targets, subset::Selection, Pruning},
    units::{Platform, Units},
};
use serde_json::{json, Value};
use std::fs;

#[test]
fn subset_keeps_whole_commands_and_required_publishers() {
    let repo = Repo::new();
    repo.write_units(
        r#"
---
check = "cargo build --offline -p leaf --lib"
gate = false
warm = true
paths = ["leaf"]
exclusive = ["cache:fixture"]
publishes = "cache:fixture"
---
prepare = "touch target/prepared"
check = "test -f target/prepared"
requires = ["true"]
prebuilt = ["cache:fixture"]
gate = false
package = "leaf"
paths = ["leaf"]
---
prepare = "touch target/prepared"
check = "test -f target/prepared"
requires = ["true"]
prebuilt = ["cache:fixture"]
gate = false
paths = ["app"]
---
check = "false"
gate = false
paths = ["spare"]
"#,
    );
    let units = Units::load(repo.directory.path(), None).unwrap();
    let platform = Platform::Macos;
    let list = commands_for(&units, platform);
    let selected = Selection::full(list).select(&units, platform, &["row-002".into()]).unwrap();
    let ids: Vec<_> = selected.commands.iter().map(|row| row.units.as_slice()).collect();
    assert_eq!(ids, [&["row-000"][..], &["row-001", "row-002"]]);
    assert_eq!(selected.subset.unwrap().units, ["row-002"]);
    assert_eq!(
        selected.commands[1].command,
        "prepare: touch target/prepared\ncheck: test -f target/prepared"
    );
}

#[test]
fn subset_refuses_every_unheld_unit_before_dispatch() {
    let repo = Repo::new();
    let root = repo.directory.path();
    let cache = repo.cache.path();
    repo.write_units(
        r#"
---
check = "touch target/unwanted"
gate = false
platform = "linux"
paths = ["leaf"]
---
check = "true"
gate = true
measured_ms = 1
budget_ms = 100
linux_budget_ms = 100
platform = "linux"
paths = ["leaf"]
---
check = "false"
gate = false
paths = ["leaf"]
"#,
    );
    let only = ["row-000,missing-a,row-002,row-001,missing-b".into()];
    let refusal = hourly_on(
        root,
        cache,
        Platform::Linux,
        Pruning::BeforeRun,
        0,
        (crate::hourly::Tier::Hourly, &only),
        crate::hourly::timings::Timings::load,
    )
    .unwrap_err();
    for expected in [
        "missing-a: unknown unit",
        "missing-b: unknown unit",
        "row-001: blocking unit (use scripts/gate)",
        "row-002: assigned to macos",
        "Choose hourly units assigned to this host.",
    ] {
        assert!(refusal.contains(expected), "{refusal}");
    }
    assert!(!root.join("target/unwanted").exists());
    assert!(fs::read_dir(cache.join("hourly-subset")).is_err());
}

#[test]
fn subset_publication_preserves_full_records_baselines_and_private_targets() {
    let repo = Repo::new();
    let root = repo.directory.path();
    let cache = repo.cache.path();
    repo.write(
        "leaf/src/lib.rs",
        r#"
#[test]
fn full_run_targets_are_reused() {
    let compiled = std::path::Path::new(env!("CARGO_TARGET_DIR"));
    assert!(compiled.ends_with("target/hourly/prebuilt-artifacts"), "{compiled:?}");
    let private = std::env::var_os("EXACT_HOURLY_PRIVATE_TARGET").unwrap();
    let warm = std::path::Path::new(&private).join("warm");
    assert_eq!(std::fs::read(&warm).unwrap(), b"full-run output", "{warm:?}");
}
"#,
    );
    repo.write_units(
        r#"
---
check = "cargo test --offline -p leaf --lib"
gate = false
platform = "linux"
paths = ["leaf"]
exclusive = ["cache:fixture"]
publishes = "cache:fixture"
---
check = "test -d target"
gate = false
platform = "linux"
paths = ["leaf"]
---
check = "false"
gate = false
exclusive = ["simulator"]
paths = ["leaf"]
---
check = "touch unselected-ran"
gate = false
platform = "linux"
paths = ["leaf"]
"#,
    );
    let records = crate::hourly::timings::RECORD_PATHS.checkout().1;
    let ceilings = crate::pieces::REPLAY_PATHS.checkout().1;
    let controls = [
        (crate::hourly::timings::RECORD_PATHS.0[1], records.as_str()),
        (
            "loop/src/hourly/dispatcher-baseline.jsonl",
            include_str!("../hourly/dispatcher-baseline.jsonl"),
        ),
        (crate::pieces::REPLAY_PATHS.0[1], ceilings.as_str()),
        (
            "loop/src/hourly/apple-trace.json",
            r#"[{"id":"row-002","command":"false","writes":[],"provisional":true}]"#,
        ),
    ];
    for (path, contents) in controls {
        repo.write(path, contents);
    }
    repo.commit();
    let revision = super::command_in("git", root).args(["rev-parse", "HEAD"]).output().unwrap();
    assert!(revision.status.success());
    let revision = std::str::from_utf8(&revision.stdout).unwrap().trim();
    let full = cache.join("hourly").join(format!("{revision}.json"));
    fs::create_dir(full.parent().unwrap()).unwrap();
    fs::write(&full, "prior full record").unwrap();
    let targets = planned_private_targets(root, Platform::Linux).unwrap();
    let (live, _) = targets.iter().find(|(_, ids)| ids.as_slice() == ["row-000"]).unwrap();
    repo.write(&format!("target/hourly/{live}/warm"), "full-run output");
    let stale = format!("target/hourly/{}/keep", "a".repeat(64));
    repo.write(&stale, "unrelated full-run target");

    let only = ["row-001,row-000,row-000".into()];
    let (record, path) = hourly_on(
        root,
        cache,
        Platform::Linux,
        Pruning::BeforeRun,
        0,
        (crate::hourly::Tier::Hourly, &only),
        crate::hourly::timings::Timings::load,
    )
    .unwrap()
    .unwrap();
    let digest = crate::tree::digest([b"row-000".as_slice(), b"row-001"]);
    assert_eq!(
        path,
        cache.join("hourly-subset").join(format!("{revision}-{}.json", &digest[..16]))
    );
    assert_eq!(
        fs::read(root.join(&stale)).expect("subset pruned an unrelated target"),
        b"unrelated full-run target"
    );
    assert!(record.passed, "{:?}", record.commands);
    let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["revision"], revision);
    assert_eq!(
        saved["subset"],
        json!({"units": ["row-000", "row-001"], "flags": ["--only", "row-001,row-000,row-000"]})
    );
    assert_eq!(saved["status"], "subset");
    assert_eq!(saved["passed_count"], 2);
    assert_eq!(saved["commands"].as_array().unwrap().len(), 2);
    assert!(!root.join("unselected-ran").exists(), "an unselected row on this host ran");
    assert!(saved.get("provisional_apple_traces").is_none());
    assert_eq!(fs::read(full).unwrap(), b"prior full record");
    for (path, contents) in controls {
        assert_eq!(fs::read(root.join(path)).unwrap(), contents.as_bytes(), "{path}");
    }
}

use super::*;
use std::collections::BTreeSet;

#[test]
fn all_retired_seeds_apply_cleanly_to_production_swift() {
    let reg = registry();
    assert_eq!(reg.schema_version, 1);
    assert_eq!(reg.retired_seeds.len(), 240);

    let swift_dir = crate::root().join("apple/swift");
    let mut covered_seeds = BTreeSet::new();
    for patch in &reg.patches {
        for seed in &patch.seeds {
            covered_seeds.insert(seed.clone());
        }
    }
    let listed: BTreeSet<String> = reg.retired_seeds.iter().cloned().collect();
    assert_eq!(covered_seeds, listed);

    for file in reg.files() {
        let clean = fs::read_to_string(swift_dir.join(file))
            .unwrap_or_else(|e| panic!("read apple/swift/{file}: {e}"));
        let patched = reg
            .apply_to_source(file, &clean, SeedSelection::All)
            .unwrap_or_else(|e| panic!("apply all patches to {file}: {e}"));
        assert_ne!(patched, clean, "{file} should change when seeded");
    }

    for seed in &reg.retired_seeds {
        let target_files: BTreeSet<&str> = reg
            .patches
            .iter()
            .filter(|p| p.seeds.iter().any(|s| s == seed))
            .map(|p| p.file.as_str())
            .collect();
        assert!(!target_files.is_empty(), "seed {seed} has no patch hunk");
        for file in target_files {
            let clean = fs::read_to_string(swift_dir.join(file)).unwrap();
            let patched = reg
                .apply_to_source(file, &clean, SeedSelection::Only(seed))
                .unwrap_or_else(|e| panic!("apply single seed {seed} to {file}: {e}"));
            assert!(
                patched.contains(seed),
                "patched {file} for seed {seed} did not contain {seed}"
            );
        }
    }
}

#[test]
fn seeded_missing_duplicate_and_unknown_patches_are_refused() {
    let reg = registry();
    let err = reg
        .apply_to_source("Applier.swift", "", SeedSelection::Only("no-such-seed"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("unknown W1 Apple Swift seed"), "{err}");

    let head = fs::read_to_string(crate::root().join("apple/swift/Head.swift")).unwrap();
    let missing = head.replace("screen.sessions.first === self", "false");
    let err = reg
        .apply_to_source(
            "Head.swift",
            &missing,
            SeedSelection::Only("head-drops-title"),
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains("expected 1 anchor match, found 0"), "{err}");

    let duplicated = format!("{head}\n{head}");
    let err = reg
        .apply_to_source(
            "Head.swift",
            &duplicated,
            SeedSelection::Only("head-drops-title"),
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains("expected 1 anchor match, found 2"), "{err}");
}

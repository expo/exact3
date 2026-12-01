//! The chapter budget includes every Rust file below src.
use std::{fs, path::Path};

/// The lines of every Rust file below `dir`. A walker broken on purpose
/// (LLP 1177.010 W1) skips the file `omit` names.
fn source_lines(dir: &Path, omit: Option<&str>) -> usize {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            if path.is_dir() {
                source_lines(&path, omit)
            } else if omit.is_some_and(|name| path.ends_with(name)) {
                0
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                fs::read_to_string(path).unwrap().lines().count()
            } else {
                0
            }
        })
        .sum()
}

/// Whether a walk's total holds each chapter read here by name: a walk that
/// misses one counts fewer lines than these alone.
fn counts_every_chapter(total: usize) -> bool {
    let named = [
        include_str!("../src/lib.rs"),
        include_str!("../src/lending_tests.rs"),
        include_str!("../src/physics.rs"),
    ];
    total >= named.iter().map(|chapter| chapter.lines().count()).sum()
}

#[test]
fn every_chapter_counts_toward_the_source_ceiling() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let total = source_lines(&src, None);
    assert!(counts_every_chapter(total));
    assert!(total <= 1300, "{total} guide source lines exceed 1,300. A chapter that needs more raises the ceiling in the same change.");
}

#[test]
#[cfg(debug_assertions)]
fn seeded_a_walk_that_omits_a_chapter_is_refused() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for chapter in ["lib.rs", "lending_tests.rs", "physics.rs"] {
        let short = source_lines(&src, Some(chapter));
        assert!(!counts_every_chapter(short), "{chapter}");
    }
}

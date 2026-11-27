#![forbid(unsafe_code)]
//! The pin is the suite: a changed byte, a changed size, an extra file or a
//! checkout at another commit is refused, a linked worktree's `.git` file
//! included.
use exact_js_test262::suite::{fingerprint, verify_against, Manifest};
use std::path::{Path, PathBuf};

const COMMIT: &str = "4db99ac4dc8924279ae07ed3246385924e878519";

fn tree(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("exact-test262-pin-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("harness")).unwrap();
    std::fs::create_dir_all(root.join("test/language")).unwrap();
    std::fs::write(root.join("harness/assert.js"), "function a() {}\n").unwrap();
    std::fs::write(root.join("test/language/a.js"), "/*---\n---*/\n1;\n").unwrap();
    root
}

fn manifest(root: &Path) -> Manifest {
    let (files, digest) = fingerprint(root).unwrap();
    Manifest {
        commit: COMMIT.into(),
        digest,
        files,
    }
}

fn refused(root: &Path, m: &Manifest) -> String {
    verify_against(root, m).expect_err("the changed tree verifies")
}

#[test]
fn a_changed_byte_or_size_or_file_is_refused() {
    let root = tree("content");
    let m = manifest(&root);
    assert_eq!(
        verify_against(&root, &m).unwrap(),
        ["test/language/a.js".to_string()]
    );
    let test = root.join("test/language/a.js");
    // The same size, one byte changed.
    std::fs::write(&test, "/*---\n---*/\n2;\n").unwrap();
    assert!(refused(&root, &m).contains("digest"));
    // One byte longer.
    std::fs::write(&test, "/*---\n---*/\n12;\n").unwrap();
    assert!(refused(&root, &m).contains("digest"));
    std::fs::write(&test, "/*---\n---*/\n1;\n").unwrap();
    verify_against(&root, &m).unwrap();
    std::fs::write(root.join("harness/extra.js"), "").unwrap();
    assert!(refused(&root, &m).contains("files"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_git_file_is_resolved_and_its_commit_required() {
    let root = tree("worktree");
    let m = manifest(&root);
    // A linked worktree: `.git` names a directory whose HEAD names a ref kept
    // in the common directory.
    let common = root.join("common.git");
    let gitdir = common.join("worktrees/w");
    std::fs::create_dir_all(common.join("refs/heads")).unwrap();
    std::fs::create_dir_all(&gitdir).unwrap();
    std::fs::write(root.join(".git"), "gitdir: common.git/worktrees/w\n").unwrap();
    std::fs::write(gitdir.join("commondir"), "../..\n").unwrap();
    std::fs::write(gitdir.join("HEAD"), "ref: refs/heads/pin\n").unwrap();
    std::fs::write(common.join("refs/heads/pin"), format!("{COMMIT}\n")).unwrap();
    verify_against(&root, &m).unwrap();
    let other = "0000000000000000000000000000000000000001";
    std::fs::write(common.join("refs/heads/pin"), format!("{other}\n")).unwrap();
    assert!(refused(&root, &m).contains(other));
    // A ref that resolves to nothing is refused, not skipped.
    std::fs::remove_file(common.join("refs/heads/pin")).unwrap();
    assert!(refused(&root, &m).contains("resolves to no commit"));
    // A packed ref in the common directory resolves.
    std::fs::write(
        common.join("packed-refs"),
        format!("# pack-refs\n{COMMIT} refs/heads/pin\n"),
    )
    .unwrap();
    verify_against(&root, &m).unwrap();
    // A `.git` file naming a missing directory is refused.
    std::fs::write(root.join(".git"), "gitdir: nowhere\n").unwrap();
    assert!(refused(&root, &m).contains("HEAD"));
    // A detached HEAD in a `.git` directory.
    std::fs::remove_file(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join(".git/HEAD"), format!("{other}\n")).unwrap();
    assert!(refused(&root, &m).contains(other));
    std::fs::remove_dir_all(root).unwrap();
}

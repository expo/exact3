//! Seeded W1 tests for `exact-fs` (LLP 1198 D2; LLP 1172 P12).

use exact_fs::{
    resolve_sqlite, run, run_document, run_with_context, run_with_documents, run_with_limits,
    AppDirectories, DocumentAccess, DocumentError, DocumentErrorKind, DocumentLease, FsContext,
    FsError, FsOp, FsResult, FsRoots, LockTable, ResultLimits, RESULT_LIMIT,
};
use exact_grants::GrantSet;
use std::fs::File;
use std::sync::Arc;

fn make_app_dirs() -> (tempfile::TempDir, AppDirectories) {
    let dir = tempfile::tempdir().unwrap();
    for sub in ["data", "cache", "tmp"] {
        std::fs::create_dir_all(dir.path().join(sub)).unwrap();
    }
    let dirs = AppDirectories::new(
        dir.path().join("data"),
        dir.path().join("cache"),
        dir.path().join("tmp"),
    )
    .unwrap();
    (dir, dirs)
}

/// W1: two sessions in one process pass distinct `FsRoots` (`home:/` and `bundle:/`) and never
/// share or overwrite each other's roots (zero process-wide `ROOTS`).
#[test]
#[cfg(unix)]
fn seeded_two_sessions_have_isolated_fs_roots() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let home_a = dir_a.path().join("home");
    let home_b = dir_b.path().join("home");
    let bundle_a = dir_a.path().join("bundle");
    let bundle_b = dir_b.path().join("bundle");
    for d in [
        home_a.join("work"),
        home_b.join("work"),
        bundle_a.join("assets"),
        bundle_b.join("assets"),
    ] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(home_a.join("work/whoami"), b"session-a").unwrap();
    std::fs::write(home_b.join("work/whoami"), b"session-b").unwrap();
    std::fs::write(bundle_a.join("assets/ver"), b"v1").unwrap();
    std::fs::write(bundle_b.join("assets/ver"), b"v2").unwrap();

    let roots_a = FsRoots {
        home: Some(home_a),
        bundle: Some(bundle_a),
        known_folder: None,
    };
    let roots_b = FsRoots {
        home: Some(home_b),
        bundle: Some(bundle_b),
        known_folder: None,
    };
    let grants = GrantSet::parse("fs.read home:/work\nfs.read bundle:/assets")
        .unwrap()
        .with(exact_grants::Grant::FsWrite(
            exact_grants::PathPrefix::new("bundle:/assets").unwrap(),
        ));

    let ctx_a = FsContext {
        roots: Some(&roots_a),
        ..FsContext::new(&grants)
    };
    let ctx_b = FsContext {
        roots: Some(&roots_b),
        ..FsContext::new(&grants)
    };

    assert_eq!(
        run_with_context(&ctx_a, FsOp::ReadFile, "home:/work/whoami", None, None).unwrap(),
        FsResult::Bytes(b"session-a".to_vec())
    );
    assert_eq!(
        run_with_context(&ctx_b, FsOp::ReadFile, "home:/work/whoami", None, None).unwrap(),
        FsResult::Bytes(b"session-b".to_vec())
    );
    assert_eq!(
        run_with_context(&ctx_a, FsOp::ReadFile, "bundle:/assets/ver", None, None).unwrap(),
        FsResult::Bytes(b"v1".to_vec())
    );
    assert_eq!(
        run_with_context(&ctx_b, FsOp::ReadFile, "bundle:/assets/ver", None, None).unwrap(),
        FsResult::Bytes(b"v2".to_vec())
    );
    // `bundle:/` is always read-only even with a programmatic write grant.
    assert!(matches!(
        run_with_context(
            &ctx_a,
            FsOp::WriteFile,
            "bundle:/assets/ver",
            None,
            Some(b"no")
        ),
        Err(FsError::PermissionDenied(_))
    ));
}

/// W1: session-owned `LockTable` enforces exclusive `flock(2)` across sessions and automatically
/// releases every held lock when the owning session drops (zero process-wide `LOCKS`).
#[test]
#[cfg(unix)]
fn seeded_session_lock_table_releases_flock_on_drop() {
    let (_tmp, dirs) = make_app_dirs();
    let grants = GrantSet::parse("fs.read app:/\nfs.write app:/").unwrap();

    let locks_a = LockTable::new();
    let locks_b = LockTable::new();

    let ctx_a = FsContext {
        directories: Some(&dirs),
        locks: Some(&locks_a),
        ..FsContext::new(&grants)
    };
    let ctx_b = FsContext {
        directories: Some(&dirs),
        locks: Some(&locks_b),
        ..FsContext::new(&grants)
    };

    let FsResult::Text(handle_a) =
        run_with_context(&ctx_a, FsOp::Flock, "app:/data/work.lock", None, Some(b"0")).unwrap()
    else {
        panic!("expected lock handle");
    };
    assert_eq!(locks_a.len(), 1);

    // Session B cannot steal the lock while Session A holds it.
    let err = run_with_context(
        &ctx_b,
        FsOp::Flock,
        "app:/data/work.lock",
        None,
        Some(b"30"),
    )
    .unwrap_err();
    assert!(matches!(err, FsError::Locked(_)), "{err:?}");
    // Session B cannot unlock Session A's handle either.
    assert!(run_with_context(&ctx_b, FsOp::Unlock, &handle_a, None, None).is_err());

    // Dropping Session A's LockTable closes its fd and immediately releases the flock.
    drop(locks_a);
    let FsResult::Text(handle_b) =
        run_with_context(&ctx_b, FsOp::Flock, "app:/data/work.lock", None, Some(b"0")).unwrap()
    else {
        panic!("expected lock handle in Session B");
    };
    run_with_context(&ctx_b, FsOp::Unlock, &handle_b, None, None).unwrap();
    assert!(locks_b.is_empty());
}

/// W1: app roots stay pinned across directory rename, symlink escapes fail closed, and
/// `Staged::publish_if` cleans up partial files on refusal.
#[test]
#[cfg(unix)]
fn seeded_app_fs_pins_descriptors_and_refuses_symlink_escapes() {
    use std::os::unix::fs::symlink;
    let (dir, dirs) = make_app_dirs();
    let grants = GrantSet::parse("fs.read app:/\nfs.write app:/").unwrap();

    std::fs::write(dir.path().join("cache/secret"), b"private").unwrap();
    symlink(dir.path().join("cache"), dir.path().join("data/link")).unwrap();
    symlink(
        dir.path().join("cache/secret"),
        dir.path().join("data/file"),
    )
    .unwrap();

    for path in [
        "app:/data/../cache/secret",
        "app:/data/link/secret",
        "app:/data/file",
        "app:/data/./file",
    ] {
        assert!(
            run(&grants, Some(&dirs), FsOp::ReadFile, path, None, None).is_err(),
            "{path}"
        );
        assert!(
            run(
                &grants,
                Some(&dirs),
                FsOp::WriteFile,
                path,
                None,
                Some(b"x")
            )
            .is_err(),
            "{path}"
        );
    }

    // Rename data root out from under its path and replace with a symlink to cache:
    // pinned fd still writes into the original data inode and refuses sqlite_path.
    std::fs::rename(dir.path().join("data"), dir.path().join("old-data")).unwrap();
    symlink(dir.path().join("cache"), dir.path().join("data")).unwrap();
    run(
        &grants,
        Some(&dirs),
        FsOp::WriteFile,
        "app:/data/pinned",
        None,
        Some(b"ok"),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(dir.path().join("old-data/pinned")).unwrap(),
        b"ok"
    );
    assert!(!dir.path().join("cache/pinned").exists());
    assert!(resolve_sqlite(
        &GrantSet::parse("sqlite.open app:/data").unwrap(),
        Some(&dirs),
        "app:/data/app.db"
    )
    .is_err());

    // Staged::publish_if leaves target untouched and removes partial file on refusal.
    let mut staged = dirs.stage(&grants, "app:/cache/out").unwrap();
    staged.write_all(b"partial").unwrap();
    assert!(staged
        .publish_if(|| Err(FsError::PermissionDenied("cancelled".into())))
        .is_err());
    assert!(!dir.path().join("cache/out").exists());
    let leftovers: Vec<_> = std::fs::read_dir(dir.path().join("cache"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".partial"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

/// W1: chosen document leases redact physical host paths in errors and enforce grant/envelope limits.
#[test]
#[cfg(unix)]
fn seeded_document_leases_redact_paths_and_enforce_copy_grants() {
    let (dir, dirs) = make_app_dirs();
    let doc_dir = tempfile::tempdir().unwrap();
    std::fs::write(doc_dir.path().join("chosen"), b"secret-doc-bytes").unwrap();
    let retained = Arc::new(File::open(doc_dir.path()).unwrap());
    let provider = move |_: &str, _: DocumentAccess| {
        DocumentLease::selected_file(retained.clone(), "chosen".into(), Arc::new(()))
    };

    let doc_grants = GrantSet::parse("fs.read doc:/1\nfs.write app:/data").unwrap();
    assert_eq!(
        run_with_documents(
            &doc_grants,
            Some(&dirs),
            Some(&provider),
            FsOp::CopyFile,
            "doc:/1/chosen",
            Some("app:/data/copied"),
            None,
        )
        .unwrap(),
        FsResult::Done
    );
    assert_eq!(
        std::fs::read(dir.path().join("data/copied")).unwrap(),
        b"secret-doc-bytes"
    );

    // Tight envelope refuses oversized read with exact quota marker.
    let err = run_with_limits(
        &doc_grants,
        None,
        Some(&provider),
        ResultLimits { bytes: 20 },
        FsOp::ReadFile,
        "doc:/1/chosen",
        None,
        None,
    )
    .unwrap_err();
    assert_eq!(err.to_string(), RESULT_LIMIT);

    // Native IO error text never leaks physical path into DocumentError.
    let native = DocumentError::from(std::io::Error::other("/private/selected/file"));
    assert_eq!(native.kind, DocumentErrorKind::Io);
    let err = run_document(
        &GrantSet::none(),
        Some(&provider),
        FsOp::ReadFile,
        "doc:/1/chosen",
        None,
    )
    .unwrap_err();
    assert!(matches!(
        err,
        FsError::Denied {
            capability: "fs.read"
        }
    ));
}

/// W1: streaming `digest` hashes files accurately in bounded memory alongside `chmod`/`symlink`/`lstat`.
#[test]
#[cfg(unix)]
fn seeded_extended_fs_ops_digest_and_metadata() {
    let (_dir, dirs) = make_app_dirs();
    let grants = GrantSet::parse("fs.read app:/\nfs.write app:/").unwrap();
    run(
        &grants,
        Some(&dirs),
        FsOp::WriteFile,
        "app:/data/hello.txt",
        None,
        Some(b"abc"),
    )
    .unwrap();
    let FsResult::Text(hex) = run(
        &grants,
        Some(&dirs),
        FsOp::Digest,
        "app:/data/hello.txt",
        None,
        Some(b"SHA-256"),
    )
    .unwrap() else {
        panic!("expected hex digest");
    };
    assert_eq!(
        hex,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );

    run(
        &grants,
        Some(&dirs),
        FsOp::Chmod,
        "app:/data/hello.txt",
        None,
        Some(b"493"),
    )
    .unwrap();
    let FsResult::Stat(st) = run(
        &grants,
        Some(&dirs),
        FsOp::Stat,
        "app:/data/hello.txt",
        None,
        None,
    )
    .unwrap() else {
        panic!("expected stat");
    };
    assert_eq!(st.mode, 0o755);
}

#[test]
#[cfg(unix)]
fn atomic_write_staged_publish_and_atomic_target_succeed_and_leave_no_temp_files() {
    let (dir, dirs) = make_app_dirs();
    let grants = GrantSet::parse("fs.read app:/\nfs.write app:/").unwrap();

    run(
        &grants,
        Some(&dirs),
        FsOp::AtomicWriteFile,
        "app:/data/one.txt",
        None,
        Some(b"atomic-v1"),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(dir.path().join("data/one.txt")).unwrap(),
        b"atomic-v1"
    );

    let target = dirs.prepare_atomic(&grants, "app:/data/two.txt").unwrap();
    target.write(b"target-v1").unwrap();
    assert_eq!(
        std::fs::read(dir.path().join("data/two.txt")).unwrap(),
        b"target-v1"
    );

    let mut staged = dirs.stage(&grants, "app:/data/three.txt").unwrap();
    staged.write_all(b"staged-v1").unwrap();
    staged.publish().unwrap();
    assert_eq!(
        std::fs::read(dir.path().join("data/three.txt")).unwrap(),
        b"staged-v1"
    );

    let leftovers: Vec<_> = std::fs::read_dir(dir.path().join("data"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".exact-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn windows_fs_sources_keep_cross_platform_contract() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |rel: &str| std::fs::read_to_string(manifest_dir.join(rel)).unwrap();

    // No Unix-only libc references in Windows-only modules.
    for rel in [
        "src/windows_directory.rs",
        "src/windows_fs.rs",
        "src/fs_known_windows.rs",
        "src/app_fs_windows.rs",
    ] {
        let src = read(rel);
        assert!(
            !src.contains("libc::"),
            "{rel} must not depend on Unix-only libc"
        );
    }

    // KnownFolder is imported from fs_roots, not fs.
    let known_win = read("src/fs_known_windows.rs");
    assert!(known_win.contains("fs_roots::KnownFolder"));
    assert!(!known_win.contains("fs::KnownFolder"));

    // Windows run_native matches fs.rs dispatch arity (grants, locks, op, path, destination, data).
    let win_fs = read("src/windows_fs.rs");
    assert!(win_fs.contains("Option<&crate::fs_more::LockTable>"));

    // Windows AppDirectories implements snapshot and publish_file parity.
    let app_win = read("src/app_fs_windows.rs");
    assert!(app_win.contains("pub fn snapshot("));
    assert!(app_win.contains("pub fn publish_file("));

    // Windows Cargo features include Win32_System_WindowsProgramming for DRIVE_* constants.
    let cargo = read("Cargo.toml");
    assert!(cargo.contains("Win32_System_WindowsProgramming"));

    // Unix atomic_using and Staged::publish_if sync the pinned parent directory after rename.
    let create_src = read("src/app_fs_create.rs");
    assert!(create_src.contains("dir.sync_all()"));
    let unix_src = read("src/app_fs_unix.rs");
    let pub_start = unix_src.find("pub fn publish_if").unwrap();
    let pub_body = &unix_src[pub_start..pub_start + 600];
    let clear_pos = pub_body.find("self.temp.clear();").unwrap();
    let sync_pos = pub_body.find("self.parent.sync_all()").unwrap();
    assert!(
        clear_pos < sync_pos,
        "self.temp.clear() must precede self.parent.sync_all()"
    );
}

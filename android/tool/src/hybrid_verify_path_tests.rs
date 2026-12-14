use crate::hybrid_verify::{resolve_expectations, HybridVerifyOptions};

#[test]
fn seeded_missing_app_dir_or_unreadable_app_json_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("does-not-exist");
    let err = resolve_expectations(&HybridVerifyOptions {
        app_dir: Some(missing),
        ..Default::default()
    })
    .expect_err("missing --app-dir must fail closed");
    assert!(
        err.contains("does not exist or is not a directory"),
        "{err}"
    );

    let broken = dir.path().join("broken-app");
    std::fs::create_dir_all(broken.join("app.json")).unwrap();
    let err = resolve_expectations(&HybridVerifyOptions {
        app_dir: Some(broken),
        ..Default::default()
    })
    .expect_err("non-file app.json must fail closed");
    assert!(err.contains("read "), "{err}");
}

#[test]
fn directory_without_manifest_retains_the_default_package() {
    let app = tempfile::tempdir().unwrap();
    let resolved = resolve_expectations(&HybridVerifyOptions {
        app_dir: Some(app.path().to_path_buf()),
        ..Default::default()
    })
    .expect("a directory without an app.json still uses the default package");
    assert_eq!(resolved.package, "org.exact.app");
    assert!(resolved.world.is_none());
}

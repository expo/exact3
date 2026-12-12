use super::*;

#[test]
fn seeded_bundle_damage_preserves_the_previous_release() {
    check_damaged_bundle(false);
}

#[test]
#[ignore = "builds and verifies a real UDZO disk image with hdiutil"]
fn seeded_bundle_damage_preserves_a_verified_image() {
    check_damaged_bundle(true);
}

fn check_damaged_bundle(build_image: bool) {
    use exact_macos::{package::package_dmg, MacosProduct};
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("Sample.app");
    let executable = bundle.join("Contents/MacOS/Sample");
    fs::create_dir_all(executable.parent().unwrap()).unwrap();
    fs::copy("/usr/bin/true", &executable).unwrap();
    let plist = bundle.join("Contents/Info.plist");
    fs::write(
        &plist,
        r#"<plist version="1.0"><dict>
        <key>CFBundleIdentifier</key><string>test.sample</string>
        <key>CFBundleExecutable</key><string>Sample</string>
        <key>CFBundlePackageType</key><string>APPL</string></dict></plist>"#,
    )
    .unwrap();
    assert!(Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-"])
        .arg(&bundle)
        .status()
        .unwrap()
        .success());
    let product = MacosProduct {
        bundle,
        executable,
        identifier: "test.sample".into(),
        signed: true,
        hardened_runtime: false,
        catalogue: String::new(),
        piece: String::new(),
        no_std: false,
        dsym_archive: None,
        executable_bytes: 0,
        bundle_bytes: 0,
        plan_digest: String::new(),
    };
    let dmg = dir.path().join("Sample.dmg");
    if build_image {
        let package = package_dmg(&product, dir.path(), None).unwrap();
        assert_eq!(package.dmg, dmg);
        assert_eq!(fs::metadata(&dmg).unwrap().len(), package.dmg_bytes);
    } else {
        fs::write(&dmg, b"previous release").unwrap();
    }
    let image = fs::read(&dmg).unwrap();
    assert!(!image.is_empty());
    fs::write(plist, b"invalid").unwrap();
    let failure = package_dmg(&product, dir.path(), None).unwrap_err();
    assert!(failure.contains("verify signature"), "{failure}");
    assert_eq!(fs::read(&dmg).unwrap(), image);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
#[ignore = "builds and signs a native macOS Origin app"]
fn dev_host_keeps_build_products_outside_disposable_generations() {
    let app = workspace_root().join("apps/notebook");
    let cache = tempfile::tempdir().unwrap();
    let dir = cache.path();
    let build =
        |n| exact_macos::build::build_or_stamp_dev_host_generation(&app, dir, Some(n)).unwrap();
    let first = build(1);
    assert!(dir.join("work").is_dir());
    let next = build(2);
    assert_ne!(first.bundle, next.bundle);
    assert!(first.executable.is_file() && next.executable.is_file());
    assert!(!dir.join("app-gen-2/work").exists());
}

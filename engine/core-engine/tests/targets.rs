//! The adapter builds for each Apple target whose scene catalogue differs from the host's:
//! iOS's scene generates no sparse colour-role table, and the adapter visits the side
//! tables the scene generates for the target it is built for.

#[test]
#[ignore = "checks the adapter for aarch64-apple-ios, a target rustup installs"]
fn the_adapter_builds_for_ios() {
    let status = std::process::Command::new(env!("CARGO"))
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .args([
            "check",
            "--locked",
            "--quiet",
            "-p",
            "exact-core-engine",
            "--lib",
        ])
        .args(["--target", "aarch64-apple-ios"])
        .status()
        .unwrap();
    assert!(status.success(), "the adapter does not build for iOS");
}

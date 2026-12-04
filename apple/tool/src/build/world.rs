use super::*;
use std::process::Command;

pub(super) fn header() -> &'static str {
    include_str!("../../../world/include/exact_world.h")
}

pub(super) fn swift_source(root: &Path) -> PathBuf {
    root.join("apple/world/swift/WorldView.swift")
}

pub(super) fn write_manifest(
    bundle: &Path,
    worlds: &std::collections::BTreeMap<String, String>,
) -> Result<()> {
    if worlds.is_empty() {
        return Ok(());
    }
    let names: Vec<&String> = worlds.keys().collect();
    let json = serde_json::to_string(&names).map_err(|e| e.to_string())?;
    fs::write(bundle.join("worlds.json"), json).map_err(|e| e.to_string())?;
    Ok(())
}

/// Builds `libexact_apple_world.a` for the requested Apple target triple into an
/// isolated target directory under `out_dir` (never touching shared `target/`).
pub(super) fn build_archive(root: &Path, target: &str, out_dir: &Path) -> Result<PathBuf> {
    let manifest = root.join("apple/world/Cargo.toml");
    let cargo_target = out_dir.join("world-target");
    let output = Command::new("cargo")
        .args([
            "build",
            "--manifest-path",
            &manifest.display().to_string(),
            "--release",
            "--target",
            target,
            "--message-format=json",
        ])
        .env("CARGO_TARGET_DIR", &cargo_target)
        .output()
        .map_err(|e| format!("failed to spawn cargo for exact-apple-world: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("exact-apple-world build failed for target {target}: {stderr}").into());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let archive = core_product::artifact_archive(&stdout, "exact_apple_world")
        .ok_or_else(|| format!("Cargo reported no world archive for target {target}"))?;
    if !archive.is_file() {
        return Err(format!("missing compiled world archive at {}", archive.display()).into());
    }
    Ok(archive)
}

//! Release packaging for macOS: `.dmg` creation via `hdiutil`, hardened-runtime codesigning,
//! and digest-keyed `.dSYM` / `.tar.zst` symbol archive emission (`LLP 1209.004`, `LLP 1252` Slice 3).

use crate::MacosProduct;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// Release distribution artifacts produced from a built macOS `.app` bundle.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MacosPackage {
    pub dmg: PathBuf,
    pub dmg_bytes: u64,
    pub symbols_archive: Option<PathBuf>,
    pub hardened_runtime: bool,
}

/// Optionally re-sign `product.bundle` with hardened runtime (`--options runtime`) when a signing
/// identity is provided, package `<name>.dmg` via `/usr/bin/hdiutil`, and extract digest-keyed
/// `.dSYM` symbols if `dsymutil` succeeds.
pub fn package_release(
    product: &MacosProduct,
    out_dir: &Path,
    signing_identity: Option<&str>,
) -> Result<MacosPackage, String> {
    if !cfg!(target_os = "macos") {
        return Err("packaging a macOS .dmg requires macOS (`hdiutil`)".into());
    }
    fs::create_dir_all(out_dir).map_err(|e| format!("create {}: {e}", out_dir.display()))?;

    let mut hardened_runtime = false;
    if let Some(identity) = signing_identity.filter(|s| !s.trim().is_empty()) {
        let sign = Command::new("/usr/bin/codesign")
            .args([
                "--force",
                "--deep",
                "--options",
                "runtime",
                "--sign",
                identity,
            ])
            .arg(&product.bundle)
            .output()
            .map_err(|e| format!("invoke codesign: {e}"))?;
        if !sign.status.success() {
            return Err(format!(
                "hardened-runtime codesign failed ({}): {}",
                sign.status,
                String::from_utf8_lossy(&sign.stderr)
            ));
        }
        hardened_runtime = true;
    }

    // Extract `.dSYM` symbol archive keyed by `plan_digest` (`LLP 1209.004`).
    let stem = product
        .bundle
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("ExactApp");
    let digest_prefix = &product.plan_digest[..product.plan_digest.len().min(12)];
    let dsym_dir = out_dir.join(format!("{stem}-{digest_prefix}.app.dSYM"));
    let _ = fs::remove_dir_all(&dsym_dir);
    let dsym_status = Command::new("/usr/bin/dsymutil")
        .arg(&product.executable)
        .arg("-o")
        .arg(&dsym_dir)
        .output()
        .ok();
    let symbols_archive = if dsym_status.is_some_and(|o| o.status.success()) && dsym_dir.is_dir() {
        let zip_path = out_dir.join(format!("{stem}-{digest_prefix}.dSYM.zip"));
        let _ = fs::remove_file(&zip_path);
        let st = Command::new("/usr/bin/ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(&dsym_dir)
            .arg(&zip_path)
            .status()
            .map_err(|e| format!("archive dSYM: {e}"))?;
        let _ = fs::remove_dir_all(&dsym_dir);
        st.success().then_some(zip_path)
    } else {
        None
    };

    // Assemble a clean staging folder containing the `.app` and `/Applications` symlink, then run `hdiutil`.
    let stage = out_dir.join(format!(".dmg-stage-{stem}-{}", std::process::id()));
    if stage.exists() {
        let _ = fs::remove_dir_all(&stage);
    }
    fs::create_dir_all(&stage).map_err(|e| format!("create {}: {e}", stage.display()))?;
    let staged_app = stage.join(
        product
            .bundle
            .file_name()
            .ok_or_else(|| "invalid .app bundle path".to_owned())?,
    );
    let cp = Command::new("/usr/bin/ditto")
        .arg(&product.bundle)
        .arg(&staged_app)
        .status()
        .map_err(|e| format!("stage .app for dmg: {e}"))?;
    if !cp.success() {
        let _ = fs::remove_dir_all(&stage);
        return Err(format!("ditto staging failed with {cp}"));
    }
    #[cfg(unix)]
    {
        let _ = std::os::unix::fs::symlink("/Applications", stage.join("Applications"));
    }

    let dmg = out_dir.join(format!("{stem}.dmg"));
    let _ = fs::remove_file(&dmg);
    let hdi = Command::new("/usr/bin/hdiutil")
        .args([
            "create",
            "-volname",
            stem,
            "-srcfolder",
            stage.to_str().unwrap(),
            "-ov",
            "-format",
            "UDZO",
            dmg.to_str().unwrap(),
        ])
        .output()
        .map_err(|e| format!("invoke hdiutil: {e}"))?;
    let _ = fs::remove_dir_all(&stage);
    if !hdi.status.success() {
        return Err(format!(
            "hdiutil create failed ({}): {}",
            hdi.status,
            String::from_utf8_lossy(&hdi.stderr)
        ));
    }
    let dmg_bytes = fs::metadata(&dmg).map_err(|e| e.to_string())?.len();
    Ok(MacosPackage {
        dmg,
        dmg_bytes,
        symbols_archive,
        hardened_runtime,
    })
}

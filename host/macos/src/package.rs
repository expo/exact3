//! Release packaging for macOS: `.dmg` creation via `hdiutil`, hardened-runtime codesigning,
//! and pre-strip `.dSYM.zip` reuse (`LLP 1209.004`, `LLP 1252` Slice 3, `LLP 1258.002` D3).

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
    pub dsym_archive: Option<PathBuf>,
    pub hardened_runtime: bool,
}

/// Package `product.bundle` into `<out_dir>/<Stem>.dmg` via `/usr/bin/hdiutil` (staging the
/// `.app` alongside an `/Applications` symlink), reusing the pre-strip `product.dsym_archive`
/// emitted by `build_app` (`LLP 1258.002` D3). When `signing_identity` is provided, re-signs the
/// bundle if not already hardened-runtime signed and signs the resulting `.dmg` with `--timestamp`.
pub fn package_dmg(
    product: &MacosProduct,
    out_dir: &Path,
    signing_identity: Option<&str>,
) -> Result<MacosPackage, String> {
    if !cfg!(target_os = "macos") {
        return Err("packaging a macOS .dmg requires macOS (`hdiutil`)".into());
    }
    fs::create_dir_all(out_dir).map_err(|e| format!("create {}: {e}", out_dir.display()))?;

    let identity = signing_identity.map(str::trim).filter(|s| !s.is_empty());
    let mut hardened_runtime = product.hardened_runtime;
    if let Some(id) = identity {
        if !hardened_runtime {
            let sign = Command::new("/usr/bin/codesign")
                .args([
                    "--force",
                    "--deep",
                    "--options",
                    "runtime",
                    "--timestamp",
                    "--sign",
                    id,
                ])
                .arg(&product.bundle)
                .output()
                .map_err(|e| format!("invoke codesign: {e}"))?;
            if !sign.status.success() {
                return Err(format!(
                    "hardened-runtime codesign failed ({}): {}",
                    sign.status,
                    String::from_utf8_lossy(&sign.stderr).trim()
                ));
            }
            hardened_runtime = true;
        }
    }

    let stem = product
        .bundle
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("ExactApp");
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
        if let Err(e) = std::os::unix::fs::symlink("/Applications", stage.join("Applications")) {
            let _ = fs::remove_dir_all(&stage);
            return Err(format!("create /Applications symlink for dmg: {e}"));
        }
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
            String::from_utf8_lossy(&hdi.stderr).trim()
        ));
    }

    if let Some(id) = identity {
        let sign_dmg = Command::new("/usr/bin/codesign")
            .args(["--force", "--timestamp", "--sign", id])
            .arg(&dmg)
            .output()
            .map_err(|e| format!("invoke codesign on dmg: {e}"))?;
        if !sign_dmg.status.success() {
            let _ = fs::remove_file(&dmg);
            return Err(format!(
                "codesign on .dmg failed ({}): {}",
                sign_dmg.status,
                String::from_utf8_lossy(&sign_dmg.stderr).trim()
            ));
        }
    }

    let dmg_bytes = fs::metadata(&dmg).map_err(|e| e.to_string())?.len();
    Ok(MacosPackage {
        dmg,
        dmg_bytes,
        dsym_archive: product.dsym_archive.clone(),
        hardened_runtime,
    })
}

/// Compatibility alias for [`package_dmg`].
pub fn package_release(
    product: &MacosProduct,
    out_dir: &Path,
    signing_identity: Option<&str>,
) -> Result<MacosPackage, String> {
    package_dmg(product, out_dir, signing_identity)
}

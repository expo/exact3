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
/// staged bundle if not already hardened-runtime signed and signs the resulting `.dmg` with `--timestamp`.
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
    let hardened_runtime = product.hardened_runtime || identity.is_some();
    let stem = product
        .bundle
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("ExactApp");
    let mut temp = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.permissions(fs::Permissions::from_mode(0o700));
    }
    let stage = temp
        .prefix(".dmg-")
        .tempdir_in(out_dir)
        .map_err(|e| format!("stage dmg: {e}"))?;
    let contents = stage.path().join("contents");
    fs::create_dir(&contents).map_err(|e| format!("stage contents: {e}"))?;
    let app = contents.join(
        product
            .bundle
            .file_name()
            .ok_or("invalid .app bundle path")?,
    );
    run(Command::new("/usr/bin/ditto")
        .arg(&product.bundle)
        .arg(&app))?;
    // Check the copy before replacing its signature or putting it in the image.
    if product.signed || product.hardened_runtime {
        verify(&app)?;
    }
    if let Some(id) = identity.filter(|_| !product.hardened_runtime) {
        run(Command::new("/usr/bin/codesign")
            .args([
                "--force",
                "--options",
                "runtime",
                "--timestamp",
                "--sign",
                id,
            ])
            .arg(&app))?;
        verify(&app)?;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink("/Applications", contents.join("Applications"))
        .map_err(|e| format!("create /Applications symlink for dmg: {e}"))?;

    let name = format!("{stem}.dmg");
    let image = stage.path().join(&name);
    run(Command::new("/usr/bin/hdiutil")
        .args(["create", "-volname", stem, "-format", "UDZO", "-srcfolder"])
        .arg(&contents)
        .arg(&image))?;
    if let Some(id) = identity {
        run(Command::new("/usr/bin/codesign")
            .args(["--force", "--timestamp", "--sign", id])
            .arg(&image))?;
        verify(&image)?;
    }

    let dmg_bytes = fs::metadata(&image).map_err(|e| e.to_string())?.len();
    let dmg = out_dir.join(name);
    fs::rename(&image, &dmg).map_err(|e| format!("publish {}: {e}", dmg.display()))?;
    Ok(MacosPackage {
        dmg,
        dmg_bytes,
        dsym_archive: product.dsym_archive.clone(),
        hardened_runtime,
    })
}

fn verify(path: &Path) -> Result<(), String> {
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(path))
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let tool = cmd.get_program().to_string_lossy().into_owned();
    let output = cmd.output().map_err(|e| format!("invoke {tool}: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{tool} failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// Compatibility alias for [`package_dmg`].
pub fn package_release(
    product: &MacosProduct,
    out_dir: &Path,
    signing_identity: Option<&str>,
) -> Result<MacosPackage, String> {
    package_dmg(product, out_dir, signing_identity)
}

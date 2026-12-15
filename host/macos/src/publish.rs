//! Publish prepared artifacts only after every requested signature and ticket passes.
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) fn directory_bytes(path: &Path) -> std::io::Result<u64> {
    let mut total = 0;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        if meta.is_dir() {
            total += directory_bytes(&entry.path())?;
        } else {
            total += meta.len();
        }
    }
    Ok(total)
}

pub(super) fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    if !src.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(dst).map_err(|e| format!("create {}: {e}", dst.display()))?;
    for entry in fs::read_dir(src).map_err(|e| format!("read {}: {e}", src.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else {
            if target.exists() {
                // Unlink before copying so codesign vnodes never collide (`Exact2 Trap 33`).
                let _ = fs::remove_file(&target);
            }
            fs::copy(&path, &target)
                .map_err(|e| format!("copy {} -> {}: {e}", path.display(), target.display()))?;
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn exchange(a: &Path, b: &Path) -> std::io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let a = CString::new(a.as_os_str().as_bytes())?;
    let b = CString::new(b.as_os_str().as_bytes())?;
    // SAFETY: Both paths are owned, NUL-terminated strings valid through this call.
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "macos"))]
fn exchange(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other("bundle exchange requires macOS"))
}

fn install(from: &Path, to: &Path, existed: bool) -> std::io::Result<()> {
    if existed {
        exchange(from, to)
    } else {
        fs::rename(from, to)
    }
}

/// All artifacts are siblings. On an error, reverse each completed rename
/// while the previous generation is still available in the staging directory.
pub(super) fn publish(
    stage: tempfile::TempDir,
    dest: &Path,
    artifacts: &[&Path],
) -> Result<(), String> {
    let mut paths: Vec<(PathBuf, PathBuf, bool)> = vec![];
    for from in artifacts {
        if from.parent() != Some(stage.path()) {
            return Err("release artifact is outside its staging directory".into());
        }
        let to = dest.join(from.file_name().ok_or("missing artifact name")?);
        let kind = from
            .symlink_metadata()
            .map_err(|e| e.to_string())?
            .file_type();
        let existed = match to.symlink_metadata() {
            Ok(m) if m.file_type() == kind && !kind.is_symlink() => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            _ => {
                return Err(format!(
                    "cannot replace {} with this artifact",
                    to.display()
                ))
            }
        };
        if existed
            && to
                .file_name()
                .is_some_and(|n| n == super::prebuilt::DIRECTORY)
        {
            for entry in fs::read_dir(&to).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                if !entry.file_type().map_err(|e| e.to_string())?.is_file()
                    || !matches!(entry.file_name().to_str(), Some("host.json" | "host.a"))
                {
                    return Err(format!("preserving unrelated files in {}", to.display()));
                }
            }
        }
        paths.push((from.to_path_buf(), to, existed));
    }
    for (index, (from, to, existed)) in paths.iter().enumerate() {
        if let Err(e) = install(from, to, *existed) {
            let mut message = format!("publish {}: {e}", to.display());
            let mut failed = false;
            for (old, new, swapped) in paths[..index].iter().rev() {
                if let Err(err) = install(new, old, *swapped) {
                    message.push_str(&format!(". Restore {}: {err}", new.display()));
                    failed = true;
                }
            }
            if failed {
                message.push_str(&format!(". Recover backups in {}", stage.keep().display()));
            }
            return Err(message);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_directory_in_place_of_image_preserves_previous_app() {
        let dir = tempfile::tempdir().unwrap();
        let stage = tempfile::tempdir_in(dir.path()).unwrap();
        let app = stage.path().join("Sample.app");
        let image = stage.path().join("Sample.dmg");
        fs::create_dir(&app).unwrap();
        fs::write(app.join("version"), b"new").unwrap();
        fs::write(&image, b"image").unwrap();
        let old = dir.path().join("Sample.app");
        fs::create_dir(&old).unwrap();
        fs::write(old.join("version"), b"previous").unwrap();
        fs::create_dir(dir.path().join("Sample.dmg")).unwrap();
        assert!(publish(stage, dir.path(), &[&app, &image]).is_err());
        assert_eq!(fs::read(old.join("version")).unwrap(), b"previous");
    }

    #[test]
    fn seeded_unrelated_files_in_pack_directory_are_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let stage = tempfile::tempdir_in(dir.path()).unwrap();
        let old = dir.path().join(super::super::prebuilt::DIRECTORY);
        let new = stage.path().join(super::super::prebuilt::DIRECTORY);
        fs::create_dir(&old).unwrap();
        fs::create_dir(&new).unwrap();
        fs::write(old.join("notes"), b"original").unwrap();
        assert!(publish(stage, dir.path(), &[&new]).is_err());
        assert_eq!(fs::read(old.join("notes")).unwrap(), b"original");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn exchange_replaces_nonempty_previous_app() {
        let dir = tempfile::tempdir().unwrap();
        let stage = tempfile::tempdir_in(dir.path()).unwrap();
        let old = dir.path().join("Sample.app");
        let new = stage.path().join("Sample.app");
        for (path, version) in [(&old, "previous"), (&new, "new")] {
            fs::create_dir(path).unwrap();
            fs::write(path.join("version"), version).unwrap();
        }
        publish(stage, dir.path(), &[&new]).unwrap();
        assert_eq!(fs::read(old.join("version")).unwrap(), b"new");
        assert!(!new.exists());
    }
}

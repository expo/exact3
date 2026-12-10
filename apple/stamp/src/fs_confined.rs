//! Safe, confined filesystem helpers (`#![forbid(unsafe_code)]`, `O_NOFOLLOW` on Unix).

use crate::StampError;
use std::fmt::Display;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

fn io_err(op: &str, path: &Path, err: impl Display) -> StampError {
    StampError::new("stamp.io", format!("{op} `{}`: {err}", path.display()))
}

/// Validates that `rel` is a clean relative path with no `..`, root, or prefix components.
pub fn clean_relative(rel: &str) -> Result<PathBuf, StampError> {
    let mut clean = PathBuf::new();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            _ => {
                return Err(StampError::new(
                    "stamp.path-escape",
                    format!("path `{rel}` escapes its root directory"),
                ));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(StampError::new(
            "stamp.invalid-path",
            format!("path `{rel}` names no file"),
        ));
    }
    Ok(clean)
}

/// Checks every path prefix under `root` up to `rel` is free of symlinks.
pub fn join_confined(root: &Path, rel: &Path) -> Result<PathBuf, StampError> {
    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => {
                cur.push(part);
                if fs::symlink_metadata(&cur).is_ok_and(|m| m.file_type().is_symlink()) {
                    return Err(StampError::new(
                        "stamp.symlink-refused",
                        format!("symlink refused at `{}`", cur.display()),
                    ));
                }
            }
            Component::CurDir => {}
            _ => {
                return Err(StampError::new(
                    "stamp.path-escape",
                    format!("unsafe relative component in `{}`", rel.display()),
                ));
            }
        }
    }
    Ok(cur)
}

/// Reads a regular file without following symlinks (`O_NOFOLLOW` on Unix).
pub fn read_no_follow(path: &Path) -> Result<Vec<u8>, StampError> {
    let meta = fs::symlink_metadata(path).map_err(|e| io_err("stat", path, e))?;
    if meta.file_type().is_symlink() {
        return Err(StampError::new(
            "stamp.symlink-refused",
            format!("symlink refused at `{}`", path.display()),
        ));
    }
    if !meta.is_file() {
        return Err(StampError::new(
            "stamp.not-file",
            format!("expected regular file at `{}`", path.display()),
        ));
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = opts.open(path).map_err(|e| io_err("open", path, e))?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.read_to_end(&mut bytes)
        .map_err(|e| io_err("read", path, e))?;
    Ok(bytes)
}

/// Writes a regular file with deterministic mode (`0o755` if executable, else `0o644`).
pub fn write_file_mode(path: &Path, bytes: &[u8], executable: bool) -> Result<(), StampError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| io_err("mkdir", parent, e))?;
    }
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(StampError::new(
            "stamp.symlink-refused",
            format!("refusing to write through symlink `{}`", path.display()),
        ));
    }
    let mut file = File::create(path).map_err(|e| io_err("create", path, e))?;
    file.write_all(bytes)
        .map_err(|e| io_err("write", path, e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if executable { 0o755 } else { 0o644 };
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .map_err(|e| io_err("chmod", path, e))?;
    }
    Ok(())
}

/// Deterministically copies `from` directory into `to` in sorted name order.
pub fn copy_dir_confined(
    from: &Path,
    to: &Path,
    forbid_code_signature: bool,
) -> Result<(), StampError> {
    let meta = fs::symlink_metadata(from).map_err(|e| io_err("stat", from, e))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(StampError::new(
            "stamp.symlink-refused",
            format!("expected real directory at `{}`", from.display()),
        ));
    }
    fs::create_dir_all(to).map_err(|e| io_err("mkdir", to, e))?;
    let mut entries = sorted_entries(from)?;
    for entry in entries.drain(..) {
        let name = entry.file_name();
        let src = entry.path();
        if forbid_code_signature && name == "_CodeSignature" {
            return Err(StampError::new(
                "stamp.signed-template-refused",
                format!(
                    "prebuilt host template contains forbidden `_CodeSignature` at `{}`",
                    src.display()
                ),
            ));
        }
        let ft = entry.file_type().map_err(|e| io_err("type", &src, e))?;
        if ft.is_symlink() {
            return Err(StampError::new(
                "stamp.symlink-refused",
                format!("symlink refused at `{}`", src.display()),
            ));
        }
        let dst = to.join(&name);
        if ft.is_dir() {
            copy_dir_confined(&src, &dst, forbid_code_signature)?;
        } else if ft.is_file() {
            let bytes = read_no_follow(&src)?;
            #[cfg(unix)]
            let exec = {
                use std::os::unix::fs::PermissionsExt;
                fs::symlink_metadata(&src).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
            };
            #[cfg(not(unix))]
            let exec = false;
            write_file_mode(&dst, &bytes, exec)?;
        }
    }
    Ok(())
}

/// Sums regular file byte lengths inside `dir` in sorted deterministic order.
pub fn dir_bytes(dir: &Path) -> Result<(u64, Vec<(String, u64)>), StampError> {
    let mut files = Vec::new();
    collect_sizes(dir, dir, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((files.iter().map(|(_, n)| *n).sum(), files))
}

fn collect_sizes(root: &Path, dir: &Path, out: &mut Vec<(String, u64)>) -> Result<(), StampError> {
    for entry in sorted_entries(dir)? {
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|e| io_err("stat", &path, e))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_sizes(root, &path, out)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| io_err("strip", &path, e))?
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, meta.len()));
        }
    }
    Ok(())
}

pub(crate) fn sorted_entries(dir: &Path) -> Result<Vec<fs::DirEntry>, StampError> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| io_err("read_dir", dir, e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| io_err("entry", dir, e))?;
    entries.sort_by_key(|e| e.file_name());
    Ok(entries)
}

use super::{differs, refuse, unread, BTreeMap, Complete, Path, Result, Stamp, ENTRY};
use crate::local::{directory, root as open_root, CWD};
use crate::{io, Files};
use exact_filesystem::Directory;
use std::{
    fs::File,
    io::{self as stdio, ErrorKind, Write},
};

pub(crate) fn lock_existing(cache: &Path) -> Result<Option<File>> {
    let dir = match open_root(cache) {
        Ok(dir) => dir,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io(e)),
    };
    let lock = dir.lock_stream().map_err(io)?;
    lock.lock().map_err(io)?;
    Ok(Some(lock))
}

fn parent(path: &Path) -> stdio::Result<(Directory, &str)> {
    let leaf = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| exact_filesystem::refuse("expected a cache file name"))?;
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    Ok((open_root(dir)?, leaf))
}

pub(crate) fn create_private_dir(path: &Path) -> stdio::Result<()> {
    let (parent, leaf) = parent(path)?;
    parent.private_child(leaf).map(drop)
}

pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let (parent, leaf) = parent(path).map_err(io)?;
    parent
        .private_file(leaf)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(io)
}

pub(super) fn write_files(root: &Path, files: Files) -> Result<()> {
    let root = open_root(root).map_err(io)?;
    for (name, (bytes, _)) in files {
        let mut dir = Directory(root.0.try_clone().map_err(io)?);
        let mut parts = name.split('/');
        let leaf = parts.next_back().expect("split always yields a leaf");
        for part in parts {
            dir = match dir.child(part, false) {
                Err(e) if e.kind() == ErrorKind::NotFound => dir.private_child(part),
                found => found,
            }
            .map_err(io)?;
        }
        dir.private_file(leaf)
            .and_then(|mut file| file.write_all(&bytes))
            .map_err(io)?;
    }
    Ok(())
}

pub(super) fn read_marker(root: &Path) -> Result<Option<Complete>> {
    let dir =
        Directory(directory(CWD, root).map_err(|_| refuse("toolchain.incomplete-cache", ENTRY))?);
    let bytes = dir
        .read_bounded(".complete.json", 8 * 1024 * 1024 - 1)
        .map_err(|_| {
            refuse(
                "toolchain.incomplete-cache",
                ".complete.json is not a regular file that can be read",
            )
        })?;
    Ok(serde_json::from_slice(&bytes).ok())
}

pub(super) fn stamps(root: &Path, _: &Path, files: &mut BTreeMap<String, Stamp>) -> Result<()> {
    let dir = Directory(directory(CWD, root).map_err(|e| unread(root, e.reason))?);
    visit(&dir, "", files)
}

fn visit(dir: &Directory, prefix: &str, files: &mut BTreeMap<String, Stamp>) -> Result<()> {
    let at = if prefix.is_empty() { "." } else { prefix };
    for leaf in dir.names().map_err(|e| unread(Path::new(at), e))? {
        let name = format!("{prefix}{leaf}");
        if name == ".complete.json" {
            continue;
        }
        let failed = |e| unread(Path::new(&name), e);
        let (kind, write, change) = dir.kind_with_times(&leaf).map_err(failed)?;
        if kind.directory {
            let child = dir.child(&leaf, false).map_err(failed)?;
            visit(&child, &format!("{name}/"), files)?;
        } else if kind.regular {
            let executable = Path::new(&leaf)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
            let (device, inode) = kind.identity;
            files.insert(
                name,
                Stamp {
                    bytes: kind.len,
                    mode: if executable { 0o111 } else { 0 },
                    modified: timestamp(write),
                    changed: timestamp(change),
                    device,
                    inode,
                },
            );
        } else {
            return Err(differs(&name, "is a link or special file"));
        }
    }
    Ok(())
}

fn timestamp(ticks: i64) -> (i64, i64) {
    // Convert the Windows epoch to the seconds and nanoseconds used by the marker.
    (
        ticks.div_euclid(10_000_000) - 11_644_473_600,
        ticks.rem_euclid(10_000_000) * 100,
    )
}

#[cfg(test)]
#[path = "cache_windows_tests.rs"]
mod tests;

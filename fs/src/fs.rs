//! Capability-checked filesystem dispatcher built on `exact-grants` with explicit
//! session-owned `FsRoots` and `LockTable` (LLP 1198 D2; LLP 1172 P12).

#[cfg(not(windows))]
use std::path::Component;
use std::path::{Path, PathBuf};

use crate::app_fs::AppDirectories;
use crate::documents::{copy_document, run_document, Documents};
use crate::fs_more::LockTable;
use crate::fs_roots::{is_known_folder, run_known, run_namespaced, FsRoots};
use crate::FsError;
#[cfg(unix)]
use exact_grants::{Grant, PathPrefix};
use exact_grants::{GrantSet, Operation};

pub const RESULT_BYTES: usize = 16 << 20;
pub const READ_BYTES: usize = ((RESULT_BYTES - 13) / 4) * 3;
pub const RESULT_LIMIT: &str = "storage result exceeds its byte limit";

/// Serialized storage envelope budget.
#[derive(Debug, Clone, Copy)]
pub struct ResultLimits {
    pub bytes: usize,
}

impl Default for ResultLimits {
    fn default() -> Self {
        Self {
            bytes: RESULT_BYTES,
        }
    }
}

/// Explicit per-session filesystem execution context (no process-wide statics).
#[derive(Clone, Copy)]
pub struct FsContext<'a> {
    pub grants: &'a GrantSet,
    pub directories: Option<&'a AppDirectories>,
    pub roots: Option<&'a FsRoots>,
    pub documents: Option<&'a Documents>,
    pub locks: Option<&'a LockTable>,
    pub limits: ResultLimits,
}

impl<'a> FsContext<'a> {
    pub fn new(grants: &'a GrantSet) -> Self {
        Self {
            grants,
            directories: None,
            roots: None,
            documents: None,
            locks: None,
            limits: ResultLimits::default(),
        }
    }
}

thread_local! {
    static RESULT_BUDGET: std::cell::Cell<usize> = const { std::cell::Cell::new(RESULT_BYTES) };
}

fn with_result_limits<T>(
    limits: ResultLimits,
    call: impl FnOnce() -> Result<T, FsError>,
) -> Result<T, FsError> {
    if limits.bytes < 16 || limits.bytes > RESULT_BYTES {
        return Err(FsError::InvalidArgument(
            "storage result limit must be between 16 bytes and 16 MiB".into(),
        ));
    }
    struct Restore(usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            RESULT_BUDGET.with(|limit| limit.set(self.0));
        }
    }
    let _restore = Restore(RESULT_BUDGET.with(|limit| limit.replace(limits.bytes)));
    call()
}

/// Same-handle bounded file read with chunk-level cancellation callback.
pub fn read_bounded_file(
    mut file: std::fs::File,
    cap: u64,
    canceled: &dyn Fn() -> bool,
) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(std::io::Error::other("read needs a regular file"));
    }
    if meta.len() > cap {
        return Err(std::io::Error::other(RESULT_LIMIT));
    }
    let cap = usize::try_from(cap).map_err(|_| std::io::Error::other(RESULT_LIMIT))?;
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        if canceled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "read abandoned",
            ));
        }
        let remaining = cap.saturating_sub(bytes.len());
        let count = chunk.len().min(remaining.saturating_add(1));
        let n = file.read(&mut chunk[..count])?;
        if n == 0 {
            return Ok(bytes);
        }
        if n > remaining {
            return Err(std::io::Error::other(RESULT_LIMIT));
        }
        bytes.extend_from_slice(&chunk[..n]);
    }
}

pub(crate) fn read_result(file: std::fs::File) -> std::io::Result<Vec<u8>> {
    read_bounded_file(
        file,
        RESULT_BUDGET.with(|limit| ((limit.get() - 13) / 4 * 3) as u64),
        &|| false,
    )
}

fn open_native(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    options.open(path)
}

pub(crate) fn push_name(
    names: &mut Vec<String>,
    used: &mut usize,
    name: String,
) -> std::io::Result<()> {
    let encoded = serde_json::to_string(&name)
        .map_err(std::io::Error::other)?
        .len();
    *used = used
        .checked_add(encoded)
        .and_then(|n| n.checked_add(usize::from(!names.is_empty())))
        .ok_or_else(|| std::io::Error::other(RESULT_LIMIT))?;
    if *used > RESULT_BUDGET.with(|limit| limit.get() - 2) {
        return Err(std::io::Error::other(RESULT_LIMIT));
    }
    names.push(name);
    Ok(())
}

/// Filesystem operations admitted by `exact-grants`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsOp {
    ReadFile,
    WriteFile,
    AppendFile,
    AtomicWriteFile,
    ReadDir,
    Mkdir,
    Remove,
    Stat,
    Rename,
    CopyFile,
    Realpath,
    Lstat,
    Readlink,
    Access,
    Chmod,
    Symlink,
    Digest,
    Flock,
    Unlock,
}

impl FsOp {
    pub fn required(self) -> (bool, bool) {
        match self {
            FsOp::ReadFile
            | FsOp::ReadDir
            | FsOp::Stat
            | FsOp::Realpath
            | FsOp::Lstat
            | FsOp::Readlink
            | FsOp::Access
            | FsOp::Digest => (true, false),
            FsOp::Chmod | FsOp::Symlink | FsOp::Flock => (false, true),
            FsOp::Unlock => (false, false),
            FsOp::WriteFile
            | FsOp::AppendFile
            | FsOp::AtomicWriteFile
            | FsOp::Mkdir
            | FsOp::Remove => (false, true),
            FsOp::Rename | FsOp::CopyFile => (true, true),
        }
    }

    pub fn takes_second_path(self) -> bool {
        matches!(self, FsOp::Rename | FsOp::CopyFile)
    }
}

#[cfg(windows)]
pub fn normalize(path: &str) -> Result<PathBuf, FsError> {
    crate::windows_path::NativePath::parse(path, true)
        .map(|path| PathBuf::from(path.spelling()))
        .map_err(|error| FsError::InvalidArgument(format!("TypeError: {error}")))
}

#[cfg(not(windows))]
pub fn normalize(path: &str) -> Result<PathBuf, FsError> {
    if !path.starts_with('/') {
        return Err(FsError::InvalidArgument(format!(
            "TypeError: path must be absolute: {path}"
        )));
    }
    let mut parts: Vec<String> = Vec::new();
    for component in Path::new(path).components() {
        match component {
            Component::RootDir => {}
            Component::CurDir => {}
            Component::ParentDir => {
                if parts.pop().is_none() {
                    return Err(FsError::OutsideRoot(format!(
                        "TypeError: path escapes the root: {path}"
                    )));
                }
            }
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::Prefix(_) => {
                return Err(FsError::InvalidArgument(format!(
                    "TypeError: unsupported path: {path}"
                )))
            }
        }
    }
    Ok(PathBuf::from(format!("/{}", parts.join("/"))))
}

pub fn realize(path: &Path) -> PathBuf {
    let mut existing = path;
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(canonical) = std::fs::canonicalize(existing) {
            let mut out = canonical;
            for component in rest.iter().rev() {
                out.push(component);
            }
            return out;
        }
        match (existing.file_name(), existing.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name.to_os_string());
                existing = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

fn realized_fs(grants: &GrantSet) -> GrantSet {
    grants.map_fs(|p| realize(Path::new(p)).to_string_lossy().into_owned())
}

pub fn admit(
    grants: &GrantSet,
    op: FsOp,
    path: &Path,
    destination: Option<&Path>,
) -> Result<(), FsError> {
    admit_as(grants, op, path, destination)?;
    let realized = realized_fs(grants);
    let real_path = realize(path);
    let real_destination = destination.map(realize);
    admit_as(&realized, op, &real_path, real_destination.as_deref())
}

pub(crate) fn admit_as(
    grants: &GrantSet,
    op: FsOp,
    path: &Path,
    destination: Option<&Path>,
) -> Result<(), FsError> {
    let (needs_read, needs_write) = op.required();
    let as_string = |p: &Path| p.to_string_lossy().into_owned();
    match (needs_read, needs_write, destination) {
        (true, true, Some(destination)) => {
            if op == FsOp::Rename {
                crate::admit(
                    grants,
                    &Operation::FsWrite {
                        path: as_string(path),
                    },
                )?;
            }
            crate::admit(
                grants,
                &Operation::FsRead {
                    path: as_string(path),
                },
            )?;
            crate::admit(
                grants,
                &Operation::FsWrite {
                    path: as_string(destination),
                },
            )
        }
        (true, true, None) => Err(FsError::InvalidArgument(
            "this operation needs a destination path".into(),
        )),
        (true, false, _) => crate::admit(
            grants,
            &Operation::FsRead {
                path: as_string(path),
            },
        ),
        _ => crate::admit(
            grants,
            &Operation::FsWrite {
                path: as_string(path),
            },
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stat {
    pub size: u64,
    pub is_file: bool,
    pub is_directory: bool,
    pub modified_ms: u64,
    pub mode: u32,
    pub is_symlink: bool,
}

pub fn perform(
    locks: Option<&LockTable>,
    op: FsOp,
    path: &Path,
    destination: Option<&Path>,
    data: Option<&[u8]>,
) -> Result<FsResult, FsError> {
    let failed = |e: std::io::Error| FsError::from_io(path.display(), e);
    match op {
        FsOp::AtomicWriteFile => crate::app_fs::atomic_native(path, data.unwrap_or(&[])),
        FsOp::ReadFile => open_native(path)
            .and_then(read_result)
            .map(FsResult::Bytes)
            .map_err(failed),
        FsOp::WriteFile => std::fs::write(path, data.unwrap_or(&[]))
            .map(|_| FsResult::Done)
            .map_err(failed),
        FsOp::AppendFile => {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .and_then(|mut file| file.write_all(data.unwrap_or(&[])))
                .map(|_| FsResult::Done)
                .map_err(failed)
        }
        FsOp::ReadDir => {
            let mut names = Vec::new();
            let mut used = 0;
            for entry in std::fs::read_dir(path).map_err(failed)? {
                let entry = entry.map_err(failed)?;
                push_name(
                    &mut names,
                    &mut used,
                    entry.file_name().to_string_lossy().into_owned(),
                )
                .map_err(failed)?;
            }
            names.sort();
            Ok(FsResult::Names(names))
        }
        FsOp::Mkdir => std::fs::create_dir_all(path)
            .map(|_| FsResult::Done)
            .map_err(failed),
        #[cfg(unix)]
        FsOp::Remove => crate::app_fs::remove_native(path),
        #[cfg(not(unix))]
        FsOp::Remove => {
            let result = if path.is_dir() {
                std::fs::remove_dir_all(path)
            } else {
                std::fs::remove_file(path)
            };
            match result {
                Ok(()) => Ok(FsResult::Done),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(FsResult::Done),
                Err(e) => Err(failed(e)),
            }
        }
        FsOp::Stat => std::fs::metadata(path)
            .map(|m| FsResult::Stat(stat_of(&m)))
            .map_err(failed),
        FsOp::Lstat => std::fs::symlink_metadata(path)
            .map(|m| FsResult::Stat(stat_of(&m)))
            .map_err(failed),
        FsOp::Readlink => std::fs::read_link(path)
            .map(|p| FsResult::Text(p.to_string_lossy().into_owned()))
            .map_err(failed),
        FsOp::Access | FsOp::Chmod | FsOp::Symlink | FsOp::Digest | FsOp::Flock | FsOp::Unlock => {
            crate::fs_more::perform(locks, op, path, data)
        }
        FsOp::Rename => std::fs::rename(
            path,
            destination
                .ok_or_else(|| FsError::InvalidArgument("rename needs a destination".into()))?,
        )
        .map(|_| FsResult::Done)
        .map_err(failed),
        FsOp::CopyFile => std::fs::copy(
            path,
            destination
                .ok_or_else(|| FsError::InvalidArgument("copyFile needs a destination".into()))?,
        )
        .map(|_| FsResult::Done)
        .map_err(failed),
        FsOp::Realpath => std::fs::canonicalize(path)
            .map(|p| FsResult::Text(p.to_string_lossy().into_owned()))
            .map_err(failed),
    }
}

pub(crate) fn stat_of(meta: &std::fs::Metadata) -> Stat {
    let modified_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    #[cfg(unix)]
    let mode = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o7777;
    #[cfg(not(unix))]
    let mode = if meta.permissions().readonly() {
        0o444
    } else {
        0o666
    };
    Stat {
        size: meta.len(),
        is_file: meta.is_file(),
        is_directory: meta.is_dir(),
        modified_ms,
        mode,
        is_symlink: meta.file_type().is_symlink(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsResult {
    Done,
    Bytes(Vec<u8>),
    Text(String),
    Names(Vec<String>),
    Stat(Stat),
}

pub fn open_read(
    grants: &GrantSet,
    directories: Option<&AppDirectories>,
    roots: Option<&FsRoots>,
    path: &str,
) -> Result<std::fs::File, FsError> {
    if is_known_folder(path) {
        return Err(FsError::PermissionDenied(
            "denied: well-known folders only create files".into(),
        ));
    }
    let regular = |file: std::fs::File| -> Result<std::fs::File, FsError> {
        match file.metadata() {
            Ok(m) if m.is_file() => Ok(file),
            _ => Err(FsError::failed(format!("{path}: not a regular file"))),
        }
    };
    if path.starts_with("app:/") {
        let directories = directories
            .ok_or_else(|| FsError::Unavailable("app directories are not configured".into()))?;
        return directories.open_file(grants, path);
    }
    let default_roots = FsRoots::default();
    let roots = roots.unwrap_or(&default_roots);
    if path.starts_with("home:/") || path.starts_with("bundle:/") {
        admit_as(grants, FsOp::ReadFile, Path::new(path), None)?;
        #[cfg(unix)]
        return regular(crate::fs_roots::below(roots, path)?.0.open()?);
        #[cfg(not(unix))]
        return Err(FsError::Unavailable(format!("unsupported: no {path} here")));
    }
    let native = normalize(path)?;
    #[cfg(unix)]
    {
        admit_as(grants, FsOp::ReadFile, &native, None)?;
        regular(
            native_below(grants, directories, roots, &native, false)?
                .0
                .open()?,
        )
    }
    #[cfg(not(unix))]
    {
        admit(grants, FsOp::ReadFile, &native, None)?;
        regular(open_native(&native).map_err(|e| FsError::from_io(path, e))?)
    }
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
fn run_native(
    grants: &GrantSet,
    directories: Option<&AppDirectories>,
    roots: &FsRoots,
    locks: Option<&LockTable>,
    op: FsOp,
    path: &Path,
    destination: Option<&Path>,
    data: Option<&[u8]>,
) -> Result<FsResult, FsError> {
    let (needs_read, needs_write) = op.required();
    let written = needs_write && (destination.is_none() || op == FsOp::Rename);
    let (source, native) = native_below(grants, directories, roots, path, written || !needs_read)?;
    if op == FsOp::Realpath {
        source.open()?;
        return Ok(FsResult::Text(native.display().to_string()));
    }
    let target = destination
        .map(|to| native_below(grants, directories, roots, to, true))
        .transpose()?
        .map(|(below, _)| below);
    crate::app_fs::run_below(locks, op, source, target, data.unwrap_or(&[]))
}

#[cfg(unix)]
fn native_below(
    grants: &GrantSet,
    directories: Option<&AppDirectories>,
    roots: &FsRoots,
    path: &Path,
    write: bool,
) -> Result<(crate::app_fs::Below, PathBuf), FsError> {
    let capability = if write { "fs.write" } else { "fs.read" };
    let denied = FsError::Denied { capability };
    let target = PathPrefix::new(&path.to_string_lossy()).ok_or(denied.clone())?;
    let line = (grants.iter())
        .filter_map(|grant| match (grant, write) {
            (Grant::FsWrite(line), true) | (Grant::FsRead(line), false) => Some(line),
            _ => None,
        })
        .filter(|line| line.components().first().is_some_and(String::is_empty))
        .filter(|line| target.components().starts_with(line.components()))
        .max_by_key(|line| line.components().len())
        .ok_or(denied.clone())?;
    let failed = |e: std::io::Error| FsError::from_io(path.display(), e);
    let line_path = crate::fs_roots::line_native(roots, line).ok_or(denied)?;
    let reached = reach(&line_path, &written(grants, directories, roots), None);
    let (root, at, mut parts) = reached.map_err(|e| {
        let Some(NamesAFile(file, as_spelt)) =
            e.get_ref().and_then(|e| e.downcast_ref::<NamesAFile>())
        else {
            return failed(e);
        };
        let spelt = |path: &Path| {
            let path = path.to_string_lossy();
            PathPrefix::new(&path).map_or(path.to_string(), |p| p.to_string())
        };
        let (names, directory) = match (as_spelt, line.components()[1..].split_last()) {
            (true, Some((_, above))) => ("names a file".into(), format!("/{}", above.join("/"))),
            _ => (
                format!("reaches a file, `{}`", spelt(file)),
                file.parent()
                    .unwrap_or(Path::new("/"))
                    .to_string_lossy()
                    .into(),
            ),
        };
        let directory = spelt(Path::new(&directory));
        FsError::PermissionDenied(format!(
            "denied: {}: the line `{capability} {line}` {names}, and a native grant line names a \
             directory, not a file; replace that line with `{capability} {directory}` and use \
             the file under it",
            path.display(),
        ))
    })?;
    parts.extend(
        target.components()[line.components().len()..]
            .iter()
            .cloned(),
    );
    let native = parts.iter().fold(at, |at, part| at.join(part));
    Ok((
        crate::app_fs::Below {
            root,
            parts,
            name: "granted",
        },
        native,
    ))
}

#[cfg(unix)]
fn written(
    grants: &GrantSet,
    directories: Option<&AppDirectories>,
    roots: &FsRoots,
) -> Vec<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let lines = grants.iter().filter_map(|grant| match grant {
        Grant::FsWrite(line) => crate::fs_roots::line_native(roots, line),
        _ => None,
    });
    (lines.filter_map(|dir| std::fs::metadata(dir).ok()))
        .map(|meta| (meta.dev(), meta.ino()))
        .chain(directories.map(|d| d.identities()).unwrap_or_default())
        .collect()
}

#[cfg(unix)]
fn reach(
    line: &Path,
    stops: &[(u64, u64)],
    replaceable: Option<&[PathBuf]>,
) -> std::io::Result<(std::fs::File, PathBuf, Vec<String>)> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    let named = |path: &Path| -> std::collections::VecDeque<std::ffi::OsString> {
        (path.components())
            .filter_map(|part| match part {
                Component::Normal(name) => Some(name.to_os_string()),
                Component::ParentDir => Some("..".into()),
                _ => None,
            })
            .collect()
    };
    let root = || crate::app_fs::open_directory(Path::new("/"));
    let (mut dir, mut at, mut todo, mut links) = (root()?, PathBuf::from("/"), named(line), 0);
    let mut past_last = false;
    loop {
        let meta = dir.metadata()?;
        if stops.contains(&(meta.dev(), meta.ino())) {
            let mut below: Vec<String> = Vec::new();
            for part in todo {
                let part = part.into_string().map_err(|_| {
                    std::io::Error::new(std::io::ErrorKind::InvalidInput, "not UTF-8")
                })?;
                if part != ".." {
                    below.push(part);
                } else if below.pop().is_none() {
                    return Err(std::io::Error::from_raw_os_error(libc::ELOOP));
                }
            }
            return Ok((dir, at, below));
        }
        let Some(part) = todo.pop_front() else {
            return Ok((dir, at, Vec::new()));
        };
        if part == ".." {
            dir = crate::app_fs::directory_at(&dir, &part)?;
            at.pop();
            continue;
        }
        let error = match crate::app_fs::directory_at(&dir, &part) {
            Ok(next) => {
                (dir, at) = (next, at.join(&part));
                continue;
            }
            Err(error) => error,
        };
        let target = match crate::app_fs::link_at(&dir, &part) {
            Ok(target) => target,
            Err(_)
                if todo.is_empty()
                    && error.raw_os_error() == Some(libc::ENOTDIR)
                    && is_file_at(&dir, &part) =>
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotADirectory,
                    NamesAFile(at.join(&part), !past_last),
                ));
            }
            Err(_) => return Err(error),
        };
        let refused = match replaceable {
            Some(entries) => {
                let link = at.join(&part);
                let identity = lstat_identity_at(&dir, &part);
                entries.iter().any(|entry| {
                    link.starts_with(entry)
                        || identity.is_some_and(|id| {
                            std::fs::symlink_metadata(entry).is_ok_and(|m| (m.dev(), m.ino()) == id)
                        })
                })
            }
            None => made_by_this_user(&dir, &part)?,
        };
        if refused {
            let link = at.join(&part);
            let who = if replaceable.is_some() {
                "the app can replace"
            } else {
                "this user could have made"
            };
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "{} is a link {who}, not followed to a grant line; \
                     grant the directory it points to",
                    link.display()
                ),
            ));
        }
        links += 1;
        if links > 40 {
            return Err(std::io::Error::from_raw_os_error(libc::ELOOP));
        }
        past_last |= todo.is_empty();
        if target.as_bytes().first() == Some(&b'/') {
            (dir, at) = (root()?, PathBuf::from("/"));
        }
        for part in named(Path::new(&target)).into_iter().rev() {
            todo.push_front(part);
        }
    }
}

#[cfg(unix)]
pub(crate) fn known_directory(
    path: &Path,
    entries: &[PathBuf],
) -> std::io::Result<(std::fs::File, PathBuf)> {
    use std::os::unix::fs::MetadataExt;
    if !path.is_absolute() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "folder path is relative",
        ));
    }
    let stops: Vec<_> = entries
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok())
        .map(|m| (m.dev(), m.ino()))
        .collect();
    let (mut root, mut at, parts) = reach(path, &stops, Some(entries))?;
    for part in parts {
        root = crate::app_fs::directory_at(&root, std::ffi::OsStr::new(&part))?;
        at.push(part);
    }
    Ok((root, at))
}

#[cfg(unix)]
#[derive(Debug)]
struct NamesAFile(PathBuf, bool);

#[cfg(unix)]
impl std::fmt::Display for NamesAFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is a file, not a directory", self.0.display())
    }
}

#[cfg(unix)]
impl std::error::Error for NamesAFile {}

#[cfg(unix)]
fn is_file_at(dir: &std::fs::File, name: &std::ffi::OsStr) -> bool {
    lstat_at(dir, name).is_some_and(|st| st.st_mode & libc::S_IFMT == libc::S_IFREG)
}

#[cfg(unix)]
#[allow(clippy::unnecessary_cast)]
fn lstat_identity_at(dir: &std::fs::File, name: &std::ffi::OsStr) -> Option<(u64, u64)> {
    let st = lstat_at(dir, name)?;
    Some((st.st_dev as u64, st.st_ino as u64))
}

#[cfg(unix)]
fn lstat_at(dir: &std::fs::File, name: &std::ffi::OsStr) -> Option<libc::stat> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(name.as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: descriptor, terminated name, and buffer stay live throughout fstatat.
    let got = unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    (got == 0).then(|| unsafe { stat.assume_init() })
}

#[cfg(unix)]
fn made_by_this_user(dir: &std::fs::File, name: &std::ffi::OsStr) -> std::io::Result<bool> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no preconditions.
    let user = unsafe { libc::geteuid() };
    if dir.metadata()?.uid() == user {
        return Ok(true);
    }
    // SAFETY: descriptor and static C literal stay live for faccessat.
    let writable = unsafe {
        libc::faccessat(
            dir.as_raw_fd(),
            c".".as_ptr(),
            libc::W_OK,
            crate::AT_EACCESS,
        )
    };
    if writable == 0 {
        return Ok(true);
    }
    let refused = std::io::Error::last_os_error().raw_os_error();
    if !matches!(refused, Some(libc::EACCES | libc::EROFS)) {
        return Ok(true);
    }
    let name = std::ffi::CString::new(name.as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "NUL in path"))?;
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: descriptor, terminated name, and buffer stay live throughout fstatat.
    let got = unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if got != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { stat.assume_init() }.st_uid == user)
}

/// Execute a filesystem operation with explicit session-owned context (`FsContext`).
pub fn run_with_context(
    ctx: &FsContext<'_>,
    op: FsOp,
    path: &str,
    destination: Option<&str>,
    data: Option<&[u8]>,
) -> Result<FsResult, FsError> {
    with_result_limits(ctx.limits, || {
        let result = dispatch(ctx, op, path, destination, data)?;
        let size = match &result {
            FsResult::Bytes(bytes) => bytes
                .len()
                .checked_add(2)
                .and_then(|n| n.checked_div(3))
                .and_then(|n| n.checked_mul(4))
                .and_then(|n| n.checked_add(13)),
            FsResult::Text(text) => serde_json::to_string(text).ok().map(|s| s.len()),
            FsResult::Names(names) => serde_json::to_vec(names).ok().map(|s| s.len()),
            FsResult::Stat(stat) => serde_json::to_vec(&serde_json::json!({
                "size": stat.size,
                "isFile": stat.is_file,
                "isDirectory": stat.is_directory,
                "modifiedMs": stat.modified_ms,
                "mode": stat.mode,
                "isSymbolicLink": stat.is_symlink,
            }))
            .ok()
            .map(|s| s.len()),
            FsResult::Done => Some(4),
        };
        if size.is_none_or(|n| n > ctx.limits.bytes) {
            return Err(FsError::failed(RESULT_LIMIT));
        }
        Ok(result)
    })
}

fn dispatch(
    ctx: &FsContext<'_>,
    op: FsOp,
    path: &str,
    destination: Option<&str>,
    data: Option<&[u8]>,
) -> Result<FsResult, FsError> {
    let default_roots = FsRoots::default();
    let roots = ctx.roots.unwrap_or(&default_roots);
    if is_known_folder(path) || destination.is_some_and(is_known_folder) {
        return run_known(
            ctx.grants,
            ctx.directories,
            roots,
            op,
            path,
            destination,
            data,
        );
    }
    if path.starts_with("doc:/") || destination.is_some_and(|p| p.starts_with("doc:/")) {
        if let (FsOp::CopyFile, true, Some(to)) = (op, path.starts_with("doc:/"), destination) {
            if to.starts_with("app:/") {
                return copy_document(ctx.grants, ctx.directories, ctx.documents, path, to);
            }
        }
        if destination.is_some() {
            return Err(FsError::Unavailable(
                "unsupported: two-path document operation".into(),
            ));
        }
        return run_document(ctx.grants, ctx.documents, op, path, data);
    }
    if path.starts_with("app:/") || destination.is_some_and(|p| p.starts_with("app:/")) {
        let directories = ctx
            .directories
            .ok_or_else(|| FsError::Unavailable("app directories are not configured".into()))?;
        return directories.run(ctx.grants, ctx.locks, op, path, destination, data);
    }
    if op == FsOp::Unlock {
        return crate::fs_more::perform(ctx.locks, op, Path::new(path), data);
    }
    let namespace = |p: &str| p.starts_with("home:/") || p.starts_with("bundle:/");
    if namespace(path) || destination.is_some_and(namespace) {
        return run_namespaced(ctx.grants, roots, ctx.locks, op, path, destination, data);
    }
    #[cfg(windows)]
    {
        crate::windows_fs::run_native(ctx.grants, ctx.locks, op, path, destination, data)
    }
    #[cfg(not(windows))]
    {
        let path = normalize(path)?;
        let destination = destination.map(normalize).transpose()?;
        #[cfg(unix)]
        {
            admit_as(ctx.grants, op, &path, destination.as_deref())?;
            run_native(
                ctx.grants,
                ctx.directories,
                roots,
                ctx.locks,
                op,
                &path,
                destination.as_deref(),
                data,
            )
        }
        #[cfg(not(unix))]
        {
            admit(ctx.grants, op, &path, destination.as_deref())?;
            perform(ctx.locks, op, &path, destination.as_deref(), data)
        }
    }
}

/// Convenience wrapper for calls without documents, custom roots, or locks.
pub fn run(
    grants: &GrantSet,
    directories: Option<&AppDirectories>,
    op: FsOp,
    path: &str,
    destination: Option<&str>,
    data: Option<&[u8]>,
) -> Result<FsResult, FsError> {
    let ctx = FsContext {
        grants,
        directories,
        roots: None,
        documents: None,
        locks: None,
        limits: ResultLimits::default(),
    };
    dispatch(&ctx, op, path, destination, data)
}

#[allow(clippy::too_many_arguments)]
pub fn run_with_documents(
    grants: &GrantSet,
    directories: Option<&AppDirectories>,
    documents: Option<&Documents>,
    op: FsOp,
    path: &str,
    destination: Option<&str>,
    data: Option<&[u8]>,
) -> Result<FsResult, FsError> {
    let ctx = FsContext {
        grants,
        directories,
        roots: None,
        documents,
        locks: None,
        limits: ResultLimits::default(),
    };
    dispatch(&ctx, op, path, destination, data)
}

#[allow(clippy::too_many_arguments)]
pub fn run_with_limits(
    grants: &GrantSet,
    directories: Option<&AppDirectories>,
    documents: Option<&Documents>,
    limits: ResultLimits,
    op: FsOp,
    path: &str,
    destination: Option<&str>,
    data: Option<&[u8]>,
) -> Result<FsResult, FsError> {
    let ctx = FsContext {
        grants,
        directories,
        roots: None,
        documents,
        locks: None,
        limits,
    };
    run_with_context(&ctx, op, path, destination, data)
}

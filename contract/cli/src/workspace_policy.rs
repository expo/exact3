//! Compiler-wide workspace read containment (`LLP 1238.001` D3, `P13`).
//!
//! Enforces handle-bound reads through [`exact_filesystem::Directory`], stops ancestor
//! package-manifest walks at `policy.root`, caps per-file and cumulative compile read bytes,
//! and provides workspace-relative path normalization and message scrubbing.

use exact_filesystem::Directory;
use std::cell::RefCell;
use std::io;
use std::path::{Component, Path, PathBuf};

/// Default per-file read cap for offline developer preflight (16 KiB).
pub const DEFAULT_MAX_FILE_BYTES: usize = 16_384;
/// Default cumulative read budget across one multi-file compile (256 KiB).
pub const DEFAULT_MAX_TOTAL_READ_BYTES: usize = 262_144;

/// Bounded read containment policy scoped to one canonical workspace root (`LLP 1238.001` D3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspacePolicy {
    root: PathBuf,
    max_file_bytes: usize,
    max_total_read_bytes: usize,
}

struct ActivePolicy {
    root: PathBuf,
    max_file_bytes: usize,
    max_total_read_bytes: usize,
    total_read_bytes: usize,
}

std::thread_local! {
    static ACTIVE_POLICY: RefCell<Option<ActivePolicy>> = const { RefCell::new(None) };
}

impl WorkspacePolicy {
    /// Creates a new workspace policy rooted at `root` after verifying it is an existing
    /// UTF-8 directory openable through [`exact_filesystem::Directory`].
    pub fn new(
        root: impl AsRef<Path>,
        max_file_bytes: usize,
        max_total_read_bytes: usize,
    ) -> io::Result<Self> {
        let canonical = root.as_ref().canonicalize()?;
        if !canonical.is_dir() {
            return Err(exact_filesystem::refuse(
                "workspace root must be an existing directory",
            ));
        }
        let root_str = utf8(&canonical)?;
        // Prove the root can be opened via handle-relative Directory without symlinks/invalid components.
        let _ = Directory::root(root_str, false)?;
        Ok(Self {
            root: canonical,
            max_file_bytes,
            max_total_read_bytes,
        })
    }

    /// Canonicalized workspace root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Maximum UTF-8 bytes allowed for any single file read under this policy.
    pub fn max_file_bytes(&self) -> usize {
        self.max_file_bytes
    }

    /// Maximum cumulative bytes read across one compile under this policy.
    pub fn max_total_read_bytes(&self) -> usize {
        self.max_total_read_bytes
    }

    fn open_root(&self) -> io::Result<Directory> {
        Directory::root(utf8(&self.root)?, false)
    }

    /// Validates and resolves `raw` (either workspace-relative or an absolute path inside
    /// `self.root`) without following escaping symlinks. Supports unsaved virtual files whose
    /// trailing segments do not yet exist on disk by verifying every existing ancestor through
    /// the retained directory handle and requiring remaining components to be normal names.
    pub fn resolve_relative_path(&self, raw: &str) -> io::Result<(PathBuf, String)> {
        let parts = self.parse_relative_segments(raw)?;
        let mut dir = self.open_root()?;
        let mut idx = 0;
        while idx + 1 < parts.len() {
            match dir.child(&parts[idx], false) {
                Ok(next) => {
                    dir = next;
                    idx += 1;
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    // Remaining components are virtual; they are already validated as normal segments.
                    break;
                }
                Err(err) => return Err(err),
            }
        }
        // If all parent directories exist on disk, verify the leaf itself is not a symlink/special file.
        if idx + 1 == parts.len() {
            let leaf = &parts[idx];
            match dir.kind(leaf) {
                Ok(kind) if !kind.regular => {
                    return Err(exact_filesystem::refuse(
                        "target path must name a regular file inside workspace root",
                    ));
                }
                Ok(_) => {}
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
        }
        let mut full = self.root.clone();
        for seg in &parts {
            full.push(seg);
        }
        Ok((full, parts.join("/")))
    }

    /// Opens and reads `raw` strictly through the retained workspace root handle, verifying it
    /// is a regular file (no symlinks) and reading at most `max_bytes` UTF-8 bytes.
    pub fn read_relative_file(
        &self,
        raw: &str,
        max_bytes: usize,
    ) -> io::Result<(PathBuf, String, String)> {
        let parts = self.parse_relative_segments(raw)?;
        let mut dir = self.open_root()?;
        for seg in &parts[..parts.len() - 1] {
            dir = dir.child(seg, false)?;
        }
        let leaf = parts.last().expect("non-empty segments");
        let cap = max_bytes.min(self.max_file_bytes);
        let bytes = dir.read_bounded(leaf, cap)?;
        let text =
            String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let mut full = self.root.clone();
        for seg in &parts {
            full.push(seg);
        }
        Ok((full, parts.join("/"), text))
    }

    /// Performs a bounded handle-safe read-only walk under `self.root` (or optional `subdir`),
    /// returning `(root_relative, sorted_contract_files, truncated)`.
    pub fn list_contract_files(
        &self,
        subdir: Option<&str>,
        limit: usize,
        max_depth: usize,
        max_entries: usize,
    ) -> io::Result<(String, Vec<String>, bool)> {
        let mut start_dir = self.open_root()?;
        let mut prefix_parts: Vec<String> = Vec::new();
        if let Some(sub) = subdir.filter(|s| !s.is_empty() && *s != ".") {
            let segs = self.parse_relative_segments(sub)?;
            for seg in &segs {
                start_dir = start_dir.child(seg, false)?;
            }
            prefix_parts = segs;
        }
        let root_relative = if prefix_parts.is_empty() {
            ".".to_owned()
        } else {
            prefix_parts.join("/")
        };
        let mut files = Vec::new();
        let mut visited_entries: usize = 0;
        let mut truncated = false;
        walk_contract_dir(
            &start_dir,
            &prefix_parts,
            0,
            max_depth,
            max_entries,
            limit,
            &mut visited_entries,
            &mut files,
            &mut truncated,
        )?;
        files.sort();
        Ok((root_relative, files, truncated))
    }

    /// Normalizes a file path string into a workspace-relative POSIX path.
    /// Returns `None` if `raw` escapes `self.root`.
    pub fn normalize_path_str(&self, raw: &str) -> Option<String> {
        let p = Path::new(raw);
        let rel = if p.is_absolute() {
            if let Ok(stripped) = p.strip_prefix(&self.root) {
                stripped.to_path_buf()
            } else if let Ok(canon) = p.canonicalize() {
                canon.strip_prefix(&self.root).ok()?.to_path_buf()
            } else {
                return None;
            }
        } else {
            p.to_path_buf()
        };
        let mut segs = Vec::new();
        for comp in rel.components() {
            match comp {
                Component::CurDir => {}
                Component::Normal(s) => segs.push(s.to_str()?.to_owned()),
                _ => return None,
            }
        }
        if segs.is_empty() {
            return None;
        }
        Some(segs.join("/"))
    }

    /// Relativizes any host `self.root` path prefix embedded in diagnostic `message` text.
    pub fn scrub_message(&self, message: &str) -> String {
        let root_str = self.root.to_string_lossy();
        if root_str.is_empty() {
            return message.to_owned();
        }
        let with_slash = format!("{root_str}/");
        let with_backslash = format!("{root_str}\\");
        let scrubbed = message
            .replace(&with_slash, "")
            .replace(&with_backslash, "")
            .replace(root_str.as_ref(), ".");
        scrubbed
    }

    fn parse_relative_segments(&self, raw: &str) -> io::Result<Vec<String>> {
        if raw.is_empty() || raw.contains('\0') {
            return Err(exact_filesystem::refuse(
                "workspace path must be non-empty UTF-8 without NUL bytes",
            ));
        }
        let candidate = Path::new(raw);
        let rel = if candidate.is_absolute() {
            candidate
                .strip_prefix(&self.root)
                .map_err(|_| exact_filesystem::refuse("path escapes workspace root"))?
        } else {
            candidate
        };
        let mut segs = Vec::new();
        for comp in rel.components() {
            match comp {
                Component::CurDir => {}
                Component::Normal(os) => {
                    let s = os
                        .to_str()
                        .ok_or_else(|| exact_filesystem::refuse("path must be UTF-8"))?;
                    if s.contains(['/', '\\', '\0']) {
                        return Err(exact_filesystem::refuse(
                            "path segment contains forbidden separator",
                        ));
                    }
                    segs.push(s.to_owned());
                }
                Component::ParentDir => {
                    return Err(exact_filesystem::refuse(
                        "path traversal (`..`) is forbidden under workspace policy",
                    ));
                }
                Component::RootDir | Component::Prefix(_) => {
                    return Err(exact_filesystem::refuse("path escapes workspace root"));
                }
            }
        }
        if segs.is_empty() {
            return Err(exact_filesystem::refuse(
                "workspace path must name a file or subdirectory",
            ));
        }
        Ok(segs)
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_contract_dir(
    dir: &Directory,
    prefix: &[String],
    depth: usize,
    max_depth: usize,
    max_entries: usize,
    limit: usize,
    visited_entries: &mut usize,
    files: &mut Vec<String>,
    truncated: &mut bool,
) -> io::Result<()> {
    if files.len() >= limit || *visited_entries >= max_entries {
        *truncated = true;
        return Ok(());
    }
    let remaining_entries = max_entries.saturating_sub(*visited_entries);
    let (names, dir_truncated) = dir.names_bounded(remaining_entries)?;
    if dir_truncated {
        *truncated = true;
    }
    for name in names {
        if *visited_entries >= max_entries || files.len() >= limit {
            *truncated = true;
            return Ok(());
        }
        *visited_entries += 1;
        if matches!(name.as_str(), ".git" | "target" | "node_modules") {
            continue;
        }
        let Ok(kind) = dir.kind(&name) else {
            // Symlinks and unreadable entries are refused by Directory::kind and skipped fail-closed.
            continue;
        };
        let mut next_prefix = prefix.to_vec();
        next_prefix.push(name.clone());
        if kind.regular {
            if name.ends_with(".contract") {
                files.push(next_prefix.join("/"));
            }
        } else if kind.directory {
            if depth >= max_depth {
                *truncated = true;
                continue;
            }
            if let Ok(child) = dir.child(&name, false) {
                walk_contract_dir(
                    &child,
                    &next_prefix,
                    depth + 1,
                    max_depth,
                    max_entries,
                    limit,
                    visited_entries,
                    files,
                    truncated,
                )?;
            }
        }
    }
    Ok(())
}

/// Runs `f` with `policy` active on the current thread, restoring any prior policy on drop/panic.
pub(crate) fn with_workspace_policy<R>(policy: &WorkspacePolicy, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<ActivePolicy>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let prev = self.0.take();
            ACTIVE_POLICY.with(|cell| *cell.borrow_mut() = prev);
        }
    }
    let next = ActivePolicy {
        root: policy.root.clone(),
        max_file_bytes: policy.max_file_bytes,
        max_total_read_bytes: policy.max_total_read_bytes,
        total_read_bytes: 0,
    };
    let prev = ACTIVE_POLICY.with(|cell| cell.borrow_mut().replace(next));
    let _restore = Restore(prev);
    f()
}

/// Returns the active [`WorkspacePolicy`] root if one is scoped on this thread.
pub(crate) fn active_root() -> Option<PathBuf> {
    ACTIVE_POLICY.with(|cell| cell.borrow().as_ref().map(|p| p.root.clone()))
}

/// Reads raw bytes for `key` under `root` via handle-relative [`Directory`], enforcing both
/// `max_bytes` (e.g. `16 MiB` static data limit) and any active [`WorkspacePolicy`] root
/// containment and per-file / aggregate byte budgets (`LLP 1234` D2, `LLP 1238.001` D3).
pub(crate) fn read_static_data_bytes(
    root: &Path,
    key: &Path,
    max_bytes: usize,
) -> Result<Vec<u8>, StaticDataReadError> {
    let policy_limits = ACTIVE_POLICY.with(|cell| {
        cell.borrow().as_ref().map(|p| {
            (
                p.root.clone(),
                p.max_file_bytes,
                p.max_total_read_bytes,
                p.total_read_bytes,
            )
        })
    });
    let (effective_root, cap, under_policy) =
        if let Some((policy_root, max_file, max_total, used)) = policy_limits {
            if !key.starts_with(&policy_root) {
                return Err(StaticDataReadError::OutsidePolicyRoot);
            }
            let remaining = max_total.saturating_sub(used);
            (policy_root, max_bytes.min(max_file).min(remaining), true)
        } else {
            (root.to_path_buf(), max_bytes, false)
        };
    let root_str = utf8(&effective_root).map_err(StaticDataReadError::Io)?;
    let relative = key.strip_prefix(&effective_root).map_err(|_| {
        if under_policy {
            StaticDataReadError::OutsidePolicyRoot
        } else {
            StaticDataReadError::Io(exact_filesystem::refuse(
                "source leaves its authorized root",
            ))
        }
    })?;
    let directory = Directory::root(root_str, false).map_err(StaticDataReadError::Io)?;
    let bytes = read_relative_bounded(directory, relative, cap).map_err(|err| {
        if err.kind() == io::ErrorKind::Other && err.to_string().contains("-byte read limit") {
            StaticDataReadError::TooLarge { limit: cap }
        } else {
            StaticDataReadError::Io(err)
        }
    })?;
    if under_policy {
        ACTIVE_POLICY.with(|cell| {
            if let Some(active) = cell.borrow_mut().as_mut() {
                active.total_read_bytes = active.total_read_bytes.saturating_add(bytes.len());
            }
        });
    }
    Ok(bytes)
}

/// Failure modes for bounded static-data reads under optional [`WorkspacePolicy`].
pub(crate) enum StaticDataReadError {
    OutsidePolicyRoot,
    TooLarge { limit: usize },
    Io(io::Error),
}

/// Reads `key` under `root` via handle-relative [`Directory`], enforcing the active
/// [`WorkspacePolicy`] containment and per-file / aggregate byte budgets when active.
pub(crate) fn read_bounded_under(
    root: &Path,
    key: &Path,
    allow_pinned: bool,
) -> io::Result<String> {
    let policy_limits = ACTIVE_POLICY.with(|cell| {
        cell.borrow().as_ref().map(|p| {
            (
                p.root.clone(),
                p.max_file_bytes,
                p.max_total_read_bytes,
                p.total_read_bytes,
            )
        })
    });
    if let Some((policy_root, max_file, max_total, used)) = policy_limits {
        let effective_root = if allow_pinned {
            root
        } else {
            if !key.starts_with(&policy_root) {
                return Err(exact_filesystem::refuse(
                    "source read leaves active workspace policy root",
                ));
            }
            policy_root.as_path()
        };
        let remaining = max_total.saturating_sub(used);
        let cap = max_file.min(remaining);
        let root_str = utf8(effective_root)?;
        let relative = key
            .strip_prefix(effective_root)
            .map_err(|_| exact_filesystem::refuse("source leaves its authorized root"))?;
        let directory = Directory::root(root_str, false)?;
        let bytes = read_relative_bounded(directory, relative, cap)?;
        ACTIVE_POLICY.with(|cell| {
            if let Some(active) = cell.borrow_mut().as_mut() {
                active.total_read_bytes = active.total_read_bytes.saturating_add(bytes.len());
            }
        });
        return String::from_utf8(bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error));
    }
    let root_name = utf8(root)?;
    let relative = key
        .strip_prefix(root)
        .map_err(|_| exact_filesystem::refuse("source leaves its authorized root"))?;
    let directory = Directory::root(root_name, false)?;
    crate::sources::read_relative(directory, relative)
}

/// Reads a single file for diagnostic/fix harvesting: when a [`WorkspacePolicy`] is active,
/// enforces containment and read budgets through [`Directory`]; otherwise falls back to
/// `std::fs::read_to_string`.
pub(crate) fn read_for_diagnostics(path: &Path) -> Option<String> {
    if let Some(policy_root) = active_root() {
        let canon = path.canonicalize().ok()?;
        if !canon.starts_with(&policy_root) {
            return None;
        }
        return read_bounded_under(&policy_root, &canon, false).ok();
    }
    std::fs::read_to_string(path).ok()
}

fn read_relative_bounded(
    mut directory: Directory,
    relative: &Path,
    max_bytes: usize,
) -> io::Result<Vec<u8>> {
    let mut parts = relative.components().peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(part) = part else {
            return Err(exact_filesystem::refuse(
                "source path must be relative to its root",
            ));
        };
        let leaf = utf8(Path::new(part))?;
        if parts.peek().is_none() {
            return directory.read_bounded(leaf, max_bytes);
        }
        directory = directory.child(leaf, false)?;
    }
    Err(exact_filesystem::refuse("entry must name a regular file"))
}

fn utf8(path: &Path) -> io::Result<&str> {
    path.to_str()
        .ok_or_else(|| exact_filesystem::refuse("source path must be UTF-8"))
}

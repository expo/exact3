//! @ref LLP 0068#windows-app-storage-qualification — logical app paths on Windows.
use crate::fs::{FsOp, FsResult};
use crate::windows_directory::{
    self, identity, Directory, OPEN_APPEND, OPEN_CREAT, OPEN_EXCL, OPEN_RDONLY, OPEN_WRONLY,
};
use crate::windows_fs::{error, token, Target};
use crate::FsError;
use exact_grants::{GrantSet, Operation};
use std::{
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
fn document_parts(path: &str) -> io::Result<Vec<&str>> {
    let parts: Vec<_> = if path.is_empty() {
        Vec::new()
    } else {
        path.split('/').collect()
    };
    for part in &parts {
        windows_directory::validate_name(part)?;
    }
    Ok(parts)
}
/// A chosen document's regular file at `path` beneath `root`, opened for
/// reading as `readFile` opens it.
pub(crate) fn document_file(root: &File, path: &str) -> io::Result<File> {
    let parts = document_parts(path)?;
    let (leaf, ancestors) = parts
        .split_last()
        .ok_or_else(|| io::Error::new(io::ErrorKind::IsADirectory, "EISDIR"))?;
    let mut parent = Directory::selected(root)?;
    for part in ancestors {
        parent = parent.child(part, false)?;
    }
    parent.document_file(leaf)
}
/// Chosen documents use the selected directory's owned Windows handle.
pub(crate) fn document(
    root: &File,
    path: &str,
    op: FsOp,
    data: Option<&[u8]>,
) -> io::Result<FsResult> {
    let parts = document_parts(path)?;
    let mut parents = vec![Directory::selected(root)?];
    if op == FsOp::Mkdir {
        for part in parts {
            parents.push(parents.last().unwrap().child(part, true)?);
        }
        return Ok(FsResult::Done);
    }
    let (leaf, ancestors) = parts
        .split_last()
        .map_or((None, &[][..]), |(leaf, parents)| (Some(*leaf), parents));
    for part in ancestors {
        parents.push(parents.last().unwrap().child(part, false)?);
    }
    let parent = parents.last().unwrap();
    let leaf_required =
        || leaf.ok_or_else(|| io::Error::new(io::ErrorKind::IsADirectory, "EISDIR"));
    match op {
        FsOp::ReadFile => parent.document_read(leaf_required()?).map(FsResult::Bytes),
        FsOp::ReadDir => {
            let dir = match leaf {
                Some(leaf) => parent.child(leaf, false)?,
                None => parent.try_clone()?,
            };
            dir.names().map(FsResult::Names)
        }
        FsOp::Stat => {
            let file = match leaf {
                Some(leaf) => parent.entry(leaf)?,
                None => parent.0.try_clone()?,
            };
            let meta = file.metadata()?;
            Ok(FsResult::Stat(crate::fs::Stat {
                mode: if meta.permissions().readonly() {
                    0o444
                } else {
                    0o666
                },
                is_symlink: false,
                size: meta.len(),
                is_file: meta.is_file(),
                is_directory: meta.is_dir(),
                modified_ms: meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0),
            }))
        }
        FsOp::WriteFile | FsOp::AppendFile => {
            let flags = OPEN_WRONLY
                | OPEN_CREAT
                | if op == FsOp::AppendFile {
                    OPEN_APPEND
                } else {
                    0
                };
            let mut file = parent.file(leaf_required()?, flags)?;
            if op == FsOp::WriteFile {
                file.set_len(0)?;
            }
            file.write_all(data.unwrap_or(&[]))?;
            Ok(FsResult::Done)
        }
        FsOp::AtomicWriteFile => {
            parent.write(leaf_required()?, data.unwrap_or(&[]), &token()?)?;
            Ok(FsResult::Done)
        }
        FsOp::Remove => {
            parent.unlink(leaf_required()?)?;
            Ok(FsResult::Done)
        }
        _ => Err(io::Error::other("operation is not available on a document")),
    }
}
#[derive(Clone, Debug)]
pub struct AppDirectories {
    roots: Arc<[Option<Directory>; 3]>,
    paths: Arc<[PathBuf; 3]>,
}
fn text(path: &Path) -> Result<&str, FsError> {
    path.to_str().ok_or_else(|| error("non-Unicode path"))
}
impl AppDirectories {
    pub fn new(
        data: impl AsRef<Path>,
        cache: impl AsRef<Path>,
        tmp: impl AsRef<Path>,
    ) -> Result<Self, FsError> {
        Self::open_roots([data.as_ref(), cache.as_ref(), tmp.as_ref()], false)
    }
    pub fn snapshot(
        data: impl AsRef<Path>,
        cache: impl AsRef<Path>,
        tmp: impl AsRef<Path>,
    ) -> Result<Self, FsError> {
        Self::open_roots([data.as_ref(), cache.as_ref(), tmp.as_ref()], true)
    }
    fn open_roots(paths: [&Path; 3], missing_ok: bool) -> Result<Self, FsError> {
        let owned = paths.map(Path::to_owned);
        let mut roots = [None, None, None];
        for (i, path) in owned.iter().enumerate() {
            match Directory::root(text(path)?, false) {
                Ok(dir) => roots[i] = Some(dir),
                Err(e) if missing_ok && e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(error(e)),
            }
        }
        Ok(Self {
            roots: Arc::new(roots),
            paths: Arc::new(owned),
        })
    }
    fn root(&self, index: usize) -> Result<&Directory, FsError> {
        self.roots[index]
            .as_ref()
            .ok_or_else(|| error(io::Error::from(io::ErrorKind::NotFound)))
    }
    fn parse<'a>(&self, path: &'a str) -> Result<(usize, Vec<&'a str>), FsError> {
        let tail = path
            .strip_prefix("app:/")
            .ok_or_else(|| error("cannot mix app and native paths"))?;
        let mut components = tail.split('/').filter(|part| !part.is_empty());
        let index = match components.next() {
            Some("data") => 0,
            Some("cache") => 1,
            Some("tmp") => 2,
            _ => return Err(error("unknown app directory")),
        };
        let parts: Vec<_> = components.collect();
        // Pure lexical validation; no filesystem access precedes grant admission.
        for part in &parts {
            windows_directory::validate_name(part).map_err(error)?;
        }
        Ok((index, parts))
    }
    fn parent(&self, path: &str) -> Result<(Directory, String), FsError> {
        let (index, parts) = self.parse(path)?;
        if parts.is_empty() {
            return Err(error("operation needs a path below the app root"));
        }
        self.root(index)?
            .parent(&parts.join("/"), false)
            .map_err(error)
    }
    fn open(&self, path: &str) -> Result<File, FsError> {
        let (index, parts) = self.parse(path)?;
        if parts.is_empty() {
            return self.root(index)?.0.try_clone().map_err(error);
        }
        let (parent, leaf) = self.parent(path)?;
        parent.entry(&leaf).map_err(error)
    }
    pub fn prepare_atomic(&self, grants: &GrantSet, path: &str) -> Result<AtomicTarget, FsError> {
        self.parse(path)?;
        crate::admit(grants, &Operation::FsWrite { path: path.into() })?;
        let (parent, leaf) = self.parent(path)?;
        Ok(AtomicTarget { parent, leaf })
    }
    /// Publish a host-owned source file by same-filesystem rename into an admitted app path.
    pub fn publish_file(
        &self,
        grants: &GrantSet,
        path: &str,
        source: &Path,
    ) -> Result<bool, FsError> {
        self.parse(path)?;
        crate::admit(grants, &Operation::FsWrite { path: path.into() })?;
        let (parent, leaf) = self.parent(path)?;
        let target_exists = match parent.kind(&leaf) {
            Ok(kind) if kind.regular => true,
            Ok(_) => return Err(error("write needs a regular file")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(error(e)),
        };
        let from = Directory::root(
            text(
                source
                    .parent()
                    .ok_or_else(|| error("missing source parent"))?,
            )?,
            false,
        )
        .map_err(error)?;
        let name = source
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| error("invalid source name"))?;
        let file = match from.file_sync_and_rename(name) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(target_exists),
            Err(e) => return Err(error(e)),
        };
        file.sync_all().map_err(error)?;
        parent.rename(&file, &leaf).map_err(error)?;
        Ok(true)
    }
    /// Trusted Rust callers own subsequent scheduling and byte bounds.
    pub fn open_file(&self, grants: &GrantSet, path: &str) -> Result<File, FsError> {
        self.parse(path)?;
        crate::admit(grants, &Operation::FsRead { path: path.into() })?;
        let (parent, leaf) = self.parent(path)?;
        parent.file(&leaf, OPEN_RDONLY).map_err(error)
    }
    pub fn read_capped(&self, grants: &GrantSet, path: &str, cap: u64) -> Result<Vec<u8>, FsError> {
        self.read_bounded(grants, path, cap, &|| false)
    }
    pub fn read_bounded(
        &self,
        grants: &GrantSet,
        path: &str,
        cap: u64,
        canceled: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, FsError> {
        crate::fs::read_bounded_file(self.open_file(grants, path)?, cap, canceled).map_err(error)
    }
    fn sqlite_path(&self, path: &str) -> Result<PathBuf, FsError> {
        let (index, parts) = self.parse(path)?;
        let (pinned, _) = self.parent(path)?;
        let physical = self.paths[index].join(parts.join("/"));
        let current = Directory::root(text(physical.parent().unwrap())?, false).map_err(error)?;
        if identity(&current.0).map_err(error)? != identity(&pinned.0).map_err(error)? {
            return Err(error("app directory was replaced"));
        }
        validate_sqlite_location(&physical)?;
        Ok(physical)
    }
    /// `copyFile` into the app file `destination` from a file `source` opens
    /// outside the app's directories, a chosen document's: `destination` is
    /// admitted under `fs.write` before `source` runs, and `source`'s guard
    /// lives until the copy is done.
    pub(crate) fn copy_in<G>(
        &self,
        grants: &GrantSet,
        destination: &str,
        source: impl FnOnce() -> Result<(File, G), FsError>,
    ) -> Result<FsResult, FsError> {
        self.parse(destination)?;
        crate::admit(
            grants,
            &Operation::FsWrite {
                path: destination.into(),
            },
        )?;
        let (parent, leaf) = self.parent(destination)?;
        let (mut source, _guard) = source()?;
        let mut target = parent
            .file(&leaf, OPEN_WRONLY | OPEN_CREAT)
            .map_err(error)?;
        if identity(&source).map_err(error)? == identity(&target).map_err(error)? {
            return Err(error("copy requires distinct regular files"));
        }
        target.set_len(0).map_err(error)?;
        io::copy(&mut source, &mut target).map_err(error)?;
        Ok(FsResult::Done)
    }
    pub(crate) fn run(
        &self,
        grants: &GrantSet,
        _locks: Option<&crate::fs_more::LockTable>,
        op: FsOp,
        path: &str,
        destination: Option<&str>,
        data: Option<&[u8]>,
    ) -> Result<FsResult, FsError> {
        self.parse(path)?;
        let check = |write, p: &str| {
            crate::admit(
                grants,
                &if write {
                    Operation::FsWrite { path: p.into() }
                } else {
                    Operation::FsRead { path: p.into() }
                },
            )
        };
        let (read, write) = op.required();
        if read {
            check(false, path)?;
        }
        if op.takes_second_path() {
            let to = destination.ok_or_else(|| error("operation needs destination"))?;
            self.parse(to)?;
            check(true, to)?;
            if op == FsOp::Rename {
                check(true, path)?;
            }
        } else if write {
            check(true, path)?;
        }
        if op == FsOp::Realpath {
            self.open(path)?;
            let (index, parts) = self.parse(path)?;
            let base = ["data", "cache", "tmp"][index];
            return Ok(FsResult::Text(if parts.is_empty() {
                format!("app:/{base}")
            } else {
                format!("app:/{base}/{}", parts.join("/"))
            }));
        }
        let (index, parts) = self.parse(path)?;
        if op == FsOp::Mkdir {
            let mut dir = self.root(index)?.try_clone().map_err(error)?;
            for part in parts {
                dir = dir.child(part, true).map_err(error)?;
            }
            return Ok(FsResult::Done);
        }
        let source = Target::pin(self.root(index)?, &parts).map_err(error)?;
        let target = destination
            .map(|path| {
                let (index, parts) = self.parse(path)?;
                Target::pin(self.root(index)?, &parts).map_err(error)
            })
            .transpose()?;
        crate::windows_fs::perform(op, &source, target.as_ref(), data)
    }
}
/// Validate a native SQLite location for a trusted provider. The embedder must
/// still keep its ancestry stable for the whole connection: SQLite uses paths.
pub fn validate_sqlite_location(path: &Path) -> Result<(), FsError> {
    let parent = path
        .parent()
        .ok_or_else(|| error("database needs a parent"))?;
    let leaf = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| error("database needs a filename"))?;
    let dir = Directory::root(text(parent)?, false).map_err(error)?;
    for suffix in ["", "-journal", "-wal", "-shm"] {
        match dir.kind(&format!("{leaf}{suffix}")) {
            Ok(kind) if !kind.regular => {
                return Err(error("database and sidecars must be regular files"))
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(error(e)),
        }
    }
    Ok(())
}
/// Admit the logical SQLite namespace. Native Windows grant spellings remain unsupported.
pub fn resolve_sqlite(
    grants: &GrantSet,
    directories: Option<&AppDirectories>,
    path: &str,
) -> Result<PathBuf, FsError> {
    if !path.starts_with("app:/") {
        return Err(error("native Windows SQLite grants are not supported"));
    }
    crate::admit(grants, &Operation::SqliteOpen { path: path.into() })?;
    directories
        .ok_or_else(|| error("app directories are not configured"))?
        .sqlite_path(path)
}
pub(crate) fn atomic_native(path: &Path, data: &[u8]) -> Result<FsResult, FsError> {
    let dir = Directory::root(
        text(
            path.parent()
                .ok_or_else(|| error("atomic write needs a parent"))?,
        )?,
        false,
    )
    .map_err(error)?;
    let leaf = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| error("atomic write needs a filename"))?;
    dir.write(leaf, data, &token().map_err(error)?)
        .map_err(error)?;
    Ok(FsResult::Done)
}

/// An app file written in pieces beside its target and put in its place
/// whole (Exact local patch 19): the staging file is removed unless
/// [`Staged::publish`] renames it over the target.
pub struct Staged {
    parent: Directory,
    leaf: String,
    temp: String,
    file: Option<File>,
}
impl AppDirectories {
    /// Admit `fs.write` on `path` and create its staging file in the pinned
    /// parent. A missing parent, or a target that is not a regular file, is
    /// refused before anything is written.
    pub fn stage(&self, grants: &GrantSet, path: &str) -> Result<Staged, FsError> {
        self.parse(path)?;
        crate::admit(grants, &Operation::FsWrite { path: path.into() })?;
        let (parent, leaf) = self.parent(path)?;
        match parent.kind(&leaf) {
            Ok(kind) if !kind.regular => return Err(error("write needs a regular file")),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(error(e)),
            _ => {}
        }
        let temp = format!(".exact-{}.partial", token().map_err(error)?);
        let file = parent
            .file(&temp, OPEN_WRONLY | OPEN_CREAT | OPEN_EXCL)
            .map_err(error)?;
        Ok(Staged {
            parent,
            leaf,
            temp,
            file: Some(file),
        })
    }
}
impl Staged {
    pub fn write_all(&mut self, bytes: &[u8]) -> Result<(), FsError> {
        match self.file.as_mut() {
            Some(file) => file.write_all(bytes).map_err(error),
            None => Err(error("staged file already published")),
        }
    }
    /// Sync the staging file and rename it over the target.
    pub fn publish(self) -> Result<(), FsError> {
        self.publish_if(|| Ok(()))
    }
    /// Sync, then admit the rename. A refusal removes the staging file.
    pub fn publish_if(
        mut self,
        admit: impl FnOnce() -> Result<(), FsError>,
    ) -> Result<(), FsError> {
        let file = self
            .file
            .take()
            .ok_or_else(|| error("staged file already published"))?;
        file.sync_all().map_err(error)?;
        admit()?;
        self.parent.rename(&file, &self.leaf).map_err(error)?;
        drop(file);
        self.temp.clear();
        Ok(())
    }
}
impl Drop for Staged {
    fn drop(&mut self) {
        drop(self.file.take());
        if !self.temp.is_empty() {
            let _ = self.parent.unlink(&self.temp);
        }
    }
}

pub struct AtomicTarget {
    parent: Directory,
    leaf: String,
}
impl AtomicTarget {
    pub fn write(self, data: &[u8]) -> Result<(), FsError> {
        self.parent
            .write(&self.leaf, data, &token().map_err(error)?)
            .map_err(error)
    }
    /// The same file with `.extension` appended, in the directory already pinned.
    pub fn extended(self, extension: &str) -> Self {
        AtomicTarget {
            leaf: format!("{}.{extension}", self.leaf),
            ..self
        }
    }
}

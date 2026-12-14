use crate::{
    cache, digest, io, local, refuse,
    release::{blob_path, read, VerifiedArchive},
    Component, Result,
};
use std::{
    fs::{self, File, Permissions},
    io::ErrorKind,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

pub(crate) struct CacheUpdate {
    cache: PathBuf,
    anchor: PathBuf,
    stage: tempfile::TempDir,
    archives: Vec<(String, u64)>,
    created: Vec<PathBuf>,
    linked: Vec<PathBuf>,
    installed: Vec<PathBuf>,
    restamp: Vec<(PathBuf, cache::Complete)>,
    _lock: Option<File>,
    committed: bool,
}

impl CacheUpdate {
    pub(crate) fn new(cache: PathBuf) -> Result<Self> {
        let (_, anchor) = local::resolve_cache(&cache)?;
        let mut staging_parent = anchor.as_path();
        if anchor == cache {
            if let Some(parent) = cache.parent() {
                if fs::metadata(parent).map_err(io)?.dev()
                    == fs::metadata(&anchor).map_err(io)?.dev()
                {
                    staging_parent = parent;
                }
            }
        }
        let stage = tempfile::Builder::new()
            .prefix(".update-")
            .suffix(".stage")
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(staging_parent)
            .map_err(io)?;
        Ok(Self {
            cache,
            anchor,
            stage,
            archives: Vec::new(),
            created: Vec::new(),
            linked: Vec::new(),
            installed: Vec::new(),
            restamp: Vec::new(),
            _lock: None,
            committed: false,
        })
    }

    pub(crate) fn current_core(cache: &Path, hash: &str) -> Result<Option<File>> {
        let Some(lock) = cache::lock_existing(cache)? else {
            return Ok(None);
        };
        let tree = cache.join(hash);
        let archive = match fs::symlink_metadata(cache.join(blob_path(hash))) {
            Ok(archive) => archive,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io(error)),
        };
        if !exists(&tree)? {
            return Ok(None);
        }
        let repair = || {
            refuse(
                "toolchain.hash-mismatch",
                "repair the retained cache archive",
            )
        };
        if !archive.is_file() {
            return Err(repair());
        }
        crate::admit(
            &tree,
            hash,
            crate::TARGET,
            true,
            false,
            "run the update again with the origin reachable",
        )?;
        if archive.len() != cache::archive_bytes(&tree)? {
            return Err(repair());
        }
        if crate::manifest(&tree)?.component != Component::Core {
            return Err(refuse(
                "toolchain.manifest-mismatch",
                "the signed head must pin a core archive",
            ));
        }
        Ok(Some(lock))
    }

    pub(crate) fn stage(&mut self, archive: VerifiedArchive) -> Result<()> {
        let size = archive.bytes.len() as u64;
        let tree = self.stage.path().join(&archive.hash);
        cache::create_private_dir(&tree).map_err(io)?;
        cache::write_tree(&tree, &archive.hash, size, archive.files)?;
        let blob = self.stage.path().join(blob_path(&archive.hash));
        cache::write_private(&blob, &archive.bytes)?;
        self.archives.push((archive.hash, size));
        Ok(())
    }

    pub(crate) fn publish(&mut self) -> Result<()> {
        sync_tree(self.stage.path())?;
        let mut missing = Vec::new();
        for directory in self.cache.ancestors().take_while(|dir| *dir != self.anchor) {
            missing.push(directory);
        }
        for directory in missing.into_iter().rev() {
            match fs::create_dir(directory) {
                Ok(()) => self.created.push(directory.to_owned()),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(io(e)),
            }
        }
        let lock = cache::lock(&self.cache)?;
        self._lock = Some(lock);
        for (hash, size) in &self.archives {
            let name = blob_path(hash);
            let blob = self.cache.join(&name);
            if exists(&blob)? {
                let retained = read(&blob, *size, "cached archive", "toolchain.hash-mismatch")?;
                if digest(&retained) != *hash {
                    return Err(refuse(
                        "toolchain.hash-mismatch",
                        "repair the retained cache archive",
                    ));
                }
                sync_dir(&blob)?;
            } else {
                fs::hard_link(self.stage.path().join(name), &blob).map_err(io)?;
                self.linked.push(blob);
            }
            let tree = self.cache.join(hash);
            if exists(&tree)? {
                let again = "run the update again with the origin reachable, which fetches both";
                if let Some(complete) =
                    crate::check_entry(&tree, hash, crate::TARGET, false, again)?
                {
                    self.restamp.push((tree.clone(), complete));
                }
                sync_tree(&tree)?;
            } else {
                fs::rename(self.stage.path().join(hash), &tree).map_err(io)?;
                self.installed.push(tree);
            }
        }
        sync_dir(&self.cache)?;
        // The cache's own name is synced once, whether this update made it or found it.
        let found = (self.created.last() != Some(&self.cache)).then_some(&self.cache);
        for dir in found.into_iter().chain(self.created.iter().rev()) {
            sync_dir(dir.parent().expect("cache directories have parents"))?;
        }
        Ok(())
    }

    /// Refuses when the cache path no longer names the directory this update locked when it
    /// found or made it. The comparison is of that directory at this moment.
    pub(crate) fn confirm(&self) -> Result<()> {
        let identity = |meta: fs::Metadata| (meta.dev(), meta.ino());
        let held = self._lock.as_ref().and_then(|lock| lock.metadata().ok());
        let named = fs::metadata(&self.cache).ok().map(identity);
        if held.is_none() || held.map(identity) != named {
            return Err(refuse("toolchain.directory-changed", local::CHANGED));
        }
        Ok(())
    }

    pub(crate) fn commit(&mut self) {
        self.committed = true;
        for (tree, complete) in self.restamp.drain(..) {
            let _ = cache::restamp(&tree, complete, true, true);
        }
    }
}

impl Drop for CacheUpdate {
    fn drop(&mut self) {
        // Entries are removed by path, so only from the directory they were put in. Before
        // the lock there are none, only directories this update made and left empty.
        let ours = self._lock.is_none() || self.confirm().is_ok();
        if !self.committed && ours {
            for tree in self.installed.iter().rev() {
                let _ = fs::remove_dir_all(tree);
            }
            for blob in self.linked.iter().rev() {
                let _ = fs::remove_file(blob);
            }
            for dir in self.created.iter().rev() {
                let _ = fs::remove_dir(dir);
            }
        }
    }
}

fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io(e)),
    }
}

fn sync_tree(path: &Path) -> Result<()> {
    for child in fs::read_dir(path).map_err(io)? {
        let child = child.map_err(io)?;
        if child.file_type().map_err(io)?.is_dir() {
            sync_tree(&child.path())?;
        } else {
            sync_dir(&child.path())?;
        }
    }
    sync_dir(path)
}

fn sync_dir(path: &Path) -> Result<()> {
    crate::release::observe("sync", &path.to_string_lossy(), 1);
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(io)
}

//! Host-selected data, cache, and temporary directories pinned by OS directory handles.

#[cfg(unix)]
#[path = "app_fs_unix.rs"]
mod implementation;
#[cfg(windows)]
#[path = "app_fs_windows.rs"]
mod implementation;
#[cfg(any(unix, windows))]
pub use implementation::*;
#[cfg(any(unix, windows))]
pub(crate) use implementation::{atomic_native, document, document_file};

#[cfg(unix)]
pub(crate) use implementation::{create_below, remove_native, run_below, Below};

#[cfg(not(any(unix, windows)))]
mod implementation {
    use crate::fs::{FsOp, FsResult};
    use crate::fs_more::LockTable;
    use crate::FsError;
    use exact_grants::GrantSet;
    use std::path::{Path, PathBuf};

    fn unsupported() -> FsError {
        FsError::Unavailable("app filesystem requires native directory capabilities".into())
    }

    #[derive(Clone, Debug)]
    pub struct AppDirectories;

    impl AppDirectories {
        pub fn new(
            _data: impl AsRef<Path>,
            _cache: impl AsRef<Path>,
            _tmp: impl AsRef<Path>,
        ) -> Result<Self, FsError> {
            Err(unsupported())
        }

        pub fn snapshot(
            _data: impl AsRef<Path>,
            _cache: impl AsRef<Path>,
            _tmp: impl AsRef<Path>,
        ) -> Result<Self, FsError> {
            Err(unsupported())
        }

        pub(crate) fn run(
            &self,
            _grants: &GrantSet,
            _locks: Option<&LockTable>,
            _op: FsOp,
            _path: &str,
            _destination: Option<&str>,
            _data: Option<&[u8]>,
        ) -> Result<FsResult, FsError> {
            Err(unsupported())
        }

        pub(crate) fn copy_in<G>(
            &self,
            _grants: &GrantSet,
            _destination: &str,
            _source: impl FnOnce() -> Result<(std::fs::File, G), FsError>,
        ) -> Result<FsResult, FsError> {
            Err(unsupported())
        }

        pub fn prepare_atomic(
            &self,
            _grants: &GrantSet,
            _path: &str,
        ) -> Result<AtomicTarget, FsError> {
            Err(unsupported())
        }

        pub fn open_file(&self, _grants: &GrantSet, _path: &str) -> Result<std::fs::File, FsError> {
            Err(unsupported())
        }

        pub fn read_capped(
            &self,
            _grants: &GrantSet,
            _path: &str,
            _cap: u64,
        ) -> Result<Vec<u8>, FsError> {
            Err(unsupported())
        }

        pub fn read_bounded(
            &self,
            _grants: &GrantSet,
            _path: &str,
            _cap: u64,
            _canceled: &dyn Fn() -> bool,
        ) -> Result<Vec<u8>, FsError> {
            Err(unsupported())
        }

        pub fn stage(&self, _grants: &GrantSet, _path: &str) -> Result<Staged, FsError> {
            Err(unsupported())
        }

        pub fn publish_file(
            &self,
            _grants: &GrantSet,
            _path: &str,
            _source: &Path,
        ) -> Result<bool, FsError> {
            Err(unsupported())
        }
    }

    pub(crate) fn document(
        _root: &std::fs::File,
        _path: &str,
        _op: FsOp,
        _data: Option<&[u8]>,
    ) -> std::io::Result<FsResult> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "document filesystem unsupported",
        ))
    }

    pub(crate) fn document_file(
        _root: &std::fs::File,
        _path: &str,
    ) -> std::io::Result<std::fs::File> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "document filesystem unsupported",
        ))
    }

    pub struct Staged;
    impl Staged {
        pub fn write_all(&mut self, _bytes: &[u8]) -> Result<(), FsError> {
            Err(unsupported())
        }
        pub fn publish_if(
            self,
            _admit: impl FnOnce() -> Result<(), FsError>,
        ) -> Result<(), FsError> {
            Err(unsupported())
        }
        pub fn publish(self) -> Result<(), FsError> {
            Err(unsupported())
        }
    }

    pub struct AtomicTarget;
    impl AtomicTarget {
        pub fn write(self, _data: &[u8]) -> Result<(), FsError> {
            Err(unsupported())
        }
        pub fn extended(self, _extension: &str) -> Self {
            self
        }
    }

    pub fn resolve_sqlite(
        _grants: &GrantSet,
        _directories: Option<&AppDirectories>,
        _path: &str,
    ) -> Result<PathBuf, FsError> {
        Err(unsupported())
    }

    pub(crate) fn atomic_native(_path: &Path, _data: &[u8]) -> Result<FsResult, FsError> {
        Err(unsupported())
    }
}

#[cfg(not(any(unix, windows)))]
pub use implementation::*;
#[cfg(not(any(unix, windows)))]
pub(crate) use implementation::{atomic_native, document, document_file};

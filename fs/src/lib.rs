//! Confined application filesystem, chosen-document leases, namespaced roots, and advisory
//! file locks built directly on `exact-grants` (LLP 1198 D2; extracted from exact2
//! `9c0431fd5:vendor/ibex/crates/ibex2/src/stdlib/`).
//!
//! Distinct from `filesystem/`, which serves CLI and tooling paths. All session state
//! (`FsRoots` and `LockTable`) is explicit and session-owned with zero process-wide statics
//! (LLP 1172 P12).

pub mod app_fs;
pub mod documents;
pub mod fs;
pub mod fs_more;
pub mod fs_roots;

#[cfg(windows)]
mod fs_known_windows;
#[cfg(windows)]
mod windows_directory;
#[cfg(windows)]
mod windows_fs;
#[cfg(windows)]
mod windows_path;

pub use app_fs::{resolve_sqlite, AppDirectories, AtomicTarget, Staged};
pub use documents::{
    copy_document, run_document, DocumentAccess, DocumentError, DocumentErrorKind, DocumentLease,
    Documents, DOCUMENT_PREFIX,
};
pub use fs::{
    admit as admit_fs, normalize, open_read, perform, read_bounded_file, realize, run,
    run_with_context, run_with_documents, run_with_limits, FsContext, FsOp, FsResult, ResultLimits,
    Stat, READ_BYTES, RESULT_BYTES, RESULT_LIMIT,
};
pub use fs_more::LockTable;
#[cfg(unix)]
pub use fs_roots::KnownFolderGuard;
pub use fs_roots::{copy_io_error, is_known_folder, FsRoots, KnownFolder, KnownFolderResolver};

use exact_grants::{GrantSet, Operation};
use std::fmt;

#[cfg(all(unix, target_os = "android"))]
pub(crate) const AT_EACCESS: libc::c_int = 0;
#[cfg(all(unix, not(target_os = "android")))]
pub(crate) const AT_EACCESS: libc::c_int = libc::AT_EACCESS;

/// Typed filesystem errors preserving grant refusals, I/O categories, lock contention,
/// root confinement failures, and invalid arguments (LLP 1198 D2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsError {
    Denied { capability: &'static str },
    NotFound(String),
    IsDirectory(String),
    PermissionDenied(String),
    Locked(String),
    OutsideRoot(String),
    Unavailable(String),
    InvalidArgument(String),
    Io(String),
}

impl FsError {
    /// Construct a general I/O / filesystem failure carrying its diagnostic text.
    pub fn failed(message: impl Into<String>) -> Self {
        Self::Io(message.into())
    }

    /// Classify a `std::io::Error` while preserving the diagnostic context string.
    pub fn from_io(context: impl fmt::Display, error: std::io::Error) -> Self {
        let message = format!("{context}: {error}");
        match error.kind() {
            std::io::ErrorKind::NotFound => Self::NotFound(message),
            std::io::ErrorKind::IsADirectory => Self::IsDirectory(message),
            std::io::ErrorKind::PermissionDenied => Self::PermissionDenied(message),
            std::io::ErrorKind::WouldBlock => Self::Locked(message),
            std::io::ErrorKind::Unsupported => Self::Unavailable(message),
            std::io::ErrorKind::InvalidInput => Self::InvalidArgument(message),
            _ => Self::Io(message),
        }
    }

    /// Short, stable text carried by non-denied variants.
    pub fn message(&self) -> Option<&str> {
        match self {
            Self::Denied { .. } => None,
            Self::NotFound(m)
            | Self::IsDirectory(m)
            | Self::PermissionDenied(m)
            | Self::Locked(m)
            | Self::OutsideRoot(m)
            | Self::Unavailable(m)
            | Self::InvalidArgument(m)
            | Self::Io(m) => Some(m),
        }
    }
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Denied { capability } => write!(f, "denied: {capability}"),
            Self::NotFound(m)
            | Self::IsDirectory(m)
            | Self::PermissionDenied(m)
            | Self::Locked(m)
            | Self::OutsideRoot(m)
            | Self::Unavailable(m)
            | Self::InvalidArgument(m)
            | Self::Io(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for FsError {}

/// Admit `operation` against `grants` using `exact-grants` as the single authority check.
pub fn admit(grants: &GrantSet, operation: &Operation) -> Result<(), FsError> {
    if grants.permits(operation) {
        Ok(())
    } else {
        Err(FsError::Denied {
            capability: operation_capability(operation),
        })
    }
}

fn operation_capability(operation: &Operation) -> &'static str {
    match operation {
        Operation::Fetch { .. } | Operation::FetchMethod { .. } => "net.fetch",
        Operation::WebSocket { .. } => "net.websocket",
        Operation::FsRead { .. } => "fs.read",
        Operation::FsWrite { .. } => "fs.write",
        Operation::EnvRead { .. } => "env.read",
        Operation::SqliteOpen { .. } => "sqlite.open",
        Operation::SecretKeep { .. } => "secret.keep",
        Operation::StorageKv { .. } => "storage.kv",
        Operation::NativeModule { .. } => "native.module",
    }
}

pub(crate) fn random_bytes(buf: &mut [u8]) -> std::io::Result<()> {
    getrandom::fill(buf).map_err(|e| std::io::Error::other(e.to_string()))
}

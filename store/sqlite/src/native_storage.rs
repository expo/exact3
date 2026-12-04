//! Host-admitted [`NativeStorage`] with exclusive [`SqliteReservation`] guards
//! and synchronous [`NativeLifecycle`] suspension fencing (LLP 1203 D2).
//!
//! All mutable state hangs off session-owned instances ([`ReservationRegistry`],
//! [`NativeStorage`], [`NativeLifecycleCoordinator`]) with zero process-wide
//! mutable globals (P12).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use exact_grants::{GrantSet, Operation, PathPrefix};
use exact_store_api::{Epoch, Refusal, StoreDirectory};

use crate::{Sqlite, SqliteDirectory};

const STORE_FILE: &str = "store.sqlite";

/// Session-owned registry of exclusively reserved canonical SQLite paths.
///
/// Shared between [`NativeStorage`] and [`ReservedSqliteDirectory`] so external
/// native storage packages and exact3's own `store/sqlite` never open the same
/// database path concurrently.
#[derive(Debug, Clone, Default)]
pub struct ReservationRegistry {
    reserved: Arc<Mutex<BTreeSet<PathBuf>>>,
}

impl ReservationRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_reserved(&self, path: &Path) -> bool {
        let normalized = normalize_path(path).unwrap_or_else(|_| path.to_path_buf());
        let guard = self
            .reserved
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.contains(&normalized)
    }

    fn conflicts_with_db_path(&self, db_path: &Path) -> bool {
        let guard = self
            .reserved
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .iter()
            .any(|reserved| reserved == db_path || db_path.starts_with(reserved))
    }

    fn reserve(&self, canonical_path: PathBuf) -> Result<(), PathBuf> {
        let mut guard = self
            .reserved
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let conflict = guard.iter().any(|existing| {
            existing == &canonical_path
                || canonical_path.starts_with(existing)
                || existing.starts_with(&canonical_path)
        });
        if conflict {
            return Err(canonical_path);
        }
        guard.insert(canonical_path);
        Ok(())
    }

    fn release(&self, canonical_path: &Path) {
        let mut guard = self
            .reserved
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.remove(canonical_path);
    }
}

impl SqliteDirectory {
    /// Returns a session-scoped directory adapter that refuses opens and
    /// destroys on any path held by a live [`SqliteReservation`].
    pub fn with_reservations(reservations: ReservationRegistry) -> ReservedSqliteDirectory {
        ReservedSqliteDirectory { reservations }
    }
}

/// [`SqliteDirectory`] paired with a session-owned [`ReservationRegistry`].
#[derive(Debug, Clone)]
pub struct ReservedSqliteDirectory {
    reservations: ReservationRegistry,
}

impl ReservedSqliteDirectory {
    pub fn reservations(&self) -> &ReservationRegistry {
        &self.reservations
    }

    /// Opens a store exclusively unless an active [`SqliteReservation`] covers
    /// the directory or its database file.
    pub fn open_exclusive(&self, dir: &Path, epoch: Epoch) -> Result<Sqlite, Refusal> {
        self.check_unreserved(dir)?;
        SqliteDirectory::open_exclusive(dir, epoch)
    }

    fn check_unreserved(&self, dir: &Path) -> Result<(), Refusal> {
        let db_path = normalize_path(&dir.join(STORE_FILE))
            .map_err(|error| Refusal::HostFailure(error.to_string()))?;
        if self.reservations.conflicts_with_db_path(&db_path) {
            return Err(Refusal::Busy);
        }
        Ok(())
    }
}

impl StoreDirectory for ReservedSqliteDirectory {
    type Handle = Sqlite;

    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Sqlite, Refusal> {
        self.check_unreserved(dir)?;
        SqliteDirectory.open(dir, epoch)
    }

    fn open_next(&self, dir: &Path) -> Result<(Sqlite, Epoch), Refusal> {
        self.check_unreserved(dir)?;
        SqliteDirectory.open_next(dir)
    }

    fn close(&self, store: Sqlite) -> Result<(), Refusal> {
        SqliteDirectory.close(store)
    }

    fn destroy(&self, dir: &Path) -> Result<(), Refusal> {
        self.check_unreserved(dir)?;
        SqliteDirectory.destroy(dir)
    }
}

/// Refusal returned by [`NativeStorage`] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeStorageError {
    /// The requested path is empty, contains traversal/invalid syntax, or
    /// escapes `app:/data/`.
    InvalidPath { path: String, reason: &'static str },
    /// The session's `grants/` policy does not permit `sqlite.open` on this path.
    PermissionDenied { app_path: String },
    /// Another handle or package currently holds an exclusive reservation on this path.
    PathReserved {
        app_path: String,
        host_path: PathBuf,
    },
    /// Host filesystem canonicalization failed.
    Io { path: PathBuf, message: String },
}

impl fmt::Display for NativeStorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath { path, reason } => write!(
                f,
                "native-storage-path: `{path}` is invalid ({reason}); pass a normalized `app:/data/<path>`"
            ),
            Self::PermissionDenied { app_path } => write!(
                f,
                "native-storage-denied: `sqlite.open {app_path}` is not granted by this session"
            ),
            Self::PathReserved {
                app_path,
                host_path,
            } => write!(
                f,
                "native-storage-reserved: `{app_path}` ({}) is already exclusively reserved; drop the active SqliteReservation after closing its connection",
                host_path.display()
            ),
            Self::Io { path, message } => write!(
                f,
                "native-storage-io: {}: {message}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for NativeStorageError {}

/// Exclusive reservation guard for a host-admitted SQLite path.
///
/// The package must close its SQLite connection before dropping this guard.
/// Dropping the guard immediately releases the path for reopening by
/// [`NativeStorage`] or [`ReservedSqliteDirectory`].
#[derive(Debug)]
pub struct SqliteReservation {
    app_path: String,
    host_path: PathBuf,
    registry: ReservationRegistry,
}

impl SqliteReservation {
    pub fn app_path(&self) -> &str {
        &self.app_path
    }

    pub fn host_path(&self) -> &Path {
        &self.host_path
    }
}

impl Drop for SqliteReservation {
    fn drop(&mut self) {
        self.registry.release(&self.host_path);
    }
}

/// Host-admitted storage handle passed to native storage package shims.
///
/// Enforces `exact_grants::GrantSet` inside exact3 so grant authority never
/// crosses into the package, and coordinates exclusive SQLite path reservations
/// with [`ReservedSqliteDirectory`].
#[derive(Debug, Clone)]
pub struct NativeStorage {
    data_root: PathBuf,
    cache_root: PathBuf,
    tmp_root: PathBuf,
    grants: GrantSet,
    reservations: ReservationRegistry,
}

impl NativeStorage {
    pub fn new(
        data_root: PathBuf,
        cache_root: PathBuf,
        tmp_root: PathBuf,
        grants: GrantSet,
    ) -> Self {
        Self::with_reservations(
            data_root,
            cache_root,
            tmp_root,
            grants,
            ReservationRegistry::new(),
        )
    }

    pub fn with_reservations(
        data_root: PathBuf,
        cache_root: PathBuf,
        tmp_root: PathBuf,
        grants: GrantSet,
        reservations: ReservationRegistry,
    ) -> Self {
        Self {
            data_root,
            cache_root,
            tmp_root,
            grants,
            reservations,
        }
    }

    pub fn data_root(&self) -> &Path {
        &self.data_root
    }

    pub fn cache_root(&self) -> &Path {
        &self.cache_root
    }

    pub fn tmp_root(&self) -> &Path {
        &self.tmp_root
    }

    pub fn reservations(&self) -> &ReservationRegistry {
        &self.reservations
    }

    /// Returns a [`ReservedSqliteDirectory`] sharing this handle's session
    /// reservation registry.
    pub fn sqlite_directory(&self) -> ReservedSqliteDirectory {
        SqliteDirectory::with_reservations(self.reservations.clone())
    }

    /// Admits and exclusively reserves a SQLite database path under `app:/data/`.
    ///
    /// Refuses empty paths, traversal (`..` / `.`), paths outside `app:/data/`,
    /// ungranted `sqlite.open` targets, symlink escapes out of `data_root`, and
    /// paths already held by a live [`SqliteReservation`].
    pub fn reserve_sqlite(&self, app_path: &str) -> Result<SqliteReservation, NativeStorageError> {
        if app_path.is_empty() {
            return Err(NativeStorageError::InvalidPath {
                path: app_path.to_owned(),
                reason: "path must not be empty",
            });
        }
        if app_path.contains(['\0', '\\']) {
            return Err(NativeStorageError::InvalidPath {
                path: app_path.to_owned(),
                reason: "path contains forbidden character",
            });
        }
        let prefix = PathPrefix::new(app_path).ok_or_else(|| NativeStorageError::InvalidPath {
            path: app_path.to_owned(),
            reason: "path must be absolute and contain no `.` or `..` segments",
        })?;
        let components = prefix.components();
        if components.len() < 3 || components[0] != "app:" || components[1] != "data" {
            return Err(NativeStorageError::InvalidPath {
                path: app_path.to_owned(),
                reason: "SQLite reservations must stay under `app:/data/<subpath>`",
            });
        }
        let canonical_app_path = format!("app:/data/{}", components[2..].join("/"));
        if !self.grants.permits(&Operation::SqliteOpen {
            path: canonical_app_path.clone(),
        }) {
            return Err(NativeStorageError::PermissionDenied {
                app_path: canonical_app_path,
            });
        }

        let canonical_root =
            normalize_path(&self.data_root).map_err(|error| NativeStorageError::Io {
                path: self.data_root.clone(),
                message: error.to_string(),
            })?;
        let mut candidate = self.data_root.clone();
        for segment in &components[2..] {
            candidate.push(segment);
        }
        let host_path = normalize_path(&candidate).map_err(|error| NativeStorageError::Io {
            path: candidate,
            message: error.to_string(),
        })?;
        if !host_path.starts_with(&canonical_root) {
            return Err(NativeStorageError::InvalidPath {
                path: canonical_app_path,
                reason: "resolved path escapes the session data container",
            });
        }

        if let Err(conflict) = self.reservations.reserve(host_path.clone()) {
            return Err(NativeStorageError::PathReserved {
                app_path: canonical_app_path,
                host_path: conflict,
            });
        }
        Ok(SqliteReservation {
            app_path: canonical_app_path,
            host_path,
            registry: self.reservations.clone(),
        })
    }
}

/// Lifecycle hook implemented by every registered native storage package
/// (LLP 1203 D2).
///
/// Packages must close open SQLite handles and drop their [`SqliteReservation`]
/// guards synchronously inside [`NativeLifecycle::on_suspend`] before OS
/// suspension completes.
pub trait NativeLifecycle: Send {
    /// Whether this package is safe to initialize during iOS `ActivePrewarm=1`.
    fn prewarm_safe(&self) -> bool {
        false
    }

    /// Synchronously release open file locks and reservations before suspension.
    fn on_suspend(&mut self) -> Result<(), String>;

    /// Reopen resources on foreground resume.
    fn on_resume(&mut self) -> Result<(), String>;
}

/// Failure reported by one package during a coordinated lifecycle transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifecycleFailure {
    pub package: String,
    pub message: String,
}

/// Session-owned coordinator driving `ActivePrewarm=1` gating, synchronous
/// background suspension, and foreground resume across named native packages.
#[derive(Default)]
pub struct NativeLifecycleCoordinator {
    packages: BTreeMap<String, Box<dyn NativeLifecycle>>,
    started: BTreeSet<String>,
    suspended: bool,
}

impl NativeLifecycleCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a named native package; refuses duplicate package names.
    pub fn register(
        &mut self,
        package: impl Into<String>,
        lifecycle: Box<dyn NativeLifecycle>,
    ) -> Result<(), String> {
        let package = package.into();
        if self.packages.contains_key(&package) {
            return Err(format!(
                "native-lifecycle-duplicate: `{package}` is already registered in this session"
            ));
        }
        self.packages.insert(package, lifecycle);
        Ok(())
    }

    /// Starts registered packages. When `is_prewarm` is `true`
    /// (`ActivePrewarm=1`), non-`prewarm_safe` packages are skipped until a
    /// non-prewarm foreground start.
    pub fn start(&mut self, is_prewarm: bool) -> Vec<String> {
        let mut newly_started = Vec::new();
        for (name, package) in &self.packages {
            if self.started.contains(name) {
                continue;
            }
            if is_prewarm && !package.prewarm_safe() {
                continue;
            }
            self.started.insert(name.clone());
            newly_started.push(name.clone());
        }
        newly_started
    }

    pub fn is_started(&self, package: &str) -> bool {
        self.started.contains(package)
    }

    pub fn active_packages(&self) -> Vec<&str> {
        self.started.iter().map(String::as_str).collect()
    }

    pub fn is_suspended(&self) -> bool {
        self.suspended
    }

    /// Calls `on_suspend()` synchronously on every active package, never
    /// short-circuiting so every package releases its file locks before
    /// suspension, and reports every failure loudly (P13).
    pub fn suspend_all(&mut self) -> Result<(), Vec<LifecycleFailure>> {
        let mut failures = Vec::new();
        for name in &self.started {
            if let Some(package) = self.packages.get_mut(name) {
                if let Err(message) = package.on_suspend() {
                    failures.push(LifecycleFailure {
                        package: name.clone(),
                        message,
                    });
                }
            }
        }
        self.suspended = true;
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures)
        }
    }

    /// Calls `on_resume()` on every active package and reports every failure
    /// loudly (P13).
    pub fn resume_all(&mut self) -> Result<(), Vec<LifecycleFailure>> {
        let mut failures = Vec::new();
        for name in &self.started {
            if let Some(package) = self.packages.get_mut(name) {
                if let Err(message) = package.on_resume() {
                    failures.push(LifecycleFailure {
                        package: name.clone(),
                        message,
                    });
                }
            }
        }
        self.suspended = false;
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures)
        }
    }
}

/// Canonicalizes the deepest existing ancestor of `path` and appends any
/// not-yet-created suffix components so reservations match before and after
/// database file creation (including symlinked temp roots such as `/var`).
fn normalize_path(path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let mut missing = Vec::new();
    let mut cursor = absolute.as_path();
    loop {
        match std::fs::canonicalize(cursor) {
            Ok(mut resolved) => {
                for segment in missing.into_iter().rev() {
                    resolved.push(segment);
                }
                return Ok(resolved);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let Some(name) = cursor.file_name() else {
                    return Ok(absolute);
                };
                missing.push(name.to_os_string());
                let Some(parent) = cursor.parent() else {
                    return Ok(absolute);
                };
                cursor = parent;
            }
            Err(error) => return Err(error),
        }
    }
}

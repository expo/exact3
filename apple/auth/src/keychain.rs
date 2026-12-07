//! The Keychain credential store (LLP 1172.009 E5, E11). Every item is a generic password
//! scoped by its app and service and named by its record, readable after the device's first
//! unlock and never moved to another device. Only `errSecItemNotFound` is absent: a Keychain
//! that cannot be read before first unlock answers `UnavailableBeforeFirstUnlock`, never a
//! signed-out `None`. A write replaces the item in place, so a failed write keeps the prior
//! value. The OAuth records sit in their own service under the account's lease: a lock on a
//! directory named for the app and service in the app's one support directory, opened afresh by
//! each lease, so two handles in one process exclude each other as two processes do. A lease
//! holds only while its locked directory is the one at that path, and it checks again after its
//! permit and before it writes. No refusal names a value.

use exact_secrets::{
    check_name, wait_for_lease, CredentialLease, Flight, LeasedBackend, SecretError, TypedBackend,
    LEASE_WAIT,
};
use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// `errSecItemNotFound`: the only status that means absent.
pub const ITEM_NOT_FOUND: i32 = -25300;
/// `errSecDuplicateItem`: another handle added the item first.
pub const DUPLICATE_ITEM: i32 = -25299;
/// `errSecInteractionNotAllowed`: the Keychain cannot be read before the device's first unlock.
pub const INTERACTION_NOT_ALLOWED: i32 = -25308;
/// `errSecMissingEntitlement`: the process may not use the Keychain it asked for.
pub const MISSING_ENTITLEMENT: i32 = -34018;

/// How many times a lease opens its directory again when it was replaced under the lock.
const REOPENS: usize = 4;
/// The empty file a held lease keeps in its directory, so the directory cannot be removed.
pub const LEASE_FILE: &str = "lease";
/// A flight's lock file prefix/suffix under the lease root, `.<app>.<service>.flight-<name>~`:
/// kept outside the lease directory so moving the lease directory never splits a held flight.
pub const FLIGHT_FILE: [&str; 2] = [".flight-", "~"];
/// The record the store adds in the account's service once it has held a lease. An item that
/// exists answers `errSecInteractionNotAllowed` before first unlock; a missing one may answer
/// absent, so this record (alongside the persisted `auth.session` record) tells a locked device
/// from an ordinary refusal of the lease.
pub const LEASE_MARK: &str = "lease.mark";
/// The persisted OAuth session record checked alongside [`LEASE_MARK`] if the lease directory is
/// refused before first unlock even when no mark was written yet.
const SESSION_RECORD: &str = "auth.session";

/// The lease directory for `app_id`'s `service`: the namespace names it, so two handles on one
/// namespace under one root lock one directory.
pub fn lease_directory(app_id: &str, service: &str) -> String {
    format!(".{app_id}.{service}.lease")
}

/// The flight lock filename for `app_id`'s `service` and `name`.
pub fn flight_file(app_id: &str, service: &str, name: &str) -> String {
    let [prefix, suffix] = FLIGHT_FILE;
    format!(".{app_id}.{service}{prefix}{name}{suffix}")
}

/// A file's device and inode, or `None` when they cannot be read.
fn identity(metadata: &io::Result<fs::Metadata>) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        metadata.as_ref().ok().map(|m| (m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        metadata.as_ref().ok().map(|_| (0, 0))
    }
}

/// Asks `fcntl` to keep `file` readable before first unlock: data protection class D
/// (`NSFileProtectionNone`). The lease's files hold no secret, so before first unlock the lease
/// opens and the Keychain itself answers for the account's records. A volume without data
/// protection classes refuses the request, which leaves nothing to keep readable.
#[cfg(unix)]
pub fn keep_readable_with(file: &File, fcntl: impl FnOnce(i32, i32, i32) -> i32) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    /// `F_SETPROTECTIONCLASS` and `PROTECTION_CLASS_D` in Apple's `<sys/fcntl.h>`.
    const SET_PROTECTION_CLASS: i32 = 64;
    const CLASS_D: i32 = 4;
    if fcntl(file.as_raw_fd(), SET_PROTECTION_CLASS, CLASS_D) == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ENOTSUP | libc::EINVAL | libc::ENOTTY) => Ok(()),
        _ => Err(error),
    }
}

fn keep_readable(file: &File) -> io::Result<()> {
    #[cfg(target_vendor = "apple")]
    // SAFETY: `fcntl` reads only its integer arguments for this command.
    return keep_readable_with(file, |fd, command, class| unsafe {
        libc::fcntl(fd, command, class)
    });
    #[cfg(not(target_vendor = "apple"))]
    {
        let _ = file;
        Ok(())
    }
}

/// Opens the directory at `path` itself, never a symbolic link standing there.
fn open_directory(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut options,
        libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
    );
    options.open(path)
}

/// Opens the lease file at `path`, created owner-only, never a symbolic link.
fn open_lease_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    options.open(path)
}

/// Creates `path` owner-only unless it is there.
fn create_private(path: &Path, recursive: bool) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(recursive);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    match builder.create(path) {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        created => created,
    }
}

/// One generic-password item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item<'a> {
    /// `kSecAttrService`: the app and service, with `/credentials` for OAuth records.
    pub service: &'a str,
    /// `kSecAttrAccount`: the record's name.
    pub account: &'a str,
}

/// The four Security calls the store makes, each failing with its raw `OSStatus`. The real one
/// is `Security`; a test gives a double, so no test reaches a Keychain that could ask anyone.
pub trait SecOps: Send + Sync {
    /// `SecItemCopyMatching` for the item's data.
    fn copy(&self, item: Item) -> Result<Vec<u8>, i32>;
    /// `SecItemAdd`, readable after first unlock and kept on this device only.
    fn add(&self, item: Item, data: &[u8]) -> Result<(), i32>;
    /// `SecItemUpdate` of the item's data.
    fn update(&self, item: Item, data: &[u8]) -> Result<(), i32>;
    /// `SecItemDelete`.
    fn delete(&self, item: Item) -> Result<(), i32>;
}

/// What a failed Security call means for record `name`. The message names the operation, the
/// record and the status, never a value.
pub fn refusal(status: i32, op: &str, name: &str) -> SecretError {
    let message = format!("keychain {op} {name}: OSStatus {status}");
    match status {
        INTERACTION_NOT_ALLOWED => SecretError::UnavailableBeforeFirstUnlock(message),
        MISSING_ENTITLEMENT => SecretError::Unavailable(message),
        _ => SecretError::Io(message),
    }
}

/// A read's answer: the value, `None` only for `errSecItemNotFound`, else its refusal.
pub fn read_answer(
    copied: Result<Vec<u8>, i32>,
    name: &str,
) -> Result<Option<String>, SecretError> {
    match copied {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| SecretError::InvalidData(format!("keychain read {name}: not UTF-8"))),
        Err(ITEM_NOT_FOUND) => Ok(None),
        Err(status) => Err(refusal(status, "read", name)),
    }
}

fn write(ops: &impl SecOps, item: Item, value: Option<&str>) -> Result<(), SecretError> {
    write_checked(ops, item, value, || Ok(()))
}

fn write_checked(
    ops: &impl SecOps,
    item: Item,
    value: Option<&str>,
    check: impl Fn() -> Result<(), SecretError>,
) -> Result<(), SecretError> {
    let name = item.account;
    check()?;
    let Some(value) = value else {
        return match ops.delete(item) {
            Ok(()) | Err(ITEM_NOT_FOUND) => Ok(()),
            Err(status) => Err(refusal(status, "forget", name)),
        };
    };
    let data = value.as_bytes();
    let added = match ops.update(item, data) {
        Err(ITEM_NOT_FOUND) => {
            check()?;
            ops.add(item, data)
        }
        updated => updated,
    };
    match added {
        // Another handle added the item between the two calls: replace its value only while the
        // lease still holds.
        Err(DUPLICATE_ITEM) => {
            check()?;
            ops.update(item, data)
        }
        added => added,
    }
    .map_err(|status| refusal(status, "write", name))
}

/// The Keychain store for one app and service.
pub struct KeychainBackend<S> {
    ops: S,
    app_id: String,
    service_name: String,
    service: String,
    credentials: String,
    lease: PathBuf,
    marked: AtomicBool,
}

impl<S> fmt::Debug for KeychainBackend<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeychainBackend")
            .field("service", &self.service)
            .finish_non_exhaustive()
    }
}

impl<S: SecOps> KeychainBackend<S> {
    /// The store for `app_id`'s `service` over `ops`, leased in the app's one support directory,
    /// `Library/Application Support/<app_id>` under `HOME` (the app's container on iOS). No caller
    /// names the directory, so every handle on one app and service locks the same one.
    pub fn for_app(ops: S, app_id: &str, service: &str) -> Result<Self, SecretError> {
        let home = std::env::var_os("HOME")
            .filter(|home| Path::new(home).is_absolute())
            .ok_or_else(|| SecretError::Unavailable("no home directory to lease in".into()))?;
        let root = Path::new(&home).join("Library/Application Support");
        Self::in_directory(ops, app_id, service, &root.join(app_id))
    }

    /// The store for `app_id`'s `service` over `ops`, leased under `directory` instead of the
    /// app's support directory: for a test, or a tool that keeps its own root. Handles that
    /// must exclude each other share the directory; the lease is named for the app and service,
    /// so apps and services under one directory never contend.
    pub fn in_directory(
        ops: S,
        app_id: &str,
        service: &str,
        directory: &Path,
    ) -> Result<Self, SecretError> {
        check_name(service)?;
        if app_id.is_empty() || app_id.starts_with('.') || app_id.contains(['/', '\0']) {
            return Err(SecretError::InvalidName(
                "name the app by its bundle identifier".into(),
            ));
        }
        let lease = directory.join(lease_directory(app_id, service));
        let full_service = format!("{app_id}/{service}");
        Ok(Self {
            ops,
            app_id: app_id.to_owned(),
            service_name: service.to_owned(),
            credentials: format!("{full_service}/credentials"),
            lease,
            service: full_service,
            marked: AtomicBool::new(false),
        })
    }

    /// The directory a lease locks.
    pub fn lease_path(&self) -> &Path {
        &self.lease
    }

    /// The flight lock file path for `name`, beside the lease directory so moving the lease
    /// directory never splits a held flight.
    pub fn flight_path(&self, name: &str) -> PathBuf {
        let parent = self.lease.parent().unwrap_or(Path::new("."));
        parent.join(flight_file(&self.app_id, &self.service_name, name))
    }

    fn hold(&self, deadline: Instant) -> Result<KeychainLease<'_, S>, SecretError> {
        for _ in 0..REOPENS {
            let anchor = self.open_lease()?;
            wait_for_lease(deadline, || match anchor.try_lock() {
                Ok(()) => Ok(Some(())),
                Err(TryLockError::WouldBlock) => Ok(None),
                Err(TryLockError::Error(e)) => {
                    Err(SecretError::Io(format!("lock the credential lease: {e}")))
                }
            })?;
            // A directory moved between the open and the lock is no longer the namespace's
            // lease, so its lock excludes no one: open the path again.
            let locked = identity(&anchor.metadata());
            if locked.is_none() || locked != identity(&fs::symlink_metadata(&self.lease)) {
                continue;
            }
            // While the file is in it the directory cannot be removed, only moved, which the
            // lease sees. Unlinking or replacing the file frees nothing: the directory is locked.
            open_lease_file(&self.lease.join(LEASE_FILE))
                .and_then(|file| keep_readable(&file))
                .map_err(|e| self.refused(e, "keep the credential lease file"))?;
            self.mark();
            return Ok(KeychainLease {
                store: self,
                _anchor: anchor,
                identity: locked,
            });
        }
        Err(SecretError::Io(
            "the credential lease directory keeps being replaced; leave the app's support directory to the app".into(),
        ))
    }

    /// The lease directory, created owner-only and kept readable before first unlock.
    fn open_lease(&self) -> Result<File, SecretError> {
        let parent = self.lease.parent().unwrap_or(Path::new("."));
        create_private(parent, true)
            .and_then(|()| create_private(&self.lease, false))
            .and_then(|()| open_directory(&self.lease))
            .and_then(|anchor| keep_readable(&anchor).map(|()| anchor))
            .map_err(|e| self.refused(e, "open the credential lease"))
    }

    /// What a refusal to open the lease means: before first unlock when data protection refused
    /// it and either the store's own mark or a persisted `auth.session` answers so; an ordinary
    /// failure otherwise.
    fn refused(&self, error: io::Error, what: &str) -> SecretError {
        let message = format!("{what}: {error}");
        let is_locked = |account| {
            self.ops.copy(Item {
                service: &self.credentials,
                account,
            }) == Err(INTERACTION_NOT_ALLOWED)
        };
        match error.kind() {
            ErrorKind::PermissionDenied if is_locked(LEASE_MARK) || is_locked(SESSION_RECORD) => {
                SecretError::UnavailableBeforeFirstUnlock(message)
            }
            _ => SecretError::Io(message),
        }
    }

    /// Adds the lease mark once per handle. A mark that cannot be added only leaves a later
    /// refusal of the lease read as an ordinary failure.
    fn mark(&self) {
        if self.marked.load(Ordering::Relaxed) {
            return;
        }
        let mark = Item {
            service: &self.credentials,
            account: LEASE_MARK,
        };
        let marked = match self.ops.copy(mark) {
            Err(ITEM_NOT_FOUND) => matches!(self.ops.add(mark, b"1"), Ok(()) | Err(DUPLICATE_ITEM)),
            copied => copied.is_ok(),
        };
        self.marked.store(marked, Ordering::Relaxed);
    }

    fn item<'a>(service: &'a str, name: &'a str) -> Result<Item<'a>, SecretError> {
        check_name(name)?;
        Ok(Item {
            service,
            account: name,
        })
    }
}

impl<S: SecOps> TypedBackend for KeychainBackend<S> {
    fn read_typed(&self, name: &str) -> Result<Option<String>, SecretError> {
        let item = Self::item(&self.service, name)?;
        read_answer(self.ops.copy(item), name)
    }

    fn write_typed(&self, name: &str, value: Option<&str>) -> Result<(), SecretError> {
        write(&self.ops, Self::item(&self.service, name)?, value)
    }
}

impl<S: SecOps> LeasedBackend for KeychainBackend<S> {
    fn lease(&self) -> Result<impl CredentialLease + '_, SecretError> {
        self.hold(Instant::now() + LEASE_WAIT)
    }

    fn try_lease(&self) -> Result<impl CredentialLease + '_, SecretError> {
        self.hold(Instant::now())
    }

    /// An exclusive lock on the flight's own file beside the namespace's lease directory, taken
    /// once and inode-verified: the platform lets it go with the file, or with its process. Because
    /// the flight file sits beside the lease directory rather than inside it, moving the lease
    /// directory never splits a held flight, and neither lock waits for the other.
    fn try_flight(&self, name: &str) -> Result<Flight, SecretError> {
        check_name(name)?;
        let parent = self.lease.parent().unwrap_or(Path::new("."));
        let path = self.flight_path(name);
        for _ in 0..REOPENS {
            create_private(parent, true)
                .map_err(|e| self.refused(e, "open the credential flight directory"))?;
            let file = open_lease_file(&path)
                .and_then(|file| keep_readable(&file).map(|()| file))
                .map_err(|e| self.refused(e, "open the credential flight"))?;
            match file.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => return Err(SecretError::Busy),
                Err(TryLockError::Error(e)) => {
                    return Err(SecretError::Io(format!("lock the credential flight: {e}")));
                }
            }
            let locked = identity(&file.metadata());
            if locked.is_some() && locked == identity(&fs::symlink_metadata(&path)) {
                return Ok(Flight::new(file));
            }
        }
        Err(SecretError::Io(
            "the credential flight file keeps being replaced; leave the app's support directory to the app".into(),
        ))
    }
}

/// The account's lease: the lock on a freshly opened lease directory, released when it drops.
struct KeychainLease<'a, S> {
    store: &'a KeychainBackend<S>,
    _anchor: File,
    identity: Option<(u64, u64)>,
}

impl<S: SecOps> KeychainLease<'_, S> {
    /// Whether the locked directory is still the lease at the namespace's path. Once it was
    /// moved, another handle can lock the directory now there, so this lease acts no more.
    fn held(&self) -> Result<(), SecretError> {
        if identity(&fs::symlink_metadata(&self.store.lease)) != self.identity {
            return Err(SecretError::Io(
                "the credential lease directory was replaced while held; take the lease again"
                    .into(),
            ));
        }
        Ok(())
    }

    /// The record `name` in the account's service, while the lease holds.
    fn item<'n>(&'n self, name: &'n str) -> Result<Item<'n>, SecretError> {
        let item = KeychainBackend::<S>::item(&self.store.credentials, name)?;
        self.held()?;
        Ok(item)
    }
}

impl<S: SecOps> CredentialLease for KeychainLease<'_, S> {
    fn read_credential(&self, name: &str) -> Result<Option<String>, SecretError> {
        read_answer(self.store.ops.copy(self.item(name)?), name)
    }

    fn write_credential(&self, name: &str, value: Option<&str>) -> Result<(), SecretError> {
        let item = self.item(name)?;
        write_checked(&self.store.ops, item, value, || self.held())
    }

    /// The Keychain stages nothing, so the permit is asked just before the write; a refusal
    /// leaves the item as it was. The lease is checked again after the permit and before every
    /// Keychain mutation step (including `add` and duplicate-add retry).
    fn write_credential_if(
        &self,
        name: &str,
        value: Option<&str>,
        permit: &mut dyn FnMut() -> bool,
    ) -> Result<bool, SecretError> {
        let item = self.item(name)?;
        if !permit() {
            return Ok(false);
        }
        write_checked(&self.store.ops, item, value, || self.held()).map(|()| true)
    }

    /// A Security call that succeeded is already durable.
    fn confirm_durability(&self) -> Result<(), SecretError> {
        Ok(())
    }
}

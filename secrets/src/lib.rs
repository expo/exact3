//! Platform credential backends implementing `exact_data::secrets::Backend` (LLP 1198 D2;
//! LLP 1172.009 E5, E11).
//!
//! - Single trait: implements `exact_data::secrets::Backend` (no duplicate secret trait, P11),
//!   with typed `SecretError` distinguishing `UnavailableBeforeFirstUnlock` from `NotFound`
//!   (`Ok(None)`) and generic `Io`.
//! - Apple: the Keychain store is its own link unit, `exact-apple-auth` (`apple/auth`), linked
//!   only by an app that signs in (P9).
//! - Windows: Windows Credential Manager (`CredReadW`/`CredWriteW`/`CredDeleteW`).
//! - Android: Keystore-wrapped backend hook + backup exclusion rule verifier.
//! - Linux: Secret Service hook + explicitly logged `0600` file fallback.
//! - Session-scoped `SessionSecretBroker` replacing `data/src/secrets.rs:432–585` `BROKER`.

#[cfg(feature = "broker")]
pub mod broker;
#[cfg(feature = "desktop")]
pub mod desktop;
mod file;
#[cfg(windows)]
pub mod windows;

#[cfg(feature = "broker")]
pub use broker::{SessionSecretBroker, MAX_LEASES_PER_SESSION};
#[cfg(feature = "desktop")]
pub use desktop::{
    DesktopPlatform, DesktopSecretStore, OsCredentialBackend, OsStoreProbe, SecretScope,
    SecretStoreError,
};
pub use file::{LoggedFileBackend, OAuthFileStore};

#[cfg(feature = "broker")]
use exact_data::secrets::Backend;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

/// Typed secret backend errors preserving the distinction between absent keys (`Ok(None)`),
/// locked / pre-first-unlock keystores, invalid names, and I/O failures (LLP 1172.009 E5, E11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretError {
    /// Device or user credential vault is locked / before first unlock; never conflate with absent.
    UnavailableBeforeFirstUnlock(String),
    /// Secret name failed `[a-z0-9._-]{1,64}` validation.
    InvalidName(String),
    /// Backend unavailable on this platform or configuration.
    Unavailable(String),
    /// Storage I/O or OS API failure.
    Io(String),
    /// A stored record is not valid UTF-8.
    InvalidData(String),
    /// Another handle still owns the lease. The caller can retry.
    Busy,
    /// The file entry changed, but flushing its directory failed.
    DurabilityUnknown(String),
}

impl SecretError {
    pub fn prefix(&self) -> &'static str {
        match self {
            Self::UnavailableBeforeFirstUnlock(_) => "secret EUNAVAILABLE_LOCKED: ",
            Self::InvalidName(_) => "secret EINVAL: ",
            Self::Unavailable(_) => "secret EUNAVAILABLE: ",
            Self::Io(_) | Self::InvalidData(_) => "secret EIO: ",
            Self::Busy => "secret EBUSY: ",
            Self::DurabilityUnknown(_) => "secret EDURABILITY: ",
        }
    }
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnavailableBeforeFirstUnlock(m)
            | Self::InvalidName(m)
            | Self::Unavailable(m)
            | Self::DurabilityUnknown(m)
            | Self::InvalidData(m)
            | Self::Io(m) => write!(f, "{}{m}", self.prefix()),
            Self::Busy => write!(
                f,
                "{}retry after the credential store lease is released",
                self.prefix()
            ),
        }
    }
}

impl std::error::Error for SecretError {}

impl From<io::Error> for SecretError {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::InvalidData {
            Self::InvalidData(error.to_string())
        } else {
            Self::Io(error.to_string())
        }
    }
}

/// Typed secret backend trait implemented by every platform credential store in this crate.
pub trait TypedBackend: Send + Sync {
    fn read_typed(&self, name: &str) -> Result<Option<String>, SecretError>;
    fn write_typed(&self, name: &str, value: Option<&str>) -> Result<(), SecretError>;
}

/// OAuth records have their own storage namespace.
pub trait LeasedBackend: TypedBackend {
    /// Dropping the returned guard releases the lease.
    fn lease(&self) -> Result<impl CredentialLease + '_, SecretError>;

    /// [`Self::lease`] without waiting: a lease another holder has answers `Busy` at once.
    /// Every store answers it itself, so none falls back to the waiting lease.
    fn try_lease(&self) -> Result<impl CredentialLease + '_, SecretError>;

    /// Take the flight `name` without waiting: a flight another holder has, through any
    /// handle over the same store and in any process, answers `Busy` at once. A flight is
    /// independent of the lease: neither waits for the other. It is let go when the
    /// [`Flight`] drops, and by the platform when its process ends.
    fn try_flight(&self, name: &str) -> Result<Flight, SecretError>;
}

/// A flight a store granted, held until it drops.
pub struct Flight(#[allow(dead_code)] Box<dyn Send + Sync>);

impl Flight {
    /// A flight held for as long as `hold` lives: a store's lock on it.
    pub fn new(hold: impl Send + Sync + 'static) -> Self {
        Self(Box::new(hold))
    }
}

impl fmt::Debug for Flight {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Flight")
    }
}

/// Use one guard for the entire credential operation, including cleanup.
pub trait CredentialLease {
    fn read_credential(&self, name: &str) -> Result<Option<String>, SecretError>;
    fn write_credential(&self, name: &str, value: Option<&str>) -> Result<(), SecretError>;
    /// Ask once after staging, immediately before installing or removing the entry.
    /// A refusal returns `Ok(false)` without changing the entry. A failed stage cleanup
    /// is retried under the lease before the stage can be reused.
    fn write_credential_if(
        &self,
        name: &str,
        value: Option<&str>,
        permit: &mut dyn FnMut() -> bool,
    ) -> Result<bool, SecretError>;
    fn confirm_durability(&self) -> Result<(), SecretError>;
}

macro_rules! impl_exact_backend {
    ($ty:ty) => {
        #[cfg(feature = "broker")]
        impl $crate::Backend for $ty {
            fn read(&self, name: &str) -> Result<Option<String>, String> {
                <Self as $crate::TypedBackend>::read_typed(self, name).map_err(|e| e.to_string())
            }
            fn write(&self, name: &str, value: Option<&str>) -> Result<(), String> {
                <Self as $crate::TypedBackend>::write_typed(self, name, value)
                    .map_err(|e| e.to_string())
            }
        }
    };
}
#[cfg(windows)]
pub(crate) use impl_exact_backend;

impl_exact_backend!(MemoryBackend);
impl_exact_backend!(LoggedFileBackend);

/// Validate secret names using the single `exact_grants::valid_name` rule (`[a-z0-9._-]{1,64}`).
pub fn check_name(name: &str) -> Result<(), SecretError> {
    if exact_grants::valid_name(name) {
        Ok(())
    } else {
        Err(SecretError::InvalidName(format!(
            "`{name}` is not a valid secret name ([a-z0-9._-]{{1,64}})"
        )))
    }
}

/// OAuth bindings exclude leading periods. Ordinary secrets use [`check_name`].
pub fn check_app_name(name: &str) -> Result<(), SecretError> {
    check_name(name)?;
    if name.starts_with('.') {
        return Err(SecretError::InvalidName(
            "choose a name without a leading period".into(),
        ));
    }
    Ok(())
}

/// How long a waiting lease waits for another holder before it answers `Busy`.
pub const LEASE_WAIT: Duration = Duration::from_secs(2);

/// Retry `attempt` until it holds a guard or `deadline` passes (`Busy`).
pub fn wait_for_lease<T>(
    deadline: Instant,
    mut attempt: impl FnMut() -> Result<Option<T>, SecretError>,
) -> Result<T, SecretError> {
    loop {
        if let Some(guard) = attempt()? {
            return Ok(guard);
        }
        if Instant::now() >= deadline {
            return Err(SecretError::Busy);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn lock_store<T>(lock: &Mutex<T>, deadline: Instant) -> Result<MutexGuard<'_, T>, SecretError> {
    wait_for_lease(deadline, || match lock.try_lock() {
        Ok(guard) => Ok(Some(guard)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Poisoned(_)) => Err(SecretError::Io(
            "credential store lease was poisoned".into(),
        )),
    })
}

#[cfg(test)]
mod memory_tests;
#[cfg(test)]
use memory_tests::RecordName;
#[cfg(not(test))]
type RecordName = String;
type Records = Mutex<BTreeMap<RecordName, String>>;

/// Ephemeral in-memory backend for tests and scripted agent drives.
#[derive(Default)]
pub struct MemoryBackend {
    locked: Mutex<bool>,
    values: Records,
}

impl fmt::Debug for MemoryBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryBackend").finish_non_exhaustive()
    }
}

#[cfg(test)]
#[test]
fn ordinary_memory_backend_has_only_its_lock_state_and_records() {
    let MemoryBackend { locked, values } = MemoryBackend::new();
    assert!(!*locked.lock().unwrap());
    assert!(values.lock().unwrap().is_empty());
    assert_eq!(
        std::mem::size_of::<MemoryBackend>(),
        std::mem::size_of::<(Mutex<bool>, Records)>()
    );
}

impl MemoryBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// Simulate a locked / pre-first-unlock keychain (for W1 seeded error-distinction tests).
    pub fn set_locked(&self, locked: bool) {
        *self.locked.lock().unwrap_or_else(|e| e.into_inner()) = locked;
    }

    fn check_unlocked(&self) -> Result<MutexGuard<'_, bool>, SecretError> {
        let locked = self.locked.lock().unwrap_or_else(|e| e.into_inner());
        if *locked {
            return Err(SecretError::UnavailableBeforeFirstUnlock(
                "credential store unavailable before first unlock".into(),
            ));
        }
        Ok(locked)
    }

    fn read_record(&self, records: &Records, name: &str) -> Result<Option<String>, SecretError> {
        let _unlocked = self.check_unlocked()?;
        Ok(records
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .cloned())
    }

    fn write_record(
        &self,
        records: &Records,
        name: &str,
        value: Option<&str>,
    ) -> Result<(), SecretError> {
        let _unlocked = self.check_unlocked()?;
        let mut map = records.lock().unwrap_or_else(|e| e.into_inner());
        match value {
            Some(value) => {
                map.insert(name.into(), value.into());
            }
            None => {
                map.remove(name);
            }
        }
        Ok(())
    }
}

impl TypedBackend for MemoryBackend {
    fn read_typed(&self, name: &str) -> Result<Option<String>, SecretError> {
        check_name(name)?;
        self.read_record(&self.values, name)
    }

    fn write_typed(&self, name: &str, value: Option<&str>) -> Result<(), SecretError> {
        check_name(name)?;
        self.write_record(&self.values, name, value)
    }
}

/// Opt-in in-memory OAuth store with credentials isolated from ordinary secrets.
#[derive(Default)]
pub struct OAuthMemoryStore {
    backend: MemoryBackend,
    lease: Mutex<()>,
    credentials: Records,
    flights: Arc<Mutex<BTreeSet<String>>>,
}

/// A flight over an [`OAuthMemoryStore`]: its name, held in the store's set until it drops.
struct MemoryFlight {
    flights: Arc<Mutex<BTreeSet<String>>>,
    name: String,
}

impl Drop for MemoryFlight {
    fn drop(&mut self) {
        let mut flights = self.flights.lock().unwrap_or_else(|e| e.into_inner());
        flights.remove(&self.name);
    }
}

impl fmt::Debug for OAuthMemoryStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthMemoryStore").finish_non_exhaustive()
    }
}

impl OAuthMemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_locked(&self, locked: bool) {
        self.backend.set_locked(locked);
    }
}

impl TypedBackend for OAuthMemoryStore {
    fn read_typed(&self, name: &str) -> Result<Option<String>, SecretError> {
        self.backend.read_typed(name)
    }

    fn write_typed(&self, name: &str, value: Option<&str>) -> Result<(), SecretError> {
        self.backend.write_typed(name, value)
    }
}

impl LeasedBackend for OAuthMemoryStore {
    /// On wasm32 the lease never waits: there is one thread and no clock to wait by.
    fn lease(&self) -> Result<impl CredentialLease + '_, SecretError> {
        #[cfg(target_arch = "wasm32")]
        return self.try_lease();
        #[cfg(not(target_arch = "wasm32"))]
        Ok(MemoryLease {
            store: self,
            _guard: lock_store(&self.lease, Instant::now() + LEASE_WAIT)?,
        })
    }

    fn try_lease(&self) -> Result<impl CredentialLease + '_, SecretError> {
        let guard = match self.lease.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::WouldBlock) => return Err(SecretError::Busy),
            Err(TryLockError::Poisoned(_)) => {
                return Err(SecretError::Io(
                    "credential store lease was poisoned".into(),
                ));
            }
        };
        Ok(MemoryLease {
            store: self,
            _guard: guard,
        })
    }

    fn try_flight(&self, name: &str) -> Result<Flight, SecretError> {
        check_name(name)?;
        let mut flights = self.flights.lock().unwrap_or_else(|e| e.into_inner());
        if !flights.insert(name.to_owned()) {
            return Err(SecretError::Busy);
        }
        let flights = self.flights.clone();
        let name = name.to_owned();
        Ok(Flight::new(MemoryFlight { flights, name }))
    }
}

struct MemoryLease<'a> {
    store: &'a OAuthMemoryStore,
    _guard: MutexGuard<'a, ()>,
}

impl CredentialLease for MemoryLease<'_> {
    fn read_credential(&self, name: &str) -> Result<Option<String>, SecretError> {
        check_name(name)?;
        self.store
            .backend
            .read_record(&self.store.credentials, name)
    }

    fn write_credential(&self, name: &str, value: Option<&str>) -> Result<(), SecretError> {
        check_name(name)?;
        self.store
            .backend
            .write_record(&self.store.credentials, name, value)
    }

    fn write_credential_if(
        &self,
        name: &str,
        value: Option<&str>,
        permit: &mut dyn FnMut() -> bool,
    ) -> Result<bool, SecretError> {
        check_name(name)?;
        drop(self.store.backend.check_unlocked()?);
        if !permit() {
            return Ok(false);
        }
        self.store
            .backend
            .write_record(&self.store.credentials, name, value)?;
        Ok(true)
    }

    fn confirm_durability(&self) -> Result<(), SecretError> {
        Ok(())
    }
}

/// Relative storage path excluded from Android Auto Backup (`fullBackupContent` and
/// `dataExtractionRules`; LLP 1198 D2, Step 1 W1).
pub const ANDROID_SECRETS_STORE_PATH: &str = "exact_secrets";

/// Verify that an Android backup-rules XML (`fullBackupContent` / `dataExtractionRules`)
/// explicitly excludes `exact_secrets` from cloud backup and device transfer.
pub fn verify_android_backup_exclusion(xml: &str) -> Result<(), SecretError> {
    let has_exclude = xml.contains("<exclude")
        && xml.contains(ANDROID_SECRETS_STORE_PATH)
        && (xml.contains("domain=\"file\"") || xml.contains("domain=\"sharedpref\""));
    if has_exclude {
        Ok(())
    } else {
        Err(SecretError::Unavailable(format!(
            "Android backup configuration omits <exclude ... path=\"{ANDROID_SECRETS_STORE_PATH}\"/>"
        )))
    }
}

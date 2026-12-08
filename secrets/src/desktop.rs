//! Desktop `secret.keep` parity and session-/drive-scoped native module secret store
//! (LLP 1172.008.000 §1.2, `1172.008.000/desktop-secrets-parity`, LLP 1172.009 E5,
//! LLP 1172.008 E13).
//!
//! Enforces three non-negotiable invariants:
//! 1. When a platform protected store (Windows Credential Manager, Linux Secret Service,
//!    Apple Keychain) is present but locked, returns typed `SecretStoreError::Unavailable`
//!    and NEVER silently downgrades to plaintext file storage.
//! 2. On Linux desktops genuinely lacking Secret Service (`OsStoreProbe::Absent`), falls back
//!    to a journaled `0600` two-slot SHA-256-checksummed atomic file store (`O_NOFOLLOW`,
//!    `fsync`, directory sync) and records the fallback event in the journal.
//! 3. Keys are scoped by `(app_id, drive_scope, app_group)` so fresh agent drives clear
//!    module secrets cleanly while preserving opt-in App Group sharing (E13).

#[cfg(test)]
#[path = "desktop_tests.rs"]
mod tests;

use exact_data::secrets::Backend;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretStoreError {
    /// OS protected credential store is locked or inaccessible — never downgraded to plaintext.
    Unavailable {
        reason: String,
    },
    InvalidKey {
        reason: String,
    },
    Corrupted {
        reason: String,
    },
    SymlinkRefused {
        path: PathBuf,
    },
    Io {
        message: String,
    },
}

impl std::fmt::Display for SecretStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SecretStoreError::Unavailable { reason } => write!(f, "Unavailable: {reason}"),
            SecretStoreError::InvalidKey { reason } => write!(f, "InvalidKey: {reason}"),
            SecretStoreError::Corrupted { reason } => write!(f, "Corrupted: {reason}"),
            SecretStoreError::SymlinkRefused { path } => {
                write!(f, "SymlinkRefused: {}", path.display())
            }
            SecretStoreError::Io { message } => write!(f, "Io: {message}"),
        }
    }
}

impl std::error::Error for SecretStoreError {}

/// Session- and drive-scoped namespace isolating app and native-module secrets (LLP 1172.008 E13).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SecretScope {
    pub app_id: String,
    /// When `Some`, isolates secrets to one agent/test drive so fresh drives start clean.
    pub drive_scope: Option<String>,
    /// Optional App Group identifier for cross-extension sharing (E10, E13).
    pub app_group: Option<String>,
}

impl SecretScope {
    pub fn canonical_target_name(&self, key: &str) -> Result<String, SecretStoreError> {
        if self.app_id.trim().is_empty()
            || key.trim().is_empty()
            || key.contains(['\0', '\n', '\r'])
        {
            return Err(SecretStoreError::InvalidKey {
                reason: "app_id and secret key must be non-empty without control characters".into(),
            });
        }
        let mut parts = vec!["exact".to_string(), self.app_id.clone()];
        if let Some(group) = &self.app_group {
            parts.push(format!("group:{group}"));
        }
        if let Some(drive) = &self.drive_scope {
            parts.push(format!("drive:{drive}"));
        }
        parts.push(key.to_string());
        Ok(parts.join("/"))
    }
}

/// Probe result describing the host OS protected credential store (LLP 1172.009 E5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OsStoreProbe {
    Available,
    Locked {
        reason: String,
    },
    /// Linux desktop lacking Secret Service daemon: eligible for journaled `0600` fallback.
    Absent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopPlatform {
    WindowsCredentialManager,
    LinuxSecretService,
    AppleKeychain,
}

/// Abstract OS protected credential backend injected into `DesktopSecretStore`.
pub trait OsCredentialBackend: Send + Sync {
    fn platform(&self) -> DesktopPlatform;
    fn probe(&self) -> OsStoreProbe;
    fn read_target(&self, target_name: &str) -> Result<Option<String>, SecretStoreError>;
    fn write_target(&self, target_name: &str, value: Option<&str>) -> Result<(), SecretStoreError>;
}

/// Journal entry emitted whenever the Linux `0600` fallback store is used (LLP 1172.009 E5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FallbackJournalEvent {
    pub seq: u64,
    pub event: String,
    pub target_hash: String,
}

/// Two-slot SHA-256-checksummed `0600` file record preserving integrity across torn writes.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct ChecksummedSlot {
    seq: u64,
    entries: BTreeMap<String, String>,
    sha256: String,
}

impl ChecksummedSlot {
    fn compute_hash(seq: u64, entries: &BTreeMap<String, String>) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"exact-secret-slot-v1\0");
        hasher.update(seq.to_le_bytes());
        let body = serde_json::to_vec(entries).expect("map serialization is infallible");
        hasher.update(&body);
        hex_lower(&hasher.finalize())
    }

    fn new(seq: u64, entries: BTreeMap<String, String>) -> Self {
        let sha256 = Self::compute_hash(seq, &entries);
        Self {
            seq,
            entries,
            sha256,
        }
    }

    fn verify(&self) -> bool {
        Self::compute_hash(self.seq, &self.entries) == self.sha256
    }
}

/// Journaled `0600` file fallback used ONLY when a Linux desktop lacks Secret Service (E5).
pub struct JournaledFileFallback {
    dir: PathBuf,
    lock: Mutex<()>,
}

impl JournaledFileFallback {
    pub fn open(dir: PathBuf) -> Result<Self, SecretStoreError> {
        ensure_private_dir(&dir)?;
        Ok(Self {
            dir,
            lock: Mutex::new(()),
        })
    }

    fn slot_path(&self, index: u8) -> PathBuf {
        self.dir.join(format!("secrets.slot{index}.json"))
    }

    fn journal_path(&self) -> PathBuf {
        self.dir.join("fallback.journal.jsonl")
    }

    fn read_slot(&self, index: u8) -> Result<Option<ChecksummedSlot>, SecretStoreError> {
        let path = self.slot_path(index);
        if !path.exists() {
            return Ok(None);
        }
        refuse_symlink(&path)?;
        let mut file = open_nofollow_read(&path)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(io_err)?;
        if bytes.is_empty() {
            return Ok(None);
        }
        match serde_json::from_slice::<ChecksummedSlot>(&bytes) {
            Ok(slot) if slot.verify() => Ok(Some(slot)),
            _ => Ok(None),
        }
    }

    fn load_latest_locked(&self) -> Result<(u64, BTreeMap<String, String>), SecretStoreError> {
        let s0 = self.read_slot(0)?;
        let s1 = self.read_slot(1)?;
        let raw0 = self.slot_path(0).exists();
        let raw1 = self.slot_path(1).exists();
        match (s0, s1) {
            (Some(a), Some(b)) => {
                if b.seq >= a.seq {
                    Ok((b.seq, b.entries))
                } else {
                    Ok((a.seq, a.entries))
                }
            }
            (Some(a), None) => Ok((a.seq, a.entries)),
            (None, Some(b)) => Ok((b.seq, b.entries)),
            (None, None) if raw0 || raw1 => Err(SecretStoreError::Corrupted {
                reason: "both checksummed secret slots are corrupted".into(),
            }),
            (None, None) => Ok((0, BTreeMap::new())),
        }
    }

    pub fn read(&self, target_name: &str) -> Result<Option<String>, SecretStoreError> {
        let _guard = self.lock.lock().unwrap();
        let (_, entries) = self.load_latest_locked()?;
        Ok(entries.get(target_name).cloned())
    }

    pub fn write(&self, target_name: &str, value: Option<&str>) -> Result<(), SecretStoreError> {
        let _guard = self.lock.lock().unwrap();
        let (seq, mut entries) = self.load_latest_locked()?;
        let next_seq = seq.checked_add(1).ok_or_else(|| SecretStoreError::Io {
            message: "secret sequence overflow".into(),
        })?;
        match value {
            Some(v) => {
                entries.insert(target_name.to_string(), v.to_string());
            }
            None => {
                entries.remove(target_name);
            }
        }
        let slot = ChecksummedSlot::new(next_seq, entries);
        let slot_index = (next_seq % 2) as u8;
        let path = self.slot_path(slot_index);
        refuse_symlink(&path)?;
        let bytes = serde_json::to_vec(&slot).map_err(|e| SecretStoreError::Io {
            message: e.to_string(),
        })?;
        write_private_synced(&path, &bytes)?;

        // Append fallback audit record to journal (never logs secret value!).
        let target_hash = hex_lower(&Sha256::digest(target_name.as_bytes()));
        let event = FallbackJournalEvent {
            seq: next_seq,
            event: if value.is_some() {
                "fallback-0600-write".into()
            } else {
                "fallback-0600-delete".into()
            },
            target_hash,
        };
        let mut line = serde_json::to_string(&event).map_err(|e| SecretStoreError::Io {
            message: e.to_string(),
        })?;
        line.push('\n');
        append_private_synced(&self.journal_path(), line.as_bytes())?;
        sync_dir(&self.dir)?;
        Ok(())
    }

    pub fn read_journal(&self) -> Result<Vec<FallbackJournalEvent>, SecretStoreError> {
        let _guard = self.lock.lock().unwrap();
        let path = self.journal_path();
        if !path.exists() {
            return Ok(vec![]);
        }
        refuse_symlink(&path)?;
        let text = fs::read_to_string(&path).map_err(io_err)?;
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                serde_json::from_str::<FallbackJournalEvent>(l).map_err(|e| {
                    SecretStoreError::Corrupted {
                        reason: format!("corrupt fallback journal line: {e}"),
                    }
                })
            })
            .collect()
    }
}

/// Complete desktop `secret.keep` store implementing LLP 1172.009 E5 and `exact_data::secrets::Backend`.
pub struct DesktopSecretStore<B: OsCredentialBackend> {
    scope: SecretScope,
    os_backend: B,
    linux_fallback: Option<JournaledFileFallback>,
}

impl<B: OsCredentialBackend> DesktopSecretStore<B> {
    pub fn new(
        scope: SecretScope,
        os_backend: B,
        linux_fallback_dir: Option<PathBuf>,
    ) -> Result<Self, SecretStoreError> {
        let linux_fallback = match linux_fallback_dir {
            Some(dir) if os_backend.platform() == DesktopPlatform::LinuxSecretService => {
                Some(JournaledFileFallback::open(dir)?)
            }
            _ => None,
        };
        Ok(Self {
            scope,
            os_backend,
            linux_fallback,
        })
    }

    pub fn read_secret(&self, name: &str) -> Result<Option<String>, SecretStoreError> {
        let target = self.scope.canonical_target_name(name)?;
        match self.os_backend.probe() {
            OsStoreProbe::Available => self.os_backend.read_target(&target),
            OsStoreProbe::Locked { reason } => Err(SecretStoreError::Unavailable { reason }),
            OsStoreProbe::Absent => {
                if self.os_backend.platform() == DesktopPlatform::LinuxSecretService {
                    let fb = self.linux_fallback.as_ref().ok_or_else(|| {
                        SecretStoreError::Unavailable {
                            reason: "Linux Secret Service absent and no journaled fallback directory configured".into(),
                        }
                    })?;
                    fb.read(&target)
                } else {
                    Err(SecretStoreError::Unavailable {
                        reason: "OS credential store unavailable on this platform".into(),
                    })
                }
            }
        }
    }

    pub fn write_secret(&self, name: &str, value: Option<&str>) -> Result<(), SecretStoreError> {
        let target = self.scope.canonical_target_name(name)?;
        match self.os_backend.probe() {
            OsStoreProbe::Available => self.os_backend.write_target(&target, value),
            OsStoreProbe::Locked { reason } => Err(SecretStoreError::Unavailable { reason }),
            OsStoreProbe::Absent => {
                if self.os_backend.platform() == DesktopPlatform::LinuxSecretService {
                    let fb = self.linux_fallback.as_ref().ok_or_else(|| {
                        SecretStoreError::Unavailable {
                            reason: "Linux Secret Service absent and no journaled fallback directory configured".into(),
                        }
                    })?;
                    fb.write(&target, value)
                } else {
                    Err(SecretStoreError::Unavailable {
                        reason: "OS credential store unavailable on this platform".into(),
                    })
                }
            }
        }
    }

    pub fn fallback_journal(&self) -> Result<Vec<FallbackJournalEvent>, SecretStoreError> {
        match &self.linux_fallback {
            Some(fb) => fb.read_journal(),
            None => Ok(vec![]),
        }
    }
}

impl<B: OsCredentialBackend> Backend for DesktopSecretStore<B> {
    fn read(&self, name: &str) -> Result<Option<String>, String> {
        self.read_secret(name).map_err(|e| e.to_string())
    }

    fn write(&self, name: &str, value: Option<&str>) -> Result<(), String> {
        self.write_secret(name, value).map_err(|e| e.to_string())
    }
}

fn ensure_private_dir(dir: &Path) -> Result<(), SecretStoreError> {
    if dir.exists() {
        refuse_symlink(dir)?;
        if !dir.is_dir() {
            return Err(SecretStoreError::Io {
                message: format!("{} is not a directory", dir.display()),
            });
        }
    } else {
        fs::create_dir_all(dir).map_err(io_err)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(io_err)?;
    }
    Ok(())
}

fn refuse_symlink(path: &Path) -> Result<(), SecretStoreError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(SecretStoreError::SymlinkRefused {
            path: path.to_path_buf(),
        }),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io_err(e)),
    }
}

fn open_nofollow_read(path: &Path) -> Result<File, SecretStoreError> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    opts.open(path).map_err(io_err)
}

fn write_private_synced(path: &Path, bytes: &[u8]) -> Result<(), SecretStoreError> {
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = opts.open(path).map_err(io_err)?;
    file.write_all(bytes).map_err(io_err)?;
    file.sync_all().map_err(io_err)?;
    Ok(())
}

fn append_private_synced(path: &Path, bytes: &[u8]) -> Result<(), SecretStoreError> {
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = opts.open(path).map_err(io_err)?;
    file.write_all(bytes).map_err(io_err)?;
    file.sync_all().map_err(io_err)?;
    Ok(())
}

fn sync_dir(dir: &Path) -> Result<(), SecretStoreError> {
    #[cfg(unix)]
    {
        File::open(dir).and_then(|f| f.sync_all()).map_err(io_err)?;
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
    Ok(())
}

fn io_err(e: std::io::Error) -> SecretStoreError {
    SecretStoreError::Io {
        message: e.to_string(),
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

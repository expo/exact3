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

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
#[cfg(not(unix))]
use std::fs::OpenOptions;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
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
        validate_scope_component("app_id", &self.app_id)?;
        if let Some(group) = &self.app_group {
            validate_scope_component("app_group", group)?;
        }
        if let Some(drive) = &self.drive_scope {
            validate_scope_component("drive_scope", drive)?;
        }
        validate_scope_component("secret key", key)?;
        // Unambiguously encode every tuple field in fixed positions so no two distinct
        // `(app_id, app_group, drive_scope, key)` tuples can ever collide.
        let app = encode_target_segment(&self.app_id);
        let group = self
            .app_group
            .as_deref()
            .map(|g| format!("some:{}", encode_target_segment(g)))
            .unwrap_or_else(|| "none".to_string());
        let drive = self
            .drive_scope
            .as_deref()
            .map(|d| format!("some:{}", encode_target_segment(d)))
            .unwrap_or_else(|| "none".to_string());
        let key_enc = encode_target_segment(key);
        Ok(format!(
            "exact/v2/app:{app}/group:{group}/drive:{drive}/key:{key_enc}"
        ))
    }
}

fn validate_scope_component(label: &str, value: &str) -> Result<(), SecretStoreError> {
    if value.trim().is_empty() || value.chars().any(char::is_control) {
        return Err(SecretStoreError::InvalidKey {
            reason: format!("{label} must be non-empty without control characters"),
        });
    }
    Ok(())
}

fn encode_target_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-') {
            out.push(byte as char);
        } else {
            out.push('%');
            let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{byte:02X}"));
        }
    }
    out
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
    next_tmp: AtomicU64,
}

impl JournaledFileFallback {
    pub fn open(dir: PathBuf) -> Result<Self, SecretStoreError> {
        ensure_private_dir(&dir)?;
        Ok(Self {
            dir,
            lock: Mutex::new(()),
            next_tmp: AtomicU64::new(0),
        })
    }

    fn slot_name(index: u8) -> &'static str {
        match index {
            0 => "secrets.slot0.json",
            _ => "secrets.slot1.json",
        }
    }

    fn journal_name() -> &'static str {
        "fallback.journal.jsonl"
    }

    fn lock_file_name() -> &'static str {
        ".fallback.lock"
    }

    fn open_dir_locked(&self) -> Result<(File, File), SecretStoreError> {
        let dir_file = open_private_dir_fd(&self.dir)?;
        let lock_file = open_dir_lock(&dir_file, &self.dir, Self::lock_file_name())?;
        Ok((dir_file, lock_file))
    }

    fn read_slot_in(
        &self,
        dir_fd: &File,
        index: u8,
    ) -> Result<(bool, Option<ChecksummedSlot>), SecretStoreError> {
        let name = Self::slot_name(index);
        let Some(mut file) = open_nofollow_read_in(dir_fd, &self.dir, name)? else {
            return Ok((false, None));
        };
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(io_err)?;
        if bytes.is_empty() {
            return Ok((true, None));
        }
        match serde_json::from_slice::<ChecksummedSlot>(&bytes) {
            Ok(slot) if slot.verify() => Ok((true, Some(slot))),
            _ => Ok((true, None)),
        }
    }

    fn load_latest_locked(
        &self,
        dir_fd: &File,
    ) -> Result<(u64, BTreeMap<String, String>), SecretStoreError> {
        let (raw0, s0) = self.read_slot_in(dir_fd, 0)?;
        let (raw1, s1) = self.read_slot_in(dir_fd, 1)?;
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
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let (dir_fd, _flock) = self.open_dir_locked()?;
        let (_, entries) = self.load_latest_locked(&dir_fd)?;
        Ok(entries.get(target_name).cloned())
    }

    pub fn write(&self, target_name: &str, value: Option<&str>) -> Result<(), SecretStoreError> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let (dir_fd, _flock) = self.open_dir_locked()?;
        let (seq, mut entries) = self.load_latest_locked(&dir_fd)?;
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
        let slot_name = Self::slot_name(slot_index);
        refuse_symlink_in(&dir_fd, &self.dir, slot_name)?;
        let bytes = serde_json::to_vec(&slot).map_err(|e| SecretStoreError::Io {
            message: e.to_string(),
        })?;
        let tmp_seq = self.next_tmp.fetch_add(1, Ordering::Relaxed);
        write_atomic_private_in(&dir_fd, &self.dir, slot_name, &bytes, tmp_seq)?;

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
        append_private_synced_in(&dir_fd, &self.dir, Self::journal_name(), line.as_bytes())?;
        sync_dir_fd(&dir_fd)?;
        Ok(())
    }

    pub fn read_journal(&self) -> Result<Vec<FallbackJournalEvent>, SecretStoreError> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let (dir_fd, _flock) = self.open_dir_locked()?;
        let Some(mut file) = open_nofollow_read_in(&dir_fd, &self.dir, Self::journal_name())?
        else {
            return Ok(vec![]);
        };
        let mut text = String::new();
        file.read_to_string(&mut text).map_err(io_err)?;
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

/// Complete desktop `secret.keep` store implementing LLP 1172.009 E5.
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

fn ensure_private_dir(dir: &Path) -> Result<(), SecretStoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        match fs::symlink_metadata(dir) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(SecretStoreError::SymlinkRefused {
                    path: dir.to_path_buf(),
                });
            }
            Ok(meta) if !meta.is_dir() => {
                return Err(SecretStoreError::Io {
                    message: format!("{} is not a directory", dir.display()),
                });
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut builder = fs::DirBuilder::new();
                builder.recursive(true).mode(0o700);
                builder.create(dir).map_err(io_err)?;
            }
            Err(e) => return Err(io_err(e)),
        }
        let dir_fd = open_private_dir_fd(dir)?;
        rustix::fs::fchmod(
            &dir_fd,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR | rustix::fs::Mode::XUSR,
        )
        .map_err(|e| io_err(std::io::Error::from(e)))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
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
        Ok(())
    }
}

#[cfg(unix)]
fn open_private_dir_fd(dir: &Path) -> Result<File, SecretStoreError> {
    use rustix::fs::{Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    match rustix::fs::open(dir, flags, Mode::empty()) {
        Ok(fd) => Ok(File::from(fd)),
        Err(rustix::io::Errno::LOOP | rustix::io::Errno::NOTDIR) => {
            if fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
                Err(SecretStoreError::SymlinkRefused {
                    path: dir.to_path_buf(),
                })
            } else {
                Err(SecretStoreError::Io {
                    message: format!("{} is not a directory", dir.display()),
                })
            }
        }
        Err(e) => Err(io_err(std::io::Error::from(e))),
    }
}

#[cfg(not(unix))]
fn open_private_dir_fd(dir: &Path) -> Result<File, SecretStoreError> {
    refuse_symlink(dir)?;
    File::open(dir).map_err(io_err)
}

#[cfg(unix)]
fn open_dir_lock(dir_fd: &File, dir: &Path, name: &str) -> Result<File, SecretStoreError> {
    use rustix::fs::{flock, FlockOperation, Mode, OFlags};
    let flags = OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mode = Mode::RUSR | Mode::WUSR;
    let file = match rustix::fs::openat(dir_fd, name, flags, mode) {
        Ok(fd) => File::from(fd),
        Err(rustix::io::Errno::LOOP) => {
            return Err(SecretStoreError::SymlinkRefused {
                path: dir.join(name),
            });
        }
        Err(e) => return Err(io_err(std::io::Error::from(e))),
    };
    let meta = file.metadata().map_err(io_err)?;
    if !meta.is_file() {
        return Err(SecretStoreError::Io {
            message: format!("{} is not a regular file", dir.join(name).display()),
        });
    }
    rustix::fs::fchmod(&file, mode).map_err(|e| io_err(std::io::Error::from(e)))?;
    flock(&file, FlockOperation::LockExclusive).map_err(|e| io_err(std::io::Error::from(e)))?;
    Ok(file)
}

#[cfg(not(unix))]
fn open_dir_lock(_dir_fd: &File, dir: &Path, name: &str) -> Result<File, SecretStoreError> {
    let path = dir.join(name);
    refuse_symlink(&path)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(io_err)?;
    file.lock().map_err(io_err)?;
    Ok(file)
}

#[cfg(unix)]
fn refuse_symlink_in(dir_fd: &File, dir: &Path, name: &str) -> Result<(), SecretStoreError> {
    use rustix::fs::{AtFlags, FileType};
    match rustix::fs::statat(dir_fd, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::Symlink => {
            Err(SecretStoreError::SymlinkRefused {
                path: dir.join(name),
            })
        }
        Ok(_) | Err(rustix::io::Errno::NOENT) => Ok(()),
        Err(e) => Err(io_err(std::io::Error::from(e))),
    }
}

#[cfg(not(unix))]
fn refuse_symlink_in(_dir_fd: &File, dir: &Path, name: &str) -> Result<(), SecretStoreError> {
    refuse_symlink(&dir.join(name))
}

#[cfg(not(unix))]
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

#[cfg(unix)]
fn open_nofollow_read_in(
    dir_fd: &File,
    dir: &Path,
    name: &str,
) -> Result<Option<File>, SecretStoreError> {
    use rustix::fs::{Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    match rustix::fs::openat(dir_fd, name, flags, Mode::empty()) {
        Ok(fd) => {
            let file = File::from(fd);
            if !file.metadata().map_err(io_err)?.is_file() {
                return Err(SecretStoreError::Io {
                    message: format!("{} is not a regular file", dir.join(name).display()),
                });
            }
            Ok(Some(file))
        }
        Err(rustix::io::Errno::NOENT) => Ok(None),
        Err(rustix::io::Errno::LOOP) => Err(SecretStoreError::SymlinkRefused {
            path: dir.join(name),
        }),
        Err(e) => Err(io_err(std::io::Error::from(e))),
    }
}

#[cfg(not(unix))]
fn open_nofollow_read_in(
    _dir_fd: &File,
    dir: &Path,
    name: &str,
) -> Result<Option<File>, SecretStoreError> {
    let path = dir.join(name);
    refuse_symlink(&path)?;
    match OpenOptions::new().read(true).open(&path) {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_err(e)),
    }
}

#[cfg(unix)]
fn write_atomic_private_in(
    dir_fd: &File,
    dir: &Path,
    name: &str,
    bytes: &[u8],
    seq: u64,
) -> Result<(), SecretStoreError> {
    use rustix::fs::{AtFlags, Mode, OFlags};
    let mode = Mode::RUSR | Mode::WUSR;
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let pid = std::process::id();
    let mut opened = None;
    for attempt in 0..64u32 {
        let tmp_name = format!(".{name}.{pid}.{seq}.{attempt}.tmp");
        match rustix::fs::openat(dir_fd, &tmp_name, flags, mode) {
            Ok(fd) => {
                opened = Some((tmp_name, File::from(fd)));
                break;
            }
            Err(rustix::io::Errno::EXIST) => continue,
            Err(e) => return Err(io_err(std::io::Error::from(e))),
        }
    }
    let (tmp_name, mut file) = opened.ok_or_else(|| SecretStoreError::Io {
        message: "unable to allocate unique temporary slot file".into(),
    })?;
    let write_res = (|| -> Result<(), SecretStoreError> {
        rustix::fs::fchmod(&file, mode).map_err(|e| io_err(std::io::Error::from(e)))?;
        file.write_all(bytes).map_err(io_err)?;
        file.sync_all().map_err(io_err)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = rustix::fs::unlinkat(dir_fd, &tmp_name, AtFlags::empty());
        return Err(err);
    }
    drop(file);
    refuse_symlink_in(dir_fd, dir, name)?;
    if let Err(err) = rustix::fs::renameat(dir_fd, &tmp_name, dir_fd, name) {
        let _ = rustix::fs::unlinkat(dir_fd, &tmp_name, AtFlags::empty());
        return Err(io_err(std::io::Error::from(err)));
    }
    Ok(())
}

#[cfg(not(unix))]
fn write_atomic_private_in(
    _dir_fd: &File,
    dir: &Path,
    name: &str,
    bytes: &[u8],
    seq: u64,
) -> Result<(), SecretStoreError> {
    let pid = std::process::id();
    let tmp_path = dir.join(format!(".{name}.{pid}.{seq}.tmp"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(io_err)?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&tmp_path);
        return Err(io_err(err));
    }
    drop(file);
    let dest = dir.join(name);
    refuse_symlink(&dest)?;
    if let Err(err) = fs::rename(&tmp_path, &dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(io_err(err));
    }
    Ok(())
}

#[cfg(unix)]
fn append_private_synced_in(
    dir_fd: &File,
    dir: &Path,
    name: &str,
    bytes: &[u8],
) -> Result<(), SecretStoreError> {
    use rustix::fs::{Mode, OFlags};
    let mode = Mode::RUSR | Mode::WUSR;
    let flags =
        OFlags::WRONLY | OFlags::APPEND | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut file = match rustix::fs::openat(dir_fd, name, flags, mode) {
        Ok(fd) => File::from(fd),
        Err(rustix::io::Errno::LOOP) => {
            return Err(SecretStoreError::SymlinkRefused {
                path: dir.join(name),
            });
        }
        Err(e) => return Err(io_err(std::io::Error::from(e))),
    };
    if !file.metadata().map_err(io_err)?.is_file() {
        return Err(SecretStoreError::Io {
            message: format!("{} is not a regular file", dir.join(name).display()),
        });
    }
    rustix::fs::fchmod(&file, mode).map_err(|e| io_err(std::io::Error::from(e)))?;
    file.write_all(bytes).map_err(io_err)?;
    file.sync_all().map_err(io_err)?;
    Ok(())
}

#[cfg(not(unix))]
fn append_private_synced_in(
    _dir_fd: &File,
    dir: &Path,
    name: &str,
    bytes: &[u8],
) -> Result<(), SecretStoreError> {
    let path = dir.join(name);
    refuse_symlink(&path)?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(io_err)?;
    file.write_all(bytes).map_err(io_err)?;
    file.sync_all().map_err(io_err)?;
    Ok(())
}

fn sync_dir_fd(dir_fd: &File) -> Result<(), SecretStoreError> {
    #[cfg(unix)]
    {
        dir_fd.sync_all().map_err(io_err)?;
    }
    #[cfg(not(unix))]
    {
        let _ = dir_fd;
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

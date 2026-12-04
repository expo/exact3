//! Atomic `TrustState`, release slot, and synchronous crash-marker persistence
//! for app OTA delivery (LLP 1192 D4.2, LLP 1193 D1.5, LLP 1210.007 D1).
use crate::{DeliveryError, Result};
#[cfg(not(target_arch = "wasm32"))]
use exact_trust::sha256_hex;
use exact_trust::TrustState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
#[cfg(not(target_arch = "wasm32"))]
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

/// Post-first-pixel stability window before an activated release is promoted to
/// `last_known_good` (30 seconds per LLP 1193 D1.5).
pub const DEFAULT_HEALTH_WINDOW_SECS: u64 = 30;
/// Number of consecutive non-OS/non-user exits within the health window that
/// triggers automatic demotion and rollback.
pub const DEMOTION_CRASH_THRESHOLD: u8 = 2;

/// Process exit classification used to distinguish app crashes from benign OS
/// Jetsam kills or explicit user swipe-kills (LLP 1193 D1.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitReason {
    Clean,
    Panic,
    Signal,
    UncleanPreviousBoot,
    OsJetsam,
    UserSwipeKill,
}

impl ExitReason {
    /// Returns true when this exit counts toward two-exit demotion.
    pub const fn counts_as_crash(self) -> bool {
        matches!(self, Self::Panic | Self::Signal | Self::UncleanPreviousBoot)
    }
}

/// Immutable identifier and verified metadata for an installed or staged app release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseSlot {
    pub sequence: u64,
    pub root_version: u64,
    pub channel: String,
    pub commit: String,
    pub manifest_sha256: String,
    pub manifest_bytes: u64,
}

/// Synchronous crash-marker persisted on disk while a newly activated release is
/// inside its post-first-pixel health window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrashMarker {
    pub manifest_sha256: String,
    pub sequence: u64,
    pub boot_id: u64,
    pub activated_at: u64,
    pub first_pixel_at: Option<u64>,
    pub consecutive_crashes: u8,
    pub armed: bool,
}

/// Persisted OTA delivery state kept beside `TrustState` in the app-private
/// update partition / App Group.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeliverySlots {
    pub active: Option<ReleaseSlot>,
    pub previous_good: Option<ReleaseSlot>,
    pub staged: Option<ReleaseSlot>,
    pub demoted_manifests: BTreeSet<String>,
}

/// Storage backend for atomic `TrustState`, slot, and crash-marker persistence.
pub trait TrustStore {
    fn load_trust_state(&self) -> Result<Option<TrustState>>;
    fn save_trust_state(&mut self, state: &TrustState) -> Result<()>;

    fn load_slots(&self) -> Result<DeliverySlots>;
    fn save_slots(&mut self, slots: &DeliverySlots) -> Result<()>;

    fn load_crash_marker(&self) -> Result<Option<CrashMarker>>;
    fn save_crash_marker(&mut self, marker: Option<&CrashMarker>) -> Result<()>;

    fn save_staged_manifest(&mut self, manifest_sha256: &str, bytes: &[u8]) -> Result<()>;
    fn load_staged_manifest(&self, manifest_sha256: &str) -> Result<Option<Vec<u8>>>;
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredTrustState {
    domain: String,
    channel: String,
    root_version: u64,
    root_text: String,
    timestamp_seq_floor: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    timestamp_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    timestamp_floor_keys: Option<Vec<String>>,
    targets_seq_floor: u64,
    targets_sha256: String,
    time_floor: u64,
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hex_decode_32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (byte, pair) in out.iter_mut().zip(s.as_bytes().chunks_exact(2)) {
        if !pair
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
        {
            return None;
        }
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

pub(crate) fn encode_trust_state(state: &TrustState) -> Result<Vec<u8>> {
    let root_text = String::from_utf8(state.root_bytes.clone())
        .map_err(|_| DeliveryError::Storage("root envelope must be UTF-8".into()))?;
    let stored = StoredTrustState {
        domain: state.domain.clone(),
        channel: state.channel.clone(),
        root_version: state.root_version,
        root_text,
        timestamp_seq_floor: state.timestamp_seq_floor,
        timestamp_sha256: state.timestamp_sha256.map(|h| hex_encode(&h)),
        timestamp_floor_keys: state.timestamp_floor_keys.clone(),
        targets_seq_floor: state.targets_seq_floor,
        targets_sha256: hex_encode(&state.targets_sha256),
        time_floor: state.time_floor,
    };
    let mut bytes = serde_json::to_vec_pretty(&stored)
        .map_err(|e| DeliveryError::Storage(format!("serialize trust state: {e}")))?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub(crate) fn decode_trust_state(bytes: &[u8]) -> Result<TrustState> {
    let stored: StoredTrustState = serde_json::from_slice(bytes)
        .map_err(|e| DeliveryError::Storage(format!("parse trust state: {e}")))?;
    let timestamp_sha256 = match stored.timestamp_sha256.as_deref() {
        Some(hex) => Some(
            hex_decode_32(hex)
                .ok_or_else(|| DeliveryError::Storage("invalid timestamp_sha256 hex".into()))?,
        ),
        None => None,
    };
    let timestamp_floor_keys = match stored.timestamp_floor_keys {
        Some(keys) => {
            if keys.len() > exact_trust::MAX_ROLE_KEYS * 4
                || (stored.timestamp_seq_floor > 0 && keys.is_empty())
                || keys.iter().any(|k| hex_decode_32(k).is_none())
            {
                return Err(DeliveryError::Storage(
                    "invalid timestamp_floor_keys".into(),
                ));
            }
            Some(keys)
        }
        None => None,
    };
    let targets_sha256 = hex_decode_32(&stored.targets_sha256)
        .ok_or_else(|| DeliveryError::Storage("invalid targets_sha256 hex".into()))?;
    Ok(TrustState {
        domain: stored.domain,
        channel: stored.channel,
        root_version: stored.root_version,
        root_bytes: stored.root_text.into_bytes(),
        timestamp_seq_floor: stored.timestamp_seq_floor,
        timestamp_sha256,
        timestamp_floor_keys,
        targets_seq_floor: stored.targets_seq_floor,
        targets_sha256,
        time_floor: stored.time_floor,
    })
}

/// In-memory `TrustStore` usable on `wasm32` and in hostless unit/fault tests.
#[derive(Clone, Debug, Default)]
pub struct MemoryTrustStore {
    trust_bytes: Option<Vec<u8>>,
    slots: DeliverySlots,
    crash_marker: Option<CrashMarker>,
    manifests: std::collections::BTreeMap<String, Vec<u8>>,
}

impl TrustStore for MemoryTrustStore {
    fn load_trust_state(&self) -> Result<Option<TrustState>> {
        self.trust_bytes
            .as_deref()
            .map(decode_trust_state)
            .transpose()
    }

    fn save_trust_state(&mut self, state: &TrustState) -> Result<()> {
        self.trust_bytes = Some(encode_trust_state(state)?);
        Ok(())
    }

    fn load_slots(&self) -> Result<DeliverySlots> {
        Ok(self.slots.clone())
    }

    fn save_slots(&mut self, slots: &DeliverySlots) -> Result<()> {
        self.slots = slots.clone();
        Ok(())
    }

    fn load_crash_marker(&self) -> Result<Option<CrashMarker>> {
        Ok(self.crash_marker.clone())
    }

    fn save_crash_marker(&mut self, marker: Option<&CrashMarker>) -> Result<()> {
        self.crash_marker = marker.cloned();
        Ok(())
    }

    fn save_staged_manifest(&mut self, manifest_sha256: &str, bytes: &[u8]) -> Result<()> {
        self.manifests
            .insert(manifest_sha256.to_owned(), bytes.to_vec());
        Ok(())
    }

    fn load_staged_manifest(&self, manifest_sha256: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.manifests.get(manifest_sha256).cloned())
    }
}

/// Durable filesystem `TrustStore` backed by write + fsync + atomic rename +
/// parent directory fsync inside an app-private / App Group update partition.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug)]
pub struct FileTrustStore {
    root: PathBuf,
    counter: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileTrustStore {
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(root.join("staged"))
            .map_err(|e| DeliveryError::Storage(format!("create delivery dir: {e}")))?;
        Ok(Self { root, counter: 0 })
    }

    fn atomic_write(&mut self, rel: &str, bytes: &[u8]) -> Result<()> {
        let dest = self.root.join(rel);
        let parent = dest
            .parent()
            .ok_or_else(|| DeliveryError::Storage("missing parent directory".into()))?;
        fs::create_dir_all(parent)
            .map_err(|e| DeliveryError::Storage(format!("create parent dir: {e}")))?;
        self.counter = self.counter.wrapping_add(1);
        let tmp_name = format!(
            ".tmp-{}-{}-{}",
            std::process::id(),
            self.counter,
            &sha256_hex(bytes)[..12]
        );
        let tmp_path = parent.join(tmp_name);
        {
            let mut file = File::create(&tmp_path)
                .map_err(|e| DeliveryError::Storage(format!("create temp file: {e}")))?;
            file.write_all(bytes)
                .and_then(|()| file.sync_all())
                .map_err(|e| DeliveryError::Storage(format!("write/sync temp file: {e}")))?;
        }
        fs::rename(&tmp_path, &dest)
            .map_err(|e| DeliveryError::Storage(format!("atomic rename {rel}: {e}")))?;
        let dir = File::open(parent)
            .map_err(|e| DeliveryError::Storage(format!("open dir for sync: {e}")))?;
        dir.sync_all()
            .map_err(|e| DeliveryError::Storage(format!("sync dir for {rel}: {e}")))?;
        Ok(())
    }

    fn read_optional(&self, rel: &str, max_bytes: usize) -> Result<Option<Vec<u8>>> {
        let path = self.root.join(rel);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(DeliveryError::Storage(format!("stat {rel}: {err}"))),
        };
        if !meta.is_file() {
            return Err(DeliveryError::Storage(format!(
                "{rel} must be a regular file"
            )));
        }
        if meta.len() as usize > max_bytes {
            return Err(DeliveryError::Storage(format!("{rel} exceeds size limit")));
        }
        fs::read(&path)
            .map(Some)
            .map_err(|e| DeliveryError::Storage(format!("read {rel}: {e}")))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl TrustStore for FileTrustStore {
    fn load_trust_state(&self) -> Result<Option<TrustState>> {
        self.read_optional("trust-state.json", 32 * 1024)?
            .as_deref()
            .map(decode_trust_state)
            .transpose()
    }

    fn save_trust_state(&mut self, state: &TrustState) -> Result<()> {
        let bytes = encode_trust_state(state)?;
        self.atomic_write("trust-state.json", &bytes)
    }

    fn load_slots(&self) -> Result<DeliverySlots> {
        match self.read_optional("slots.json", 64 * 1024)? {
            Some(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| DeliveryError::Storage(format!("parse slots.json: {e}"))),
            None => Ok(DeliverySlots::default()),
        }
    }

    fn save_slots(&mut self, slots: &DeliverySlots) -> Result<()> {
        let mut bytes = serde_json::to_vec_pretty(slots)
            .map_err(|e| DeliveryError::Storage(format!("serialize slots.json: {e}")))?;
        bytes.push(b'\n');
        self.atomic_write("slots.json", &bytes)
    }

    fn load_crash_marker(&self) -> Result<Option<CrashMarker>> {
        match self.read_optional("crash-marker.json", 8 * 1024)? {
            Some(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| DeliveryError::Storage(format!("parse crash-marker.json: {e}"))),
            None => Ok(None),
        }
    }

    fn save_crash_marker(&mut self, marker: Option<&CrashMarker>) -> Result<()> {
        match marker {
            Some(marker) => {
                let mut bytes = serde_json::to_vec_pretty(marker).map_err(|e| {
                    DeliveryError::Storage(format!("serialize crash-marker.json: {e}"))
                })?;
                bytes.push(b'\n');
                self.atomic_write("crash-marker.json", &bytes)
            }
            None => {
                let path = self.root.join("crash-marker.json");
                match fs::remove_file(&path) {
                    Ok(()) => {
                        let dir = File::open(&self.root)
                            .map_err(|e| DeliveryError::Storage(format!("open dir: {e}")))?;
                        dir.sync_all()
                            .map_err(|e| DeliveryError::Storage(format!("sync dir: {e}")))
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(e) => Err(DeliveryError::Storage(format!("remove crash marker: {e}"))),
                }
            }
        }
    }

    fn save_staged_manifest(&mut self, manifest_sha256: &str, bytes: &[u8]) -> Result<()> {
        if hex_decode_32(manifest_sha256).is_none() {
            return Err(DeliveryError::InvalidDigest(
                "manifest_sha256 must be 64 lowercase hex digits".into(),
            ));
        }
        self.atomic_write(&format!("staged/{manifest_sha256}.manifest"), bytes)
    }

    fn load_staged_manifest(&self, manifest_sha256: &str) -> Result<Option<Vec<u8>>> {
        if hex_decode_32(manifest_sha256).is_none() {
            return Err(DeliveryError::InvalidDigest(
                "manifest_sha256 must be 64 lowercase hex digits".into(),
            ));
        }
        self.read_optional(
            &format!("staged/{manifest_sha256}.manifest"),
            16 * 1024 * 1024,
        )
    }
}

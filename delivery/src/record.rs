use crate::{ActiveRelease, BlobDigest, Error, ReleaseId, Result, Schema};
use exact_trust::{TrustState, MAX_ROLE_KEYS, ROOT_LIMIT, TARGETS_LIMIT, TIMESTAMP_LIMIT};
use same_file::Handle;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::SystemTime;
use tempfile::NamedTempFile;

pub(crate) const BOOT_BYTES: usize = 1024;
// A JSON byte array takes at most four bytes per byte, plus the surrounding fields.
pub(crate) const TRUST_BYTES: usize = 4 * ROOT_LIMIT + 4 * MAX_ROLE_KEYS * 67 + 1024;
const CHECKPOINT_BYTES: usize = 384;
pub(crate) const STAGE_BYTES: usize = 4 * (TIMESTAMP_LIMIT + TARGETS_LIMIT) + 1024;

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Release {
    #[serde(flatten, with = "CompactReleaseId")]
    pub id: ReleaseId,
    #[serde(rename = "s", with = "compact_schema")]
    pub schema: Schema,
    #[serde(rename = "e", with = "crate::digest_hex")]
    pub envelope_sha256: BlobDigest,
    #[serde(rename = "el")]
    pub envelope_bytes: u64,
    #[serde(rename = "ml")]
    pub manifest_bytes: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "ReleaseId")]
struct CompactReleaseId {
    #[serde(rename = "i")]
    sequence: u64,
    #[serde(rename = "d", with = "crate::digest_hex")]
    manifest_sha256: BlobDigest,
}

#[derive(Clone, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct BootRecord {
    #[serde(rename = "o", with = "crate::digest_hex")]
    pub owner: [u8; 32],
    #[serde(rename = "b", with = "crate::digest_hex")]
    pub binary: [u8; 32],
    #[serde(rename = "rv")]
    pub root_floor: u64,
    #[serde(rename = "tv")]
    pub targets_floor: u64,
    #[serde(rename = "tf")]
    pub bootstrap_time_floor: u64,
    #[serde(rename = "a")]
    pub active: Option<Release>,
    #[serde(rename = "h")]
    pub healthy: Option<Release>,
    #[serde(rename = "q")]
    pub quarantine: u64,
    #[serde(rename = "id")]
    pub last_boot_id: u64,
    #[serde(rename = "p")]
    pub pending: Option<crate::boot::Attempt>,
    #[serde(rename = "n")]
    pub abnormal: u8,
    #[serde(rename = "s")]
    pub stable: bool,
    #[serde(rename = "st")]
    pub installed_stage: u64,
    #[serde(rename = "epoch")]
    pub activation: u64,
    #[serde(default, rename = "fr", skip_serializing_if = "Option::is_none")]
    pub failed_recovery: Option<crate::BootId>,
}

impl BootRecord {
    pub fn selection(&self) -> ActiveRelease {
        self.active
            .map_or(ActiveRelease::Embedded, |r| ActiveRelease::Staged(r.id))
    }

    pub fn targets_floor(&self) -> u64 {
        self.targets_floor
            .max(self.active.map_or(0, |active| active.id.sequence))
    }

    pub(crate) fn same_recovery(&self, before: &Self) -> bool {
        self.activation == before.activation
            && self.active == before.active
            && self.healthy == before.healthy
            && self.stable == before.stable
    }

    pub fn next_activation(&mut self) -> Result<()> {
        self.activation = self.activation.checked_add(1).ok_or(Error::LaunchRecord)?;
        self.pending = None;
        self.abnormal = 0;
        self.failed_recovery = None;
        Ok(())
    }
}

mod compact_schema {
    use super::Schema;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(schema: &Schema, out: S) -> Result<S::Ok, S::Error> {
        (schema.min_read, schema.max_read, schema.writes).serialize(out)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<Schema, D::Error> {
        let (min_read, max_read, writes) = Deserialize::deserialize(input)?;
        Ok(Schema {
            min_read,
            max_read,
            writes,
        })
    }
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Stage {
    pub epoch: u64,
    pub id: ReleaseId,
    pub root_version: u64,
    pub manifest_bytes: u64,
    #[serde(with = "crate::digest_hex")]
    pub trust_sha256: BlobDigest,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct SignedStage {
    pub timestamp: Option<Vec<u8>>,
    pub targets: Vec<u8>,
}

#[derive(Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct TrustCheckpoint {
    #[serde(with = "crate::digest_hex")]
    pub owner: BlobDigest,
    #[serde(with = "crate::digest_hex")]
    pub digest: BlobDigest,
    pub root_version: u64,
    pub targets_floor: u64,
    pub time_floor: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "TrustState")]
pub(crate) struct Trust {
    domain: String,
    channel: String,
    root_version: u64,
    root_bytes: Vec<u8>,
    timestamp_seq_floor: u64,
    timestamp_sha256: Option<[u8; 32]>,
    timestamp_floor_keys: Option<Vec<String>>,
    targets_seq_floor: u64,
    targets_sha256: [u8; 32],
    time_floor: u64,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct TrustRecord(#[serde(with = "Trust")] pub TrustState);

// A fixed prefix holds the first element of a JSON pair; admission never reads the second.
pub(crate) fn write_checkpoint(path: &Path, header: &impl Serialize, body: &[u8]) -> Result<()> {
    let mut bytes = vec![b'['];
    serde_json::to_writer(&mut bytes, header)?;
    if bytes.len() >= CHECKPOINT_BYTES {
        return Err(crate::directory::invalid(
            "delivery checkpoint header is oversized",
        ));
    }
    bytes.resize(CHECKPOINT_BYTES - 1, b' ');
    bytes.push(b',');
    bytes.extend_from_slice(body);
    bytes.push(b']');
    write_bytes(path, &bytes)
}

// Quarantine entries hold a release id and a short host reason string.
pub(crate) const QUARANTINE_BYTES: usize = 4 * 1024;
pub(crate) fn read_quarantine<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    read_bounded(path, QUARANTINE_BYTES)
}

pub(crate) fn read_bounded<T: DeserializeOwned>(path: &Path, limit: usize) -> Result<Option<T>> {
    open(path)?
        .map(|mut file| read_bounded_file(&mut file, limit))
        .transpose()
}

// Checkpoints are published by rename. The open handle keeps the original file identity live.
pub(crate) struct Checkpoint {
    handle: Handle,
    length: u64,
    modified: SystemTime,
}

impl Checkpoint {
    pub fn read<T: DeserializeOwned>(path: &Path, limit: usize) -> Result<Option<(T, Self)>> {
        let Some(mut file) = open(path)? else {
            return Ok(None);
        };
        let metadata = file.metadata()?;
        let modified = metadata.modified()?;
        check_length(&file, limit)?;
        let mut bytes = [0; CHECKPOINT_BYTES];
        file.read_exact(&mut bytes)?;
        if bytes[0] != b'[' || bytes[CHECKPOINT_BYTES - 1] != b',' {
            return Err(Error::StaleTrust);
        }
        let value = serde_json::from_slice(&bytes[1..CHECKPOINT_BYTES - 1])?;
        let checkpoint = Self {
            handle: Handle::from_file(file)?,
            length: metadata.len(),
            modified,
        };
        Ok(Some((value, checkpoint)))
    }

    pub fn is_current(&self, path: &Path) -> Result<bool> {
        let Some(file) = open(path)? else {
            return Ok(false);
        };
        let metadata = file.metadata()?;
        Ok(metadata.len() == self.length
            && metadata.modified()? == self.modified
            && Handle::from_file(file)? == self.handle)
    }
}

fn check_length(file: &File, limit: usize) -> Result<usize> {
    let length = file.metadata()?.len();
    if length > limit as u64 {
        return Err(crate::directory::invalid(
            "delivery checkpoint is oversized; restore a valid record",
        ));
    }
    Ok(length as usize)
}

fn read_bounded_file<T: DeserializeOwned>(file: &mut File, limit: usize) -> Result<T> {
    let length = check_length(file, limit)?;
    let mut bytes = vec![0; length];
    file.read_exact(&mut bytes)?;
    if file.metadata()?.len() != length as u64 {
        return Err(crate::directory::invalid(
            "delivery checkpoint changed length during reading",
        ));
    }
    Ok(serde_json::from_slice(&bytes)?)
}

pub(crate) fn open(path: &Path) -> Result<Option<File>> {
    open_existing(path, false)
}

pub(crate) fn open_existing(path: &Path, write: bool) -> Result<Option<File>> {
    let mut options = OpenOptions::new();
    options.read(true).write(write);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    #[cfg(not(unix))]
    match path.symlink_metadata() {
        Ok(meta) if !meta.is_file() => {
            return Err(crate::directory::invalid("delivery file must be regular"));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    match options.open(path) {
        Ok(file) if file.metadata()?.is_file() => Ok(Some(file)),
        Ok(_) => {
            Err(io::Error::new(io::ErrorKind::InvalidData, "delivery file must be regular").into())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn read_boot(root: &Path, owner: [u8; 32]) -> Result<Option<BootRecord>> {
    let Some(mut file) = open(&root.join("record.json"))? else {
        return Ok(None);
    };
    let mut bytes = [0; BOOT_BYTES];
    if file.metadata()?.len() != BOOT_BYTES as u64 {
        return Err(Error::LaunchRecord);
    }
    file.read_exact(&mut bytes)?;
    let mut boot: BootRecord = serde_json::from_slice(&bytes)?;
    boot.targets_floor = boot.targets_floor();
    if boot.owner != owner {
        return Err(Error::StoreOwner);
    }
    Ok(Some(boot))
}

pub(crate) fn write(path: &Path, value: &impl Serialize) -> Result<()> {
    write_bytes(path, &serde_json::to_vec(value)?)
}

pub(crate) fn write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().expect("store file has a parent");
    let mut temp = NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    sync_dir(dir)
}

pub(crate) fn sync_dir(path: &Path) -> Result<()> {
    File::open(path)?.sync_all().map_err(Error::SyncDirectory)
}

pub(crate) struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        // Release the lease even if a concurrent fork temporarily inherited the descriptor.
        release(&self.0);
    }
}

pub(crate) fn transaction(root: &Path) -> Result<Lock> {
    let file = lock_file(&root.join("lock"))?;
    try_lock(file, false)?.ok_or_else(|| io::Error::from(io::ErrorKind::WouldBlock).into())
}

pub(crate) fn lock_file(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    Ok(file)
}

pub(crate) fn try_lock(file: File, shared: bool) -> Result<Option<Lock>> {
    Ok(take(&file, shared)?.then(|| Lock(file)))
}

/// Takes a whole-file advisory lock without waiting; `false` when another holder has it.
/// Unix hosts with `flock(2)` call it directly: `std`'s file locks report Unsupported on Android.
#[cfg(all(unix, not(target_os = "solaris")))]
fn take(file: &File, shared: bool) -> io::Result<bool> {
    use rustix::fs::FlockOperation::{NonBlockingLockExclusive, NonBlockingLockShared};
    let operation = if shared {
        NonBlockingLockShared
    } else {
        NonBlockingLockExclusive
    };
    match rustix::fs::flock(file, operation) {
        Ok(()) => Ok(true),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(all(unix, not(target_os = "solaris")))]
fn release(file: &File) {
    let _ = rustix::fs::flock(file, rustix::fs::FlockOperation::Unlock);
}

#[cfg(not(all(unix, not(target_os = "solaris"))))]
fn take(file: &File, shared: bool) -> io::Result<bool> {
    let result = if shared {
        file.try_lock_shared()
    } else {
        file.try_lock()
    };
    match result {
        Ok(()) => Ok(true),
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

#[cfg(not(all(unix, not(target_os = "solaris"))))]
fn release(file: &File) {
    let _ = file.unlock();
}

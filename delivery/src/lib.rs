//! Signed release verification and optional local delivery (LLP 1172.014).
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate self as exact_delivery;

use exact_trust::{sha256_bytes, TargetsMetadata, TrustError};
pub use exact_trust::{verify_release, verify_root_chain, VerifiedOutcome, VerifiedRoot};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};

mod evolution;
mod faults;
pub use evolution::{
    check_beta_ota_evolution, check_ga_ota_evolution, CollectionEvolutionEntry, EvolutionManifest,
    EvolutionRefusal, OtaEvolutionVerdict, RollbackEvent, RollbackReason, SafeModeRefusal,
    VersionRange,
};
pub use faults::{
    symbolicate, validate_telemetry_tag_key, FaultKind, FaultRecord, FaultSinkQueue,
    ReleaseIdentity, SymbolArchive, SymbolLocation, SymbolicatedFault, SymbolicationError,
    TelemetryRing, TelemetrySample,
};

#[cfg(not(target_arch = "wasm32"))]
mod boot;
#[cfg(not(target_arch = "wasm32"))]
mod directory;
#[cfg(not(target_arch = "wasm32"))]
mod record;
#[cfg(not(target_arch = "wasm32"))]
mod store;

#[cfg(not(target_arch = "wasm32"))]
pub use assets::{Asset, Generation};
#[cfg(not(target_arch = "wasm32"))]
pub use boot::{BootId, CrashMarker, Launch, PriorTermination, SuspendError, SuspendedLaunch};
#[cfg(not(target_arch = "wasm32"))]
pub use store::Delivery;
#[cfg(not(target_arch = "wasm32"))]
mod assets;

pub type BlobDigest = [u8; 32];
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug, Serialize)]
pub struct BinaryEnvelope {
    pub target: String,
    pub runtime_abi: u32,
    pub plan_format: u32,
    pub grants: BTreeSet<String>,
    pub linked_capabilities: BTreeSet<String>,
    pub min_schema_version: u32,
    pub embedded_bundle_id: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Schema {
    pub min_read: u32,
    pub max_read: u32,
    pub writes: u32,
}

impl Schema {
    pub fn reads(self, version: u32) -> bool {
        (self.min_read..=self.max_read).contains(&version)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Blob {
    pub sha256: BlobDigest,
    pub bytes: u64,
}

#[derive(Clone)]
pub struct EmbeddedBundle {
    pub directory: std::path::PathBuf,
    pub schema: Schema,
    pub assets: std::sync::Arc<dyn EmbeddedAssets>,
}

/// The immutable binary receipt supplies individual entries and a bulk view for maintenance.
pub trait EmbeddedAssets: Send + Sync {
    fn get(&self, name: &str) -> Option<Blob>;
    fn entries(&self) -> Box<dyn Iterator<Item = (&str, Blob)> + '_>;
}

impl EmbeddedAssets for BTreeMap<String, Blob> {
    fn get(&self, name: &str) -> Option<Blob> {
        BTreeMap::get(self, name).copied()
    }

    fn entries(&self) -> Box<dyn Iterator<Item = (&str, Blob)> + '_> {
        Box::new(self.iter().map(|(name, blob)| (name.as_str(), *blob)))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BundleManifest {
    pub target: String,
    pub runtime_abi: u32,
    pub plan_format: u32,
    pub grants: BTreeSet<String>,
    pub linked_capabilities: BTreeSet<String>,
    pub schema: Schema,
    pub assets: BTreeMap<String, Blob>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ReleaseId {
    pub sequence: u64,
    #[serde(with = "digest_hex")]
    pub manifest_sha256: BlobDigest,
}

mod digest_hex {
    use super::BlobDigest;
    use serde::{de::Error, Deserialize, Deserializer, Serializer};
    use std::fmt::Write as _;

    pub fn encode(digest: BlobDigest) -> String {
        let mut name = String::with_capacity(64);
        for byte in digest {
            write!(name, "{byte:02x}").expect("writing to a string");
        }
        name
    }

    pub fn serialize<S: Serializer>(
        digest: &BlobDigest,
        out: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        out.serialize_str(&encode(*digest))
    }

    pub fn decode(text: &str) -> Option<BlobDigest> {
        if text.len() != 64 || !text.is_ascii() {
            return None;
        }
        let mut digest = [0; 32];
        for (index, byte) in digest.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
        }
        Some(digest)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        input: D,
    ) -> std::result::Result<BlobDigest, D::Error> {
        decode(&String::deserialize(input)?)
            .ok_or_else(|| D::Error::custom("expected a hexadecimal SHA-256 digest"))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum ActiveRelease {
    Embedded,
    Staged(ReleaseId),
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct QuarantinedRelease {
    pub release: ReleaseId,
    pub reason: String,
}

pub struct SignedUpdate<'a> {
    pub now: Option<u64>,
    pub root_chain: &'a [&'a [u8]],
    pub timestamp: Option<&'a [u8]>,
    pub targets: &'a [u8],
    pub manifest: &'a [u8],
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("delivery I/O: {0}")]
    Io(#[from] io::Error),
    #[error("sync delivery directory; reopen the store to check the visible commit: {0}")]
    SyncDirectory(io::Error),
    #[error("delivery JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("update trust refused; check the signed metadata and clock: {0}")]
    Trust(TrustError),
    #[error("manifest length differs from signed targets; republish the exact manifest")]
    ManifestLength,
    #[error("manifest SHA-256 differs from signed targets; republish the exact manifest")]
    ManifestDigest,
    #[error("compatibility receipt differs from the verified manifest; restage the release")]
    CompatibilityReceipt,
    #[error("bundle {0} is outside the binary envelope; publish for this binary")]
    Envelope(String),
    #[error("asset path {0:?} must use nonempty relative slash-separated components")]
    AssetPath(String),
    #[error("conflicting sizes for one blob digest; correct the bundle receipt")]
    ConflictingBlobLength,
    #[error("blob length mismatch; download the declared blob again")]
    BlobLength,
    #[error("blob SHA-256 mismatch; download the declared blob again")]
    BlobDigest,
    #[error("release cannot migrate persisted state: {0}")]
    Schema(&'static str),
    #[error("release was quarantined; publish a corrected release at a new sequence")]
    Quarantined,
    #[error("release is no longer staged; discard its late completion")]
    StaleRelease,
    #[error("staging predates accepted trust metadata; refresh the signed head before activation")]
    StaleTrust,
    #[error("blob is outside this staging or embedded receipt")]
    UnexpectedBlob,
    #[error("release still has missing blobs; resume staging before activation")]
    MissingBlobs,
    #[error("delivery record has an invalid launch selection; restore a valid store")]
    LaunchRecord,
    #[error("delivery store belongs to a different application or update stream")]
    StoreOwner,
    #[error("initialized delivery store lost trust.json; restore its persisted trust state")]
    MissingTrust,
    #[error("boot attempt is stale; discard its late notification")]
    StaleBoot,
    #[error("boot transition is incompatible with the current boot stage")]
    BootStage,
    #[error("boot time is outside the interval for this transition; use the first-pixel monotonic clock")]
    BootTime,
    #[error("boot attempt identity exhausted")]
    BootIdExhausted,
    #[error("asset {0:?} is absent from the opened generation")]
    MissingAsset(String),
}

/// Verifies content after the caller has persisted the root and release results.
pub fn verify_head(
    verified: &VerifiedOutcome,
    manifest: &[u8],
    envelope: &BinaryEnvelope,
) -> Result<(ReleaseId, BundleManifest)> {
    verify_manifest(&verified.targets, manifest, envelope)
}

fn verify_manifest(
    targets: &TargetsMetadata,
    bytes: &[u8],
    envelope: &BinaryEnvelope,
) -> Result<(ReleaseId, BundleManifest)> {
    if u64::try_from(bytes.len()) != Ok(targets.manifest_bytes) {
        return Err(Error::ManifestLength);
    }
    let manifest = read_manifest(bytes, targets.manifest_sha256)?;
    if targets.target != envelope.target {
        return Err(Error::Envelope(format!(
            "signed target {:?}",
            targets.target
        )));
    }
    check_envelope(&manifest, envelope)?;
    blob_index(manifest.assets.entries())?;
    Ok((
        ReleaseId {
            sequence: targets.sequence,
            manifest_sha256: targets.manifest_sha256,
        },
        manifest,
    ))
}

fn read_manifest(bytes: &[u8], digest: BlobDigest) -> Result<BundleManifest> {
    if sha256_bytes(bytes) != digest {
        return Err(Error::ManifestDigest);
    }
    Ok(serde_json::from_slice(bytes)?)
}

fn check_envelope(manifest: &BundleManifest, envelope: &BinaryEnvelope) -> Result<()> {
    if manifest.target != envelope.target {
        return Err(Error::Envelope(format!(
            "manifest target {:?}",
            manifest.target
        )));
    }
    if manifest.runtime_abi != envelope.runtime_abi {
        return Err(Error::Envelope(format!(
            "runtime ABI {}",
            manifest.runtime_abi
        )));
    }
    if manifest.plan_format != envelope.plan_format {
        return Err(Error::Envelope(format!(
            "plan format {}",
            manifest.plan_format
        )));
    }
    if let Some(grant) = manifest.grants.difference(&envelope.grants).next() {
        return Err(Error::Envelope(format!("grant {grant}")));
    }
    if let Some(cap) = manifest
        .linked_capabilities
        .difference(&envelope.linked_capabilities)
        .next()
    {
        return Err(Error::Envelope(format!("capability {cap}")));
    }
    if !manifest.schema.reads(manifest.schema.writes)
        || manifest.schema.writes < envelope.min_schema_version
    {
        return Err(Error::Schema(
            "manifest must read its written version within the binary schema floor",
        ));
    }
    Ok(())
}

pub(crate) fn blob_index<'a>(
    assets: impl IntoIterator<Item = (&'a str, Blob)>,
) -> Result<BTreeMap<BlobDigest, Blob>> {
    let mut blobs = BTreeMap::new();
    for (name, blob) in assets {
        check_asset_path(name)?;
        if let Some(previous) = blobs.insert(blob.sha256, blob) {
            if previous != blob {
                return Err(Error::ConflictingBlobLength);
            }
        }
    }
    Ok(blobs)
}

fn check_asset_path(name: &str) -> Result<()> {
    if name.split('/').any(|part| matches!(part, "" | "." | ".."))
        || name.contains(['\\', ':'])
        || name.chars().any(char::is_control)
    {
        return Err(Error::AssetPath(name.into()));
    }
    Ok(())
}

/// Streams at most the declared length plus one byte from the input.
pub fn verify_blob(input: impl Read, expected: Blob) -> Result<()> {
    transfer_blob(input, expected, io::sink())
}

pub(crate) fn transfer_blob(
    mut input: impl Read,
    expected: Blob,
    mut output: impl Write,
) -> Result<()> {
    let mut hash = Sha256::new();
    let mut remaining = expected.bytes;
    let mut buffer = [0; 16 * 1024];
    while remaining > 0 {
        let chunk = remaining.min(buffer.len() as u64) as usize;
        let size = match input.read(&mut buffer[..chunk]) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if size == 0 {
            return Err(Error::BlobLength);
        }
        let bytes = &buffer[..size];
        hash.update(bytes);
        output.write_all(bytes)?;
        remaining -= size as u64;
    }
    match input.read_exact(&mut buffer[..1]) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {}
        Err(error) => return Err(error.into()),
        Ok(()) => return Err(Error::BlobLength),
    }
    if <[u8; 32]>::from(hash.finalize()) != expected.sha256 {
        return Err(Error::BlobDigest);
    }
    Ok(())
}

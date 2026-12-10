use exact_delivery::*;
use exact_trust::*;
use ring::signature::{Ed25519KeyPair, KeyPair};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

pub const NOW: u64 = 10_000;
pub const SCHEMA: u32 = 1;

pub struct Fixture {
    pub dir: TempDir,
    pub root: RootMetadata,
    pub key: Ed25519KeyPair,
    pub envelope: BinaryEnvelope,
    pub embedded: EmbeddedBundle,
}

pub struct Signed {
    pub targets: Vec<u8>,
    pub timestamp: Vec<u8>,
    pub manifest: Vec<u8>,
}

impl Signed {
    pub fn input(&self) -> SignedUpdate<'_> {
        SignedUpdate {
            now: Some(NOW),
            root_chain: &[],
            timestamp: Some(&self.timestamp),
            targets: &self.targets,
            manifest: &self.manifest,
        }
    }
}

impl Fixture {
    pub fn new() -> Self {
        let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let public_key = key.public_key().as_ref().try_into().unwrap();
        let role = RoleKeys {
            threshold: 1,
            keys: vec![PublicKeyEntry {
                key_id: key_id(&public_key),
                public_key,
            }],
        };
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("embedded");
        std::fs::create_dir(&bundle).unwrap();
        Self {
            dir,
            root: RootMetadata {
                domain: "test.app".into(),
                channel: "stable".into(),
                version: 1,
                issued_at: NOW - 10,
                expires_at: NOW + 100,
                freshness: FreshnessPolicy::Automated {
                    max_age_secs: DEFAULT_AUTOMATED_MAX_AGE,
                },
                max_targets_validity: DEFAULT_AUTOMATED_MAX_AGE,
                root: role.clone(),
                targets: role.clone(),
                timestamp: role,
            },
            key,
            envelope: BinaryEnvelope {
                target: "test-target".into(),
                runtime_abi: 2,
                plan_format: 3,
                grants: BTreeSet::from(["camera".into()]),
                linked_capabilities: BTreeSet::from(["scanner".into()]),
                min_schema_version: SCHEMA,
                embedded_bundle_id: "entry-zero".into(),
                plan_format_contract: None,
            },
            embedded: EmbeddedBundle {
                directory: bundle,
                schema: schema(),
                assets: std::sync::Arc::new(BTreeMap::new()),
            },
        }
    }

    pub fn sign(&self, payload: &str) -> Vec<u8> {
        let public_key = self.key.public_key().as_ref().try_into().unwrap();
        encode_envelope(
            payload,
            &[SignatureEntry {
                key_id: key_id(&public_key),
                signature: self
                    .key
                    .sign(payload.as_bytes())
                    .as_ref()
                    .try_into()
                    .unwrap(),
            }],
        )
        .into_bytes()
    }

    pub fn open(&self) -> Delivery {
        self.open_at(self.dir.path())
    }

    pub fn restart(&self, store: Delivery) -> Delivery {
        drop(store);
        self.open()
    }

    pub fn open_at(&self, path: &Path) -> Delivery {
        self.try_open_at(path).unwrap()
    }

    pub fn try_open_at(&self, path: &Path) -> exact_delivery::Result<Delivery> {
        Delivery::open(
            path,
            self.envelope.clone(),
            self.embedded.clone(),
            self.bootstrap(),
        )
    }

    pub fn bootstrap(&self) -> TrustState {
        TrustState {
            domain: self.root.domain.clone(),
            channel: self.root.channel.clone(),
            root_version: self.root.version,
            root_bytes: self.sign(&serialize_root(&self.root)),
            timestamp_seq_floor: 0,
            timestamp_sha256: None,
            timestamp_floor_keys: None,
            targets_seq_floor: 0,
            targets_sha256: [0; 32],
            time_floor: 0,
        }
    }

    pub fn manifest(&self, assets: &[(&str, &[u8])]) -> BundleManifest {
        BundleManifest {
            target: self.envelope.target.clone(),
            runtime_abi: self.envelope.runtime_abi,
            plan_format: self.envelope.plan_format,
            grants: self.envelope.grants.clone(),
            linked_capabilities: self.envelope.linked_capabilities.clone(),
            schema: schema(),
            assets: assets
                .iter()
                .map(|(name, data)| ((*name).into(), blob(data)))
                .collect(),
            plan_requirements: None,
        }
    }

    pub fn signed(&self, sequence: u64, manifest: &BundleManifest) -> Signed {
        self.signed_with(sequence, manifest, |_| {}, |_| {})
    }

    pub fn signed_with(
        &self,
        sequence: u64,
        manifest: &BundleManifest,
        targets_change: impl FnOnce(&mut TargetsMetadata),
        timestamp_change: impl FnOnce(&mut TimestampMetadata),
    ) -> Signed {
        let manifest = serde_json::to_vec(manifest).unwrap();
        let mut targets = TargetsMetadata {
            domain: self.root.domain.clone(),
            channel: self.root.channel.clone(),
            sequence,
            issued_at: NOW - 2,
            expires_at: NOW + 20,
            target: self.envelope.target.clone(),
            commit: format!("release-{sequence}"),
            manifest_sha256: sha256_bytes(&manifest),
            manifest_bytes: manifest.len().try_into().unwrap(),
            core_sha256: None,
            qualification_sha256: None,
        };
        targets_change(&mut targets);
        let targets = self.sign(&serialize_targets(&targets));
        let mut timestamp = TimestampMetadata {
            domain: self.root.domain.clone(),
            channel: self.root.channel.clone(),
            timestamp_seq: sequence,
            issued_at: NOW - 1,
            expires_at: NOW + 10,
            targets_sequence: sequence,
            targets_sha256: sha256_bytes(&targets),
        };
        timestamp_change(&mut timestamp);
        let timestamp = self.sign(&serialize_timestamp(&timestamp));
        Signed {
            targets,
            timestamp,
            manifest,
        }
    }

    pub fn install(
        &self,
        store: &mut Delivery,
        sequence: u64,
        assets: &[(&str, &[u8])],
    ) -> ReleaseId {
        let id = store
            .stage_update(
                self.signed(sequence, &self.manifest(assets)).input(),
                SCHEMA,
            )
            .unwrap();
        for missing in store.missing_blobs(id).unwrap() {
            let (_, data) = assets
                .iter()
                .find(|(_, data)| blob(data) == missing)
                .unwrap();
            store.stage_blob(id, missing.sha256, *data).unwrap();
        }
        store.activate_at(id, SCHEMA, || Some(NOW)).unwrap();
        id
    }

    /// Accepts the next root online, then restores the trust file it replaced.
    pub fn restore_trust_before_an_online_root(&self, store: &mut Delivery, sequence: u64) {
        let previous = self.trust();
        let mut root = self.root.clone();
        root.version += 1;
        let rotated = self.sign(&serialize_root(&root));
        let chain = [rotated.as_slice()];
        let signed = self.signed(sequence, &self.manifest(&[]));
        let mut input = signed.input();
        input.root_chain = &chain;
        store.stage_update(input, SCHEMA).unwrap();
        std::fs::write(self.dir.path().join("trust.json"), previous).unwrap();
    }

    pub fn trust(&self) -> Vec<u8> {
        std::fs::read(self.dir.path().join("trust.json")).unwrap()
    }

    pub fn record(&self) -> Vec<u8> {
        std::fs::read(self.dir.path().join("record.json")).unwrap()
    }

    pub fn blob_path(&self, data: &[u8]) -> PathBuf {
        self.dir.path().join("blobs").join(sha256_hex(data))
    }
}

pub fn schema() -> Schema {
    Schema {
        min_read: SCHEMA,
        max_read: SCHEMA,
        writes: SCHEMA,
    }
}

pub fn blob(data: &[u8]) -> Blob {
    Blob {
        sha256: sha256_bytes(data),
        bytes: data.len().try_into().unwrap(),
    }
}

pub fn boot(store: &mut Delivery, id: ReleaseId) -> BootId {
    let launch = store.begin_launch(SCHEMA).unwrap();
    assert_eq!(launch.active, ActiveRelease::Staged(id));
    launch.boot_id.unwrap()
}

pub fn assert_only_targets_floor_changed(before: &[u8], after: &[u8], floor: u64) {
    let mut before: serde_json::Value = serde_json::from_slice(before).unwrap();
    let after: serde_json::Value = serde_json::from_slice(after).unwrap();
    before["tv"] = floor.into();
    assert_eq!(after, before);
}

pub struct CallbackReader<F> {
    pub action: Option<F>,
    pub bytes: &'static [u8],
}

impl<F: FnOnce()> Read for CallbackReader<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(action) = self.action.take() {
            action();
        }
        self.bytes.read(buf)
    }
}

/// Takes a nonblocking whole-file exclusive lock using the store's own locking primitive
/// (`flock(2)` on Unix hosts that provide it, `std` elsewhere), distinguishing `WouldBlock`
/// (`false`) from unexpected errors (which panic instead of masquerading as contention).
#[cfg(all(unix, not(target_os = "solaris")))]
pub fn try_lock_exclusive(file: &std::fs::File) -> bool {
    match rustix::fs::flock(file, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => true,
        Err(rustix::io::Errno::WOULDBLOCK) => false,
        Err(error) => panic!("unexpected flock error: {error}"),
    }
}

#[cfg(not(all(unix, not(target_os = "solaris"))))]
pub fn try_lock_exclusive(file: &std::fs::File) -> bool {
    match file.try_lock() {
        Ok(()) => true,
        Err(std::fs::TryLockError::WouldBlock) => false,
        Err(std::fs::TryLockError::Error(error)) => panic!("unexpected lock error: {error}"),
    }
}

/// Opens `path` and holds an exclusive lock on it until the returned file is dropped.
pub fn hold_exclusive(path: &Path) -> std::fs::File {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    assert!(
        try_lock_exclusive(&file),
        "expected uncontested exclusive lock on {}",
        path.display()
    );
    file
}

/// Whether `path` can be exclusively locked right now (i.e. no store lease/pin holds it).
pub fn exclusive_unlocked(path: &Path) -> bool {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    try_lock_exclusive(&file)
}

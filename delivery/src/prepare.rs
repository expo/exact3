//! Compare one proposed update to one recovery snapshot (LLP 1209.002.000 D3).
use crate::directory::Directory;
use crate::host::{SignedUpdateMetadata, METADATA_JSON_LIMIT};
use crate::{
    blob_index, check_beta_ota_evolution, check_envelope, encode_hex, record, transfer_blob,
    verify_blob, verify_head, Blob, BundleManifest, DeliveryBootstrap, Error, EvolutionManifest,
    ReleaseId, Result, Schema,
};
use exact_trust::{sha256_bytes, verify_update, RingEd25519Verifier, TrustError, TrustState};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(unix)]
mod sets;
#[cfg(unix)]
pub use sets::{release_set, SetReceipt};

pub struct Comparison {
    pub target: String,
    pub recovery: ReleaseId,
    pub release: Option<ReleaseId>,
    pub bootstrap_sha256: String,
    pub manifest_sha256: String,
    pub manifest_bytes: u64,
    pub comparison: String,
    pub files: Vec<(PathBuf, Blob)>,
}

fn bounded(file: File) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(METADATA_JSON_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > METADATA_JSON_LIMIT {
        return Err(Error::OversizedMetadata {
            bytes: bytes.len(),
            limit: METADATA_JSON_LIMIT,
        });
    }
    Ok(bytes)
}

fn input(path: &Path) -> Result<Vec<u8>> {
    bounded(record::open(path)?.ok_or_else(|| Error::MissingAsset(path.display().to_string()))?)
}

fn blobs(path: &Path) -> Result<Directory> {
    Directory::open(path.parent().unwrap_or(Path::new(".")))?
        .child("blobs")?
        .ok_or_else(|| Error::MissingAsset("blobs".into()))
}

fn open(dir: &Directory, name: &str) -> Result<File> {
    dir.open_file(name, false)?
        .ok_or_else(|| Error::MissingAsset(name.into()))
}

fn evolution(dir: &Directory, m: &BundleManifest) -> Result<EvolutionManifest> {
    let blob = m
        .assets
        .get("evolution.json")
        .ok_or_else(|| Error::MissingAsset("evolution.json".into()))?;
    let bytes = bounded(open(dir, &encode_hex(blob.sha256))?)?;
    verify_blob(&bytes[..], *blob)?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn authenticate(
    state: &TrustState,
    metadata: &SignedUpdateMetadata,
    at: u64,
) -> Result<exact_trust::VerifiedOutcome> {
    let roots: Vec<_> = metadata.root_chain.iter().map(String::as_bytes).collect();
    verify_update(
        state,
        Some(at),
        &roots,
        metadata.timestamp.as_deref().map(str::as_bytes),
        metadata.targets.as_bytes(),
        &RingEd25519Verifier,
        Default::default(),
    )
    .map_err(|e| Error::Trust(e.error))
}

// A recovery snapshot can outlive its short-lived timestamp. Authenticate it only
// as historical evidence. A candidate always has to pass with the current clock.
fn historical(
    state: &TrustState,
    meta: &SignedUpdateMetadata,
    now: u64,
) -> Result<exact_trust::VerifiedOutcome> {
    let issued = match &meta.timestamp {
        Some(ts) => {
            exact_trust::parse_timestamp(ts.as_bytes())
                .map_err(Error::Trust)?
                .1
                .issued_at
        }
        None => {
            exact_trust::parse_targets(meta.targets.as_bytes())
                .map_err(Error::Trust)?
                .1
                .issued_at
        }
    };
    if issued > now {
        return Err(Error::Schema("recovery snapshot is dated in the future"));
    }
    authenticate(state, meta, issued)
}

fn content(
    dir: &Directory,
    manifest: &BundleManifest,
    dest: Option<&Path>,
) -> Result<Vec<(PathBuf, Blob)>> {
    let mut files = Vec::new();
    for blob in
        blob_index(manifest.assets.iter().map(|(name, b)| (name.as_str(), *b)))?.into_values()
    {
        let name = encode_hex(blob.sha256);
        let reader = open(dir, &name)?;
        if let Some(root) = dest {
            let path = PathBuf::from("blobs").join(&name);
            let mut file = File::create_new(root.join(&path))?;
            transfer_blob(reader, blob, &mut file)?;
            file.sync_all()?;
            files.push((path, blob));
        } else {
            verify_blob(reader, blob)?;
        }
    }
    Ok(files)
}

fn check_advance(
    id: ReleaseId,
    prior: &SignedUpdateMetadata,
    verified: &exact_trust::VerifiedOutcome,
    release: ReleaseId,
    metadata: &SignedUpdateMetadata,
    now: u64,
) -> Result<()> {
    if release.sequence <= id.sequence {
        return Err(Error::Schema("candidate must follow the recovery sequence"));
    }
    if !metadata.root_chain.starts_with(&prior.root_chain) {
        return Err(Error::Envelope(
            "candidate root history differs from recovery".into(),
        ));
    }
    let mut next = metadata.clone();
    next.root_chain.drain(..prior.root_chain.len());
    authenticate(&verified.next_state, &next, now)?;
    Ok(())
}

fn check_data(
    v: u32,
    old: &BundleManifest,
    new: &BundleManifest,
    old_state: &EvolutionManifest,
    new_state: &EvolutionManifest,
) -> Result<()> {
    if !new.schema.reads(v)
        || !old.schema.reads(v)
        || !old.schema.reads(new.schema.writes)
        || !new.schema.reads(old.schema.writes)
    {
        return Err(Error::Schema(
            "candidate and recovery must read each other's writes and the embedded schema",
        ));
    }
    check_beta_ota_evolution(old_state, new_state)
        .and_then(|_| check_beta_ota_evolution(new_state, old_state))
        .map_err(|e| Error::Envelope(format!("incompatible persisted state: {e:?}")))?;
    Ok(())
}

fn clock() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|t| t.as_secs())
        .map_err(|_| Error::Trust(TrustError::ClockUnavailable))
}

/// With no destination, the candidate is an unsigned bundle manifest. Staging
/// accepts a signed head and the digest of the earlier comparison.
pub fn compare(
    bootstrap: &Path,
    recovery: &Path,
    candidate: &Path,
    stage: Option<(&str, PathBuf)>,
) -> Result<Comparison> {
    let now = clock()?;
    let raw = input(bootstrap)?;
    let (app, _) = DeliveryBootstrap::parse_for_launch(&raw)?;
    if !matches!(app.target.as_str(), "ios-arm64" | "android-arm64") {
        return Err(Error::Envelope(format!(
            "unsupported mobile target {}",
            app.target
        )));
    }
    let v = app.schema_version;
    let config = app.into_host_config(
        PathBuf::new(),
        PathBuf::new(),
        Schema {
            min_read: v,
            max_read: v,
            writes: v,
        },
        Default::default(),
    );
    let state = config.bootstrap.into_trust_state();
    let prior: SignedUpdateMetadata = serde_json::from_slice(&input(recovery)?)?;
    let verified = historical(&state, &prior, now)?;
    let (id, old) = verify_head(&verified, prior.manifest.as_bytes(), &config.envelope)?;
    let source = blobs(recovery)?;
    content(&source, &old, None)?;
    let old_state = evolution(&source, &old)?;

    let bytes = input(candidate)?;
    let signed = stage
        .as_ref()
        .map(|_| serde_json::from_slice::<SignedUpdateMetadata>(&bytes))
        .transpose()?;
    let manifest_bytes = signed
        .as_ref()
        .map_or(&bytes[..], |m| m.manifest.as_bytes());
    let (release, new) = if let Some(metadata) = &signed {
        let current = authenticate(&state, metadata, now)?;
        let (release, manifest) = verify_head(&current, manifest_bytes, &config.envelope)?;
        check_advance(id, &prior, &verified, release, metadata, now)?;
        (Some(release), manifest)
    } else {
        let m: BundleManifest = serde_json::from_slice(manifest_bytes)?;
        check_envelope(&m, &config.envelope)?;
        (None, m)
    };
    let src = blobs(candidate)?;
    let new_state = evolution(&src, &new)?;
    check_data(v, &old, &new, &old_state, &new_state)?;

    let base = sha256_bytes(&raw);
    let digest = sha256_bytes(manifest_bytes);
    let comparison = encode_hex(sha256_bytes(
        &[
            &base[..],
            &id.sequence.to_be_bytes(),
            &id.manifest_sha256,
            &digest,
        ]
        .concat(),
    ));
    let mut files = vec![];
    if let Some((expected, out)) = stage {
        if expected != comparison {
            return Err(Error::CompatibilityReceipt);
        }
        let parent = out
            .parent()
            .ok_or_else(|| io::Error::other("use a new staging directory"))?;
        let temp = tempfile::tempdir_in(parent)?;
        fs::create_dir(temp.path().join("blobs"))?;
        files = content(&src, &new, Some(temp.path()))?;
        record::sync_dir(&temp.path().join("blobs"))?;
        record::write_bytes(&temp.path().join("candidate.json"), &bytes)?;
        authenticate(&state, signed.as_ref().unwrap(), clock()?)?;
        // create_dir reserves this exact destination even against a second writer.
        fs::create_dir(&out)?;
        if let Err(e) = fs::rename(temp.path().join("blobs"), out.join("blobs")) {
            let _ = fs::remove_dir(&out);
            return Err(e.into());
        }
        if let Err(e) = fs::rename(
            temp.path().join("candidate.json"),
            out.join("candidate.json"),
        ) {
            let _ = fs::rename(out.join("blobs"), temp.path().join("blobs"));
            let _ = fs::remove_dir(&out);
            return Err(e.into());
        }
        files.push((
            PathBuf::from("candidate.json"),
            Blob {
                sha256: sha256_bytes(&bytes),
                bytes: bytes.len() as u64,
            },
        ));
        for (path, _) in &mut files {
            *path = out.join(&*path);
        }
    } else {
        content(&src, &new, None)?;
    }
    Ok(Comparison {
        target: app.target,
        recovery: id,
        release,
        bootstrap_sha256: encode_hex(base),
        manifest_sha256: encode_hex(digest),
        manifest_bytes: manifest_bytes.len() as u64,
        comparison,
        files,
    })
}

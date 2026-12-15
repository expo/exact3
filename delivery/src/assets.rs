use crate::directory::Directory;
use crate::{
    blob_index, check_asset_path, record, transfer_blob, Blob, BlobDigest, BundleManifest,
    EmbeddedAssets, Error, Result,
};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) use crate::digest_hex::encode as hex;

pub(crate) const PIN: &str = "pin";

pub(crate) fn release(root: &Path, digest: BlobDigest) -> Result<Option<Directory>> {
    let Some(releases) = Directory::open(root)?.child("releases")? else {
        return Ok(None);
    };
    releases.child(hex(digest))
}

pub(crate) fn open_blob(root: &Path, digest: BlobDigest) -> Result<Option<File>> {
    let Some(blobs) = Directory::open(root)?.child("blobs")? else {
        return Ok(None);
    };
    blobs.open_file(hex(digest), false)
}

pub(crate) struct Transfer {
    _lease: record::Lock,
    parent: Directory,
    name: String,
    pub dir: Directory,
}

impl Transfer {
    pub fn new(root: &Path) -> Result<Self> {
        let _lock = record::transaction(root)?;
        let parent = Directory::open(root)?.ensure("tmp")?;
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos());
        for attempt in 0..64 {
            let name = format!("{}-{nonce}-{attempt}", std::process::id());
            match parent.create(&name) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                result => result?,
            }
            let dir = parent.child(&name)?.ok_or(Error::StaleRelease)?;
            let file = dir.create_file(PIN)?;
            let lease = record::try_lock(file, false)?.ok_or(Error::StaleRelease)?;
            return Ok(Self {
                _lease: lease,
                parent,
                name,
                dir,
            });
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "delivery transfer names are busy",
        )
        .into())
    }

    pub fn parent(&self) -> &Directory {
        &self.parent
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        let _ = self.dir.clear();
        let _ = self.parent.remove_empty(self.name.as_ref());
    }
}

pub(crate) fn prepare_release(
    root: &Path,
    manifest: &BundleManifest,
    signed_manifest: &[u8],
    envelope: &[u8],
) -> Result<Transfer> {
    let transfer = Transfer::new(root)?;
    let dir = transfer.dir.ensure("release")?;
    write_new(&dir, PIN, &(signed_manifest.len() as u64).to_le_bytes())?;
    write_new(&dir, "manifest.json", signed_manifest)?;
    write_new(&dir, "envelope.json", envelope)?;
    for (digest, blob) in blob_index(manifest.assets.entries())? {
        write_new(&dir, &hex(digest), &blob.bytes.to_le_bytes())?;
    }
    dir.sync()?;
    Ok(transfer)
}

pub(crate) fn write_new(dir: &Directory, name: &str, bytes: &[u8]) -> Result<()> {
    let mut file = dir.create_file(name)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

pub(crate) fn prepare_blob(root: &Path, blob: Blob, input: impl Read) -> Result<Transfer> {
    let temp = Transfer::new(root)?;
    let mut file = temp.dir.create_file("blob")?;
    transfer_blob(input, blob, &mut file)?;
    file.sync_all()?;
    Ok(temp)
}

pub(crate) fn publish_blob(root: &Path, blob: Blob, temp: &Transfer) -> Result<()> {
    let root = Directory::open(root)?;
    let blobs = root.ensure("blobs")?;
    temp.dir.rename("blob", &blobs, hex(blob.sha256))?;
    blobs.sync()?;
    root.sync()
}

pub(crate) fn read_receipt(dir: &Directory, name: &str, blob: Blob) -> Result<Vec<u8>> {
    let file = dir.open_file(name, false)?.ok_or(Error::StaleRelease)?;
    snapshot(file, blob)
}

fn snapshot(mut file: File, blob: Blob) -> Result<Vec<u8>> {
    if file.metadata()?.len() != blob.bytes {
        return Err(Error::BlobLength);
    }
    let len = usize::try_from(blob.bytes).map_err(|_| Error::BlobLength)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).map_err(io::Error::other)?;
    bytes.resize(len, 0);
    if let Err(error) = file.read_exact(&mut bytes) {
        return if error.kind() == io::ErrorKind::UnexpectedEof {
            Err(Error::BlobLength)
        } else {
            Err(error.into())
        };
    }
    match file.read_exact(&mut [0]) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {}
        Err(error) => return Err(error.into()),
        Ok(()) => return Err(Error::BlobLength),
    }
    if exact_trust::sha256_bytes(&bytes) != blob.sha256 {
        return Err(Error::BlobDigest);
    }
    Ok(bytes)
}

pub(crate) fn pin(release: &Directory) -> Result<record::Lock> {
    let file = release.open_file(PIN, false)?.ok_or(Error::StaleRelease)?;
    record::try_lock(file, true)?.ok_or(Error::StaleRelease)
}

pub(crate) fn recorded_length(dir: &Directory, name: &str) -> Result<Option<u64>> {
    let Some(mut file) = dir.open_file(name, false)? else {
        return Ok(None);
    };
    let mut bytes = [0; 8];
    if file.metadata()?.len() != bytes.len() as u64 {
        return Ok(None);
    }
    file.read_exact(&mut bytes)?;
    Ok(Some(u64::from_le_bytes(bytes)))
}

/// Keeps an installed generation reachable while assets are resolved on demand.
pub struct Generation {
    assets: Arc<dyn EmbeddedAssets>,
    source: Source,
}

enum Source {
    Embedded(PathBuf),
    Installed { root: PathBuf, _pin: record::Lock },
}

/// A reader with an independent cursor bounded by the verified byte length.
pub struct Asset {
    reader: Cursor<Vec<u8>>,
}

impl Generation {
    pub(crate) fn embedded(assets: Arc<dyn EmbeddedAssets>, directory: PathBuf) -> Self {
        Self {
            assets,
            source: Source::Embedded(directory),
        }
    }

    pub(crate) fn installed(
        root: &Path,
        assets: BTreeMap<String, Blob>,
        pin: record::Lock,
    ) -> Self {
        Self {
            assets: Arc::new(assets),
            source: Source::Installed {
                root: root.into(),
                _pin: pin,
            },
        }
    }

    pub(crate) fn live_contract(&self) -> Result<Vec<u8>> {
        let name = "evolution.json";
        let asset = self
            .assets
            .get(name)
            .ok_or_else(|| Error::MissingAsset(name.into()))?;
        if asset.bytes > crate::host::METADATA_JSON_LIMIT as u64 {
            return Err(Error::Schema("live evolution evidence is too large"));
        }
        let bytes = self.open_asset(name)?.reader.into_inner();
        let state: crate::EvolutionManifest = serde_json::from_slice(&bytes)?;
        crate::check_beta_ota_evolution(&state, &state)
            .map_err(|_| Error::Schema("invalid live evolution evidence"))?;
        Ok(bytes)
    }

    /// Returns the immutable bytes that passed verification.
    pub fn open_asset(&self, name: &str) -> Result<Asset> {
        let blob = self
            .assets
            .get(name)
            .ok_or_else(|| Error::MissingAsset(name.into()))?;
        let file = match &self.source {
            Source::Embedded(directory) => {
                check_asset_path(name)?;
                record::open(&directory.join(name))?
            }
            Source::Installed { root, .. } => open_blob(root, blob.sha256)?,
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "delivery asset file is missing"))?;
        Ok(Asset {
            reader: Cursor::new(snapshot(file, blob)?),
        })
    }
}

impl Read for Asset {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buf)
    }
}

impl Seek for Asset {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.reader.seek(position)
    }
}

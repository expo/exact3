use super::{hex, io, refuse, unpack, Component, Files, Manifest, Refusal, Result, Target, LIMIT};
use crate::local::{directory, open_confined, regular};
pub use exact_toolchain_api::{ReleaseReceipt, ReleaseTarget};
use rustix::fs::CWD;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const RECORD_LIMIT: u64 = 64 * 1024;
pub const QUALIFICATION_LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Deserialize)]
struct Archive {
    hash: String,
    archive_bytes: u64,
}

#[derive(Deserialize)]
pub struct CommitRecord {
    pub commit: String,
    tree: Option<String>,
    target: String,
    #[serde(flatten)]
    core: Archive,
    parts: BTreeMap<String, Archive>,
}

pub struct VerifiedArchive {
    pub hash: String,
    pub bytes: Vec<u8>,
    pub(crate) files: Files,
}

pub fn read(path: &Path, limit: u64, kind: &str, code: &'static str) -> Result<Vec<u8>> {
    read_at(CWD, path, limit, kind, code)
}

pub fn read_at(
    parent: impl rustix::fd::AsFd,
    path: &Path,
    limit: u64,
    kind: &str,
    code: &'static str,
) -> Result<Vec<u8>> {
    read_object(parent, path, limit, false, kind, code)
}

fn read_object(
    parent: impl rustix::fd::AsFd,
    path: &Path,
    limit: u64,
    exact: bool,
    kind: &str,
    code: &'static str,
) -> Result<Vec<u8>> {
    let reading = |e| refuse(code, format!("{kind}: {e}"));
    let (file, metadata) = if path.is_absolute() {
        regular(parent, path, code, code)?
    } else {
        open_confined(parent, path, code, code)?
    };
    let size = metadata.len();
    if exact && size != limit {
        return Err(refuse(
            "toolchain.archive-size",
            format!("restore the archive with the recorded size of {limit} bytes"),
        ));
    }
    if size > limit {
        return Err(refuse(
            code,
            format!("{kind} must be a regular file within {limit} bytes"),
        ));
    }
    let mut bytes = Vec::new();
    let mut reader = file.take(size);
    reader.read_to_end(&mut bytes).map_err(reading)?;
    if kind != "signing key" {
        observe("read", kind, bytes.len());
    }
    if bytes.len() as u64 != size || reader.get_ref().metadata().map_err(reading)?.len() != size {
        return Err(refuse(
            code,
            format!("{kind} changed; retry with a complete file"),
        ));
    }
    Ok(bytes)
}

pub fn observe(operation: &str, kind: &str, bytes: usize) {
    #[cfg(feature = "dev-authority")]
    {
        if std::env::var_os("EXACT_TOOLCHAIN_WORK_COUNTS").is_some() {
            eprintln!("toolchain-{operation} {kind} {bytes}");
        }
    }
    #[cfg(not(feature = "dev-authority"))]
    {
        let _ = (operation, kind, bytes);
    }
}

pub fn commit_path(commit: &str) -> Result<PathBuf> {
    if !hex(commit, 40) {
        return Err(refuse(
            "toolchain.commit-invalid",
            "use a 40-digit commit hash",
        ));
    }
    Ok(PathBuf::from(format!("{commit}.json")))
}

pub fn read_record(root: &File, path: &Path) -> Result<Vec<u8>> {
    let commits = directory(root, Path::new("commits"))?;
    read_at(
        &commits,
        path,
        RECORD_LIMIT,
        "record",
        "toolchain.record-invalid",
    )
}

pub fn blob_path(hash: &str) -> PathBuf {
    PathBuf::from(format!("{hash}.tar.gz"))
}

pub fn read_blob(root: &File, hash: &str, size: Option<u64>) -> Result<Vec<u8>> {
    if !hex(hash, 64) {
        return Err(refuse(
            "toolchain.hash-mismatch",
            "expected a lowercase SHA-256 hash",
        ));
    }
    read_object(
        root,
        &blob_path(hash),
        size.unwrap_or(LIMIT),
        size.is_some(),
        "archive",
        "toolchain.archive-unavailable",
    )
}

pub fn signature_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unix_time() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_secs())
        .map_err(|_| {
            refuse(
                "toolchain.clock-invalid",
                "set the system clock after the Unix epoch",
            )
        })
}

impl CommitRecord {
    pub fn parse(bytes: &[u8], commit: &str, target: Option<&str>) -> Result<Self> {
        let invalid = || {
            refuse(
                "toolchain.record-invalid",
                "repair the pack's commit, target or archive pins",
            )
        };
        let row: Self = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        if row.commit != commit
            || Target::parse(&row.target).is_err()
            || target.is_some_and(|target| row.target != target)
            || row
                .archives()
                .any(|(_, a)| !hex(&a.hash, 64) || !(1..=LIMIT).contains(&a.archive_bytes))
            || row
                .parts
                .keys()
                .any(|name| !["javascript", "browser"].contains(&name.as_str()))
        {
            return Err(invalid());
        }
        Ok(row)
    }

    pub fn core_hash(&self) -> &str {
        &self.core.hash
    }

    pub fn target(&self) -> &str {
        &self.target
    }

    pub fn tree(&self) -> Option<&str> {
        self.tree.as_deref()
    }

    fn archives(&self) -> impl Iterator<Item = (&str, &Archive)> {
        std::iter::once(("core", &self.core)).chain(
            self.parts
                .iter()
                .map(|(name, archive)| (name.as_str(), archive)),
        )
    }

    pub fn verify_archives(
        &self,
        mut fetch: impl FnMut(&str, u64) -> Result<Vec<u8>>,
        mut accept: impl FnMut(VerifiedArchive) -> Result<()>,
    ) -> Result<()> {
        for (name, archive) in self.archives() {
            let named =
                |e: Refusal| refuse(e.code, format!("{}.tar.gz: {}", archive.hash, e.reason));
            let bytes = fetch(&archive.hash, archive.archive_bytes).map_err(named)?;
            let (manifest, files) = unpack(&bytes, &archive.hash, &self.target).map_err(named)?;
            self.check_manifest(name, &manifest)?;
            accept(VerifiedArchive {
                hash: archive.hash.clone(),
                bytes,
                files,
            })?;
        }
        Ok(())
    }

    fn check_manifest(&self, name: &str, manifest: &Manifest) -> Result<()> {
        let component = match name {
            "core" => Component::Core,
            "javascript" => Component::Javascript,
            "browser" => Component::Browser,
            _ => unreachable!("commit record validates part names"),
        };
        if manifest.commit != self.commit
            || manifest.component != component
            || (component == Component::Core
                && (manifest.parts.len() != self.parts.len()
                    || self.parts.iter().any(|(name, archive)| {
                        !manifest.parts.get(name).is_some_and(|part| {
                            part.sha256 == archive.hash
                                && part.archive_bytes == archive.archive_bytes
                        })
                    })))
        {
            return Err(refuse(
                "toolchain.manifest-mismatch",
                format!("{name} disagrees with the commit record"),
            ));
        }
        Ok(())
    }
}

pub fn staged_file(
    directory: &Path,
    bytes: &[u8],
    mode: fs::Permissions,
) -> Result<tempfile::NamedTempFile> {
    let mut stage = tempfile::NamedTempFile::new_in(directory).map_err(io)?;
    stage.write_all(bytes).map_err(io)?;
    stage.as_file().set_permissions(mode).map_err(io)?;
    stage.as_file().sync_all().map_err(io)?;
    Ok(stage)
}

pub fn sync_after_replace(directory: &File, object: &str) -> Result<()> {
    directory.sync_all().map_err(|error| {
        refuse(
            "toolchain.durability-uncertain",
            format!("{object} was replaced but its directory could not be synced: {error}; inspect it before retrying"),
        )
    })
}

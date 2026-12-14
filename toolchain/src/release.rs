#[cfg(unix)]
use super::Files;
use super::{hex, io, refuse, unpack, Component, Manifest, Refusal, Result, Target, LIMIT};
use crate::local::{directory, open_confined, regular, CWD};
pub use exact_toolchain_api::{ReleaseHead, ReleaseReceipt};
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const HEAD_FILE: &str = "head.json";
pub const HEAD_LIMIT: u64 = 512;
pub const RECORD_LIMIT: u64 = 64 * 1024;
/// What the origin served is not a signed head of this form. No bytes of it choose another
/// refusal, and none asks for the app's receipt (LLP 1172.025.001).
const HEAD_SIGNATURE: &str = "repair the origin or use its signing key: the head's signature does not verify; the app's saved receipt stays as it is";
const HEAD_INVALID: &str = "repair the origin: its head is not a signed head of the current form; the app's saved receipt stays as it is";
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
    #[serde(default)]
    version: Option<String>,
    target: String,
    #[serde(flatten)]
    core: Archive,
    parts: BTreeMap<String, Archive>,
}

#[cfg_attr(windows, non_exhaustive)]
pub struct VerifiedArchive {
    pub hash: String,
    pub bytes: Vec<u8>,
    #[cfg(unix)]
    pub(crate) files: Files,
}

pub fn read(path: &Path, limit: u64, kind: &str, code: &'static str) -> Result<Vec<u8>> {
    read_at(CWD, path, limit, kind, code)
}

pub fn read_initial_root(path: &Path) -> Result<Vec<u8>> {
    let code = "toolchain.trust-refused";
    let kind = "initial trust root";
    let limit = exact_trust::ROOT_LIMIT as u64;
    #[cfg(unix)]
    if let Ok(relative) = path.strip_prefix("/") {
        let root = directory(CWD, Path::new("/"))?;
        return read_at(&root, relative, limit, kind, code);
    }
    read_at(
        CWD,
        path.strip_prefix(".").unwrap_or(path),
        limit,
        kind,
        code,
    )
}

pub fn read_at(
    parent: impl crate::local::Parent,
    path: &Path,
    limit: u64,
    kind: &str,
    code: &'static str,
) -> Result<Vec<u8>> {
    read_object(parent, path, limit, false, kind, code)
}

fn read_object(
    parent: impl crate::local::Parent,
    path: &Path,
    limit: u64,
    exact: bool,
    kind: &str,
    code: &'static str,
) -> Result<Vec<u8>> {
    let reading = |e| refuse(code, format!("{kind}: {e}"));
    let invalid = if kind == "head" {
        "toolchain.head-invalid"
    } else {
        code
    };
    let (file, metadata) = if path.is_absolute() {
        regular(parent, path, code, invalid)?
    } else {
        open_confined(parent, path, code, invalid)?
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
            invalid,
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
            invalid,
            format!("{kind} changed; retry with a complete file"),
        ));
    }
    Ok(bytes)
}

pub fn observe(operation: &str, kind: &str, bytes: usize) {
    if cfg!(debug_assertions) && std::env::var_os("EXACT_TOOLCHAIN_WORK_COUNTS").is_some() {
        eprintln!("toolchain-{operation} {kind} {bytes}");
    }
}

pub fn commit_path(commit: &str) -> Result<PathBuf> {
    commit_name(commit).map(PathBuf::from)
}

pub(crate) fn commit_name(commit: &str) -> Result<String> {
    if !hex(commit, 40) {
        return Err(refuse(
            "toolchain.commit-invalid",
            "use a 40-digit commit hash",
        ));
    }
    Ok(format!("{commit}.json"))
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
    blob_name(hash).into()
}

pub(crate) fn blob_name(hash: &str) -> String {
    format!("{hash}.tar.gz")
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

pub(crate) fn decode<const N: usize>(value: &str) -> Option<[u8; N]> {
    if !hex(value, N * 2) {
        return None;
    }
    let mut bytes = [0; N];
    for (byte, pair) in bytes.iter_mut().zip(value.as_bytes().chunks_exact(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(bytes)
}

pub fn trusted_key() -> Result<[u8; 32]> {
    let pin = option_env!("EXACT_TOOLCHAIN_PUBLIC_KEY_HEX").map(str::to_owned);
    #[cfg(debug_assertions)]
    let pin = pin.or_else(|| std::env::var("EXACT_TOOLCHAIN_DEV_PUBLIC_KEY_HEX").ok());
    pin.and_then(|pin| decode(&pin)).ok_or_else(|| {
        refuse(
            "toolchain.key-unavailable",
            "use a build with a pinned Ed25519 public key",
        )
    })
}

pub fn signed_message(head: &ReleaseHead) -> String {
    format!(
        "exact-toolchain-head-v2\n{}\n{}\n{}\n{}\n{}\n{}\n",
        head.sequence,
        head.signed_at,
        head.target,
        head.commit,
        head.record_sha256,
        head.core_sha256
    )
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

pub fn verify_head(bytes: &[u8], key: &[u8; 32]) -> Result<ReleaseHead> {
    observe("verify", "head", 1);
    let invalid = || refuse("toolchain.head-invalid", HEAD_INVALID);
    let head: ReleaseHead = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if head.sequence == 0
        || commit_path(&head.commit).is_err()
        || !hex(&head.record_sha256, 64)
        || !hex(&head.core_sha256, 64)
        || head.target.is_empty()
        || !head
            .target
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(invalid());
    }
    let bad_signature = || refuse("toolchain.head-signature", HEAD_SIGNATURE);
    let signature = decode::<64>(&head.signature).ok_or_else(bad_signature)?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(signed_message(&head).as_bytes(), &signature)
        .map_err(|_| bad_signature())?;
    if Target::parse(&head.target).is_err() {
        return Err(refuse(
            "toolchain.head-target",
            "use an origin whose signed head names a supported toolchain target",
        ));
    }
    Ok(head)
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
                .version
                .as_deref()
                .is_some_and(|v| !is_valid_semver_label(v))
            || row
                .archives()
                .any(|(_, a)| !hex(&a.hash, 64) || !(1..=LIMIT).contains(&a.archive_bytes))
            || row
                .parts
                .keys()
                .any(|name| !crate::ALLOWED_PARTS.contains(&name.as_str()))
        {
            return Err(invalid());
        }
        Ok(row)
    }

    pub fn core_hash(&self) -> &str {
        &self.core.hash
    }

    pub fn core_bytes(&self) -> u64 {
        self.core.archive_bytes
    }

    pub fn target(&self) -> &str {
        &self.target
    }

    pub fn tree(&self) -> Option<&str> {
        self.tree.as_deref()
    }

    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    pub fn parts_map(&self) -> BTreeMap<String, (String, u64)> {
        self.parts
            .iter()
            .map(|(k, v)| (k.clone(), (v.hash.clone(), v.archive_bytes)))
            .collect()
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
        fetch: impl FnMut(&str, u64) -> Result<Vec<u8>>,
        accept: impl FnMut(VerifiedArchive) -> Result<()>,
    ) -> Result<()> {
        self.verify_selected_archives(None, fetch, accept)
    }

    pub(crate) fn verify_selected_archives(
        &self,
        usage: Option<crate::Use>,
        mut fetch: impl FnMut(&str, u64) -> Result<Vec<u8>>,
        mut accept: impl FnMut(VerifiedArchive) -> Result<()>,
    ) -> Result<()> {
        for (name, archive) in self.archives() {
            if name != "core" && usage.is_some_and(|usage| !crate::parts_for(usage).contains(&name))
            {
                continue;
            }
            let named =
                |e: Refusal| refuse(e.code, format!("{}.tar.gz: {}", archive.hash, e.reason));
            let bytes = fetch(&archive.hash, archive.archive_bytes).map_err(named)?;
            let (manifest, files) = unpack(&bytes, &archive.hash, &self.target).map_err(named)?;
            self.check_manifest(name, &manifest)?;
            #[cfg(windows)]
            drop(files);
            accept(VerifiedArchive {
                hash: archive.hash.clone(),
                bytes,
                #[cfg(unix)]
                files,
            })?;
        }
        Ok(())
    }

    fn check_manifest(&self, name: &str, manifest: &Manifest) -> Result<()> {
        let component =
            Component::from_part_name(name).expect("commit record validates part names");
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

/// Strict ASCII SemVer validation (`major.minor.patch[-pre][+build]`, <= 64 bytes)
/// for optional release version labels recorded in `commits/<commit>.json` (LLP 1242 D5).
pub fn is_valid_semver_label(v: &str) -> bool {
    if v.is_empty() || v.len() > 64 || !v.is_ascii() {
        return false;
    }
    let (without_build, build) = match v.split_once('+') {
        Some((a, b)) => (a, Some(b)),
        None => (v, None),
    };
    let (core, pre) = match without_build.split_once('-') {
        Some((a, b)) => (a, Some(b)),
        None => (without_build, None),
    };
    let nums: Vec<&str> = core.split('.').collect();
    if nums.len() != 3 {
        return false;
    }
    if !nums.iter().all(|n| {
        !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
            && (n.len() == 1 || !n.starts_with('0'))
    }) {
        return false;
    }
    let valid_idents = |s: &str| {
        !s.is_empty()
            && s.split('.').all(|part| {
                !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
    };
    pre.is_none_or(valid_idents) && build.is_none_or(valid_idents)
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

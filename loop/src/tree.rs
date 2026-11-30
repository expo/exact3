//! The tracked and unignored files of a working tree, read for revision checks.
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub(crate) struct Input {
    bytes: std::sync::OnceLock<Result<Vec<u8>, String>>,
    root: PathBuf,
    oid: String,
    deadline: Option<Instant>,
    work: std::rc::Rc<crate::work::Work>,
    pub(crate) executable: bool,
    pub(crate) fingerprint: String,
    pub(crate) link: Option<(PathBuf, String)>,
}
impl Input {
    #[cfg(test)]
    pub(crate) fn fixture(name: &str, bytes: Result<Vec<u8>, String>) -> Self {
        Self {
            bytes: bytes.into(),
            root: PathBuf::new(),
            oid: String::new(),
            deadline: None,
            work: std::rc::Rc::default(),
            executable: false,
            fingerprint: digest([name.as_bytes()]),
            link: None,
        }
    }

    pub(crate) fn oid(&self) -> &str {
        &self.oid
    }
    pub(crate) fn visit(&self) {
        #[cfg(debug_assertions)]
        self.work.add(|c| c.revision_check_file_visits += 1);
    }
    pub(crate) fn bytes(&self) -> Result<&[u8], String> {
        if self.bytes.get().is_none() {
            prefetch(std::iter::once(self))?;
        }
        self.bytes.get().ok_or("blob batch omitted an input")?.as_deref().map_err(Clone::clone)
    }
}
// Read immutable objects in one bounded process, never working bytes under an old id.
pub(crate) fn prefetch<'a>(inputs: impl IntoIterator<Item = &'a Input>) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    let pending: Vec<_> = inputs
        .into_iter()
        .filter(|i| i.bytes.get().is_none() && seen.insert(&i.fingerprint))
        .collect();
    let Some(first) = pending.first() else { return Ok(()) };
    let temporary = tempfile::tempdir().map_err(|e| e.to_string())?;
    let (names, output) = (temporary.path().join("names"), temporary.path().join("blobs"));
    fs::write(&names, pending.iter().map(|i| format!("{}\n", i.oid)).collect::<String>())
        .map_err(|e| e.to_string())?;
    first.work.add(|c| c.git_subprocesses += 1);
    first.work.capture(
        &first.root,
        &[
            "sh",
            "-c",
            "exec git cat-file --batch < \"$1\" > \"$2\"",
            "gate-blobs",
            names.to_str().ok_or("non UTF-8 temporary path")?,
            output.to_str().ok_or("non UTF-8 temporary path")?,
        ],
        &[],
        first.deadline,
    )?;
    let bytes = fs::read(output).map_err(|e| e.to_string())?;
    let mut rest = bytes.as_slice();
    for input in pending {
        let end = rest.iter().position(|b| *b == b'\n').ok_or("truncated blob header")?;
        let header: Vec<_> = std::str::from_utf8(&rest[..end])
            .map_err(|e| e.to_string())?
            .split_whitespace()
            .collect();
        let length: usize = header
            .get(2)
            .ok_or("missing blob length")?
            .parse()
            .map_err(|_| "invalid blob length")?;
        if header.first().copied() != Some(input.oid.as_str())
            || header.get(1).copied() != Some("blob")
            || rest.len() < end + 2 + length
        {
            return Err("invalid blob batch response".into());
        }
        input
            .bytes
            .set(Ok(rest[end + 1..end + 1 + length].to_vec()))
            .map_err(|_| "duplicate blob response")?;
        input.work.add(|c| c.file_content_reads += 1);
        rest = &rest[end + 2 + length..];
    }
    Ok(())
}
pub(crate) type Inputs = BTreeMap<String, Input>;
pub(crate) type LinkTargets = BTreeMap<String, Result<String, String>>;

pub(crate) fn resolve_link(root: &Path, name: &str) -> Result<String, String> {
    let resolved =
        root.join(name).canonicalize().map_err(|e| format!("{name}: resolve source link: {e}"))?;
    let relative =
        resolved.strip_prefix(root).map_err(|_| format!("{name}: link escapes the repository"))?;
    relative.to_str().map(str::to_string).ok_or_else(|| format!("{name}: link target is not UTF-8"))
}

pub(crate) fn inventory(root: &Path, deadline: Option<Instant>) -> Result<Inputs, String> {
    let tree = crate::gate::tree_id(root, deadline)?.0;
    inventory_with(root, &tree, deadline, std::rc::Rc::default())
}
pub(crate) fn inventory_with(
    root: &Path,
    tree: &str,
    deadline: Option<Instant>,
    work: std::rc::Rc<crate::work::Work>,
) -> Result<Inputs, String> {
    let files = work.listing(root, tree, deadline)?;
    let mut inputs = BTreeMap::new();
    for entry in files.split('\0').filter(|s| !s.is_empty()) {
        let (header, name) = entry.split_once('\t').ok_or("invalid tree entry")?;
        let fields: Vec<_> = header.split_whitespace().collect();
        if fields.len() != 3 || fields[1] != "blob" {
            return Err(format!("{name}: gate inputs must be regular files; materialize the link or submodule before running the gate"));
        }
        let link = if fields[0] == "120000" {
            let target = fs::read_link(root.join(name)).map_err(|e| e.to_string())?;
            Some((target, resolve_link(root, name)?))
        } else {
            None
        };
        inputs.insert(
            name.to_string(),
            Input {
                bytes: std::sync::OnceLock::new(),
                root: root.to_path_buf(),
                oid: fields[2].to_string(),
                deadline,
                work: work.clone(),
                executable: fields[0] == "100755",
                fingerprint: digest([name.as_bytes(), header.as_bytes()]),
                link,
            },
        );
    }
    for (name, input) in &inputs {
        if let Some((_, relative)) = &input.link {
            if !inputs.contains_key(relative)
                && !inputs.keys().any(|p| p.starts_with(&format!("{relative}/")))
            {
                return Err(format!("{name}: link target is not a source input; track its target before running the gate"));
            }
        }
    }
    Ok(inputs)
}

// The index stores full stat fields even on Git builds that compare only seconds.
pub(crate) fn stat_changes(
    root: &Path,
    mut listing: &str,
    mut dirty: BTreeSet<String>,
) -> Result<BTreeSet<String>, String> {
    while !listing.is_empty() {
        let (name, tail) = listing.split_once('\0').ok_or("invalid index stat entry")?;
        let lines: Vec<_> = tail.splitn(6, '\n').collect();
        if lines.len() != 6 {
            return Err("invalid index stat fields".into());
        }
        listing = lines[5];
        let fields: Vec<u64> = lines[..5]
            .iter()
            .flat_map(|l| {
                l.split(|c: char| !c.is_ascii_digit())
                    .filter(|p| !p.is_empty())
                    .filter_map(|p| p.parse().ok())
            })
            .collect();
        #[cfg(unix)]
        let clean = fs::symlink_metadata(root.join(name)).is_ok_and(|m| {
            use std::os::unix::fs::MetadataExt;
            fields.len() == 10
                && fields[..9]
                    == [
                        m.ctime() as u64,
                        m.ctime_nsec() as u64,
                        m.mtime() as u64,
                        m.mtime_nsec() as u64,
                        m.dev() & 0xffff_ffff,
                        m.ino() & 0xffff_ffff,
                        m.uid() as u64,
                        m.gid() as u64,
                        m.len(),
                    ]
        });
        #[cfg(not(unix))]
        let clean = false;
        if clean {
            dirty.remove(name);
        } else {
            dirty.insert(name.to_string());
        }
    }
    Ok(dirty)
}

// Keep unchanged bytes and mtimes; Cargo's fingerprints invalidate only edited inputs.
pub(crate) fn sync_snapshot(inputs: &Inputs, source: &Path) -> Result<(), String> {
    fs::create_dir_all(source).map_err(|e| e.to_string())?;
    fn clean(directory: &Path, source: &Path, inputs: &Inputs) -> Result<(), String> {
        for entry in fs::read_dir(directory).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            let name = path.strip_prefix(source).unwrap().to_str().ok_or("non UTF-8 input")?;
            if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                if inputs.contains_key(name) {
                    fs::remove_dir_all(&path).map_err(|e| e.to_string())?;
                } else {
                    clean(&path, source, inputs)?;
                    if fs::read_dir(&path).map_err(|e| e.to_string())?.next().is_none() {
                        fs::remove_dir(&path).map_err(|e| e.to_string())?;
                    }
                }
            } else {
                let keep = inputs.get(name).is_some_and(|input| {
                    if let Some((target, _)) = &input.link {
                        fs::read_link(&path).ok().as_ref() == Some(target)
                    } else {
                        !entry.file_type().is_ok_and(|t| t.is_symlink())
                            && fs::read(&path)
                                .is_ok_and(|b| input.bytes().is_ok_and(|bytes| b == bytes))
                    }
                });
                if !keep {
                    fs::remove_file(&path).map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(())
    }
    clean(source, source, inputs)?;
    for (name, input) in inputs {
        let path = source.join(name);
        if fs::symlink_metadata(&path).is_err() {
            fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
            if let Some((target, _)) = &input.link {
                #[cfg(unix)]
                std::os::unix::fs::symlink(target, &path).map_err(|e| e.to_string())?;
            } else {
                fs::write(&path, input.bytes()?).map_err(|e| e.to_string())?;
            }
        }
        #[cfg(unix)]
        if input.link.is_none() {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(
                &path,
                fs::Permissions::from_mode(if input.executable { 0o755 } else { 0o644 }),
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub(crate) fn digest<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    format!("{:x}", hash.finalize())
}

pub(crate) fn content_key(inputs: &Inputs, names: &BTreeSet<String>, identity: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(identity.as_bytes());
    for name in names {
        if let Some(input) = inputs.get(name) {
            hash.update(input.fingerprint.as_bytes());
        } else {
            hash.update(digest([b"absent".as_slice(), name.as_bytes()]).as_bytes());
        }
    }
    format!("{:x}", hash.finalize())
}

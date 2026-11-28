//! Three instruments for native format 2: failed file operations through the public API,
//! structurally damaged images, and the cut model's directories and sector masks. Each
//! reports every violation of a run, grouped by law with its smallest reproduction, and
//! passes only when exactly the findings pinned in `findings.txt` occur.
use super::*;
use exact_store_api::{Bound, Operation};
use exact_store_faults::{NativeCut, NativeOp};
use exact_store_reader::{native_directory, read_native, Outcome};
use std::{
    collections::{BTreeMap, BTreeSet},
    os::unix::fs::MetadataExt,
};

mod errors_tests;
mod format_tests;
mod images_tests;
mod masks_tests;
mod medium_tests;
mod readers_tests;
pub use medium_tests::{Defect, Medium};

pub const PARTITION: u128 = 7;
pub type Image = BTreeMap<String, Vec<u8>>;

/// A partition's tree as files with their inodes, and directories.
pub struct Tree {
    pub root: PathBuf,
    pub files: Vec<(PathBuf, u64, Vec<u8>)>,
    pub folders: Vec<PathBuf>,
}
impl Tree {
    pub fn take(root: &Path) -> Self {
        let (mut files, mut folders) = (Vec::new(), Vec::new());
        let mut dirs = vec![root.to_owned()];
        while let Some(dir) = dirs.pop() {
            for e in fs::read_dir(&dir).unwrap() {
                let e = e.unwrap();
                if e.file_type().unwrap().is_dir() {
                    folders.push(e.path());
                    dirs.push(e.path());
                } else {
                    let ino = e.metadata().unwrap().ino();
                    files.push((e.path(), ino, fs::read(e.path()).unwrap()));
                }
            }
        }
        Self {
            root: root.to_owned(),
            files,
            folders,
        }
    }
    pub fn model(&self) -> NativeCut {
        let mut m = NativeCut::default();
        for folder in &self.folders {
            m.folder(folder.clone());
        }
        for (path, id, b) in &self.files {
            m.existing(path.clone(), *id, b.clone());
        }
        m
    }
    /// The tree as an image: names relative to the root, directories ending in `/`.
    pub fn image(&self) -> Image {
        let name = |p: &Path| {
            p.strip_prefix(&self.root)
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned()
        };
        let mut image: Image = self
            .files
            .iter()
            .map(|(p, _, b)| (name(p), b.clone()))
            .collect();
        image.extend(self.folders.iter().map(|p| (name(p) + "/", Vec::new())));
        image
    }
}

pub fn materialize(image: &Image) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for (name, b) in image {
        let path = root.path().join(name);
        if name.ends_with('/') {
            fs::create_dir_all(path).unwrap();
        } else {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b).unwrap();
        }
    }
    root
}

pub fn digest(image: &Image) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    image.hash(&mut h);
    h.finish()
}

pub type Rows = Vec<(Vec<u8>, Vec<u8>)>;

pub fn all_rows(h: &Handle) -> Result<Rows, Refusal> {
    let mut rows = Vec::new();
    let all = Range {
        lo: Bound::Unbounded,
        hi: Bound::Unbounded,
        limit: usize::MAX,
        reverse: false,
    };
    h.range(all, &mut |k, v| {
        rows.push((k.to_vec(), v.to_vec()));
        true
    })?;
    Ok(rows)
}

/// What the independent reader finds in an image of a partition directory.
pub fn reader(image: &Image) -> Result<(Rows, u64), String> {
    let selector = image.get("selector").ok_or("no selector")?;
    let dir = native_directory(PARTITION, selector).ok_or("invalid selector")? + "/";
    let files = image
        .iter()
        .filter(|(p, _)| !p.ends_with('/'))
        .filter_map(|(p, b)| Some((p.strip_prefix(&dir)?.to_owned(), b.clone())))
        .collect();
    match read_native(PARTITION, selector, &files) {
        Outcome::Store(s) => Ok((s.rows, s.last_commit)),
        other => Err(format!("{other:?}")),
    }
}

/// What the writer opens from a copy of an image, and the copy's tree after it closed.
pub fn writer(image: &Image, epoch: Epoch) -> (Result<Rows, String>, Image) {
    let (rows, after, _) = writer_then(image, epoch, None);
    (rows, after)
}
/// The key a writer that opened commits, to show the open returned a usable writer.
pub const PROBE: u8 = 250;
/// As `writer`, then a strict commit of `PROBE` on the opened handle, with its answer.
pub fn writer_then(
    image: &Image,
    epoch: Epoch,
    probe: Option<()>,
) -> (Result<Rows, String>, Image, Option<Result<(), Refusal>>) {
    let root = materialize(image);
    let host = NativeDirectory::new(PARTITION, Default::default());
    // An open below the recorded epoch is superseded; open as the current writer instead.
    let open = || match host.open(root.path(), epoch) {
        Err(Refusal::Superseded { recorded, .. }) => host.open(root.path(), recorded),
        other => other,
    };
    let mut committed = None;
    let rows = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(open)) {
        Ok(Ok(mut h)) => {
            let rows = all_rows(&h).map_err(|e| format!("range refused: {e:?}"));
            // The first slice checks what no read reaches: each run file's length, and the
            // headers of spares and emptied files.
            let slice = std::panic::AssertUnwindSafe(|| h.maintain());
            let rows = rows.and_then(|rows| match std::panic::catch_unwind(slice) {
                Ok(Ok(_)) => Ok(rows),
                Ok(Err(e)) => Err(format!("first slice refused: {e:?}")),
                Err(_) => Err("panicked".into()),
            });
            if probe.is_some() {
                committed = Some(h.commit(&put(&[PROBE], 20), Durability::Strict));
            }
            drop(h);
            rows
        }
        Ok(Err(e)) => Err(format!("{e:?}")),
        Err(_) => Err("panicked".into()),
    };
    (rows, Tree::take(root.path()).image(), committed)
}

/// A file's role in the partition, from its name.
pub fn role(root: &Path, path: &Path) -> &'static str {
    if path == root {
        return "partition";
    }
    if path == root.parent().unwrap_or(root) {
        return "parent";
    }
    let name = path.file_name().unwrap().to_str().unwrap();
    match name {
        "selector" => "selector",
        "selector.stage" => "selector-stage",
        "0" => "slots",
        "0.stage" => "slots-stage",
        _ if incarnation_name(name) => "incarnation",
        _ if name.starts_with('l') => "log",
        _ if name.starts_with('t') => "staged",
        _ if name.starts_with('r') => "run",
        _ => "other",
    }
}

/// Names each file operation by its kind and the role of what it touches, following
/// inodes through creation and renames.
#[derive(Default)]
pub struct Roles {
    inodes: BTreeMap<u64, PathBuf>,
}
impl Roles {
    /// Roles that already know the files of a tree.
    pub fn of(tree: &Tree) -> Self {
        Self {
            inodes: tree
                .files
                .iter()
                .map(|(p, id, _)| (*id, p.clone()))
                .collect(),
        }
    }
    pub fn class(&mut self, root: &Path, op: &NativeOp) -> String {
        let of = |id: &u64| {
            self.inodes
                .get(id)
                .map_or("unknown", |p| role(root, p))
                .to_owned()
        };
        match op {
            NativeOp::Create(id, p) => {
                self.inodes.insert(*id, p.clone());
                format!("create {}", role(root, p))
            }
            NativeOp::Write(id, at, _) => {
                let r = of(id);
                match (r.as_str(), *at < 3 * UNIT) {
                    ("slots", true) => "write root".into(),
                    ("slots", false) => "write head".into(),
                    _ => format!("write {r}"),
                }
            }
            NativeOp::Truncate(id, _) => format!("truncate {}", of(id)),
            NativeOp::Sync(id) => format!("sync {}", of(id)),
            NativeOp::Rename(id, _, to) => {
                self.inodes.insert(*id, to.clone());
                format!("rename {}", role(root, to))
            }
            NativeOp::Unlink(p) => format!("unlink {}", role(root, p)),
            NativeOp::Mkdir(p) => format!("mkdir {}", role(root, p)),
            NativeOp::Rmdir(p) => format!("rmdir {}", role(root, p)),
            NativeOp::Directory(p) => format!("dirsync {}", role(root, p)),
            NativeOp::Read(p) => format!("read {}", role(root, p)),
            NativeOp::Exists(p) => format!("exists {}", role(root, p)),
            NativeOp::Claim(p) => format!("claim {}", role(root, p)),
        }
    }
}

/// One violation: the instrument, the law, the group it counts in and its reproduction.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Violation {
    pub instrument: &'static str,
    pub law: &'static str,
    pub group: String,
    pub reproduction: String,
    pub detail: String,
}

/// Keeps the smallest reproduction of each instrument, law and group, in the order seen.
pub fn grouped(all: Vec<Violation>) -> Vec<Violation> {
    let mut out: Vec<(Violation, Vec<String>)> = Vec::new();
    for v in all {
        let same = |o: &&mut (Violation, Vec<String>)| {
            (o.0.instrument, o.0.law, &o.0.group) == (v.instrument, v.law, &v.group)
        };
        match out.iter_mut().find(same) {
            Some(o) => o.1.push(v.reproduction),
            None => out.push((v, Vec::new())),
        }
    }
    out.into_iter()
        .map(|(mut v, more)| {
            if !more.is_empty() {
                let mut seen: Vec<&String> = Vec::new();
                for r in &more {
                    if !seen.contains(&r) && seen.len() < 4 {
                        seen.push(r);
                    }
                }
                v.detail += &format!(" ({} more, as {seen:?})", more.len());
            }
            v
        })
        .collect()
}

/// A pinned finding: `instrument | law | group | reproduction | description`.
#[derive(Clone, Debug)]
pub struct Pinned {
    pub instrument: String,
    pub law: String,
    pub group: String,
    pub reproduction: String,
}
pub fn pinned(instrument: &str) -> Vec<Pinned> {
    include_str!("findings.txt")
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let f: Vec<_> = l.split(" | ").map(str::trim).collect();
            assert!(f.len() == 5, "a finding has five fields: {l}");
            Pinned {
                instrument: f[0].into(),
                law: f[1].into(),
                group: f[2].into(),
                reproduction: f[3].into(),
            }
        })
        .filter(|p| p.instrument == instrument)
        .collect()
}

/// Every difference between what occurred and what is pinned, in one list. With `whole`
/// false only pinned findings among the groups explored are expected.
pub fn compare(
    instrument: &str,
    found: &[Violation],
    explored: &dyn Fn(&Pinned) -> bool,
) -> Vec<String> {
    compare_with(&pinned(instrument), found, explored)
}
/// As `compare`, against the pins given.
pub fn compare_with(
    pins: &[Pinned],
    found: &[Violation],
    explored: &dyn Fn(&Pinned) -> bool,
) -> Vec<String> {
    let mut failures = Vec::new();
    for v in found {
        if !pins
            .iter()
            .any(|p| (p.law.as_str(), p.group.as_str()) == (v.law, v.group.as_str()))
        {
            failures.push(format!(
                "new finding: {} | {} | {} | {} | {}",
                v.instrument, v.law, v.group, v.reproduction, v.detail
            ));
        }
    }
    for p in pins.iter().filter(|p| explored(p)) {
        if !found
            .iter()
            .any(|v| (p.law.as_str(), p.group.as_str()) == (v.law, v.group.as_str()))
        {
            failures.push(format!(
                "{} | {} | {} no longer occurs: remove this finding",
                p.instrument, p.law, p.group
            ));
        }
    }
    failures
}

pub fn put(key: &[u8], size: usize) -> Batch {
    Batch::new([Operation::Put(key.to_vec(), value(key, size))]).unwrap()
}
pub fn value(key: &[u8], size: usize) -> Vec<u8> {
    vec![key[0]; size]
}

/// The comparison fails on a violation not pinned and on a pin that did not occur.
#[test]
fn a_pin_must_occur_and_every_occurrence_must_be_pinned() {
    let first = Pinned {
        instrument: "images".into(),
        law: "unstable".into(),
        group: "a pinned group".into(),
        reproduction: "a reproduction".into(),
    };
    let unpinned = Violation {
        instrument: "images",
        law: "panic",
        group: "no such group".into(),
        reproduction: "none".into(),
        detail: String::new(),
    };
    let pins = [first.clone()];
    let failures = compare_with(&pins, &[unpinned], &|p| p.group == first.group);
    assert_eq!(failures.len(), 2, "{failures:#?}");
    assert!(failures[0].starts_with("new finding: images | panic | no such group"));
    assert!(failures[1].ends_with("no longer occurs: remove this finding"));
}

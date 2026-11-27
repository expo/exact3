//! Native file contents and directory entries have separate barriers.
use super::{disk::Op, Crash, Image};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    rc::Rc,
};

#[derive(Clone, Debug)]
pub enum NativeOp {
    /// A new, empty file; its name is durable only after its directory's sync.
    Create(u64, PathBuf),
    Write(u64, usize, Vec<u8>),
    /// A new length, which can persist without an earlier write.
    Truncate(u64, usize),
    Sync(u64),
    Rename(u64, PathBuf, PathBuf),
    Unlink(PathBuf),
    /// A directory made or removed, durable only after its parent's sync.
    Mkdir(PathBuf),
    Rmdir(PathBuf),
    Directory(PathBuf),
    /// A read of a file's bytes or a directory's names, a test of a name, or the lease
    /// taken: none changes what a cut leaves, and each can fail.
    Read(PathBuf),
    Exists(PathBuf),
    Claim(PathBuf),
}

impl NativeOp {
    /// Whether the operation can change what a cut leaves.
    pub fn changes(&self) -> bool {
        !matches!(self, Self::Read(_) | Self::Exists(_) | Self::Claim(_))
    }
}

/// A directory's entry in `names`.
const FOLDER: u32 = u32::MAX;
const BOUND: usize = 256;
const SAMPLES: usize = 24;
const SECTOR: usize = 512;
const RANDOM_MASKS: usize = 8;

#[derive(Default)]
pub struct NativeCut {
    numbers: BTreeMap<u64, u32>,
    stable: Image,
    writes: Vec<(u32, Op)>,
    names: BTreeMap<PathBuf, u32>,
    pending: Vec<(PathBuf, Option<u32>)>,
    owner: Option<Rc<[u8]>>,
    masked: std::cell::Cell<usize>,
}

impl NativeCut {
    fn fresh(&mut self) -> u32 {
        let n = self.stable.len() as u32;
        self.stable.insert(n, Rc::default());
        n
    }
    fn number(&mut self, inode: u64) -> u32 {
        match self.numbers.get(&inode) {
            Some(&n) => n,
            None => {
                let n = self.fresh();
                self.numbers.insert(inode, n);
                n
            }
        }
    }
    pub fn existing(&mut self, name: PathBuf, inode: u64, b: Vec<u8>) {
        let n = self.number(inode);
        self.stable.insert(n, Rc::new(b));
        self.names.insert(name, n);
    }
    pub fn folder(&mut self, name: PathBuf) {
        self.names.insert(name, FOLDER);
    }
    /// A unit a write allocates may hold these bytes, at the same offset, until the write
    /// itself is stable: a previous owner's data under ext4 `data=writeback` or f2fs.
    pub fn previous_owner(&mut self, bytes: Vec<u8>) {
        self.owner = Some(bytes.into());
    }
    pub fn step(&mut self, op: &NativeOp) {
        match op {
            NativeOp::Create(id, path) => {
                // A reused inode number is a new file that does not carry its old bytes.
                let n = self.fresh();
                self.numbers.insert(*id, n);
                self.pending.push((path.clone(), Some(n)));
            }
            NativeOp::Write(id, at, b) => {
                let n = self.number(*id);
                self.writes.push((n, Op::Write(*at, b.clone().into())));
            }
            NativeOp::Truncate(id, len) => {
                let n = self.number(*id);
                self.writes.push((n, Op::Resize(*len)));
            }
            NativeOp::Sync(id) => {
                let n = self.number(*id);
                let data = Rc::make_mut(self.stable.get_mut(&n).unwrap());
                self.writes.retain(|(f, w)| {
                    if *f != n {
                        return true;
                    }
                    w.apply(data, &vec![b'1'; w.units()]);
                    false
                });
            }
            NativeOp::Rename(id, from, to) => {
                let n = self.number(*id);
                self.pending
                    .extend([(from.clone(), None), (to.clone(), Some(n))]);
            }
            NativeOp::Unlink(name) | NativeOp::Rmdir(name) => {
                self.pending.push((name.clone(), None))
            }
            NativeOp::Mkdir(name) => self.pending.push((name.clone(), Some(FOLDER))),
            NativeOp::Read(_) | NativeOp::Exists(_) | NativeOp::Claim(_) => {}
            NativeOp::Directory(dir) => self.pending.retain(|(path, n)| {
                if path.parent() != Some(dir) {
                    return true;
                }
                match n {
                    Some(n) => {
                        self.names.insert(path.clone(), *n);
                    }
                    None => {
                        self.names.remove(path);
                    }
                }
                false
            }),
        }
    }
    /// A sync that failed and dropped what it was given: the file's pending writes never
    /// reach the medium, though a later sync of the same file succeeds.
    pub fn lose(&mut self, inode: u64) {
        let n = self.number(inode);
        self.writes.retain(|(f, _)| *f != n);
    }
    /// Each pending write as the medium may hold it: whole, cut short inside a sector, or
    /// with its first sector old while the later ones landed.
    fn variants(&self) -> Vec<Vec<(u32, Op)>> {
        let mut out = vec![self.writes.clone()];
        for (i, (n, op)) in self.writes.iter().enumerate() {
            let Op::Write(at, b) = op else { continue };
            let after = (at / SECTOR + 1) * SECTOR - at;
            let parts = [
                (0, b.len() / 2),
                (0, b.len().saturating_sub(1)),
                (after, b.len()),
            ];
            for (from, to) in parts
                .into_iter()
                .filter(|(f, t)| f < t && (*f, *t) != (0, b.len()))
            {
                let mut ops = self.writes.clone();
                ops[i] = (*n, Op::Write(at + from, b[from..to].into()));
                out.push(ops);
            }
        }
        out
    }
    /// Before a successful sync, or after a failed one, any subset of pending writes and
    /// unsynced directory entries can have persisted. Each image names the files under
    /// `root` by their path from it, each present only while every directory above it is,
    /// and each present directory as its path followed by `/` with no bytes.
    pub fn images(&self, root: &Path, mut check: impl FnMut(BTreeMap<String, Vec<u8>>)) {
        let mut bases = vec![self.stable.clone()];
        if let Some(owner) = &self.owner {
            // A write's units are allocated, and the length recorded, before its data lands.
            let mut base = self.stable.clone();
            for (n, op) in &self.writes {
                let Op::Write(at, b) = op else { continue };
                let data = Rc::make_mut(base.get_mut(n).unwrap());
                let (start, end) = (data.len(), (at + b.len()).next_multiple_of(4096));
                if end > start {
                    data.extend((start..end).map(|i| owner.get(i).copied().unwrap_or(0)));
                }
            }
            bases.push(base);
        }
        let mut states = BTreeSet::new();
        for base in &bases {
            for ops in self.variants() {
                let crash = Crash {
                    base: base.clone(),
                    ops,
                };
                states.extend(crash.states(0x1172, BOUND, SAMPLES).images.into_keys());
            }
        }
        let mut names = BTreeSet::from([self.names.clone()]);
        for (path, value) in &self.pending {
            let mut new = Vec::new();
            for old in &names {
                let mut map = old.clone();
                match value {
                    Some(n) => {
                        map.insert(path.clone(), *n);
                    }
                    None => {
                        map.remove(path);
                    }
                }
                new.push(map);
            }
            names.extend(new);
        }
        for data in &states {
            for names in &names {
                check(self.project(root, data, names));
            }
        }
        // A unit written in place persists sector by sector: a cut inside the write leaves
        // the writes before it whole, the masked sectors of its first unit new and the rest
        // as they were, beside the names as last synced and with every pending name.
        let mut every = self.names.clone();
        for (path, value) in &self.pending {
            match value {
                Some(n) => every.insert(path.clone(), *n),
                None => every.remove(path),
            };
        }
        let mut masked = 0;
        for (i, (n, op)) in self.writes.iter().enumerate() {
            let Op::Write(at, b) = op else { continue };
            let sectors = b.len().min(4096).div_ceil(SECTOR);
            if at % 4096 != 0 || sectors < 2 {
                continue;
            }
            for base in &bases {
                let mut before = base.clone();
                for (m, w) in &self.writes[..i] {
                    w.apply(
                        Rc::make_mut(before.get_mut(m).unwrap()),
                        &vec![b'1'; w.units()],
                    );
                }
                for mask in masks(sectors) {
                    let mut image = before.clone();
                    let data = Rc::make_mut(image.get_mut(n).unwrap());
                    for s in (0..sectors).filter(|s| mask >> s & 1 == 1) {
                        let part = &b[s * SECTOR..((s + 1) * SECTOR).min(b.len())];
                        let from = at + s * SECTOR;
                        if data.len() < from + part.len() {
                            data.resize(from + part.len(), 0);
                        }
                        data[from..from + part.len()].copy_from_slice(part);
                    }
                    for names in [&self.names, &every] {
                        masked += 1;
                        check(self.project(root, &image, names));
                    }
                }
            }
        }
        self.masked.set(self.masked.get() + masked);
    }
    /// Images of sector masks `images` has produced so far.
    pub fn masked(&self) -> usize {
        self.masked.get()
    }
    fn project(
        &self,
        root: &Path,
        data: &Image,
        names: &BTreeMap<PathBuf, u32>,
    ) -> BTreeMap<String, Vec<u8>> {
        let tracked = |p: &Path| {
            self.names.get(p) == Some(&FOLDER) || self.pending.iter().any(|(q, _)| q == p)
        };
        let present = |p: &Path| {
            p.ancestors()
                .skip(1)
                .take_while(|a| *a != root)
                .all(|a| !tracked(a) || names.get(a) == Some(&FOLDER))
        };
        names
            .iter()
            .filter(|(p, _)| p.starts_with(root) && *p != root && present(p))
            .filter_map(|(path, n)| {
                let name = path.strip_prefix(root).ok()?.to_str()?.to_owned();
                if *n == FOLDER {
                    return Some((name + "/", Vec::new()));
                }
                Some((name, data.get(n)?.as_ref().clone()))
            })
            .collect()
    }
}

/// Which sectors of a unit's first `sectors` land: each alone, every prefix and suffix,
/// alternate sectors and seeded subsets, never none or all.
pub fn masks(sectors: usize) -> Vec<u32> {
    let all = (1u32 << sectors) - 1;
    let mut out = BTreeSet::new();
    for s in 0..sectors {
        out.extend([1 << s, (1 << s) - 1, all & !((1 << s) - 1)]);
    }
    out.extend([0x5555_5555 & all, 0xaaaa_aaaa & all]);
    let mut random = crate::Random(0x1172_0026);
    for _ in 0..RANDOM_MASKS {
        out.insert(random.below(all as usize + 1) as u32);
    }
    out.remove(&0);
    out.remove(&all);
    out.into_iter().collect()
}

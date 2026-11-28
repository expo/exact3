//! Explicit creation and lookup of a format 2 partition.
use super::*;
use crate::disk::{claim, file_error};
use exact_store_files::{FileLayer, Refusal as FileError};
use exact_store_web::native::runs::Layout;
use exact_store_web::native::{
    change_header, header_version, layout_slot_bytes, manifest_files, manifest_logs,
    manifest_shown, read_selector, read_slots, run_header, selector_bytes, Group, Ids, Selector,
    Slot, SELECTED, SLOTS, UNIT, VERSION,
};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    rc::Rc,
};
mod handles;
#[cfg(any(test, feature = "observe"))]
pub use handles::Seed as DescriptorSeed;
mod log;
mod names;
mod open;
mod retire;
mod volume;
mod witness;
use log::STEP;
use names::Names;
pub(crate) use open::Opened;
pub(crate) use volume::Volume;

fn damage(s: &str) -> Refusal {
    Refusal::CannotRecover(s.into())
}
fn missing(e: io::Error) -> Refusal {
    if e.kind() == io::ErrorKind::NotFound {
        damage("required native partition file is missing")
    } else {
        host_error(e)
    }
}
fn data_error(e: Refusal) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}
fn active_path(path: &Path, s: Selector) -> PathBuf {
    path.join(format!("{:032x}", s.store))
}
/// The first header that holds among format 1's two slots and format 2's four.
fn legacy_version(dir: &Path, names: &mut Names) -> Result<Option<u32>, Refusal> {
    for (n, slots) in [("0", SLOTS as u64), ("1", 1)] {
        names.read(&dir.join(n)).map_err(host_error)?;
        names::tally(&dir.join(n), names::Op::Open);
        let file = match File::open(dir.join(n)) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(host_error(e)),
        };
        for at in (0..slots).map(|i| i * UNIT as u64) {
            let mut b = [0; 16];
            let read = file.read_at(&mut b, at).map_err(host_error)?;
            names::tally(&dir.join(n), names::Op::Read(read));
            if let Some(v) = header_version(&b[..read]) {
                return Ok(Some(v.into()));
            }
        }
    }
    Ok(None)
}
fn incarnation_name(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
/// The host's names in a partition directory (LLP 1172.026.004.002.001 §6), by exact match:
/// the selector, its staging name, an incarnation name and the same with `.stage`.
pub(super) fn partition_name(s: &str) -> bool {
    s == "selector"
        || s == "selector.stage"
        || incarnation_name(s.strip_suffix(".stage").unwrap_or(s))
}
/// What format 1 checks before it makes a directory `dir` or anything in it (§5): the
/// name is not format 2's, no partition name of format 2 is in `dir` or, while `dir` is
/// absent, in its parent, and no unit of five in `dir`'s file `0` has a header of version 2
/// or 3, as format 2's slots have had.
pub(super) fn legacy_guard(dir: &Path, names: bool) -> Result<(), Refusal> {
    let two = Err(Refusal::UnsupportedFormat { version: 2 });
    let leaf = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if names && (leaf.ends_with(".stage") || incarnation_name(leaf)) {
        return two;
    }
    let listed = match dir.try_exists().map_err(host_error)? {
        true => dir,
        false => match dir.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        },
    };
    let mut entries = match fs::read_dir(listed) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(host_error(e)),
    };
    // Every name is read before the answer, which the directory's order does not decide.
    let mut found = false;
    for entry in entries.by_ref() {
        let name = entry.map_err(host_error)?.file_name();
        found |= names && name.to_str().is_some_and(partition_name);
    }
    let file = match File::open(dir.join("0")) {
        Ok(file) => Some(file),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            None
        }
        Err(e) => return Err(host_error(e)),
    };
    for at in (0..SLOTS as u64).map(|i| i * UNIT as u64) {
        let Some(file) = &file else { break };
        let mut b = [0; 16];
        let read = file.read_at(&mut b, at).map_err(host_error)?;
        found |= matches!(header_version(&b[..read]), Some(2 | 3));
    }
    match found {
        true => two,
        false => Ok(()),
    }
}
/// Whether a staged or unselected incarnation holds only what creation makes, with no
/// log holding anything past its first unit: what an unfinished creation or destroy left
/// (§5, Resumption). A store whose selector was lost holds more, and is preserved.
fn unfinished(dir: &Path, names: &mut Names) -> Result<bool, Refusal> {
    names.read(dir).map_err(host_error)?;
    for e in fs::read_dir(dir).map_err(host_error)? {
        let e = e.map_err(host_error)?;
        let name = e.file_name();
        let name = name.to_str().unwrap_or_default();
        let log = name.starts_with('l') && volume::own_name(name);
        if !(name == "0" || log || (name.starts_with('m') && volume::own_name(name))) {
            return Ok(false);
        }
        if log {
            names.read(&e.path()).map_err(host_error)?;
            let bytes = fs::read(e.path()).map_err(host_error)?;
            if bytes.get(UNIT..).is_some_and(|b| b.iter().any(|&x| x != 0)) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
/// Removes a directory of the partition and every file in it, then syncs nothing: the
/// caller syncs the partition directory.
fn remove_all(dir: &Path, names: &mut Names) -> io::Result<()> {
    names.read(dir)?;
    for e in fs::read_dir(dir)? {
        exact_store_files::NativeNames::unlink(names, &e?.path())?;
    }
    names.rmdir(dir)
}
/// The partition directory's name with `.stage`, beside it in its parent.
fn staging(path: &Path) -> Result<PathBuf, Refusal> {
    let mut name = path
        .file_name()
        .ok_or_else(|| damage("a partition directory needs a name"))?
        .to_owned();
    name.push(".stage");
    Ok(path.with_file_name(name))
}
pub struct NativeDirectory {
    partition: u128,
    options: Options,
    parts: exact_store_web::native::runs::Config,
    #[cfg(test)]
    fault: names::Fault,
    #[cfg(test)]
    by_name: std::rc::Rc<std::cell::Cell<usize>>,
    #[cfg(test)]
    events: std::rc::Rc<std::cell::RefCell<Vec<exact_store_faults::NativeOp>>>,
    #[cfg(test)]
    medium: std::rc::Rc<std::cell::RefCell<explore_tests::Medium>>,
    #[cfg(any(test, feature = "observe"))]
    draws: std::rc::Rc<std::cell::Cell<u64>>,
    /// The run-file descriptors a handle holds at most.
    descriptors: usize,
    #[cfg(any(test, feature = "observe"))]
    descriptor_seed: DescriptorSeed,
}

impl NativeDirectory {
    /// Selects the native policy for a store using the shared default watermark.
    pub fn new(partition: u128, mut options: Options) -> Self {
        if options.freeze_bytes == Options::default().freeze_bytes {
            options.freeze_bytes = 2 << 20;
        }
        Self::with_options(partition, options)
    }

    /// Preserves an explicitly configured watermark, including the shared default.
    pub fn with_options(partition: u128, options: Options) -> Self {
        Self {
            partition,
            options,
            parts: Default::default(),
            #[cfg(test)]
            fault: Default::default(),
            #[cfg(test)]
            by_name: Default::default(),
            #[cfg(test)]
            events: Default::default(),
            #[cfg(test)]
            medium: Default::default(),
            // The instruments draw a sequence of their own, which differs by partition.
            #[cfg(any(test, feature = "observe"))]
            draws: std::rc::Rc::new(std::cell::Cell::new(if cfg!(test) {
                partition as u64 ^ 0x5eed
            } else {
                0
            })),
            // The unit tests hold eight, so every explorer runs with run files closed and
            // opened again, and eighteen tests at once stay under a soft limit of 256.
            descriptors: if cfg!(test) { 8 } else { handles::CAP },
            #[cfg(any(test, feature = "observe"))]
            descriptor_seed: DescriptorSeed::None,
        }
    }

    /// Runs the descriptor cap with a seeded mutation its checks refuse.
    #[cfg(any(test, feature = "observe"))]
    pub fn with_descriptor_seed(mut self, seed: DescriptorSeed) -> Self {
        self.descriptor_seed = seed;
        self
    }

    /// Holds at most `cap` run-file descriptors a handle, for a check; `usize::MAX` closes
    /// none, the seed the descriptor checks refuse.
    #[cfg(any(test, feature = "observe"))]
    pub fn with_descriptors(mut self, cap: usize) -> Self {
        self.descriptors = cap;
        self
    }

    /// Draws identities from a sequence that starts at `seed` instead of the kernel's
    /// generator, for a check that compares bytes; zero restores the kernel's.
    #[cfg(any(test, feature = "observe"))]
    pub fn with_draws(self, seed: u64) -> Self {
        self.draws.set(seed);
        self
    }
    /// The first key of each key family the store's parts keep apart (LLP
    /// 1172.026.004.002.000 §2.1), ascending. A store told none has one family.
    pub fn with_families(mut self, starts: Vec<Vec<u8>>) -> Self {
        self.parts.families = exact_store_web::native::parts::Families::new(starts);
        self
    }

    /// The file operations that read, counted on this thread since the last call.
    #[cfg(any(test, feature = "observe"))]
    pub fn take_work() -> names::Work {
        names::take_work()
    }

    /// Runs the layout with a seeded mutation its checks refuse.
    #[cfg(any(test, feature = "observe"))]
    pub fn with_seed(mut self, seed: exact_store_web::native::runs::Seed) -> Self {
        self.parts.seed = seed;
        self
    }

    /// Passes the run-file list to list pages past `files`, for a check's store of few files.
    #[cfg(any(test, feature = "observe"))]
    pub fn with_slot(mut self, files: usize) -> Self {
        self.parts.slot = files;
        self
    }

    /// Seals run files at `bytes`, for a check's short history.
    #[cfg(any(test, feature = "observe"))]
    pub fn with_seal(mut self, bytes: u64) -> Self {
        self.parts.seal = bytes;
        self
    }

    /// Cuts parts at `limits` and stops a merge's slice once it has appended `slice`
    /// bytes, for a check's short history.
    #[cfg(any(test, feature = "observe"))]
    pub fn with_parts(
        mut self,
        limits: exact_store_web::native::parts::Limits,
        slice: u64,
    ) -> Self {
        (self.parts.limits, self.parts.slice) = (limits, slice);
        self
    }

    /// Ends each call's appends once `bytes` are appended, for a check's short history.
    #[cfg(any(test, feature = "observe"))]
    pub fn with_calls(mut self, bytes: u64) -> Self {
        self.parts.call = bytes;
        self
    }
    /// Whether the instruments seeded `d`.
    #[inline(always)]
    fn seeded(&self, _d: &str) -> bool {
        #[cfg(test)]
        return format!("{:?}", self.medium.borrow().defect) == _d;
        #[cfg(not(test))]
        false
    }
    fn names(&self) -> Names {
        #[allow(unused_mut)]
        let mut names = Names::default();
        #[cfg(test)]
        {
            names.fail = self.fault.clone();
            names.by_name = self.by_name.clone();
            names.events = self.events.clone();
            names.medium = self.medium.clone();
        }
        #[cfg(any(test, feature = "observe"))]
        {
            names.draws = self.draws.clone();
        }
        names
    }
    fn selected(&self, path: &Path) -> Result<Selector, Refusal> {
        let mut names = self.names();
        if let Some(version) = legacy_version(path, &mut names)? {
            return Err(Refusal::UnsupportedFormat { version });
        }
        names.read(&path.join("selector")).map_err(host_error)?;
        let bytes = names::read_whole(&path.join("selector")).map_err(missing)?;
        let s = read_selector(&bytes)?;
        if s.partition != self.partition {
            return Err(damage("selector names a different partition"));
        }
        Ok(s)
    }
    pub fn active(&self, path: &Path) -> Result<PathBuf, Refusal> {
        Ok(active_path(path, self.selected(path)?))
    }
    fn lock(&self, path: &Path) -> Result<File, Refusal> {
        // The partition directory inode stays in place across every incarnation.
        names::tally(path, names::Op::Open);
        let fd = File::open(path).map_err(missing)?;
        self.names().claim(&fd, path)?;
        Ok(fd)
    }
    /// Creation (LLP 1172.026.004.002.001 §5). Step 1: the partition directory's name is
    /// made afresh in its parent, by two renames where the directory is present without a
    /// completed store, and the parent synced; what an unfinished creation left is removed.
    pub fn create(&self, path: &Path, _incarnation: u128, epoch: Epoch) -> Result<Handle, Refusal> {
        exact_store_web::native::validate_options::<Locked>(&self.options)?;
        let mut names = self.names();
        if let Some(version) = legacy_version(path, &mut names)? {
            return Err(Refusal::UnsupportedFormat { version });
        }
        let staged = staging(path)?;
        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        let lease = if names.exists(path).map_err(host_error)? {
            let lease = self.lock(path)?;
            self.resumable(path, &mut names)?;
            let (from, to) = (path.to_owned(), staged.clone());
            if !self.seeded("ParentSyncOnly") {
                let names = &mut names;
                exact_store_files::NativeNames::rename(names, &from, &to).map_err(host_error)?;
                exact_store_files::NativeNames::rename(names, &to, &from).map_err(host_error)?;
            }
            lease
        } else {
            match names.exists(&staged).map_err(host_error)? {
                // A cut between step 1's renames: the staged name goes back first.
                true => {
                    exact_store_files::NativeNames::rename(&mut names, &staged, &path.to_owned())
                        .map_err(host_error)?
                }
                false => names.mkdir(path).map_err(host_error)?,
            }
            self.lock(path)?
        };
        names.directory(parent).map_err(host_error)?;
        self.resume(path, &mut names)?;
        self.initialize(path, lease, epoch)
    }
    /// Removes what an unfinished creation or destroy left with no selector: its staged
    /// selector, and each staged or unselected incarnation that holds only what creation
    /// makes. Anything else of the host's is a store whose selector was lost, preserved.
    fn resume(&self, path: &Path, names: &mut Names) -> Result<(), Refusal> {
        self.resumable(path, names)?;
        names.read(path).map_err(host_error)?;
        // Every name is judged before any is removed, so a refusal removes nothing.
        let judged = !self.seeded("RemovesBeforeJudging");
        let preserved =
            || damage("an incarnation without a selector holds a store; it is preserved");
        let mut leftovers = Vec::new();
        for e in fs::read_dir(path).map_err(host_error)? {
            let e = e.map_err(host_error)?;
            let name = e.file_name();
            let name = name.to_str().unwrap_or_default();
            if !partition_name(name) {
                continue;
            }
            let dir = e.file_type().map_err(host_error)?.is_dir() && name != "selector.stage";
            if dir && judged && !unfinished(&e.path(), names)? {
                return Err(preserved());
            }
            leftovers.push((dir, e.path()));
        }
        leftovers.sort();
        for (dir, leftover) in &leftovers {
            if *dir && !judged && !unfinished(leftover, names)? {
                return Err(preserved());
            }
            match dir {
                true => remove_all(leftover, names).map_err(host_error)?,
                false => {
                    exact_store_files::NativeNames::unlink(names, leftover).map_err(host_error)?
                }
            }
        }
        if !leftovers.is_empty() {
            names.directory(path).map_err(host_error)?;
        }
        Ok(())
    }
    /// A partition directory without a completed store: it holds no selector.
    fn resumable(&self, path: &Path, names: &mut Names) -> Result<(), Refusal> {
        names.read(&path.join("selector")).map_err(host_error)?;
        match names.exists(&path.join("selector")).map_err(host_error)? {
            true => Err(damage(
                "the partition directory holds a store: open it, or destroy it first",
            )),
            false => Ok(()),
        }
    }
    /// Creation's steps 2 to 6 for a fresh identity: the incarnation built under a staging
    /// name, renamed, then the selector, then a root recording it.
    fn initialize(&self, path: &Path, lease: File, epoch: Epoch) -> Result<Handle, Refusal> {
        let mut names = self.names();
        let s = Selector {
            partition: self.partition,
            store: names.draw().map_err(host_error)?,
        };
        let staged = path.join(format!("{:032x}.stage", s.store));
        names.mkdir(&staged).map_err(host_error)?;
        let volume = Volume::creating(staged, s, lease, self.names(), epoch)?;
        let (handle, _) = self.attach(volume, epoch, true)?;
        // A creation that fails answers its own failure: no store exists for a stop to hold.
        handle.disk.complete(active_path(path, s))?;
        Ok(handle)
    }
    /// The engine reads the store, then the open settles what it writes (§3).
    fn attach(
        &self,
        mut v: Volume,
        epoch: Epoch,
        rested: bool,
    ) -> Result<(Handle, Opened), Refusal> {
        v.handles.cap = self.descriptors;
        #[cfg(any(test, feature = "observe"))]
        {
            v.handles.seed = self.descriptor_seed;
        }
        let active = v.dir.clone();
        let disk = Disk::Two(Rc::new(RefCell::new(v)));
        let mut directory = Directory::with_options(self.options);
        directory.parts = self.parts.clone();
        let h = directory.open_disk(disk, &active, epoch)?;
        // A failure the engine absorbed refuses the open before anything is written.
        h.disk.settle(false, Ok(()))?;
        let opened = h.disk.settle_open(rested);
        let opened = h.disk.settle(false, opened)?;
        Ok((h, opened))
    }
}

impl StoreDirectory for NativeDirectory {
    type Handle = Handle;
    fn open(&self, path: &Path, epoch: Epoch) -> Result<Handle, Refusal> {
        let lease = self.lock(path)?;
        let s = self.selected(path)?;
        let dir = active_path(path, s);
        let held = lease.try_clone().map_err(host_error)?;
        let v = Volume::load(dir.clone(), s, held, self.names(), epoch)?;
        let (handle, opened) = self.attach(v, epoch, false)?;
        if opened == Opened::Read {
            return Ok(handle);
        }
        // A recovery published a fresh log: the engine reads the store it left.
        drop(handle);
        let v = Volume::load(dir, s, lease, self.names(), epoch)?;
        match self.attach(v, epoch, true)? {
            (handle, Opened::Read) => Ok(handle),
            _ => Err(damage("a recovered log did not open clean")),
        }
    }
    /// A close leaves the store clean (§3); a stopped writer's close answers the stop,
    /// writes nothing and releases the lease.
    fn close(&self, h: Handle) -> Result<(), Refusal> {
        h.disk.begin(false)?;
        let closed = h.disk.close();
        h.disk.settle(false, closed)
    }
    /// Destroy (§5): creation's steps 2 to 6 for a new identity, so the empty store is
    /// selected and recorded first; then every file of the old incarnation, the incarnation
    /// and a sync of the partition directory. It reads the selector only.
    fn destroy(&self, path: &Path) -> Result<(), Refusal> {
        let lease = self.lock(path)?;
        let active = self.active(path)?;
        let h = self.initialize(path, lease, 0)?;
        let mut names = self.names();
        if names.exists(&active).map_err(host_error)? {
            remove_all(&active, &mut names).map_err(host_error)?;
            names.directory(path).map_err(host_error)?;
        }
        drop(h);
        Ok(())
    }
}

#[cfg(test)]
mod clean_tests;
#[cfg(test)]
mod counters_tests;
#[cfg(test)]
mod create_tests;
#[cfg(test)]
mod cuts_tests;
#[cfg(test)]
mod explore_tests;
#[cfg(test)]
mod fence_tests;
#[cfg(test)]
mod handles_tests;
#[cfg(test)]
mod held_tests;
#[cfg(test)]
mod hold_tests;
#[cfg(test)]
mod laws_tests;
#[cfg(test)]
mod list_tests;
#[cfg(test)]
mod names_tests;
#[cfg(test)]
mod open_work_tests;
#[cfg(test)]
mod opens_tests;
#[cfg(test)]
mod retire_tests;
#[cfg(test)]
mod spares_tests;

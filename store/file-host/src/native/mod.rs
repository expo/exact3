//! Explicit creation and lookup of a format 2 partition.
use super::*;
use crate::disk::{file_error, Lease};
use exact_store_files::{FileLayer, Refusal as FileError};
use exact_store_web::native::runs::Layout;
use exact_store_web::native::{
    change_header, layout_slot_bytes, manifest_files, manifest_logs, manifest_shown, read_selector,
    read_slots, run_header, selector_bytes, validate_epoch, Group, Ids, Selector, Slot, HEADS,
    SELECTED, SLOTS, UNIT, VERSION,
};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    rc::Rc,
};
mod fill;
#[cfg(any(test, feature = "observe"))]
pub use fill::Seed as FillSeed;
mod handles;
mod heads;
pub(crate) mod kind;
#[cfg(any(test, feature = "observe"))]
pub use handles::Seed as DescriptorSeed;
mod log;
mod names;
mod open;
mod retire;
mod segments;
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
fn partition_directory_name(path: &Path) -> Result<&std::ffi::OsStr, Refusal> {
    let name = path
        .file_name()
        .ok_or_else(|| damage("a partition directory needs a name"))?;
    if name.as_encoded_bytes().ends_with(b".stage") {
        return Err(damage("a partition directory name ends in .stage"));
    }
    Ok(name)
}
/// The partition directory's name with `.stage`, beside it in its parent.
fn staging(path: &Path) -> Result<PathBuf, Refusal> {
    let mut name = partition_directory_name(path)?.to_owned();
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
    #[cfg(feature = "powercut-native")]
    trace: Option<names::Trace>,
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
    /// Selects the native policy for a store using the shared defaults.
    pub fn new(partition: u128, mut options: Options) -> Self {
        let defaults = Options::default();
        if options.freeze_bytes == defaults.freeze_bytes {
            options.freeze_bytes = 2 << 20;
        }
        if options.replay_bytes == defaults.replay_bytes {
            options.replay_bytes = debt::REPLAY_BYTES;
        }
        Self::with_options(partition, options)
    }

    /// Preserves explicitly configured options, including the shared defaults.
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
            #[cfg(feature = "powercut-native")]
            trace: None,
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

    /// Bounds the block cache at `bytes`, for a check's reading of other sizes.
    #[cfg(any(test, feature = "observe"))]
    pub fn with_blocks(mut self, bytes: usize) -> Self {
        self.parts.blocks = bytes;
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
    /// Drains the recorded file operations since the last call.
    #[cfg(feature = "powercut-native")]
    pub fn take_file_operations(&self) -> Vec<exact_store_faults::NativeOp> {
        self.trace
            .as_ref()
            .map_or_else(Vec::new, |trace| trace.take())
    }

    /// Records attempted file operations from this directory and handles opened after
    /// this call. Replay through a successful call boundary, or up to a selected attempt.
    #[cfg(feature = "powercut-native")]
    pub fn record_file_operations(&mut self) {
        self.trace.get_or_insert_with(Default::default);
    }

    fn names(&self) -> Names {
        #[allow(unused_mut)]
        let mut names = Names::default();
        #[cfg(feature = "powercut-native")]
        {
            names.trace = self.trace.clone();
        }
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
        self.selection(path)?
            .ok_or_else(|| damage("required native partition file is missing"))
    }

    fn selection(&self, path: &Path) -> Result<Option<Selector>, Refusal> {
        let mut names = self.names();
        names.read(&path.join("selector")).map_err(host_error)?;
        let bytes = match names::read_whole(&path.join("selector")) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(host_error(error)),
        };
        let s = read_selector(&bytes)?;
        if s.partition != self.partition {
            return Err(damage("selector names a different partition"));
        }
        Ok(Some(s))
    }
    pub fn active(&self, path: &Path) -> Result<PathBuf, Refusal> {
        kind::before_native(path, &mut self.names())?;
        Ok(active_path(path, self.selected(path)?))
    }
    fn claim_present(&self, path: &Path) -> Result<Option<Lease>, Refusal> {
        // The partition directory inode stays in place across every incarnation.
        names::tally(path, names::Op::Open);
        match File::open(path) {
            Ok(fd) => self.names().claim(fd, path).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(host_error(error)),
        }
    }

    fn lock_present(&self, path: &Path) -> Result<Option<Lease>, Refusal> {
        let lease = self.claim_present(path)?;
        if lease.is_some() {
            kind::before_native(path, &mut self.names())?;
        }
        Ok(lease)
    }

    fn lock(&self, path: &Path) -> Result<Lease, Refusal> {
        if let Some(lease) = self.lock_present(path)? {
            return Ok(lease);
        }
        // A creator can temporarily move the partition's name to its staging name.
        // Recheck under the namespace lock before calling the partition absent.
        let _namespace = match Lease::namespace(path, false) {
            Err(Refusal::HostFailure(_)) if !Lease::parent(path).exists() => {
                return Err(damage("required native partition file is missing"));
            }
            result => result?,
        };
        if let Some(lease) = self.lock_present(path)? {
            return Ok(lease);
        }
        if let Ok(staged) = staging(path) {
            kind::before_native(&staged, &mut self.names())?;
        }
        Err(damage("required native partition file is missing"))
    }

    /// Creation (LLP 1172.026.004.002.001 §5).
    pub fn create(&self, path: &Path, _incarnation: u128, epoch: Epoch) -> Result<Handle, Refusal> {
        validate_epoch(epoch)?;
        partition_directory_name(path)?;
        exact_store_web::native::validate_options::<Locked>(&self.options)?;
        let namespace = Lease::namespace(path, true)?;
        let (lease, fresh) = self.lock_or_make(path)?;
        self.create_locked(path, lease, namespace, fresh, epoch)
    }

    /// While the parent is locked, no other creator can make a second inode between
    /// the two renames that make a previously unsynced partition name durable.
    fn lock_or_make(&self, path: &Path) -> Result<(Lease, bool), Refusal> {
        if let Some(lease) = self.lock_present(path)? {
            return Ok((lease, false));
        }
        let mut names = self.names();
        let staged = staging(path)?;
        let present = names.exists(&staged).map_err(host_error)?;
        if !present {
            names.mkdir(&staged).map_err(host_error)?;
        }
        // Publish the partition name only after the inode carrying its lease is locked.
        let lease = self
            .claim_present(&staged)?
            .ok_or_else(|| damage("the staged partition directory is missing"))?;
        if present {
            kind::before_native(&staged, &mut names)?;
            self.resumable(&staged, &mut names)?;
        }
        exact_store_files::NativeNames::rename(&mut names, &staged, &path.to_owned())
            .map_err(host_error)?;
        Ok((lease, true))
    }

    fn create_locked(
        &self,
        path: &Path,
        lease: Lease,
        namespace: Lease,
        fresh: bool,
        epoch: Epoch,
    ) -> Result<Handle, Refusal> {
        let mut names = self.names();
        self.resumable(path, &mut names)?;
        if !fresh && !self.seeded("ParentSyncOnly") {
            let staged = staging(path)?;
            kind::before_native(&staged, &mut names)?;
            self.resumable(&staged, &mut names)?;
            exact_store_files::NativeNames::rename(&mut names, &path.to_owned(), &staged)
                .map_err(host_error)?;
            exact_store_files::NativeNames::rename(&mut names, &staged, &path.to_owned())
                .map_err(host_error)?;
        }
        names.directory(Lease::parent(path)).map_err(host_error)?;
        drop(namespace);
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
    fn initialize(&self, path: &Path, lease: Lease, epoch: Epoch) -> Result<Handle, Refusal> {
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

    fn open_locked(
        &self,
        path: &Path,
        selector: Selector,
        lease: Lease,
        epoch: Option<Epoch>,
    ) -> Result<(Handle, Epoch), Refusal> {
        let v = Volume::load(
            active_path(path, selector),
            selector,
            lease,
            self.names(),
            epoch,
        )?;
        let epoch = v.epoch;
        let (handle, opened) = self.attach(v, epoch, false)?;
        if opened == Opened::Read {
            return Ok((handle, epoch));
        }
        // Recovery moved the records. Reattach to the kept logs and new manifest.
        let Disk::Two(volume) = handle.disk.clone() else {
            unreachable!()
        };
        drop(handle);
        let mut v = Rc::try_unwrap(volume)
            .map_err(|_| damage("the recovered volume is still attached"))?
            .into_inner();
        v.show_manifest()?;
        v.opening = true;
        self.attach(v, epoch, true)
            .map(|(handle, _)| (handle, epoch))
    }
}

impl StoreDirectory for NativeDirectory {
    type Handle = Handle;

    /// Refuses Busy while another handle holds the partition lease.
    fn open(&self, path: &Path, epoch: Epoch) -> Result<Handle, Refusal> {
        let lease = self.lock(path)?;
        validate_epoch(epoch)?;
        let selector = self.selected(path)?;
        self.open_locked(path, selector, lease, Some(epoch))
            .map(|(handle, _)| handle)
    }

    /// Refuses Busy before reading the store. The returned handle retains the lease.
    fn open_next(&self, path: &Path) -> Result<(Handle, Epoch), Refusal> {
        partition_directory_name(path)?;
        let (lease, namespace, fresh) = match self.lock_present(path)? {
            Some(lease) => (lease, None, false),
            None => {
                let namespace = Lease::namespace(path, false)?;
                exact_store_web::native::validate_options::<Locked>(&self.options)?;
                let (lease, fresh) = self.lock_or_make(path)?;
                (lease, Some(namespace), fresh)
            }
        };
        if let Some(selector) = self.selection(path)? {
            drop(namespace);
            return self.open_locked(path, selector, lease, None);
        }
        let namespace = match namespace {
            Some(namespace) => namespace,
            None => {
                let namespace = Lease::namespace(path, true)?;
                exact_store_web::native::validate_options::<Locked>(&self.options)?;
                namespace
            }
        };
        self.create_locked(path, lease, namespace, fresh, 1)
            .map(|handle| (handle, 1))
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
        let active = active_path(path, self.selected(path)?);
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
mod fill_tests;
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

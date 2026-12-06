//! Explicit creation and lookup of a format 2 partition.
use super::*;
use crate::disk::{file_error, Lease};
use exact_store_api::{Admission, EmptyStore, OpenDecision, StoreRead};
use exact_store_files::{FileLayer, NativeNames, Refusal as FileError};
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
mod publication;
mod retire;
mod segments;
mod volume;
mod witness;
use log::STEP;
use names::Names;
pub(crate) use open::Opened;
use publication::{
    claim_directory, clear_publication, mark_publication, publication_stage, recovery_destination,
    resolve_partition, verified_marker, verify_directory, ANCESTOR_PENDING,
};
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
/// log holding anything past its first unit unless its root lacks `selected`: what an
/// unfinished creation or destroy left (§5, Resumption). A store whose selector was lost
/// holds more under a root with `selected`, and is preserved.
fn unfinished(dir: &Path, names: &mut Names) -> Result<bool, Refusal> {
    names.read(dir).map_err(host_error)?;
    let unselected = unselected(dir, names)?;
    for e in fs::read_dir(dir).map_err(host_error)? {
        let e = e.map_err(host_error)?;
        let name = e.file_name();
        let name = name.to_str().unwrap_or_default();
        let log = name.starts_with('l') && volume::own_name(name);
        if !(name == "0" || log || (name.starts_with('m') && volume::own_name(name))) {
            return Ok(false);
        }
        // Judged unfollowed, before anything is removed; the removal judges each again.
        if log {
            let meta = e.metadata().map_err(host_error)?;
            if !meta.is_file() || std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
                return Err(damage(FOREIGN_LOG));
            }
        }
        if log && !unselected {
            names.read(&e.path()).map_err(host_error)?;
            if written_past_first_unit(&e.path()).map_err(host_error)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
/// Whether a log holds a nonzero byte past its first unit, read a bounded piece at a time.
fn written_past_first_unit(path: &Path) -> io::Result<bool> {
    let file = File::open(path)?;
    let mut piece = vec![0; 1 << 16];
    let mut at = UNIT as u64;
    loop {
        match file.read_at(&mut piece, at)? {
            0 => return Ok(false),
            n if piece[..n].iter().any(|&x| x != 0) => return Ok(true),
            n => at += n as u64,
        }
    }
}
/// Whether the incarnation's root lacks `selected`: no selector naming it was recorded, so
/// its logs hold at most creation's initialization batch, which no call acknowledged.
fn unselected(dir: &Path, names: &mut Names) -> Result<bool, Refusal> {
    let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let Ok(store) = u128::from_str_radix(name.strip_suffix(".stage").unwrap_or(name), 16) else {
        return Ok(false);
    };
    let slots = dir.join("0");
    names.read(&slots).map_err(host_error)?;
    let file = match File::open(&slots) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(host_error(error)),
    };
    names::tally(&slots, names::Op::Open);
    names::tally(&slots, names::Op::Length);
    let length = file.metadata().map_err(host_error)?.len();
    // As an open reads it: at most the units the format holds, and a slots file of a
    // version this build does not read refused as such, whatever its length.
    let mut bytes = vec![0; length.min((SLOTS * UNIT) as u64) as usize];
    file.read_exact_at(&mut bytes, 0).map_err(host_error)?;
    names::tally(&slots, names::Op::Read(bytes.len()));
    exact_store_web::native::slots_version(&bytes)?;
    match exact_store_web::native::slots_length(length) {
        Ok(()) => {}
        // The old three-head layout carries this version's headers and is refused as such.
        Err(refusal @ Refusal::UnsupportedFormat { .. }) => return Err(refusal),
        Err(_) => return Ok(false),
    }
    Ok(read_slots(&bytes, store).is_ok_and(|s| s.root.flags & SELECTED == 0))
}
/// Removes an unfinished incarnation: each log emptied and synced first, so whatever names
/// a cut or a lost directory writeback keeps, no log holds a byte past its first unit, with
/// or without `0`; then every file and the directory. The caller syncs the partition.
fn remove_unfinished(dir: &Path, names: &mut Names) -> io::Result<()> {
    names.read(dir)?;
    let files = fs::read_dir(dir)?.map(|e| e.map(|e| e.path()));
    let files = files.collect::<io::Result<Vec<_>>>()?;
    let mut logs = Vec::new();
    for path in &files {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.starts_with('l') && volume::own_name(&name) {
            logs.push(own_log(path)?);
            names::tally(path, names::Op::Open);
        }
    }
    for log in &logs {
        // Emptied again on every attempt: an earlier attempt's sync may have failed.
        names.resize(log, 0)?;
        names.barrier(log)?;
    }
    for path in &files {
        exact_store_files::NativeNames::unlink(names, path)?;
    }
    names.rmdir(dir)
}
/// Opens a log of an unfinished incarnation for emptying, without following a symlink or
/// truncating: a symlink, a file that is not regular (a FIFO answers at once) or one with
/// another name elsewhere is refused, so emptying changes no byte outside the incarnation.
fn own_log(path: &Path) -> io::Result<File> {
    use rustix::{fs::OFlags, io::Errno};
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let flags = (OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32;
    let foreign = [Errno::LOOP, Errno::NXIO].map(|e| Some(e.raw_os_error()));
    let own = match OpenOptions::new()
        .write(true)
        .custom_flags(flags)
        .open(path)
    {
        Err(error) if foreign.contains(&error.raw_os_error()) => None,
        log => {
            let log = log?;
            let meta = log.metadata()?;
            (meta.is_file() && meta.nlink() == 1).then_some(log)
        }
    };
    own.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, FOREIGN_LOG))
}
const FOREIGN_LOG: &str =
    "an unfinished incarnation's log is not its own regular file; it is preserved";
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
/// The partition's ordinary staging name beside it.
fn staging(path: &Path) -> Result<PathBuf, Refusal> {
    publication::stage(path, ".stage")
}
fn name_hash(bytes: impl IntoIterator<Item = u8>) -> u128 {
    const OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    bytes.into_iter().fold(OFFSET, |hash, byte| {
        (hash ^ u128::from(byte)).wrapping_mul(PRIME)
    })
}

/// The format 2 partition number for an app's declared collection (LLP 1172.026.004.002.001 §2).
pub fn collection_partition(app_id: &str, name: &str) -> u128 {
    name_hash(
        (app_id.len() as u64)
            .to_le_bytes()
            .into_iter()
            .chain(app_id.bytes())
            .chain(name.bytes()),
    )
}

#[cfg(test)]
#[test]
fn collection_partition_numbers_are_stable() {
    for (app_id, name, partition) in [
        ("ab", "c", 0x9d02_0e9e_1102_7818_fb18_412f_eec0_e229),
        ("a", "bc", 0x6d3e_75ca_aaa3_db56_85a0_7607_0ad3_b8a4),
        (
            "com.exact.notes",
            "notes",
            0x66fc_01dd_a574_f972_67b9_54e9_4598_5aba,
        ),
        ("é", "筆記", 0xf4a8_4990_1326_d6ec_0214_4ce0_9437_98c9),
    ] {
        assert_eq!(
            collection_partition(app_id, name),
            partition,
            "changing collection_partition makes every existing store refuse to open ({app_id:?}, {name:?})"
        );
    }
}

#[cfg(test)]
mod account_tests;

/// The format 2 partition number for an account-scoped declared collection
/// (LLP 1172.026 §1.2 and LLP 1172.026.004.002.001 §2).
pub fn account_collection_partition(app_id: &str, issuer: &str, subject: &str, name: &str) -> u128 {
    name_hash(
        b"exact.account.v1".iter().copied().chain(
            [app_id, issuer, subject, name]
                .into_iter()
                .flat_map(|segment| {
                    (segment.len() as u64)
                        .to_le_bytes()
                        .into_iter()
                        .chain(segment.bytes())
                }),
        ),
    )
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
    draws: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// The run-file descriptors a handle holds at most.
    descriptors: usize,
    #[cfg(any(test, feature = "observe"))]
    descriptor_seed: DescriptorSeed,
    #[cfg(any(test, feature = "observe"))]
    exhausted: std::sync::Arc<std::sync::atomic::AtomicU32>,
}

impl NativeDirectory {
    /// The format 2 partition number for an account-scoped declared collection.
    pub fn account_collection_partition(
        app_id: &str,
        issuer: &str,
        subject: &str,
        name: &str,
    ) -> u128 {
        account_collection_partition(app_id, issuer, subject, name)
    }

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
            draws: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(if cfg!(test) {
                partition as u64 ^ 0x5eed
            } else {
                0
            })),
            // The unit tests hold eight, so every explorer runs with run files closed and
            // opened again, and eighteen tests at once stay under a soft limit of 256.
            descriptors: if cfg!(test) { 8 } else { handles::CAP },
            #[cfg(any(test, feature = "observe"))]
            descriptor_seed: DescriptorSeed::None,
            #[cfg(any(test, feature = "observe"))]
            exhausted: Default::default(),
        }
    }

    /// While `admissions` is above zero, each commit's admission to the live log is refused
    /// as full and counts it down, for a check of a store out of space.
    #[cfg(any(test, feature = "observe"))]
    pub fn with_exhaustion(
        mut self,
        admissions: std::sync::Arc<std::sync::atomic::AtomicU32>,
    ) -> Self {
        self.exhausted = admissions;
        self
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
        self.draws.store(seed, std::sync::atomic::Ordering::Relaxed);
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
            .map_or_else(Vec::new, |trace| std::mem::take(&mut trace.lock().unwrap()))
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
            return Err(Refusal::DifferentPartition);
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
        let resolved = resolve_partition(path)?;
        let alias = (resolved.as_ref() != path).then_some(path);
        let path = resolved.as_ref();
        exact_store_web::native::validate_options::<Locked>(&self.options)?;
        let namespace = self.publication_namespace(path, alias, None, true)?;
        let (lease, fresh) = self.lock_or_make(path)?;
        self.create_locked(path, lease, namespace, fresh, epoch, None)
    }

    /// While the parent is locked, no other creator can make a second inode between
    /// the two renames that make a previously unsynced partition name durable.
    fn lock_or_make(&self, path: &Path) -> Result<(Lease, bool), Refusal> {
        if let Some(lease) = self.lock_present(path)? {
            return Ok((lease, false));
        }
        self.make_locked(path).map(|lease| (lease, true))
    }

    fn make_locked(&self, path: &Path) -> Result<Lease, Refusal> {
        let mut names = self.names();
        let staged = publication_stage(path, &mut names)?;
        let present = names.exists(&staged).map_err(host_error)?;
        if !present {
            names.mkdir(&staged).map_err(host_error)?;
        }
        // Publish the partition name only after the inode carrying its lease is locked.
        let lease = claim_directory(&staged, &mut names)?;
        if present {
            kind::before_native(&staged, &mut names)?;
            self.resumable(&staged, &mut names)?;
        }
        let marker_created = mark_publication(&staged, &mut names)?;
        if let Err(error) = names.rename(&staged, &path.to_owned()) {
            if marker_created {
                let _ = names.unlink(&staged.join(ANCESTOR_PENDING));
            }
            if !present {
                let _ = names.rmdir(&staged);
            }
            return Err(host_error(error));
        }
        Ok(lease)
    }

    fn create_locked(
        &self,
        path: &Path,
        lease: Lease,
        namespace: Lease,
        fresh: bool,
        epoch: Epoch,
        batch: Option<&Batch>,
    ) -> Result<Handle, Refusal> {
        let mut names = self.names();
        self.resumable(path, &mut names)?;
        let republish = !fresh && !self.seeded("ParentSyncOnly");
        if republish {
            verify_directory(path)?;
            let staged = if verified_marker(path, &mut names)? {
                recovery_destination(path, &mut names)?
            } else {
                let staged = staging(path)?;
                kind::before_native(&staged, &mut names)?;
                self.resumable(&staged, &mut names)?;
                staged
            };
            mark_publication(path, &mut names)?;
            names
                .rename(&path.to_owned(), &staged)
                .map_err(host_error)?;
            names
                .rename(&staged, &path.to_owned())
                .map_err(host_error)?;
        }
        names.directory(Lease::parent(path)).map_err(host_error)?;
        if fresh || republish {
            clear_publication(path, &mut names)?;
        }
        drop(namespace);
        self.resume(path, &mut names)?;
        self.initialize(path, lease, epoch, batch)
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
                true => remove_unfinished(leftover, names).map_err(host_error)?,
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
    /// name, renamed, then the selector, then a root recording it. An initialization batch
    /// commits before the selector names the incarnation; refused, the incarnation is
    /// removed and no selector is written.
    fn initialize(
        &self,
        path: &Path,
        lease: Lease,
        epoch: Epoch,
        batch: Option<&Batch>,
    ) -> Result<Handle, Refusal> {
        let mut names = self.names();
        let s = Selector {
            partition: self.partition,
            store: names.draw().map_err(host_error)?,
        };
        let staged = path.join(format!("{:032x}.stage", s.store));
        names.mkdir(&staged).map_err(host_error)?;
        let volume = Volume::creating(staged, s, lease, self.names(), epoch)?;
        let handle = match self.read_handle(volume, epoch) {
            Ok(handle) => handle,
            Err(error) => return Err(error),
        };
        let opened = handle.disk.settle_open(true);
        handle.disk.settle(false, opened)?;
        // A creation that fails answers its own failure: no store exists for a stop to hold.
        let active = active_path(path, s);
        let Some(batch) = batch else {
            handle.disk.complete(active)?;
            return Ok(handle);
        };
        let mut handle = handle;
        handle.disk.stage(active.clone())?;
        if let Err(error) = handle.commit(batch, Durability::Strict) {
            let volume = take_volume(handle)?;
            remove_unfinished(&active, &mut names).map_err(host_error)?;
            names.directory(path).map_err(host_error)?;
            drop(volume);
            return Err(error);
        }
        handle.disk.select()?;
        Ok(handle)
    }
    fn read_handle(&self, mut v: Volume, epoch: Epoch) -> Result<Handle, Refusal> {
        v.handles.cap = self.descriptors;
        #[cfg(any(test, feature = "observe"))]
        {
            v.handles.seed = self.descriptor_seed;
            v.exhausted = self.exhausted.clone();
        }
        let active = v.dir.clone();
        let disk = Disk::Two(Rc::new(RefCell::new(v)));
        let mut directory = Directory::with_options(self.options);
        directory.parts = self.parts.clone();
        let handle = match directory.open_disk(disk, &active, epoch) {
            Ok(handle) => handle,
            Err(error) => return Err(error),
        };
        // A failure the engine absorbed refuses the open before anything is written.
        handle.disk.settle(false, Ok(()))?;
        Ok(handle)
    }

    fn settle_handle(&self, handle: Handle) -> Result<Handle, Refusal> {
        let opened = handle.disk.settle_open(false);
        if handle.disk.settle(false, opened)? == Opened::Read {
            return Ok(handle);
        }
        // Recovery moved the records. Reattach to the kept logs and new manifest.
        let mut v = take_volume(handle)?;
        v.show_manifest()?;
        v.opening = true;
        let epoch = v.epoch;
        let handle = match self.read_handle(v, epoch) {
            Ok(handle) => handle,
            Err(error) => return Err(error),
        };
        let opened = handle.disk.settle_open(true);
        handle.disk.settle(false, opened)?;
        Ok(handle)
    }

    fn install_layout(
        &self,
        mut handle: Handle,
        batch: &Batch,
        epoch: Epoch,
    ) -> Result<Handle, Refusal> {
        handle.commit(batch, Durability::Strict)?;
        let v = take_volume(handle)?.reload(epoch)?;
        self.open_ready(v, epoch)
    }

    fn open_ready(&self, volume: Volume, epoch: Epoch) -> Result<Handle, Refusal> {
        match self.read_handle(volume, epoch) {
            Ok(handle) => self.settle_handle(handle),
            Err(error) => Err(error),
        }
    }

    fn install_at_recorded_epoch(
        &self,
        handle: Handle,
        recorded: Epoch,
        batch: &Batch,
        next: Epoch,
    ) -> Result<Handle, Refusal> {
        let v = take_volume(handle)?.reload(recorded)?;
        match self.open_ready(v, recorded) {
            Ok(prior) => self.install_layout(prior, batch, next),
            Err(error) => Err(error),
        }
    }

    fn open_locked(
        &self,
        path: &Path,
        selector: Selector,
        lease: Lease,
        epoch: Option<Epoch>,
        admit: Option<&mut Admission<'_>>,
    ) -> Result<Option<(Handle, Epoch)>, Refusal> {
        let v = Volume::load(
            active_path(path, selector),
            selector,
            lease,
            self.names(),
            epoch,
        )?;
        let (epoch, recorded) = (v.epoch, v.root.epoch);
        let handle = match self.read_handle(v, epoch) {
            Ok(handle) => handle,
            Err(error) => return Err(error),
        };
        let decision = admit.map_or(OpenDecision::Accept, |check| check(&OpenReader(&handle)));
        let opened = match decision {
            OpenDecision::Reject => return Ok(None),
            OpenDecision::Accept => self.settle_handle(handle),
            OpenDecision::Commit(batch) => {
                self.install_at_recorded_epoch(handle, recorded, &batch, epoch)
            }
        };
        match opened {
            Ok(handle) => Ok(Some((handle, epoch))),
            Err(error) => Err(error),
        }
    }

    fn open_next_admitted(
        &self,
        path: &Path,
        mut admit: Option<&mut Admission<'_>>,
    ) -> Result<Option<(Handle, Epoch)>, Refusal> {
        let resolved = resolve_partition(path)?;
        let alias = (resolved.as_ref() != path).then_some(path);
        let path = resolved.as_ref();
        let mut empty = None;
        let (lease, namespace) = match self.lock_present(path)? {
            Some(lease) => (Some(lease), None),
            None => {
                let namespace = Lease::namespace_if_present(path)?;
                if let (None, Some(check)) = (&namespace, admit.as_mut()) {
                    // The parent is missing: the check decides before any directory is made.
                    let decision = check(&EmptyStore);
                    let rejected = matches!(decision, OpenDecision::Reject);
                    // A store a competitor made during the callback is admitted on its own.
                    if rejected && !Lease::parent(path).try_exists().map_err(host_error)? {
                        return Ok(None);
                    }
                    empty = Some(decision);
                }
                exact_store_web::native::validate_options::<Locked>(&self.options)?;
                let namespace = self.publication_namespace(path, alias, namespace, false)?;
                (self.lock_present(path)?, Some(namespace))
            }
        };
        if let Some(lease) = lease {
            if let Some(selector) = self.selection(path)? {
                drop(namespace);
                self.recover_ancestors(path, alias)?;
                return self.open_locked(path, selector, lease, None, admit);
            }
            let namespace = match namespace {
                Some(namespace) => namespace,
                None => {
                    let namespace = Lease::namespace(path, true)?;
                    exact_store_web::native::validate_options::<Locked>(&self.options)?;
                    self.publication_namespace(path, alias, Some(namespace), true)?
                }
            };
            return self.create_admitted(path, namespace, Some(lease), admit, empty);
        }
        self.create_admitted(
            path,
            namespace.expect("the absent path holds its namespace"),
            None,
            admit,
            empty,
        )
    }

    fn create_admitted(
        &self,
        path: &Path,
        namespace: Lease,
        lease: Option<Lease>,
        admit: Option<&mut Admission<'_>>,
        empty: Option<OpenDecision>,
    ) -> Result<Option<(Handle, Epoch)>, Refusal> {
        let decision =
            empty.unwrap_or_else(|| admit.map_or(OpenDecision::Accept, |check| check(&EmptyStore)));
        if matches!(decision, OpenDecision::Reject) {
            return Ok(None);
        }
        let (lease, fresh) = match lease {
            Some(lease) => (lease, false),
            None => (self.make_locked(path)?, true),
        };
        let batch = match decision {
            OpenDecision::Commit(batch) => Some(batch),
            _ => None,
        };
        match self.create_locked(path, lease, namespace, fresh, 1, batch.as_ref()) {
            Ok(handle) => Ok(Some((handle, 1))),
            Err(error) => Err(error),
        }
    }
}

fn take_volume(handle: Handle) -> Result<Volume, Refusal> {
    let Disk::Two(volume) = handle.disk.clone() else {
        unreachable!()
    };
    drop(handle);
    Rc::try_unwrap(volume)
        .map(RefCell::into_inner)
        .map_err(|_| damage("the volume is still attached"))
}

struct OpenReader<'a>(&'a Handle);

impl OpenReader<'_> {
    fn inspect<T>(&self, read: impl FnOnce() -> Result<T, Refusal>) -> Result<T, Refusal> {
        self.0.disk.begin(true)?;
        self.0.disk.settle(true, read())
    }
}

impl StoreRead for OpenReader<'_> {
    fn read(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.inspect(|| self.0.store.get(key))
    }

    fn read_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.inspect(|| self.0.store.get_many(keys))
    }

    fn visit(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.inspect(|| self.0.store.range(range, visit))
    }
}

impl StoreDirectory for NativeDirectory {
    type Handle = Handle;

    /// Refuses Busy while another handle holds the partition lease.
    fn open(&self, path: &Path, epoch: Epoch) -> Result<Handle, Refusal> {
        let lease = self.lock(path)?;
        validate_epoch(epoch)?;
        let selector = self.selected(path)?;
        match self.open_locked(path, selector, lease, Some(epoch), None) {
            Ok(Some((handle, _))) => Ok(handle),
            Ok(None) => unreachable!("an unchecked open cannot decline"),
            Err(error) => Err(error),
        }
    }

    /// Refuses Busy before reading the store. The returned handle retains the lease.
    fn open_next(&self, path: &Path) -> Result<(Handle, Epoch), Refusal> {
        match self.open_next_admitted(path, None) {
            Ok(Some(opened)) => Ok(opened),
            Ok(None) => unreachable!("an unchecked open cannot decline"),
            Err(error) => Err(error),
        }
    }

    fn open_next_when(
        &self,
        path: &Path,
        admit: &mut Admission<'_>,
    ) -> Result<Option<(Handle, Epoch)>, Refusal> {
        self.open_next_admitted(path, Some(admit))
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
        let h = self.initialize(path, lease, 0, None)?;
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
mod first_append_tests;
#[cfg(test)]
mod handles_tests;
#[cfg(test)]
mod held_tests;
#[cfg(test)]
mod hold_tests;
#[cfg(test)]
mod joined_tests;
#[cfg(test)]
mod keys_tests;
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
mod reopen_histories_tests;
#[cfg(test)]
mod retire_tests;
#[cfg(test)]
mod spares_tests;

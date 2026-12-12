//! The log and memtable of LLP 1172.026.004 and LLP 1172.026.004.000.

#![deny(unsafe_code)]

mod format;
mod log;
mod maintenance;
mod manifest;
#[cfg(feature = "observe")]
pub mod observe;
mod reads;
mod rows;
mod run;
mod space;

use exact_store_api::{
    validate_key, Admission, Batch, Durability, Epoch, OpenDecision, Range, Refusal, Space, Store,
    StoreDirectory, Value,
};
use exact_store_files::{FileInventory, FileLayer, FileNumber, FileRequests};
use format::{boundary, damage, file_error, write_span};
use maintenance::{upcoming, Job, Rewrite, Slice};
use manifest::{Manifest, FORMAT_RUNS, MAX_RUNS};
use rows::Rows;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

pub trait Host {
    type Files: FileLayer + FileInventory;

    /// Acquires the directory's already-open file handles under host exclusion.
    /// The host grant excludes other workers and independent hosts from the same store.
    /// The file layer sees handles opened later. Its inventory may be a snapshot at open.
    fn files(&self, dir: &Path) -> Result<Self::Files, Refusal>;
    /// Claims this epoch for the lifetime of the file handles, or returns Busy
    /// if another live handle to the directory already claims it.
    fn claim_writer(&self, files: &mut Self::Files, epoch: Epoch) -> Result<(), Refusal>;
    fn busy(&self, dir: &Path) -> bool;
    fn allowance(&self, files: &Self::Files) -> Option<u64>;
}

/// What a host paces maintenance by. A commit is refused as busy at any of three bounds
/// of the logs: their charged extent, their bytes of records and their entries.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pace {
    /// The charged extent this handle's commits added to the log, which is at least
    /// their bytes of records.
    pub added: u64,
    /// The same commits' entries, as their share of the bound on entries in bytes of the
    /// bound on records.
    pub shared: u64,
    /// The bytes this handle's maintenance wrote.
    pub maintained: u64,
    /// The parts in `FULL` of the bound nearest that the logs hold.
    pub held: u64,
    /// Whether a maintenance call would find work owed. A range can make it so: one that
    /// passes more of a run's deletes than the run may keep leaves its merge down owed.
    pub owes: bool,
}

impl Pace {
    pub const FULL: u64 = 1 << 16;
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub slice_bytes: usize,
    /// A freeze is owed once the live log passes one of these: its bytes of records,
    /// its entries, or its charged extent beyond the header.
    pub freeze_bytes: u64,
    pub freeze_entries: u64,
    pub freeze_extent: u64,
    /// The length at which a run leaves the newest level, and how many times longer
    /// a run is before it leaves the level below.
    pub level_bytes: u64,
    pub level_ratio: NonZeroU64,
    /// The most deletes of a run above the oldest that a range may be known to pass
    /// between two rows it returns, before the run owes its merge down. The writer's
    /// longest stretch of deletes with no put of the run's own between them is the first
    /// knowledge of that figure, and a range's count of what it passed is the rest.
    pub level_deletes: u64,
    /// The rows of the run below for each delete a run above the oldest may hold, however
    /// its deletes lie, where that is more than `level_deletes`.
    pub level_deletes_share: NonZeroU64,
    /// The charged extent of both logs above which a commit is refused as busy.
    pub backpressure_bytes: u64,
    /// The most an open replays: a commit that would leave both logs more bytes of
    /// records or more entries is refused as busy, unless the logs hold no record.
    pub replay_bytes: u64,
    pub replay_entries: u64,
    /// The most bytes of index pages the listed runs keep beside their roots.
    pub index_cache_bytes: usize,
    /// The most runs the policy lists: six, the most this build reads. The checks seed
    /// five, where a freeze can find the list with no place. A list above six is
    /// refused: the pool of twelve files does not hold seven, and this build refuses
    /// to open or destroy a store whose manifest lists them.
    pub list_runs: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            slice_bytes: 32 * 1024,
            freeze_bytes: 1024 * 1024,
            freeze_entries: 8192,
            freeze_extent: 4 * 1024 * 1024,
            level_bytes: 8 * 1024 * 1024,
            level_ratio: NonZeroU64::new(8).unwrap(),
            level_deletes: 2048,
            level_deletes_share: NonZeroU64::new(16).unwrap(),
            backpressure_bytes: 8 * 1024 * 1024,
            replay_bytes: 3 * 1024 * 1024,
            replay_entries: 3 * 8192,
            index_cache_bytes: 4 * 1024 * 1024,
            list_runs: MAX_RUNS,
        }
    }
}

#[derive(Default)]
struct LeaseRegistry {
    // The worker's file grant names its directory without a path.
    unnamed: LeaseState,
    named: BTreeMap<PathBuf, LeaseState>,
}

impl LeaseRegistry {
    fn registered(&mut self, dir: &Path) -> &mut LeaseState {
        if dir.as_os_str().is_empty() {
            &mut self.unnamed
        } else {
            self.named.get_mut(dir).expect("registered store lease")
        }
    }
}

#[derive(Default)]
struct LeaseState {
    handles: usize,
    exclusive: bool,
    published: (u64, Epoch),
}

impl LeaseState {
    fn release(&mut self) -> bool {
        self.handles -= 1;
        self.exclusive = false;
        self.handles == 0
    }
}

#[derive(Default)]
pub struct Leases(Rc<RefCell<LeaseRegistry>>);

pub struct OpenLease {
    registry: Weak<RefCell<LeaseRegistry>>,
    directory: PathBuf,
}

/// Lease bookkeeping for a directory, selected by its host.
pub trait LeasePolicy {
    type Guard;

    fn exclusive(&self, dir: &Path) -> bool;
    fn claim(&self, dir: &Path, exclusive: bool) -> Result<Self::Guard, Refusal>;
    fn record(&self, dir: &Path, generation: u64, epoch: Epoch);
}

impl LeasePolicy for Leases {
    type Guard = OpenLease;

    fn exclusive(&self, dir: &Path) -> bool {
        let registry = self.0.borrow();
        if dir.as_os_str().is_empty() {
            registry.unnamed.exclusive
        } else {
            registry.named.get(dir).is_some_and(|lease| lease.exclusive)
        }
    }

    fn claim(&self, dir: &Path, exclusive: bool) -> Result<OpenLease, Refusal> {
        let mut registry = self.0.borrow_mut();
        let lease = if dir.as_os_str().is_empty() {
            &mut registry.unnamed
        } else {
            registry.named.entry(dir.to_owned()).or_default()
        };
        if lease.exclusive || exclusive && lease.handles != 0 {
            return Err(Refusal::Busy);
        }
        lease.handles += 1;
        lease.exclusive = exclusive;
        Ok(OpenLease {
            registry: Rc::downgrade(&self.0),
            directory: dir.to_owned(),
        })
    }

    fn record(&self, dir: &Path, generation: u64, epoch: Epoch) {
        let mut registry = self.0.borrow_mut();
        let lease = registry.registered(dir);
        lease.published = lease.published.max((generation, epoch));
    }
}

impl Drop for OpenLease {
    fn drop(&mut self) {
        let Some(registry) = self.registry.upgrade() else {
            return;
        };
        let mut registry = registry.borrow_mut();
        let lease = registry.registered(&self.directory);
        if lease.release() && lease.published == (0, 0) && !self.directory.as_os_str().is_empty() {
            registry.named.remove(&self.directory);
        }
        #[cfg(test)]
        {
            drop(registry);
            checks::next::observe_open("lease released");
        }
    }
}

/// The browser worker has the two manifest handles under an exclusive file grant
/// and keeps at most one open store in its session.
#[cfg(target_arch = "wasm32")]
pub struct WorkerGrant;

#[cfg(target_arch = "wasm32")]
impl LeasePolicy for WorkerGrant {
    type Guard = ();

    fn exclusive(&self, _: &Path) -> bool {
        false
    }

    fn claim(&self, _: &Path, _: bool) -> Result<(), Refusal> {
        Ok(())
    }

    fn record(&self, _: &Path, _: u64, _: Epoch) {}
}

pub struct WebDirectory<H, L = Leases> {
    host: Rc<H>,
    leases: L,
    options: Options,
    commit_slice_limit: usize,
    #[cfg(test)]
    defect: checks::Defect,
}

impl<H> WebDirectory<H> {
    pub fn new(host: H) -> Self {
        Self::with_leases(host, Leases::default(), Options::default())
    }

    pub fn with_options(host: H, options: Options) -> Result<Self, Refusal> {
        Self::with_lease_options(host, Leases::default, options)
    }
}

#[cfg(target_arch = "wasm32")]
impl<H> WebDirectory<H, WorkerGrant> {
    pub fn with_file_grant(host: H) -> Self {
        Self::with_leases(host, WorkerGrant, Options::default())
    }

    pub fn with_granted_options(host: H, options: Options) -> Result<Self, Refusal> {
        Self::with_lease_options(host, || WorkerGrant, options)
    }
}

impl<H, L> WebDirectory<H, L> {
    fn with_leases(host: H, leases: L, options: Options) -> Self {
        Self {
            host: Rc::new(host),
            leases,
            options,
            commit_slice_limit: 1,
            #[cfg(test)]
            defect: checks::Defect::None,
        }
    }

    fn with_lease_options(
        host: H,
        leases: impl FnOnce() -> L,
        options: Options,
    ) -> Result<Self, Refusal> {
        Self::admit(
            &options,
            #[cfg(test)]
            checks::Defect::None,
        )?;
        Ok(Self::with_leases(host, leases(), options))
    }

    fn admit(options: &Options, #[cfg(test)] defect: checks::Defect) -> Result<(), Refusal> {
        if options.slice_bytes < manifest::MAX_BYTES {
            return Err(Refusal::HostFailure(
                "maintenance slice must be at least 184 bytes".into(),
            ));
        }
        let most = MAX_RUNS;
        #[cfg(test)]
        let most = [most, FORMAT_RUNS][usize::from(defect == checks::Defect::ListOfSeven)];
        if !(4..=most).contains(&options.list_runs) {
            return Err(Refusal::HostFailure(
                "the list must be four to six runs: format 1 reserves a count of seven".into(),
            ));
        }
        if options.backpressure_bytes <= exact_store_api::MAX_BATCH_BYTES as u64 {
            return Err(Refusal::HostFailure(
                "backpressure must exceed the 4 MiB batch limit".into(),
            ));
        }
        Ok(())
    }
    /// Limits the maintenance slices one pressured commit may run. The default
    /// is one. Zero leaves all maintenance to the caller.
    pub fn with_commit_slice_limit(mut self, limit: usize) -> Self {
        self.commit_slice_limit = limit;
        self
    }
}

#[derive(Debug)]
pub struct OpenFailure {
    pub refusal: Refusal,
    pub during_repair: bool,
}

impl From<Refusal> for OpenFailure {
    fn from(refusal: Refusal) -> Self {
        Self {
            refusal,
            during_repair: false,
        }
    }
}

pub struct WebStore<F, L = OpenLease> {
    files: RefCell<F>,
    state: Manifest,
    slot: FileNumber,
    log: log::Log,
    rows: Rows,
    /// The runs the manifest lists, newest first.
    runs: Vec<run::Run>,
    read_checksums: std::cell::OnceCell<Rc<format::Wide>>,
    frozen: Rows,
    frozen_extent: u64,
    /// The frozen log's bytes of records.
    frozen_records: u64,
    #[cfg(test)]
    prepared_cut: Option<u64>,
    /// The entries the ranges have stepped over, returned or not.
    #[cfg(test)]
    stepped: std::cell::Cell<usize>,
    /// The deletes the published jobs met with a run behind their output, those of
    /// them they did not write, and the runs they asked.
    #[cfg(test)]
    spared: [u64; 3],
    /// The flush: the job that takes the frozen memtable.
    rewrite: Option<Rewrite>,
    /// The merge between levels, which a flush runs ahead of.
    merge: Option<Rewrite>,
    /// The lowest file number no log and no job's output has taken.
    ahead: FileNumber,
    /// The job a check has chosen in place of maintenance's own.
    #[cfg(test)]
    plan: Option<Job>,
    /// A check has chosen a job, so maintenance starts no merge of its own.
    #[cfg(test)]
    chosen: bool,
    /// The files a published run replaced, to hand back in the next maintenance call.
    retired: Option<[Option<FileNumber>; FORMAT_RUNS + 1]>,
    options: Options,
    commit_slice_limit: usize,
    stopped: Option<Refusal>,
    requests: Requests,
    finished_cursor: usize,
    quota: space::Quota<F>,
    /// A commit was refused for room that maintenance can clear, so a rewrite is owed.
    pressed: bool,
    backpressure_count: u64,
    written: (u64, u64),
    shared: u64,
    _lease: L,
    #[cfg(test)]
    defect: checks::Defect,
}

/// File preparation and reclamation to serve between store calls.
#[derive(Default)]
pub struct Requests {
    needed: Vec<FileNumber>,
    finished: Vec<FileNumber>,
}

impl FileRequests for Requests {
    fn needed(&self) -> &[FileNumber] {
        &self.needed
    }

    fn finished(&self) -> &[FileNumber] {
        &self.finished
    }
}

impl<F, L> WebStore<F, L> {
    /// Number of commits this handle acknowledged after running maintenance for space.
    pub fn backpressure_count(&self) -> u64 {
        self.backpressure_count
    }
}

impl<F, L> FileRequests for WebStore<F, L> {
    fn needed(&self) -> &[FileNumber] {
        self.requests.needed()
    }

    fn finished(&self) -> &[FileNumber] {
        self.requests.finished()
    }
}

/// The manifests as one read found them. An open that is given them reads the slots no
/// second time: its host holds both slots from that read to the open.
pub struct Manifests(Option<(FileNumber, Manifest)>);

impl Manifests {
    /// The initial log to open ahead, where no manifest names a log.
    pub fn first_log(&self) -> Option<FileNumber> {
        match self.0 {
            Some((_, state)) => state.log.is_none().then_some(state.next - 1),
            None => Some(2),
        }
    }

    /// The recorded epoch of the newest valid manifest, or `None` when neither slot is valid.
    pub fn epoch(&self) -> Option<Epoch> {
        self.0.map(|(_, state)| state.epoch)
    }
}

impl<H: Host, L: LeasePolicy> WebDirectory<H, L> {
    fn latest(&self, files: &mut H::Files) -> Result<Option<(FileNumber, Manifest)>, Refusal> {
        manifest::latest(
            files,
            #[cfg(test)]
            self.defect,
        )
    }

    /// With both manifest handles open, reads the manifests.
    pub fn read_manifests(&self, dir: &Path) -> Result<Manifests, Refusal> {
        let mut files = self.host.files(dir)?;
        Ok(Manifests(self.latest(&mut files)?))
    }

    /// Publishes the empty directory and returns the host's removal requests. Refused,
    /// with no file changed, by a slot or a named file in a format this build does not read.
    pub fn destroy_checked(&self, dir: &Path) -> Result<Requests, Refusal> {
        if self.leases.exclusive(dir) || self.host.busy(dir) {
            return Err(Refusal::Busy);
        }
        let mut files = self.host.files(dir)?;
        let present = files.present();
        if !present.contains(&0) || !present.contains(&1) {
            return Err(Refusal::Busy);
        }
        let latest = self.latest(&mut files)?;
        let Some((slot, state)) = latest else {
            check_empty(&mut files, &present)?;
            return Ok(requests(&present, &[2], 2));
        };
        if state.destroyed() {
            return Ok(requests(&present, &[state.next - 1], state.next - 1));
        }
        // A named file in a format this build does not read is a later build's, and live.
        let logs = [state.frozen, Some(state.log.unwrap_or(state.next - 1))];
        let runs = state.runs().map(|run| run.number);
        let named = runs.chain(logs.into_iter().flatten());
        #[cfg(test)]
        let named = named.filter(|_| self.defect != checks::Defect::DestroyReadsNoNamedFile);
        for file in named {
            readable(&mut files, file)?;
        }
        let live = next_number(&present, state.next)?;
        let state = Manifest {
            first: 0,
            runs: [None; FORMAT_RUNS],
            frozen: None,
            next: live.checked_add(1).ok_or(Refusal::Full)?,
            ..advance(state, 0, None)?
        };
        publish(
            &mut files,
            slot,
            state,
            #[cfg(test)]
            self.defect,
        )?;
        Ok(requests(&present, &[], live))
    }

    pub fn open_checked(
        &self,
        dir: &Path,
        epoch: Epoch,
    ) -> Result<WebStore<H::Files, L::Guard>, OpenFailure>
    where
        H: 'static,
    {
        self.open_read(dir, epoch, None)
    }

    /// An open from manifests already read, or from a read of its own.
    pub fn open_read(
        &self,
        dir: &Path,
        epoch: Epoch,
        read: Option<Manifests>,
    ) -> Result<WebStore<H::Files, L::Guard>, OpenFailure>
    where
        H: 'static,
    {
        let lease = self.leases.claim(dir, false)?;
        self.open_selected(dir, Some(epoch), read, lease, None)
            .map(|opened| opened.expect("an unchecked open cannot decline").0)
    }

    fn open_selected(
        &self,
        dir: &Path,
        requested: Option<Epoch>,
        read: Option<Manifests>,
        lease: L::Guard,
        admit: Option<&mut Admission<'_>>,
    ) -> Result<Option<(WebStore<H::Files, L::Guard>, Epoch)>, OpenFailure>
    where
        H: 'static,
    {
        let next_writer = requested.is_none();
        let mut files = self.host.files(dir)?;
        let present = files.present();
        if !present.contains(&0) || !present.contains(&1) {
            return Err(Refusal::Busy.into());
        }
        let latest = match read {
            Some(read) => read.0,
            None => self.latest(&mut files)?,
        };
        let (slot, state) = match latest {
            Some((slot, state)) => (slot, state),
            None => {
                check_empty(&mut files, &present)?;
                (
                    1,
                    Manifest {
                        generation: 0,
                        epoch: 0,
                        next: 3,
                        log: None,
                        first: 1,
                        runs: [None; FORMAT_RUNS],
                        frozen: None,
                    },
                )
            }
        };
        let epoch = match requested {
            Some(epoch) => epoch,
            None => state
                .epoch
                .checked_add(1)
                .ok_or_else(|| damage("the epoch cannot advance"))?,
        };
        let live = state.log.unwrap_or(state.next - 1);
        self.check_epoch(epoch, state.epoch)?;
        let claim = true;
        #[cfg(test)]
        let claim = claim && self.defect != checks::Defect::DuplicateWriter;
        if claim {
            self.host.claim_writer(&mut files, epoch)?;
        }
        let next = next_number(&present, state.next)?;
        let finished: Vec<_> = present
            .iter()
            .copied()
            .filter(|&n| n > 1 && n != live && !state.names(n) && !space::kept!(files, n))
            .collect();
        let quota = space::Quota::open(&mut files, &self.host, &finished)?;
        // Each run is verified in the list's order against the run listed before it.
        let mut runs: Vec<run::Run> = Vec::new();
        let listed = state.runs().count();
        for file in state.runs() {
            let newer = runs.last().map(|newer| newer.last).ok_or(state.first);
            runs.push(run::Run::open(
                &mut files,
                file,
                (
                    newer,
                    runs.len() + 1 == listed,
                    #[cfg(unix)]
                    0,
                ),
                self.options.index_cache_bytes,
                #[cfg(test)]
                self.defect,
            )?);
        }
        #[cfg(test)]
        if self.defect == checks::Defect::OpenedByCount {
            runs.iter().for_each(|run| run.adjacent.set(run.deletes));
        }
        #[cfg(test)]
        if self.defect == checks::Defect::ExtraRunReadOnOpen {
            if let Some(run) = runs.first() {
                run.blocks(&mut files);
            }
        }
        #[cfg(test)]
        if self.defect == checks::Defect::ExtraOpenLength && latest.is_some() {
            files.len(live).map_err(file_error)?;
        }
        let mut frozen = Rows::default();
        let (mut frozen_extent, mut frozen_records) = (0, 0);
        let mut first = state.first.max(1);
        if let Some(file) = state.frozen {
            let head =
                log::head(&mut files, file, false)?.ok_or_else(|| damage("missing frozen log"))?;
            self.check_epoch(epoch, head.epoch)?;
            if head.first != first {
                return Err(damage("frozen log starts at the wrong commit").into());
            }
            let (last, rows, keep) = log::validate(
                &mut files,
                file,
                &head,
                #[cfg(test)]
                self.defect,
            )?;
            if keep != head.extent {
                return Err(damage("frozen log has a rejected suffix").into());
            }
            first = last.number.checked_add(1).ok_or(Refusal::Full)?;
            frozen_extent = boundary(last.end)?;
            frozen_records = last.record_bytes;
            frozen = rows;
        }
        let head = log::head(&mut files, live, state.log.is_none())?;
        let (log, rows, repair) = if let Some(head) = head {
            self.check_epoch(epoch, head.epoch)?;
            if head.first != first {
                return Err(damage("live log starts at the wrong commit").into());
            }
            if epoch != state.epoch || state.log.is_none() {
                advance(state, epoch, Some(live))?;
            }
            let (log, rows, keep) = log::validate(
                &mut files,
                live,
                &head,
                #[cfg(test)]
                self.defect,
            )?;
            (log, rows, Some((head.extent, keep)))
        } else {
            (log::Log::default(), Rows::default(), None)
        };
        let mut store = WebStore {
            quota,
            pressed: false,
            backpressure_count: 0,
            written: (0, 0),
            shared: 0,
            _lease: lease,
            files: RefCell::new(files),
            state,
            slot,
            log,
            rows,
            runs,
            read_checksums: std::cell::OnceCell::new(),
            frozen,
            frozen_extent,
            frozen_records,
            #[cfg(test)]
            prepared_cut: None,
            #[cfg(test)]
            stepped: std::cell::Cell::new(0),
            #[cfg(test)]
            spared: [0; 3],
            #[cfg(test)]
            plan: None,
            #[cfg(test)]
            chosen: false,
            finished_cursor: 0,
            options: self.options,
            commit_slice_limit: self.commit_slice_limit,
            rewrite: None,
            merge: None,
            ahead: next,
            retired: None,
            stopped: None,
            requests: Requests {
                needed: Vec::new(),
                finished,
            },
            #[cfg(test)]
            defect: self.defect,
        };
        let batch = match admit.map_or(OpenDecision::Accept, |check| check(&store)) {
            OpenDecision::Reject => return Ok(None),
            OpenDecision::Accept => None,
            OpenDecision::Commit(batch) => Some(batch),
        };
        // A first store has no epoch to keep: it reserves its writer's, and names its log
        // in a manifest only once the batch is in it.
        let initial = batch.is_some() && state.generation == 0;
        #[cfg(test)]
        let initial = initial && self.defect != checks::Defect::FirstPublishedBeforeInitialization;
        let working_epoch = if batch.is_some() && !initial {
            state.epoch
        } else {
            epoch
        };
        #[cfg(test)]
        let working_epoch = if self.defect == checks::Defect::PublishBeforeInitialization {
            epoch
        } else {
            working_epoch
        };
        if let (true, Some(batch)) = (initial, &batch) {
            // Space for the batch is settled before any flush: refused, no manifest exists.
            let empty = std::mem::replace(&mut store.log.end, format::UNIT);
            store.reserve(store.reservation(batch, Durability::Strict), &mut false)?;
            store.log.end = empty;
        }
        {
            let files = store.files.get_mut();
            if let Some((extent, keep)) = repair {
                match log::repair(
                    files,
                    live,
                    extent,
                    keep,
                    store.log,
                    #[cfg(test)]
                    self.defect,
                )? {
                    Some(log) => store.log = log,
                    None if next_writer => return Err(Refusal::Full.into()),
                    None => {
                        store.stopped = Some(Refusal::Full);
                        store.requests.finished.clear();
                    }
                }
            } else {
                let bootstrap_epoch = 0;
                #[cfg(test)]
                let bootstrap_epoch = if self.defect == checks::Defect::PrematureEpoch {
                    epoch
                } else {
                    bootstrap_epoch
                };
                if state.generation == 0 || state.destroyed() {
                    let reserved = if next_writer {
                        working_epoch
                    } else {
                        bootstrap_epoch
                    };
                    let reservation = advance(state, reserved, None)?;
                    advance(reservation, working_epoch, Some(live))?;
                    store.slot = publish(
                        files,
                        slot,
                        reservation,
                        #[cfg(test)]
                        self.defect,
                    )?;
                    store.state = reservation;
                } else {
                    advance(state, working_epoch, Some(live))?;
                }
                store.log = log::initialize(files, live, bootstrap_epoch, 0)?;
            }
        }
        if !initial {
            store.publish_epoch(working_epoch, live)?;
        }
        store.share_cache();
        if store.state.frozen.is_some() {
            // A flush cut short begins again, with the job this list now gives it.
            let job = store.flush_job().unwrap_or(Job::all(store.runs.len()));
            store.begin(first - 1, job);
            if store.stopped.is_some() {
                store.requests.needed.clear();
            }
        } else if store.stopped.is_none() {
            store.requests.needed = upcoming(next);
        }
        if let Some(batch) = batch {
            #[cfg(test)]
            if initial && self.defect == checks::Defect::LiveBeforeBatch {
                store.publish_epoch(epoch, live)?;
            }
            store.commit(&batch, Durability::Strict)?;
            let live = (store.state.log)
                .or(initial.then_some(live))
                .ok_or_else(|| damage("the open lost its live log"))?;
            // The batch is flushed: the manifest naming it may reach the medium whatever
            // its write or flush answers, so a refusal for space is no definite answer.
            store
                .publish_epoch(epoch, live)
                .map_err(|error| match error {
                    Refusal::Full => Refusal::HostFailure(
                        "the manifest naming the open's batch may be published: out of space"
                            .into(),
                    ),
                    error => error,
                })?;
        }
        self.leases
            .record(dir, store.state.generation, store.state.epoch);
        Ok(Some((store, epoch)))
    }

    fn check_epoch(&self, requested: Epoch, recorded: Epoch) -> Result<(), Refusal> {
        #[cfg(test)]
        if self.defect == checks::Defect::LowerEpoch {
            return Ok(());
        }
        fence(requested, recorded)
    }
}

impl<H: Host + 'static> WebDirectory<H> {
    /// Takes the next epoch using manifests already read under the host's exclusive
    /// file grant. The grant must still be held when this call is made. A superseded
    /// read must be refreshed under the grant.
    pub fn open_next_read(
        &self,
        dir: &Path,
        read: Manifests,
    ) -> Result<(WebStore<H::Files>, Epoch), OpenFailure> {
        self.open_next_selected(dir, Some(read), None)
            .map(|opened| opened.expect("an unchecked open cannot decline"))
    }

    pub fn open_next_read_when(
        &self,
        dir: &Path,
        read: Manifests,
        admit: &mut Admission<'_>,
    ) -> Result<Option<(WebStore<H::Files>, Epoch)>, OpenFailure> {
        self.open_next_selected(dir, Some(read), Some(admit))
    }

    fn open_next_selected(
        &self,
        dir: &Path,
        read: Option<Manifests>,
        admit: Option<&mut Admission<'_>>,
    ) -> Result<Option<(WebStore<H::Files>, Epoch)>, OpenFailure> {
        let lease = self.leases.claim(dir, true)?;
        if self.host.busy(dir) {
            return Err(Refusal::Busy.into());
        }
        if let Some(read) = &read {
            let (generation, epoch) = read
                .0
                .map_or((0, 0), |(_, state)| (state.generation, state.epoch));
            let published = self.leases.0.borrow_mut().registered(dir).published;
            if generation <= published.0 {
                fence(epoch, published.1)?;
            }
        }
        self.open_selected(dir, None, read, lease, admit)
    }
}

fn publish(
    files: &mut impl FileLayer,
    prev: FileNumber,
    state: Manifest,
    #[cfg(test)] defect: checks::Defect,
) -> Result<FileNumber, Refusal> {
    let slot = 1 - prev;
    #[cfg(test)]
    let slot = if defect == checks::Defect::OverwriteManifest && state.generation > 2 {
        prev
    } else {
        slot
    };
    manifest::write(files, slot, state)?;
    #[cfg(test)]
    if state.destroyed() && defect == checks::Defect::UnflushedDestroy {
        return Ok(slot);
    }
    write_span!(Sync, 0, files.flush(slot)).map_err(file_error)?;
    Ok(slot)
}

impl<F: FileLayer, L> WebStore<F, L> {
    fn publish_epoch(&mut self, epoch: Epoch, live: FileNumber) -> Result<(), Refusal> {
        if self.stopped.is_none() && (epoch != self.state.epoch || self.state.log.is_none()) {
            #[cfg(test)]
            let takeover = epoch > self.state.epoch && self.state.log.is_some();
            let files = self.files.get_mut();
            let state = advance(self.state, epoch, Some(live))?;
            self.slot = publish(
                files,
                self.slot,
                state,
                #[cfg(test)]
                self.defect,
            )?;
            self.state = state;
            #[cfg(test)]
            if takeover && self.defect == checks::Defect::ExtraTakeoverFlush {
                files.flush(self.slot).map_err(file_error)?;
            }
        }
        Ok(())
    }
}

fn advance(state: Manifest, epoch: Epoch, log: Option<FileNumber>) -> Result<Manifest, Refusal> {
    let generation = state.generation.checked_add(1).ok_or(Refusal::Full)?;
    Ok(Manifest {
        generation,
        epoch,
        log,
        first: state.first.max(1),
        ..state
    })
}

fn fence(requested: Epoch, recorded: Epoch) -> Result<(), Refusal> {
    if requested < recorded {
        return Err(Refusal::Superseded {
            requested,
            recorded,
        });
    }
    Ok(())
}

impl<H: Host + 'static> StoreDirectory for WebDirectory<H> {
    type Handle = WebStore<H::Files>;

    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Self::Handle, Refusal> {
        self.open_checked(dir, epoch)
            .map_err(|failure| failure.refusal)
    }

    /// Uses the host's file grant and refuses Busy while another handle holds the directory.
    fn open_next(&self, dir: &Path) -> Result<(Self::Handle, Epoch), Refusal> {
        self.open_next_selected(dir, None, None)
            .map(|opened| opened.expect("an unchecked open cannot decline"))
            .map_err(|failure| failure.refusal)
    }

    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, Refusal> {
        self.open_next_selected(dir, None, Some(admit))
            .map_err(|failure| failure.refusal)
    }

    fn close(&self, _: Self::Handle) -> Result<(), Refusal> {
        Ok(())
    }

    fn destroy(&self, dir: &Path) -> Result<(), Refusal> {
        self.destroy_checked(dir).map(|_| ())
    }
}

/// Refuses a file whose header holds its checksum and states a format this build does not
/// read (LLP 1172.026.004.000 §4, steps 3 and 4), by one read of its 16 bytes. A file
/// that is missing, shorter than a header, not a byte store's, under a damaged header or
/// of any kind this build writes is not refused: a destroy clears a broken store.
fn readable(files: &mut impl FileLayer, file: FileNumber) -> Result<(), Refusal> {
    use exact_store_files::Refusal::{NotFound, ShortRead};
    let mut header = [0; 16];
    let read = files.read(file, 0, &mut header);
    match read.map(|()| format::kind(&header)) {
        Ok(Err(refusal @ Refusal::UnsupportedFormat { .. })) => Err(refusal),
        Ok(_) | Err(NotFound | ShortRead) => Ok(()),
        Err(error) => Err(file_error(error)),
    }
}

fn next_number(present: &[FileNumber], next: FileNumber) -> Result<FileNumber, Refusal> {
    let largest = present.iter().copied().max().unwrap_or(1);
    Ok(next.max(largest.checked_add(1).ok_or(Refusal::Full)?))
}

fn requests(present: &[FileNumber], live: &[FileNumber], needed: FileNumber) -> Requests {
    Requests {
        needed: vec![needed],
        finished: present
            .iter()
            .copied()
            .filter(|n| *n > 1 && !live.contains(n))
            .collect(),
    }
}

fn check_empty(files: &mut impl FileLayer, present: &[FileNumber]) -> Result<(), Refusal> {
    for &number in present.iter().filter(|&&number| number > 1) {
        if files.len(number).map_err(file_error)? != 0 {
            return Err(damage("neither manifest identifies the files"));
        }
    }
    Ok(())
}

fn required_writer(
    files: &mut impl FileLayer,
    state: Manifest,
    #[cfg(test)] defect: checks::Defect,
) -> Result<(), Refusal> {
    let latest = manifest::latest(
        files,
        #[cfg(test)]
        defect,
    )?;
    let (_, current) = latest.ok_or_else(|| damage("neither manifest is valid"))?;
    fence(state.epoch, current.epoch)?;
    #[cfg(test)]
    if defect == checks::Defect::UnnamedLog
        && state.frozen == current.log
        && state.epoch == current.epoch
    {
        return Ok(());
    }
    if current != state {
        return Err(damage("writer no longer matches the live manifest"));
    }
    Ok(())
}

const UNCERTAIN_SPACE: &str =
    "host ran out of space after a log write or flush began; reopen to recover";

fn append_error(error: exact_store_files::Refusal) -> Refusal {
    if error == exact_store_files::Refusal::NoSpace {
        return Refusal::HostFailure(UNCERTAIN_SPACE.into());
    }
    file_error(error)
}

impl<F: FileLayer + FileInventory, L> WebStore<F, L> {
    /// What a host paces maintenance by (LLP 1172.026.004 §5).
    pub fn written(&self) -> Pace {
        let ((records, entries), options) = (self.replay(), &self.options);
        let part = |held: u64, bound: u64| held.saturating_mul(Pace::FULL) / bound.max(1);
        let held = part(records, options.replay_bytes)
            .max(part(entries, options.replay_entries))
            .max(part(self.uncompacted(), options.backpressure_bytes));
        Pace {
            added: self.written.0,
            shared: self.shared,
            maintained: self.written.1,
            held,
            owes: self.owes_work(),
        }
    }

    fn live(&self) -> FileNumber {
        self.state.log.unwrap_or(self.state.next - 1)
    }

    fn check_writer(&mut self) -> Result<(), Refusal> {
        #[cfg(test)]
        let live = self.live();
        let files = self.files.get_mut();
        required_writer(
            files,
            self.state,
            #[cfg(test)]
            self.defect,
        )?;
        #[cfg(test)]
        if self.defect == checks::Defect::ExtraRead {
            files.len(live).map_err(file_error)?;
        }
        Ok(())
    }

    fn append(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        let live = self.live();
        let files = self.files.get_mut();
        let number = self.log.number.checked_add(1).ok_or(Refusal::Full)?;
        #[cfg(feature = "observe")]
        let log = observe::write::span(observe::write::Cause::Log, 0);
        let (bytes, crc, record_bytes) = log::encode(batch, &self.log, number);
        let end = self
            .log
            .end
            .checked_add(bytes.len() as u64)
            .ok_or(Refusal::Full)?;
        let strict = durability == Durability::Strict;
        let (next, through) = if strict {
            (boundary(end)?, number)
        } else {
            (end, self.log.through)
        };
        #[cfg(test)]
        if self.defect == checks::Defect::ApplyBeforeWrite {
            for (key, value) in batch.entries() {
                self.rows.apply(key, value);
            }
        }
        write_span!(Write, bytes.len(), files.write(live, self.log.end, &bytes))
            .map_err(append_error)?;
        drop(bytes);
        let flush = strict;
        #[cfg(test)]
        let flush = flush && self.defect != checks::Defect::EarlyAck;
        if flush {
            write_span!(Sync, 0, files.flush(live)).map_err(append_error)?;
        }
        #[cfg(feature = "observe")]
        log.bytes(record_bytes);
        self.written.0 += next - self.log.end;
        // Saturating: a store may be configured with no bound on what an open replays.
        let (entries, options) = (batch.entries().count() as u64, &self.options);
        let share = entries.saturating_mul(options.replay_bytes) / options.replay_entries.max(1);
        self.shared = self.shared.saturating_add(share);
        self.log = log::Log {
            end: next,
            record_bytes: self.log.record_bytes + record_bytes,
            number,
            through,
            previous: crc,
        };
        #[cfg(feature = "observe")]
        let _span = observe::write::span(observe::write::Cause::Rows, record_bytes);
        for (key, value) in batch.entries() {
            #[cfg(test)]
            if self.defect == checks::Defect::ReplayPerEntry {
                std::hint::black_box(key.to_vec());
            }
            self.rows.apply(key, value);
        }
        Ok(())
    }
}

impl<F: FileLayer + FileInventory, L> Store for WebStore<F, L> {
    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        validate_key(key)?;
        self.get_row(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.get_rows(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.scan(range, visit)
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        if let Some(refusal) = &self.stopped {
            #[cfg(test)]
            if self.defect == checks::Defect::ForgetRefusal {
                return Err(Refusal::HostFailure(
                    "open the store again after a refused commit".into(),
                ));
            }
            return Err(refusal.clone());
        }
        if let Err(error) = self.check_writer() {
            self.stopped = Some(error.clone());
            return Err(error);
        }
        let mut waited = false;
        #[cfg(test)]
        if self.defect == checks::Defect::BelowBoundMaintenance && self.owes_work() {
            self.maintenance_step(false)?;
        }
        let flush_only = durability == Durability::Strict && batch.entries().next().is_none();
        #[cfg(test)]
        let flush_only = flush_only && self.defect != checks::Defect::BlockFlushOnly;
        let already_flushed = self.log.through == self.log.number;
        #[cfg(test)]
        let already_flushed = already_flushed && self.defect != checks::Defect::RepeatPressureFlush;
        // Over either bound of the logs: their charged extent, or what an open replays.
        let record = log::measure(batch);
        let over = |store: &Self| {
            store.uncompacted() > store.options.backpressure_bytes || store.replay_over(record)
        };
        if flush_only && already_flushed && over(self) {
            return Ok(());
        }
        let reservation = self.reservation(batch, durability);
        #[cfg(test)]
        if self.defect == checks::Defect::HalfOnFull
            && self.reserve(reservation, &mut false).is_err()
        {
            if let Some((key, value)) = batch.entries().next() {
                self.rows.apply(key, value);
            }
        }
        // The host is asked once for a commit, whatever its slices begin.
        let mut asked = false;
        self.reserve(reservation, &mut asked)?;
        if !flush_only {
            let limit = self.commit_slice_limit;
            #[cfg(test)]
            let limit = if self.defect == checks::Defect::UnboundedCommit {
                usize::MAX
            } else {
                limit
            };
            for _ in 0..limit {
                if !over(self) {
                    break;
                }
                match self.maintenance_step(true) {
                    Ok(Slice::Waiting) => return Err(Refusal::Busy),
                    Ok(Slice::Full) => return Err(Refusal::Full),
                    Ok(Slice::More | Slice::Idle) => waited = true,
                    Err(Refusal::Full) => {
                        let refusal = Refusal::HostFailure(
                            "space ran out during maintenance; reopen before retrying the commit"
                                .into(),
                        );
                        self.stopped = Some(refusal.clone());
                        return Err(refusal);
                    }
                    Err(error) => return Err(error),
                }
                // The slice may have read the first figure a host states: it holds the batch too.
                let stated = reservation.or_else(|| self.reservation(batch, durability));
                #[cfg(test)]
                let stated =
                    [stated, reservation][usize::from(self.defect == checks::Defect::BatchUnheld)];
                self.reserve(stated, &mut asked)?;
            }
            if over(self) {
                return Err(Refusal::Busy);
            }
        }
        let result = self.append(batch, durability);
        #[cfg(test)]
        if self.defect == checks::Defect::Retry {
            return result;
        }
        self.stopped = result.as_ref().err().cloned();
        if result.is_ok() && waited {
            self.backpressure_count = self.backpressure_count.saturating_add(1);
        }
        result
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        match self.maintenance_step(false)? {
            Slice::Full => Err(Refusal::Full),
            step => Ok(step != Slice::Idle),
        }
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.file_space()
    }
}

#[cfg(test)]
#[allow(unsafe_code)]
#[path = "../tests/measure/mod.rs"]
mod measure;

#[cfg(test)]
#[path = "../tests/checks/mod.rs"]
mod checks;

#[cfg(unix)]
pub mod native;

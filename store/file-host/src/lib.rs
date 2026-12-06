//! Numbered native files for the byte-store comparison.
#![cfg(unix)]
#![forbid(unsafe_code)]

#[allow(dead_code)]
#[path = "../../web-host/src/debt.rs"]
mod browser_debt;
mod debt;
mod disk;
#[cfg(test)]
mod fault;
#[cfg(test)]
mod held_tests;
#[cfg(test)]
mod service_tests;

mod pool;

use browser_debt::{share, Debt};
#[cfg(any(test, feature = "observe"))]
pub use debt::ServiceSeed;
use debt::{Request, Service};
use disk::{host_error, Disk};
use exact_store_api::{
    Admission, Batch, Durability, EmptyStore, Epoch, OpenDecision, Range, Refusal, Space, Store,
    StoreDirectory, Value,
};
use exact_store_files::FileRequests;
use exact_store_web::native::runs::{Config, Native};
use exact_store_web::{Host, Options, WebDirectory};
use std::{cell::RefCell, path::Path};

/// Each log's number, synced end and whether it owes a witness, the live log's number, and
/// the witnesses written: at a freeze, the deadline, idle and a seeded slice.
#[cfg(any(test, feature = "observe"))]
#[derive(Clone, Debug, Default)]
pub struct Witnesses {
    pub live: u32,
    pub segment: u32,
    pub root: u64,
    pub extent: u64,
    pub dead_prefix: u64,
    pub live_span: u64,
    pub logs: Vec<(u32, u64, bool)>,
    /// The file and synced end named by the root when the frozen log is apart.
    pub frozen_end: Option<(u32, u64)>,
    pub counts: [u64; 4],
    /// What retirement did, and the names unlinked and not yet carried, with their lengths.
    pub retired: Retired,
    pub unlinked: Vec<(String, u64)>,
    /// The end of the live log's written room, and the fills written and their bytes.
    pub filled: u64,
    pub fills: u64,
    pub fill_bytes: u64,
}

/// Retirement's work (LLP 1172.026.004.002.003 §10): the retired files unlinked; of them,
/// those a directory sync made for another cause carried (a staging's, a freeze's, a
/// recovery's) and those retirement's own syncs carried; and retirement's own directory
/// syncs: before an unlink past the cap, after one of a file over 16 MiB, at idle and
/// close, and a sweep's.
#[cfg(any(test, feature = "observe"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Retired {
    pub unlinked: u64,
    pub carried: u64,
    pub synced: u64,
    pub syncs: u64,
    /// The times the worker reached idle, after which nothing is outstanding.
    pub idles: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Io {
    pub read_calls: u64,
    pub read_bytes: u64,
    /// Extents of run files advised before the reads that follow.
    pub advised: u64,
    pub write_calls: u64,
    pub write_bytes: u64,
    /// Bytes written when idle copies a live segment and publishes its replacement.
    pub idle_log_bytes: u64,
    /// Zeros the log's fill wrote ahead of its end (LLP 1172.026.004.002.003 §4).
    pub fill_log_bytes: u64,
    pub run_allocations: u64,
    pub run_allocated_bytes: u64,
    pub sync_calls: u64,
    pub renames: u64,
    pub directory_syncs: u64,
    /// Names unlinked: a retirement's with no directory sync of its own.
    pub unlinks: u64,
    pub maintenance_slices: u64,
    /// Native run-file descriptors opened, at a first use or again after the cap closed one.
    pub run_opens: u64,
    /// Of those, opened again after the cap closed them.
    pub reopens: u64,
    /// Run-file descriptors the cap closed, and of them those a call closed after using.
    pub closes: u64,
    pub call_closes: u64,
    /// The most run files one call used, and the most descriptors the handle held at once.
    pub most_call_files: u64,
    pub most_descriptors: u64,
}

struct Locked(Disk);

impl Host for Locked {
    type Files = Disk;

    fn files(&self, _: &Path) -> Result<Disk, Refusal> {
        Ok(self.0.clone())
    }

    fn claim_writer(&self, _: &mut Disk, _: Epoch) -> Result<(), Refusal> {
        // The lock covers the inventory and manifest read as well as the writer.
        Ok(())
    }

    fn busy(&self, _: &Path) -> bool {
        // Only an operation already holding the lease can construct this host.
        false
    }

    fn allowance(&self, files: &Disk) -> Option<u64> {
        let held = files.allowance_held();
        Some(
            files
                .available()
                .map_or(held, |free| free.saturating_add(held)),
        )
    }
}

#[derive(Default)]
pub struct Directory {
    options: Options,
    parts: Config,
    /// The seed: format 2's guard reads headers alone, not names.
    #[cfg(test)]
    pub(crate) unguarded_names: bool,
}

impl Directory {
    pub fn with_options(options: Options) -> Self {
        Self {
            options,
            ..Self::default()
        }
    }

    /// Whether format 2's guard reads names as well as headers.
    fn guarded(&self) -> bool {
        #[cfg(test)]
        return !self.unguarded_names;
        #[cfg(not(test))]
        true
    }

    fn engine(&self, disk: &Disk) -> Result<WebDirectory<Locked>, Refusal> {
        let host = Locked(disk.clone());
        match disk {
            Disk::One(_) => WebDirectory::with_options(host, self.options),
            Disk::Two(_) => Ok(WebDirectory::with_options(
                host,
                debt::native_options(self.options),
            )?
            .with_commit_slice_limit(0)),
        }
    }

    fn open_disk(&self, disk: Disk, dir: &Path, epoch: Epoch) -> Result<Handle, Refusal> {
        self.open_disk_at(disk, dir, Some(epoch))
            .map(|(handle, _)| handle)
    }

    fn open_disk_at(
        &self,
        disk: Disk,
        dir: &Path,
        epoch: Option<Epoch>,
    ) -> Result<(Handle, Epoch), Refusal> {
        // Fail open if the OS cannot price the volume. A later unavailable estimate
        // reserves no additional space until the host can read it again.
        disk.available().map_err(host_error)?;
        let engine = self.engine(&disk)?;
        // A slot or reserved log found empty may be one an ended call made and never named
        // durably: its name is synced before a successor epoch is published, as a new one is.
        let mut new_numbered_name = disk.found_empty(0) || disk.found_empty(1);
        new_numbered_name |= disk.create(0)?;
        new_numbered_name |= disk.create(1)?;
        let manifests = exact_store_web::native::runs::opening(engine.read_manifests(dir)?, &disk)?;
        if let Some(first) = manifests.first_log() {
            if epoch.is_none() && manifests.epoch() == Some(Epoch::MAX) {
                return Err(Refusal::CannotRecover("the epoch cannot advance".into()));
            }
            new_numbered_name |= disk.found_empty(first);
            new_numbered_name |= disk.create(first)?;
        }
        if epoch.is_none() {
            disk.sync_new_names(new_numbered_name)?;
        }
        let opened = match epoch {
            Some(epoch) => engine
                .open_read(dir, epoch, Some(manifests))
                .map(|store| (store, epoch)),
            None => engine.open_next_read(dir, manifests),
        };
        let (store, epoch) = match opened {
            Ok(opened) => opened,
            Err(error) => return Err(error.refusal),
        };
        match self.handle(disk, store) {
            Ok(handle) => Ok((handle, epoch)),
            Err(error) => Err(error),
        }
    }

    fn handle(
        &self,
        disk: Disk,
        store: exact_store_web::WebStore<Disk>,
    ) -> Result<Handle, Refusal> {
        let store = match Native::new(store, self.parts.clone()) {
            Ok(store) => store,
            Err(error) => return Err(error),
        };
        let mut debt = Debt::default();
        let size = disk.held();
        debt.open(store.written(), size);
        // The worker serves no file request on open. The first maintenance or
        // accepted commit supplies one; an unserved request keeps idle work alive.
        Ok(Handle {
            store,
            disk,
            debt: RefCell::new(debt),
            service: Service::default(),
            options: self.options,
            #[cfg(any(test, feature = "observe"))]
            slices: Default::default(),
            #[cfg(any(test, feature = "observe"))]
            peak_size: size,
        })
    }
}

/// Files a checked open made for its read: removed when the open ends, refused or
/// aborted, before its check accepted and their names were made durable.
struct Made(Disk, Vec<u32>);

impl Drop for Made {
    fn drop(&mut self) {
        for &number in &self.1 {
            let _ = self.0.remove(number);
        }
    }
}

impl StoreDirectory for Directory {
    type Handle = Handle;

    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Handle, Refusal> {
        self.open_disk(Disk::open_by(dir, self.guarded())?, dir, epoch)
    }

    /// Refuses Busy before reading numbered files. The disk keeps the writer lease.
    fn open_next(&self, dir: &Path) -> Result<(Handle, Epoch), Refusal> {
        self.open_disk_at(Disk::open_by(dir, self.guarded())?, dir, None)
    }

    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut Admission<'_>,
    ) -> Result<Option<(Handle, Epoch)>, Refusal> {
        let mut empty = None;
        if !dir.try_exists().map_err(host_error)? {
            let decision = admit(&EmptyStore);
            if matches!(decision, OpenDecision::Reject) && !dir.try_exists().map_err(host_error)? {
                return Ok(None);
            }
            empty = Some(decision);
        }
        let disk = Disk::open_admission(dir, self.guarded())?;
        disk.available().map_err(host_error)?;
        let engine = self.engine(&disk)?;
        let manifests = engine.read_manifests(dir)?;
        // Refused before any callback or file: the recorded epoch has no successor.
        if manifests.epoch() == Some(Epoch::MAX) {
            return Err(Refusal::CannotRecover("the epoch cannot advance".into()));
        }
        let mut checked_empty = None;
        let mut made = Made(disk.clone(), Vec::new());
        // A file found empty may be one an ended call made and never named durably: its
        // name is synced on acceptance as one this call makes is, and never removed.
        let numbered = [0, 1].into_iter().chain(manifests.first_log());
        let mut found_empty = numbered.clone().any(|number| disk.found_empty(number));
        match (manifests.epoch(), manifests.first_log()) {
            (None, Some(first)) => {
                let decision = empty.unwrap_or_else(|| admit(&EmptyStore));
                if matches!(decision, OpenDecision::Reject) {
                    return Ok(None);
                }
                checked_empty = Some(decision);
                let mut created = disk.create(0)?;
                created |= disk.create(1)?;
                created |= disk.create(first)?;
                disk.sync_new_names(created || found_empty)?;
                found_empty = false;
            }
            // A recorded store is admitted as the engine recovers it, whatever manifest slot
            // or reserved log a cut left unmade: those are made for the read, named durably
            // only once the check accepts and before any publication, and removed otherwise.
            _ => {
                for number in numbered {
                    if disk.create(number)? {
                        made.1.push(number);
                    }
                }
            }
        }
        let mut unnamed = None;
        let opened = engine.open_next_read_when(dir, manifests, &mut |store| {
            let decision = checked_empty.take().unwrap_or_else(|| admit(store));
            if (made.1.is_empty() && !found_empty) || matches!(decision, OpenDecision::Reject) {
                return decision;
            }
            match disk.sync_new_names(true) {
                Ok(()) => {
                    made.1.clear();
                    found_empty = false;
                    decision
                }
                Err(error) => {
                    unnamed = Some(error);
                    OpenDecision::Reject
                }
            }
        });
        match (opened, unnamed) {
            (Ok(Some((store, epoch))), None) => match self.handle(disk, store) {
                Ok(handle) => Ok(Some((handle, epoch))),
                Err(error) => Err(error),
            },
            (Ok(None), unnamed) => unnamed.map_or(Ok(None), Err),
            (Ok(Some(_)), Some(error)) => Err(error),
            (Err(error), _) => Err(error.refusal),
        }
    }

    fn close(&self, store: Handle) -> Result<(), Refusal> {
        drop(store);
        Ok(())
    }

    fn destroy(&self, dir: &Path) -> Result<(), Refusal> {
        let disk = Disk::open_by(dir, self.guarded())?;
        let engine = self.engine(&disk)?;
        disk.create(0)?;
        disk.create(1)?;
        let requests = engine.destroy_checked(dir)?;
        for &number in requests.finished() {
            disk.remove(number)?;
        }
        Ok(())
    }
}

pub struct Handle {
    store: Native<Disk>,
    disk: Disk,
    debt: RefCell<Debt>,
    service: Service,
    options: Options,
    #[cfg(any(test, feature = "observe"))]
    slices: std::cell::Cell<u64>,
    #[cfg(any(test, feature = "observe"))]
    peak_size: u64,
}

/// One query's positioned reads and advisory calls.
#[cfg(any(test, feature = "observe"))]
#[derive(Default)]
pub struct ReadTrace {
    /// Whether advisory, the file, offset and length, in the order issued.
    pub extents: Vec<(bool, u32, u64, u64)>,
    /// The number of extents and their total bytes at each advisory call.
    pub advice: Vec<(usize, u64)>,
}

impl Handle {
    #[cfg(any(test, feature = "observe"))]
    pub fn take_io(&self) -> Io {
        let mut io = self.disk.take_io();
        io.maintenance_slices = self.slices.replace(0);
        io
    }

    /// Records the run files' positioned reads and advice, in order, until taken.
    #[cfg(any(test, feature = "observe"))]
    pub fn record_reads(&self) {
        if let Disk::Two(v) = &self.disk {
            v.borrow_mut().record_reads(true);
        }
    }

    /// The reads and advice recorded since `record_reads`: whether advice, the file, the
    /// offset and the length. Recording stops.
    #[cfg(any(test, feature = "observe"))]
    pub fn take_reads(&self) -> ReadTrace {
        match &self.disk {
            Disk::Two(v) => v.borrow_mut().record_reads(false),
            Disk::One(_) => ReadTrace::default(),
        }
    }

    /// Whether a native bulk request waits: for the slices owed before the next bulk
    /// commit, or for log room. Zero bytes hold the request for debt alone, which counts
    /// an owed fill of the log. Light writes check their actual durability and room when
    /// offered.
    pub fn commit_held(&self, request_bytes: usize, entries: usize) -> bool {
        let Disk::Two(v) = &self.disk else {
            return false;
        };
        if request_bytes == 0 {
            // The fill a call would run: none while the service serves a request's need.
            let fill = !self.service.serving()
                && self.owes_fill()
                && self.service.held.get() < debt::FILL_WAITS;
            let held = self.service.owed > 0 || fill;
            if held {
                self.service.waits.set(true);
            }
            return held;
        }
        let request = Request {
            bytes: request_bytes as u64,
            entries: entries as u64,
        };
        if request.light() {
            return false;
        }
        let room = request.admit(
            self.store.log_occupancy(),
            &self.options,
            Durability::Strict,
        );
        let held = match room {
            Ok(()) | Err(Refusal::Busy) => {
                let extent = v.borrow().replacement_blocks(request.record());
                self.service.wait_for_extent(&request, extent);
                room == Err(Refusal::Busy)
                    || self.service.owed > 0
                    || extent
                    || self.over_space(&request)
            }
            _ => false,
        };
        self.service.waits.set(held);
        held
    }

    /// Whether the worker serves one more light commit, read or due refill before owed
    /// work, and counts it if so. Eight go in a row; then an owed slice, or the waiting
    /// bulk request where no slice is owed, comes first.
    pub fn jump(&self, bulk_waits: bool) -> bool {
        match &self.disk {
            Disk::Two(_) => self.service.jump(bulk_waits || self.owes_fill()),
            Disk::One(_) => true,
        }
    }

    /// Withdraws a refused request: the worker no longer owes its need for log room.
    pub fn withdraw(&mut self, request_bytes: usize, entries: usize) {
        let request = Request {
            bytes: request_bytes as u64,
            entries: entries as u64,
        };
        self.service.need[usize::from(request.light())] = false;
        self.service.wait_for_extent(&request, false);
        self.service.space = false;
        if !request.light() {
            self.service.waits.set(false);
            self.service.held.set(0);
        }
    }

    /// Whether the run files are over the space bound `request` is admitted under: twice
    /// their referenced bytes plus 16 MiB for a bulk commit, three times plus 32 MiB for a
    /// light one (LLP 1172.026.004.002.002 §3.2).
    fn over_space(&self, request: &Request) -> bool {
        #[cfg(any(test, feature = "observe"))]
        if self.service.seed == debt::ServiceSeed::NoSpaceBound {
            return false;
        }
        self.store.over_space(request.light())
    }

    /// Whether a bound is near: the logs past half their records, or the run files past
    /// 1.5 times their referenced bytes plus 16 MiB (LLP 1172.026.004.002.002 §3.3).
    fn near_bound(&self) -> bool {
        let records = self.store.log_occupancy().0;
        let space = self.store.run_space();
        let space =
            space.is_some_and(|(physical, referenced)| physical * 2 > referenced * 3 + (32 << 20));
        records * 2 > self.options.replay_bytes || space
    }

    /// Whether the logs alone would make this offer wait.
    #[cfg(feature = "observe")]
    pub fn log_room_held(&self, bytes: usize, entries: usize, mode: Durability) -> bool {
        let request = Request {
            bytes: bytes as u64,
            entries: entries as u64,
        };
        request.admit(self.store.log_occupancy(), &self.options, mode) == Err(Refusal::Busy)
    }

    /// Records, entries and charged extent in both logs.
    #[cfg(any(test, feature = "observe"))]
    pub fn log_occupancy(&self) -> (u64, u64, u64) {
        self.store.log_occupancy()
    }

    /// Seeds a defect of the worker's service for its checks.
    #[cfg(any(test, feature = "observe"))]
    pub fn seed_service(&mut self, seed: ServiceSeed) {
        self.service.seed = seed;
        self.disk.witnesses(Some(seed));
    }

    /// Seeds a defect of the log's fill for its checks.
    #[cfg(any(test, feature = "observe"))]
    pub fn seed_fill(&mut self, seed: FillSeed) {
        if let Disk::Two(v) = &self.disk {
            v.borrow_mut().fill_seed(seed);
        }
    }

    /// The logs and the witnesses written (LLP 1172.026.004.002.003 §8).
    #[cfg(any(test, feature = "observe"))]
    pub fn witnesses(&self) -> Witnesses {
        self.disk.witnesses(None)
    }

    /// The slices owed before the next bulk commit.
    #[cfg(any(test, feature = "observe"))]
    pub fn owed_slices(&self) -> u64 {
        self.service.owed
    }

    #[cfg(feature = "observe")]
    pub fn charge_reading(&self) -> (u64, u64, u64) {
        (
            self.service.owed,
            self.service.fraction,
            self.store.rewrite_work().0,
        )
    }

    /// What the part layout counted of its work, where the host lists parts.
    #[cfg(any(test, feature = "observe"))]
    pub fn layout_counts(&self) -> exact_store_web::native::runs::Counts {
        self.store.counts()
    }

    /// Run bytes and the bytes reachable from their current layout, apart from logs.
    #[cfg(feature = "observe")]
    pub fn run_space(&self) -> Option<(u64, u64)> {
        self.store.run_space()
    }

    /// Last layout step and cumulative retirements and witnesses by cause.
    #[cfg(feature = "observe")]
    pub fn service_work(
        &self,
    ) -> (
        exact_store_web::native::runs::Maintenance,
        Retired,
        [u64; 4],
    ) {
        let Disk::Two(volume) = &self.disk else {
            unreachable!("service work requires a native format 2 store");
        };
        let (retirements, witnesses) = volume.borrow().service_counts();
        (self.store.maintenance(), retirements, witnesses)
    }

    /// Whether a bulk commit is over the space bound now.
    #[cfg(any(test, feature = "observe"))]
    pub fn space_binds(&self) -> bool {
        self.over_space(&Request {
            bytes: 1 << 20,
            entries: 1,
        })
    }

    /// Each value file's number, bytes, referenced bytes and mark.
    #[cfg(any(test, feature = "observe"))]
    pub fn value_files(&self) -> Vec<(u32, u64, u64, bool)> {
        self.store.value_files()
    }

    /// Each file of parts: its number, the stream appending to it, its bytes and its
    /// reachable bytes.
    #[cfg(any(test, feature = "observe"))]
    pub fn part_files(&self) -> Vec<(u32, Option<usize>, u64, u64)> {
        self.store.part_files()
    }

    /// Each stream's staged spares, the first taken first.
    #[cfg(any(test, feature = "observe"))]
    pub fn staged_spares(&self) -> [[Option<u32>; 2]; 4] {
        self.store.staged()
    }

    #[cfg(any(test, feature = "observe"))]
    pub fn layout_tables(
        &mut self,
    ) -> Result<Vec<Vec<exact_store_web::native::parts::Part>>, Refusal> {
        self.store.tables()
    }

    #[cfg(any(test, feature = "observe"))]
    pub fn pace(&self) -> exact_store_web::Pace {
        self.store.written()
    }

    /// Slice budget for a held page in the default first-sync workload. One
    /// extent of charged arrivals and one refused flush are paid at the
    /// highest rate since open, with one final call for each figure.
    #[cfg(any(test, feature = "observe"))]
    pub fn held_slice_bound(&self) -> u64 {
        let charge = u128::from(browser_debt::rate(self.peak_size))
            * (u128::from(self.options.backpressure_bytes) + u128::from(browser_debt::THIRD));
        (charge.div_ceil(pool::UNIT as u128) + 2)
            .try_into()
            .unwrap_or(u64::MAX)
    }

    fn charge_size(&mut self) -> u64 {
        let size = self.disk.held();
        #[cfg(any(test, feature = "observe"))]
        {
            self.peak_size = self.peak_size.max(size);
        }
        size
    }

    fn waiting(&mut self, bytes: usize) -> Result<(), Refusal> {
        while self.debt.get_mut().state(bytes) == 1 {
            self.slice(false, false)?;
        }
        Ok(())
    }

    fn try_commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        let answer = self.store.commit(batch, durability);
        if answer == Err(Refusal::Busy) {
            let pace = self.store.written();
            let size = self.charge_size();
            self.debt
                .get_mut()
                .refuse(pace, size, share(batch, &self.options));
        }
        answer
    }

    fn maintain_slice(&mut self) -> Result<bool, Refusal> {
        self.disk.begin(false)?;
        let held = self.service.held.get() + u32::from(self.service.waits.get());
        self.service.held.set(held);
        // An owed fill is a call of its own, after the slices owed and any request's need:
        // for a bulk request held for it, or once the store's own work has come to rest.
        let fill = !self.service.serving() && self.owes_fill();
        let mut fill_skipped = false;
        if let (true, Disk::Two(v)) = (fill, &self.disk) {
            if self.service.waits.get() || v.borrow().fill_due() {
                self.service.jumped.set(0);
                // A failed sweep ends the call before any other work: its removals stay
                // owed their directory sync, which the next call's sweep makes first.
                let filled = v.borrow_mut().fill();
                match filled {
                    Err(error) => return self.disk.settle(false, Err(host_error(error))),
                    Ok(true) => {
                        #[cfg(any(test, feature = "observe"))]
                        self.slices.update(|n| n + 1);
                        return self.disk.settle(false, Ok(true));
                    }
                    Ok(false) => fill_skipped = true,
                }
            }
        }
        // A refused request's need for log room freezes the live log below its watermark.
        let flush_log = self.service.needs_room();
        self.store.serving(self.service.serving());
        let serving = self.service.serving();
        let waits = self.service.waits.take();
        let mut result = self.slice(flush_log, !waits);
        if matches!(self.disk, Disk::Two(_)) {
            self.service.sliced(
                *result.as_ref().unwrap_or(&true),
                result.is_ok() && self.store.read_split(),
            );
            // The worker comes to rest: what the rest rule owes is owed now.
            if result == Ok(false) && serving && !self.service.serving() {
                self.store.serving(false);
                result = Ok(self.store.written().owes);
            }
            // Idle, with no request waiting: the log's room, then shrink the log before
            // settling its witness. A replacement there owes the fresh log's room.
            if result == Ok(false) && !waits && (fill_skipped || !self.fill_due()) {
                result = self.rest().map(|()| !fill_skipped && self.fill_due());
            } else if !fill_skipped && result == Ok(false) && (!waits || !self.service.serving()) {
                // The owed fill comes next, for the waiting request or before rest.
                result = Ok(self.fill_due());
            }
        }
        self.disk.settle(false, result)
    }

    fn slice(&mut self, flush_log: bool, may_idle: bool) -> Result<bool, Refusal> {
        let (admission, ordinary) = self.disk.seal(self.service.extent_wait())?;
        #[cfg(any(test, feature = "observe"))]
        {
            self.slices.update(|n| n + 1);
        }
        if let Disk::Two(v) = &self.disk {
            if v.borrow().replaces_empty() {
                return self
                    .store
                    .move_live_log(|number| {
                        v.borrow_mut()
                            .compact_log(number, false)
                            .map_err(host_error)
                    })
                    .map(|()| true);
            }
        }
        let ordinary_freeze = ordinary && may_idle && !self.store.written().owes;
        #[cfg(any(test, feature = "observe"))]
        let ordinary_freeze =
            ordinary_freeze || (ordinary && self.service.seed == debt::ServiceSeed::EagerLogFreeze);
        let more = if flush_log || admission || ordinary_freeze {
            self.store.maintain_flushing_log()
        } else {
            self.store.maintain()
        };
        let served = if more.is_ok() {
            self.disk.serve(&self.store)
        } else {
            Ok(false)
        };
        let result = match (&more, &served) {
            (Ok(more), Ok(served)) => Ok(*more || *served),
            (Err(error), _) | (_, Err(error)) => Err(error.clone()),
        };
        self.debt.get_mut().pay(
            self.store.written(),
            more.ok().zip(served.as_ref().ok()).map(|(a, b)| a || *b),
            served.as_ref().err(),
        );
        result
    }

    /// Whether the worker owes the live log a fill: not while a record waits for the
    /// log's replacement, which leaves the room behind.
    fn owes_fill(&self) -> bool {
        self.service.extent_wait().is_none()
            && matches!(&self.disk, Disk::Two(v) if v.borrow().owes_fill())
    }

    /// The store's own work has come to rest with a fill owed: the next call fills.
    fn fill_due(&self) -> bool {
        let due = self.owes_fill();
        if let (true, Disk::Two(v)) = (due, &self.disk) {
            v.borrow_mut().set_fill_due();
        }
        due
    }

    fn rest(&mut self) -> Result<(), Refusal> {
        if let Disk::Two(v) = &self.disk {
            if v.borrow().owes_idle_replacement() {
                self.store.move_live_log(|number| {
                    v.borrow_mut().compact_log(number, true).map_err(host_error)
                })?;
            }
        }
        self.disk.idle()
    }
}

/// Reads and writes answer the stop record first and settle it last.
impl Store for Handle {
    fn opened_durable(&self) -> bool {
        matches!(self.disk, Disk::Two(_))
    }

    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.disk.begin(true)?;
        let result = self.store.get(key);
        self.disk
            .settle(true, result.and_then(|v| self.disk.served().map(|()| v)))
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.disk.begin(true)?;
        let result = self.store.get_many(keys);
        self.disk
            .settle(true, result.and_then(|v| self.disk.served().map(|()| v)))
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.disk.begin(true)?;
        let owed = self.store.written().owes;
        let result = self.store.range(range, visit);
        self.debt.borrow_mut().read(owed, self.store.written());
        self.disk
            .settle(true, result.and_then(|()| self.disk.served()))
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        self.disk.begin(false)?;
        let result = self.commit_call(batch, durability);
        let native_charge = result.and_then(|charge| self.disk.served().map(|()| charge));
        if let Some((request, owes)) = self.disk.settle(false, native_charge)? {
            if let (Durability::Strict, Disk::Two(v)) = (durability, &self.disk) {
                v.borrow_mut().fill_admitted();
            }
            let near = self.near_bound();
            let flush_records = self.store.flush_records();
            let (_, rewrite_calls, list_full) = if owes {
                self.store.rewrite_work()
            } else {
                (0, 0, false)
            };
            let replay_room = self
                .options
                .replay_bytes
                .saturating_sub(self.store.log_occupancy().0 + debt::LIGHT_RECORD);
            self.service.committed(
                &request,
                owes,
                near,
                flush_records,
                (rewrite_calls, list_full),
                replay_room,
            );
        }
        Ok(())
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.maintain_slice()
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.disk.begin(true)?;
        let space = match &self.disk {
            Disk::Two(v) => v.borrow_mut().space(self.store.finished()),
            Disk::One(_) => self.store.space(),
        };
        self.disk.settle(true, space)
    }
}

impl Handle {
    fn commit_call(
        &mut self,
        batch: &Batch,
        durability: Durability,
    ) -> Result<Option<(Request, bool)>, Refusal> {
        let request = Request::measure(batch);
        let mut bytes = request.bytes as usize;
        if let Disk::Two(v) = &self.disk {
            let room = request.admit(self.store.log_occupancy(), &self.options, durability);
            let waiting_for_room = room == Err(Refusal::Busy);
            if waiting_for_room {
                self.service.refused(&request);
            } else {
                room?;
            }
            let over_space = !waiting_for_room && self.over_space(&request);
            if waiting_for_room || over_space {
                self.service.space |= over_space;
                let extent = v.borrow().replacement_blocks(request.record());
                self.service.wait_for_extent(&request, extent);
                return Err(Refusal::Busy);
            }
            #[cfg(any(test, feature = "observe"))]
            if self.service.seed == debt::ServiceSeed::DebtGate
                && !request.light()
                && self.debt.borrow().owed()
            {
                return Err(Refusal::Busy);
            }
            #[cfg(any(test, feature = "observe"))]
            if v.borrow().fill_seeded() == native::FillSeed::InCommit && v.borrow().room_short() {
                let _ = v.borrow_mut().fill();
            }
            let room = v.borrow_mut().admit(request.record());
            self.service
                .wait_for_extent(&request, room == Err(Refusal::Busy));
            room?;
            let committed = self.store.commit(batch, durability);
            if committed == Err(Refusal::Busy) {
                self.service.refused(&request);
            }
            committed?;
            bytes = if request.light() {
                browser_debt::LIGHT
            } else {
                0
            };
        } else {
            self.waiting(bytes)?;
            if let Err(error) = self.try_commit(batch, durability) {
                if error != Refusal::Busy || self.debt.get_mut().state(0) != 1 {
                    return Err(error);
                }
                // The browser admits one retry after a busy answer and its debt.
                self.waiting(0)?;
                self.store.commit(batch, durability)?;
            }
        }
        self.disk.head()?;
        let size = self.charge_size();
        let pace = self.store.written();
        self.debt.get_mut().charge(pace, size, bytes);
        // Charge the worker after the native reply settles.
        if matches!(self.disk, Disk::Two(_)) {
            return Ok(Some((request, pace.owes)));
        }
        let after_commit = self.disk.serve(&self.store).and_then(|_| {
            if self.debt.get_mut().state(bytes) == 1 {
                self.waiting(0)
            } else {
                Ok(())
            }
        });
        // The batch already took effect. A refused file request or slice stops format 1's
        // writer so this call can still return the committed batch's answer.
        if let Err(error) = after_commit {
            self.disk.stop(error);
        }
        Ok(None)
    }
}

mod native;
#[cfg(any(test, feature = "observe"))]
pub use native::DescriptorSeed;
#[cfg(any(test, feature = "observe"))]
pub use native::FillSeed;
pub use native::{account_collection_partition, collection_partition, NativeDirectory};

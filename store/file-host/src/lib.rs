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
    Batch, Durability, Epoch, Range, Refusal, Space, Store, StoreDirectory, Value,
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
    pub logs: Vec<(u32, u64, bool)>,
    pub counts: [u64; 4],
    /// What retirement did, and the names unlinked and not yet carried, with their lengths.
    pub retired: Retired,
    pub unlinked: Vec<(String, u64)>,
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
    pub write_calls: u64,
    pub write_bytes: u64,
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
        // Fail open if the OS cannot price the volume. A later unavailable estimate
        // reserves no additional space until the host can read it again.
        disk.available().map_err(host_error)?;
        let engine = self.engine(&disk)?;
        disk.create(0)?;
        disk.create(1)?;
        let manifests = exact_store_web::native::runs::opening(engine.read_manifests(dir)?, &disk)?;
        if let Some(first) = manifests.first_log() {
            disk.create(first)?;
        }
        let store = engine
            .open_read(dir, epoch, Some(manifests))
            .map_err(|error| error.refusal)?;
        let store = Native::new(store, self.parts.clone())?;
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

impl StoreDirectory for Directory {
    type Handle = Handle;

    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Handle, Refusal> {
        self.open_disk(Disk::open_by(dir, self.guarded())?, dir, epoch)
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

impl Handle {
    #[cfg(any(test, feature = "observe"))]
    pub fn take_io(&self) -> Io {
        let mut io = self.disk.take_io();
        io.maintenance_slices = self.slices.replace(0);
        io
    }

    /// Whether a native bulk request waits: for the slices owed before the next bulk
    /// commit, or for log room. Pass zero bytes to ask for the owed slices alone. Light
    /// writes check their actual durability and room when offered.
    pub fn commit_held(&self, request_bytes: usize, entries: usize) -> bool {
        if !matches!(self.disk, Disk::Two(_)) {
            return false;
        }
        if request_bytes == 0 {
            return self.service.owed > 0;
        }
        let request = Request {
            bytes: request_bytes as u64,
            entries: entries as u64,
        };
        if request.light() {
            return false;
        }
        let held = match request.admit(
            self.store.log_occupancy(),
            &self.options,
            Durability::Strict,
        ) {
            Ok(()) => self.service.owed > 0 || self.over_space(&request),
            Err(Refusal::Busy) => true,
            Err(_) => false,
        };
        self.service.waits.set(held);
        held
    }

    /// Whether the worker serves one more light commit, read or due refill before owed
    /// work, and counts it if so. Eight go in a row; then an owed slice, or the waiting
    /// bulk request where no slice is owed, comes first.
    pub fn jump(&self, bulk_waits: bool) -> bool {
        !matches!(self.disk, Disk::Two(_)) || self.service.jump(bulk_waits)
    }

    /// Withdraws a refused request: the worker no longer owes its need for log room.
    pub fn withdraw(&mut self, request_bytes: usize, entries: usize) {
        let request = Request {
            bytes: request_bytes as u64,
            entries: entries as u64,
        };
        self.service.need[usize::from(request.light())] = false;
        self.service.space = false;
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

    /// What the part layout counted of its work, where the host lists parts.
    #[cfg(any(test, feature = "observe"))]
    pub fn layout_counts(&self) -> exact_store_web::native::runs::Counts {
        self.store.counts()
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
            self.slice(false)?;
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
        // A refused request's need for log room freezes the live log below its watermark.
        let flush_log = self.service.needs_room();
        self.store.serving(self.service.serving());
        let serving = self.service.serving();
        let waits = self.service.waits.take();
        let mut result = self.slice(flush_log);
        if matches!(self.disk, Disk::Two(_)) {
            self.service.sliced(*result.as_ref().unwrap_or(&true));
            // The worker comes to rest: what the rest rule owes is owed now.
            if result == Ok(false) && serving && !self.service.serving() {
                self.store.serving(false);
                result = Ok(self.store.written().owes);
            }
            // Idle, with no request waiting: an owed witness is written now.
            if result == Ok(false) && !waits {
                result = self.disk.idle().map(|()| false);
            }
        }
        self.disk.settle(false, result)
    }

    fn slice(&mut self, flush_log: bool) -> Result<bool, Refusal> {
        self.disk.seal()?;
        #[cfg(any(test, feature = "observe"))]
        {
            self.slices.update(|n| n + 1);
        }
        let more = if flush_log {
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
}

/// Every call answers the stop record first and settles it last.
impl Store for Handle {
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
        self.disk
            .settle(false, result.and_then(|()| self.disk.served()))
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
    fn commit_call(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        let request = Request::measure(batch);
        let mut bytes = request.bytes as usize;
        if let Disk::Two(v) = &self.disk {
            let room = request.admit(self.store.log_occupancy(), &self.options, durability);
            if room == Err(Refusal::Busy) {
                self.service.refused(&request);
            }
            room?;
            // A commit over the space bound is refused before it writes, and the worker
            // cleans until it fits.
            if self.over_space(&request) {
                self.service.space = true;
                return Err(Refusal::Busy);
            }
            #[cfg(any(test, feature = "observe"))]
            if self.service.seed == debt::ServiceSeed::DebtGate
                && !request.light()
                && self.debt.borrow().owed()
            {
                return Err(Refusal::Busy);
            }
            v.borrow_mut().admit(batch, durability)?;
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
        self.debt
            .get_mut()
            .charge(self.store.written(), size, bytes);
        // Native publication and the trailing floor belong to the worker's next step, and
        // the commit's records owe it slices while work is owed.
        if matches!(self.disk, Disk::Two(_)) {
            let near = self.near_bound();
            self.service
                .committed(&request, self.store.written().owes, near);
            return Ok(());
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
        Ok(())
    }
}

mod native;
#[cfg(any(test, feature = "observe"))]
pub use native::DescriptorSeed;
pub use native::NativeDirectory;

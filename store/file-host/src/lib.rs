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

mod pool;

use browser_debt::{share, Debt};
use debt::Request;
use disk::{host_error, Disk};
use exact_store_api::{
    Batch, Durability, Epoch, Range, Refusal, Space, Store, StoreDirectory, Value,
};
use exact_store_files::FileRequests;
use exact_store_web::native::runs::{Config, Native};
use exact_store_web::{Host, Options, WebDirectory};
use std::{cell::RefCell, path::Path};

#[derive(Clone, Copy, Debug, Default)]
pub struct Io {
    pub read_calls: u64,
    pub read_bytes: u64,
    pub write_calls: u64,
    pub write_bytes: u64,
    pub sync_calls: u64,
    pub renames: u64,
    pub directory_syncs: u64,
    pub maintenance_slices: u64,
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
        let held = files.held();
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

    /// Whether a native bulk request must wait. Pass zero bytes to distinguish
    /// pacing debt from a sized request that needs log room. Light writes check
    /// their actual durability and room when offered.
    pub fn commit_held(&self, request_bytes: usize, entries: usize) -> bool {
        if !matches!(self.disk, Disk::Two(_)) {
            return false;
        }
        if request_bytes == 0 {
            return self.debt.borrow().owed();
        }
        let request = Request {
            bytes: request_bytes as u64,
            entries: entries as u64,
        };
        if request.light() {
            return false;
        }
        match request.admit(
            self.store.log_occupancy(),
            &self.options,
            Durability::Strict,
        ) {
            Ok(()) => self.debt.borrow().owed(),
            Err(Refusal::Busy) => true,
            Err(_) => false,
        }
    }

    /// What the part layout counted of its work, where the host lists parts.
    #[cfg(any(test, feature = "observe"))]
    pub fn layout_counts(&self) -> exact_store_web::native::runs::Counts {
        self.store.counts()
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

    /// Runs one slice for a retained offer that encountered a full log.
    pub fn maintain_for_commit(&mut self) -> Result<bool, Refusal> {
        self.maintain_slice(matches!(self.disk, Disk::Two(_)))
    }

    fn maintain_slice(&mut self, flush_log: bool) -> Result<bool, Refusal> {
        self.disk.begin(false)?;
        let result = self.slice(flush_log);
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
        self.disk.settle(true, self.store.get(key))
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.disk.begin(true)?;
        self.disk.settle(true, self.store.get_many(keys))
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
        self.disk.settle(true, result)
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        self.disk.begin(false)?;
        let result = self.commit_call(batch, durability);
        self.disk.settle(false, result)
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.maintain_slice(false)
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
            request.admit(self.store.log_occupancy(), &self.options, durability)?;
            if !request.light() && self.debt.borrow().owed() {
                return Err(Refusal::Busy);
            }
            v.borrow_mut().admit(batch, durability)?;
            self.store.commit(batch, durability)?;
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
        // Native publication and the trailing floor belong to the worker's next step.
        if matches!(self.disk, Disk::Two(_)) {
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
pub use native::NativeDirectory;

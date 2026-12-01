#[cfg(test)]
use crate::checks::Defect;
use crate::format::{boundary, file_error, ENTRY_HEADER, UNIT};
use crate::log::framed_length;
use crate::manifest::MAX_BYTES;
use crate::{Host, WebStore};
use exact_store_api::{Batch, Durability, Refusal, Space};
use exact_store_files::{FileInventory, FileLayer, FileNumber, Refusal as FileRefusal};
use std::{collections::BTreeMap, rc::Rc};

pub(crate) fn present_length(
    files: &mut impl FileLayer,
    file: FileNumber,
) -> Result<Option<u64>, Refusal> {
    match files.len(file) {
        Ok(length) => Ok(Some(length)),
        Err(FileRefusal::NotFound) => Ok(None),
        Err(error) => Err(file_error(error)),
    }
}

trait Allowance<F> {
    fn read(&self, files: &F) -> Option<u64>;
}

impl<H: Host> Allowance<H::Files> for H {
    fn read(&self, files: &H::Files) -> Option<u64> {
        self.allowance(files)
    }
}

/// The host's allowance as last read. A host that states none sets no bound: nothing is
/// reserved and no call is refused for room until a read states a figure. It is read at
/// the open and wherever the store asks again, whatever the last answer was.
pub(crate) struct Quota<F> {
    allowance: Option<u64>,
    ask: Rc<dyn Allowance<F>>,
    /// A figure has been stated. From the first, the files handed back are counted.
    counted: bool,
    retired: BTreeMap<FileNumber, u64>,
    retired_bytes: u64,
}

impl<F: FileLayer> Quota<F> {
    pub(crate) fn open(
        files: &mut F,
        host: &Rc<impl Host<Files = F> + 'static>,
        finished: &[FileNumber],
    ) -> Result<Self, Refusal> {
        let mut quota = Self {
            allowance: None,
            ask: Rc::clone(host) as Rc<dyn Allowance<F>>,
            counted: false,
            retired: BTreeMap::new(),
            retired_bytes: 0,
        };
        quota.read(files, finished)?;
        Ok(quota)
    }

    /// Reads the host's figure: one call. At the first figure stated, the `finished`
    /// files the host still holds are counted, by a length call each.
    fn read(&mut self, files: &mut F, finished: &[FileNumber]) -> Result<(), Refusal> {
        let allowance = self.ask.read(files);
        if allowance.is_some() && !self.counted {
            // A refused length leaves the figure and the count as they were.
            let mut held = BTreeMap::new();
            for &file in finished {
                if let Some(length) = present_length(files, file)? {
                    held.insert(file, length);
                }
            }
            self.retired_bytes = held.values().fold(0, |sum: u64, &b| sum.saturating_add(b));
            (self.retired, self.counted) = (held, true);
        }
        self.allowance = allowance;
        Ok(())
    }

    pub(crate) fn retire(&mut self, file: FileNumber, bytes: u64) {
        if self.counted {
            self.retired.insert(file, bytes);
            self.retired_bytes = self.retired_bytes.saturating_add(bytes);
        }
    }

    pub(crate) fn forget_removed(&mut self, file: FileNumber) {
        if let Some(length) = self.retired.remove(&file) {
            self.retired_bytes = self.retired_bytes.saturating_sub(length);
        }
    }

    fn refresh(&mut self, files: &mut impl FileLayer) -> Result<(), Refusal> {
        let mut still_held = BTreeMap::new();
        let mut bytes = 0u64;
        for &file in self.retired.keys() {
            if let Some(length) = present_length(files, file)? {
                still_held.insert(file, length);
                bytes = bytes.saturating_add(length);
            }
        }
        self.retired = still_held;
        self.retired_bytes = bytes;
        Ok(())
    }
}

pub(crate) fn put_bytes(key: &[u8], value: Option<&[u8]>) -> u64 {
    value.map_or(0, |value| (ENTRY_HEADER + key.len() + value.len()) as u64)
}

#[derive(Clone, Copy)]
pub(crate) struct Reservation {
    record: usize,
    pub(crate) puts: u64,
    pub(crate) max_key: usize,
    strict: bool,
}

impl Reservation {
    fn new(batch: &Batch, durability: Durability) -> Self {
        let mut reservation = Self {
            record: crate::log::RECORD_OVERHEAD,
            puts: 0,
            max_key: 0,
            strict: durability == Durability::Strict,
        };
        for (key, value) in batch.entries() {
            reservation.record += ENTRY_HEADER + key.len() + value.map_or(0, <[u8]>::len);
            reservation.puts += put_bytes(key, value);
            if value.is_some() {
                reservation.max_key = reservation.max_key.max(key.len());
            }
        }
        reservation
    }

    /// Where the log is charged to once this record is appended at `start`.
    pub(crate) fn end(self, start: u64) -> Result<u64, Refusal> {
        let end = start
            .checked_add(framed_length(start, self.record) as u64)
            .ok_or(Refusal::Full)?;
        if self.strict {
            return boundary(end);
        }
        Ok(end)
    }
}

/// What the disk must hold for a live log ending at `end` beside `held` bytes of frozen
/// log and run. The first figure is now, through a rewrite of `data` put bytes under
/// keys of at most `key` bytes, with one more strict record of a unit after `end` if
/// `unit`. The second is later: that rewrite's run beside its log, one such record and
/// the rewrite after it. A rewrite under way has its next log already.
fn need(end: u64, held: u64, frozen: bool, data: u64, key: usize, unit: bool) -> [u64; 2] {
    let output = run_bound(data, key);
    let next = (end + framed_length(end, UNIT as usize) as u64).next_multiple_of(UNIT);
    let (header, later) = if frozen { (0, next) } else { (UNIT, 2 * UNIT) };
    let fixed = 2 * MAX_BYTES as u64 + output;
    let now = if unit { next } else { end };
    [fixed + header + now + held, fixed + later + UNIT + output]
}

/// The most bytes a run of `data` bytes of entries takes under keys of at most `key`.
pub(crate) fn run_bound(data: u64, key: usize) -> u64 {
    // Each pair of consecutive blocks needs at least 4,092 data bytes. Every term is a
    // length the store holds in a file or in memory, so the sums stay far below 2^64.
    let blocks = 2 * (data / (UNIT - 4)) + 2;
    data + blocks * 4 + crate::run::index_bound(blocks, key as u64) + crate::run::EMPTY - 4
}

impl<F: FileLayer + FileInventory, L> WebStore<F, L> {
    /// Whether the allowance, as last read, holds `more` bytes beside the store as it is
    /// and its standing reservation. It asks the host nothing.
    pub(crate) fn holds(&self, more: u64) -> bool {
        let now = self.charge(self.log.end, 0, 0, false)[0];
        self.quota
            .allowance
            .is_none_or(|allowance| now + more + self.quota.retired_bytes <= allowance)
    }

    /// Whether the allowance holds `now` once the host has removed the files it was
    /// handed back.
    pub(crate) fn awaits_removal(&self, now: u64) -> bool {
        self.quota.retired_bytes != 0 && Some(now) <= self.quota.allowance
    }

    pub(crate) fn reservation(&self, batch: &Batch, mode: Durability) -> Option<Reservation> {
        self.quota.allowance.map(|_| Reservation::new(batch, mode))
    }

    /// Admits a commit the allowance holds. One it does not hold is busy where maintenance
    /// has a log record, a rewrite or debris to clear and the allowance could hold the
    /// batch in an empty store, and that refusal makes a rewrite owed. Otherwise it is full.
    /// A commit reserves before and behind each of its slices and has `asked` once it asks.
    pub(crate) fn reserve(
        &mut self,
        reservation: Option<Reservation>,
        asked: &mut bool,
    ) -> Result<(), Refusal> {
        #[cfg(test)]
        if self.defect == Defect::IgnoreAllowance {
            return Ok(());
        }
        let Some(reservation) = reservation else {
            return Ok(());
        };
        let Reservation { puts, max_key, .. } = reservation;
        #[cfg(test)]
        if self.defect == Defect::AsksEachCommit {
            self.ask_allowance()?;
        }
        #[cfg(test)]
        if self.defect == Defect::AsksEachReserve {
            *asked = false;
        }
        let unit = puts != 0;
        #[cfg(test)]
        let unit = match self.defect {
            Defect::DeleteReservation => true,
            Defect::NoUnit => false,
            _ => unit,
        };
        let end = reservation.end(self.log.end)?;
        let charge = self.charge(end, puts, max_key, unit);
        #[cfg(test)]
        let charge = if self.defect == Defect::LogOnlyPut {
            [end, 0]
        } else {
            charge
        };
        if self.fits(charge, asked)? {
            #[cfg(test)]
            if self.defect == Defect::EagerPressure {
                self.pressed = true;
            }
            return Ok(());
        }
        // No store holds this batch in less: two manifests, two log units, the record
        // and a run of its puts.
        let alone = 2 * (MAX_BYTES as u64 + UNIT) + reservation.record as u64 + puts;
        let clears = self.log.end > UNIT
            || self.frozen_extent != 0
            || self.quota.retired_bytes != 0
            || self.runs.len() > 1;
        if !clears || Some(alone) > self.quota.allowance {
            return Err(Refusal::Full);
        }
        self.pressed = true;
        #[cfg(test)]
        if self.defect == Defect::NoPressure {
            self.pressed = false;
        }
        Err(Refusal::Busy)
    }

    /// Reads the host's allowance: one call. A freeze and a merge between levels make it
    /// before they begin, and a commit only where the figure last read refuses it.
    pub(crate) fn ask_allowance(&mut self) -> Result<(), Refusal> {
        let finished = &self.requests.finished[..];
        #[cfg(test)]
        let finished = match self.defect {
            Defect::AbsentNeverAsked if !self.quota.counted => return Ok(()),
            Defect::LateFigureUncounted => &[],
            _ => finished,
        };
        self.quota.read(self.files.get_mut(), finished)
    }

    /// Whether the allowance holds the second figure, and the first beside the debris the
    /// host still holds. Before a refusal the host is asked for its allowance again,
    /// unless the call has `asked`, as it then has, and debris it has removed is forgotten.
    pub(crate) fn fits(
        &mut self,
        [now, later]: [u64; 2],
        asked: &mut bool,
    ) -> Result<bool, Refusal> {
        let over = |quota: &Quota<F>| {
            Some(later.max(now.saturating_add(quota.retired_bytes))) > quota.allowance
        };
        if self.quota.allowance.is_none() || !over(&self.quota) {
            return Ok(true);
        }
        #[cfg(test)]
        if self.defect == Defect::StaleAllowance {
            *asked = true;
        }
        if !std::mem::replace(asked, true) {
            self.ask_allowance()?;
        }
        if self.quota.allowance.is_none() {
            return Ok(true);
        }
        #[cfg(test)]
        if self.defect == Defect::StaleQuota {
            return Ok(!over(&self.quota));
        }
        if over(&self.quota) {
            self.quota.refresh(self.files.get_mut())?;
        }
        Ok(!over(&self.quota))
    }

    /// `need` for this store with its live log ending at `end` and `puts` more put bytes
    /// under keys of at most `key` bytes.
    pub(crate) fn charge(&self, end: u64, puts: u64, key: usize, unit: bool) -> [u64; 2] {
        // Every run is charged as retained, for the job of every run that a refusal for
        // room makes owed. Any other job in flight holds its output's bound beside that.
        let jobs =
            [&self.rewrite, &self.merge].map(|job| job.as_ref().map_or(0, |job| job.reserve));
        let (mut run, mut retained_data, mut retained_key) = (jobs[0] + jobs[1], 0, 0);
        for held in &self.runs {
            run += held.file.length;
            retained_data += held.data_bytes();
            retained_key = retained_key.max(held.max_key);
        }
        let data = retained_data + self.frozen.put_bytes + self.rows.put_bytes + puts;
        let key = retained_key
            .max(self.frozen.max_key())
            .max(self.rows.max_key())
            .max(key);
        #[cfg(test)]
        let key = if self.defect == Defect::WideReservation {
            exact_store_api::MAX_KEY_BYTES
        } else {
            key
        };
        let frozen = self.frozen_extent;
        need(end, frozen + run, frozen != 0, data, key, unit)
    }

    pub(crate) fn file_space(&self) -> Result<Space, Refusal> {
        let mut files = self.files.try_borrow_mut().map_err(|_| Refusal::Busy)?;
        let mut space = Space {
            allowance: self.quota.allowance,
            ..Space::default()
        };
        let mut numbers = BTreeMap::<FileNumber, u64>::new();
        for number in files
            .present()
            .into_iter()
            .chain([0, 1, self.live()])
            .chain(self.state.frozen)
            .chain(self.state.runs().map(|run| run.number))
            .chain(self.requests.needed.iter().copied())
            .chain(self.retired.iter().flat_map(|&retired| retired).flatten())
        {
            numbers.insert(number, 0);
        }
        for &number in &self.requests.finished {
            numbers.insert(number, 1);
        }
        for (&number, &reclaimable) in &numbers {
            #[cfg(test)]
            if self.defect == Defect::StaleSpace {
                files.len(number).map_err(file_error)?;
            }
            let Some(length) = present_length(&mut *files, number)? else {
                continue;
            };
            space.disk = space.disk.checked_add(length).ok_or(Refusal::Full)?;
            if reclaimable != 0 {
                space.reclaimable = space.reclaimable.checked_add(length).ok_or(Refusal::Full)?;
            }
        }
        Ok(space)
    }
}

/// Whether an open keeps `file` off the list it hands back: a file the native host's own
/// layout names (`FileInventory::kept`). No host of the web's build has a layout, so its
/// open's filter is format 1's alone.
#[cfg(unix)]
macro_rules! kept {
    ($files:expr, $file:expr) => {
        $files.kept($file)
    };
}
#[cfg(not(unix))]
macro_rules! kept {
    ($files:expr, $file:expr) => {
        false
    };
}
pub(crate) use kept;

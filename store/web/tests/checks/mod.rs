mod ahead;
mod asks;
mod churn;
mod conformance;
mod crash_schedules;
mod cycle;
mod emptied;
mod entries;
mod explorer;
mod full;
mod full_schedule;
mod headers;
mod jobs;
mod law;
mod levels;
mod maintenance;
pub(super) mod next;
mod open_law;
mod owed;
mod parts;
pub(crate) use parts::{compared, span, summed, Part};
mod read_buffers;
mod read_checksum;
mod read_merge;
mod reads;
mod replay_law;
mod reserved;
mod room;
mod rows;
mod run;
mod run_law;
mod six;
mod tree_law;
mod upgrade;
mod upgrade_fixture;

use super::*;
use exact_store_faults::Files;
use exact_store_files::Refusal as FileRefusal;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Defect {
    None,
    EarlyAck,
    Checksum,
    ApplyBeforeWrite,
    Retry,
    OverwriteManifest,
    LowerEpoch,
    DropLastEdit,
    ForwardOnly,
    ExtraRead,
    DuplicateWriter,
    ForgetRefusal,
    ExtraOpenLength,
    UnflushedDestroy,
    UncheckedRunBlock,
    OversizeSlice,
    SkipFrozen,
    RunBeforeFlush,
    FlushRunAtEnd,
    EarlyReclaim,
    KeepDeleted,
    DropFrozen,
    UnnamedLog,
    StaleOpenThrough,
    BelowBoundMaintenance,
    IgnoreAllowance,
    PublishBeforeInitialization,
    FirstPublishedBeforeInitialization,
    LiveBeforeBatch,
    ExtraRunReadOnOpen,
    UncheckedPage,
    LooseSeparator,
    LooseBracket,
    PageTwice,
    UnboundedCache,
    LevelInOneCall,
    ExtraPointBlock,
    ReadByteAtATime,
    PerKeyBlock,
    ExtraRangeBlock,
    ScanEveryRun,
    CompareRangeTwice,
    AllocateBlockPerStep,
    RewriteTooSoon,
    InventoryReadiness,
    PrematureEpoch,
    StaleSpace,
    StaleQuota,
    HideFullRepair,
    WideReservation,
    StaleAllowance,
    DeleteReservation,
    PaddedTrigger,
    LateExtentRewrite,
    RepeatPressureFlush,
    UnboundedCommit,
    BlockFlushOnly,
    TwoFlushSlice,
    ExtraTakeoverFlush,
    StallFreeze,
    FreezeWithoutOldFlush,
    SkipResumedRow,
    LogOnlyPut,
    PublishUnflushed,
    HalfOnFull,
    NoUnit,
    NoPressure,
    FreezeWithoutRoom,
    EagerPressure,
    ReplayPerEntry,
    ReplayByUnit,
    /// A replay that builds its checksum tables before it has a record.
    EagerTables,
    /// An open that does not flush a log that holds no record and that it did not cut.
    UncertifiedEmptyLog,
    ReplayKeepsLog,
    NoFilter,
    UncheckedFilter,
    ReadPastDelete,
    RangePastDelete,
    MergeDropsDelete,
    /// A writer keeps every delete while a run is listed behind its output, as before the
    /// rule of a delete no older run can hold.
    DeletesKeptToOldest,
    /// A writer asks the runs older than the run behind its output, and not that run.
    AsksPastTheRunBehind,
    /// A merge asks as that seed does once a flush has published above it: it takes the
    /// place of the older runs from the list as it was and moves it again.
    AsksAMovedPlaceTwice,
    /// A writer asks the oldest run alone, and none between it and its output.
    AsksTheOldestAlone,
    /// A slice is charged nothing for the index pages its asks read.
    AsksUncharged,
    /// A writer asks again for a delete whose block it wrote before the delete went in.
    AsksAtEachFit,
    UnorderedList,
    /// A slice writes its output a block's length at a time.
    WritesByBlock,
    /// A job checks the blocks it reads and writes a byte a step.
    BlocksByteAStep,
    /// A job checks the pages of the index it reads and sums those it writes a byte a step.
    PagesByteAStep,
    /// A job reads each block of its inputs in a call of its own.
    ReadsByBlock,
    /// A job puts the keys of its inputs in order in three passes an entry, and holds
    /// each key it reads below the block after it.
    ComparesEachPass,
    /// A job sums a key for its filter again as it writes the entry.
    HashesAtEachWrite,
    /// A block's last key is not held below the first key of the block after it.
    BlockPastTheNext,
    /// A block's first key is held at or below the key that names the block, not equal.
    FirstKeyBelowItsName,
    /// A cursor reads a block longer than a slice through the bytes it keeps.
    LongBlockKept,
    FreezeByRun,
    FlushIntoSealed,
    /// No merge is ever due and every flush takes the newest run with it: one run of
    /// the newest level at any length, which each flush writes again.
    NeverMergesDown,
    MergeBlocksFlush,
    /// The logs are bounded by their extent alone, as before the replay bound.
    ReplayByExtent,
    /// A run's deletes never owe its merge down.
    DeletesStay,
    /// A run owes its merge down by the count of its deletes alone, wherever they lie.
    OwesByCount,
    /// A commit that began with no figure stated is not held to one its own slice read.
    BatchUnheld,
    /// A run owes its merge down for a stretch of its deletes alone, whatever their count.
    StretchAlone,
    /// A run an open finds is taken to hold its deletes one after another.
    OpenedByCount,
    /// A run's writer counts no stretch of deletes: only a range finds one.
    WriterCountsNoStretch,
    /// A range that passes a stretch of a run's deletes leaves the run as it was.
    RangeMarksNoRun,
    /// A published run takes its inputs' figure whole, whatever deletes it holds.
    FigureUncapped,
    /// A published run takes its inputs' figure whatever its own writer counted.
    InheritsCount,
    /// A scan counts a returned row's own delete in an older run into the next gap.
    GapCountsItsRow,
    /// A slot that states a reserved count of runs is read as torn, as before the
    /// reservation: the open falls back to the other slot.
    ReservedRunsTorn,
    /// A slot whose header holds its checksum and states a kind or a byte 11 this build
    /// does not write is read as a damaged header, and so as torn.
    LaterHeaderTorn,
    /// A replay that verifies each record twice and copies each entry through a scratch.
    ReplayTwice,
    /// A replay into a memtable with one of its seeds (`Rows::seeded`): 3, each entry
    /// ordered as it decodes, one insertion at a time; 4, every gathered handle copied
    /// before the runs are merged; 5, an allocation for each length a key may have.
    Rows(u8),
    /// A freeze is tried, and a merge abandoned for it, before a merge that is written
    /// is published.
    FreezeBeforeWritten,
    /// A key beside a long block is held by that block's run, as missing.
    LongBlockHolds,
    /// Each listed run keeps the store's whole bound of index pages.
    CachePerRun,
    /// The cache passes over every page it holds for each page it puts.
    VictimByScan,
    /// The host is asked for its allowance at every commit.
    AsksEachCommit,
    /// The host is asked only where the store's own figure refuses, so a freeze and a
    /// merge begin on the figure last read.
    BeginsUnasked,
    /// Whether a full list waits for a merge is worked out on the figure last read, so a
    /// merge the figure just read does not hold hides the freeze that is owed.
    RoutesOnStaleFigure,
    /// A host that stated no allowance at the open is never asked again.
    AbsentNeverAsked,
    /// The files handed back before the first figure are not counted when it is stated.
    LateFigureUncounted,
    /// A destroy reads the slots and no file the manifest names.
    DestroyReadsNoNamedFile,
    /// A commit asks the host again at each reserve its figure does not hold.
    AsksEachReserve,
    /// A flush merges the frozen memtable into the newest run while that run is of the
    /// newest level, as before a flush wrote a run of its own, and nothing is joined.
    FlushIntoNewest,
    /// The leading runs of the newest level are joined once they are four.
    JoinsAtFour,
    /// A run of the newest level that owes for its deletes is merged down with a newer
    /// run above it left where it is.
    OwingMergesDownFirst,
    /// A publication moves the other job's place one run down the list, whatever
    /// runs it took: right for a flush with a place, wrong for one that takes runs.
    ShiftsByOne,
    /// The options accept a list of seven runs, which this build refuses to open.
    ListOfSeven,
    /// The newest run of the newest level that owes for its deletes is merged with the
    /// run under it alone, whatever runs of that level lie below.
    NewestOwingPairs,
    /// The job behind a commit refused for room is the policy's own, of fewer runs than
    /// every run.
    RefusedTakesFewer,
    /// A job checks the first block of each read of its inputs and trusts the blocks
    /// behind it in that read.
    ReadAheadTrusted,
    /// A handle whose maintenance call was refused goes on with its job at the next.
    RefusedSliceGoesOn,
}

type Writers = Rc<RefCell<BTreeSet<Epoch>>>;
type Partitions = RefCell<BTreeMap<PathBuf, (Files, Writers)>>;

type ReadCalls = Rc<RefCell<Option<Vec<(FileNumber, u64, usize)>>>>;

#[derive(Default)]
struct TestHost {
    dirs: Partitions,
    fixed_inventory: bool,
    allowance: Cell<Option<u64>>,
    /// The times the store asked for the allowance.
    asks: Cell<u64>,
    counts: Rc<Cell<Calls>>,
    trace: Rc<RefCell<Option<Vec<exact_store_faults::Crash>>>>,
    read_trace: ReadCalls,
    fill: Rc<full_schedule::Fill>,
}

impl TestHost {
    fn with_disk(files: Files) -> Self {
        let host = Self::default();
        host.dirs
            .borrow_mut()
            .insert(PathBuf::new(), (files, Writers::default()));
        host
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Calls {
    lengths: u64,
    reads: u64,
    read_bytes: u64,
    writes: u64,
    written_bytes: u64,
    trims: u64,
    flushes: u64,
}

impl Calls {
    fn total(self) -> u64 {
        self.lengths + self.reads + self.writes + self.trims + self.flushes
    }
}

struct CountedFiles {
    disk: Files,
    inventory: Option<Vec<FileNumber>>,
    writers: Writers,
    epoch: Option<Epoch>,
    counts: Rc<Cell<Calls>>,
    trace: Rc<RefCell<Option<Vec<exact_store_faults::Crash>>>>,
    read_trace: ReadCalls,
    fill: Rc<full_schedule::Fill>,
}

impl Drop for CountedFiles {
    fn drop(&mut self) {
        if let Some(epoch) = self.epoch {
            self.writers.borrow_mut().remove(&epoch);
        }
    }
}

impl CountedFiles {
    fn count(&self, edit: impl FnOnce(&mut Calls)) {
        next::observe_open("file operation");
        if let Some(trace) = self.trace.borrow_mut().as_mut() {
            trace.push(self.disk.crash());
        }
        let mut counts = self.counts.get();
        edit(&mut counts);
        self.counts.set(counts);
    }

    fn fill(
        &self,
        call: full_schedule::Call,
        file: FileNumber,
        bytes: usize,
    ) -> Result<(), FileRefusal> {
        let index = self.counts.get().total() as usize;
        self.fill.before(&self.disk, index, call, file, bytes)
    }
}

impl FileInventory for CountedFiles {
    fn present(&self) -> Vec<FileNumber> {
        next::observe_open("inventory");
        self.inventory
            .clone()
            .unwrap_or_else(|| self.disk.present())
    }
}

impl FileLayer for CountedFiles {
    fn len(&mut self, file: FileNumber) -> Result<u64, FileRefusal> {
        self.count(|c| c.lengths += 1);
        self.disk.len(file)
    }
    fn read(&mut self, file: FileNumber, at: u64, out: &mut [u8]) -> Result<(), FileRefusal> {
        if let Some(trace) = self.read_trace.borrow_mut().as_mut() {
            trace.push((file, at, out.len()));
        }
        self.count(|c| {
            c.reads += 1;
            c.read_bytes += out.len() as u64;
        });
        self.disk.read(file, at, out)
    }
    fn write(&mut self, file: FileNumber, at: u64, data: &[u8]) -> Result<(), FileRefusal> {
        self.count(|c| {
            c.writes += 1;
            c.written_bytes += data.len() as u64;
        });
        self.fill(full_schedule::Call::Write, file, data.len())?;
        self.disk.write(file, at, data)
    }
    fn truncate(&mut self, file: FileNumber, length: u64) -> Result<(), FileRefusal> {
        self.count(|c| c.trims += 1);
        self.fill(full_schedule::Call::Truncate, file, length as usize)?;
        self.disk.truncate(file, length)
    }
    fn flush(&mut self, file: FileNumber) -> Result<(), FileRefusal> {
        self.count(|c| c.flushes += 1);
        self.fill(full_schedule::Call::Flush, file, 0)?;
        self.disk.flush(file)
    }
}

impl Host for TestHost {
    type Files = CountedFiles;

    fn files(&self, dir: &Path) -> Result<CountedFiles, Refusal> {
        let mut dirs = self.dirs.borrow_mut();
        let (disk, writers) = dirs.entry(dir.to_owned()).or_default();
        Ok(CountedFiles {
            disk: disk.clone(),
            inventory: self.fixed_inventory.then(|| disk.present()),
            writers: writers.clone(),
            epoch: None,
            counts: self.counts.clone(),
            trace: self.trace.clone(),
            read_trace: self.read_trace.clone(),
            fill: self.fill.clone(),
        })
    }

    fn claim_writer(&self, files: &mut CountedFiles, epoch: Epoch) -> Result<(), Refusal> {
        next::observe_open("writer claim");
        if !files.writers.borrow_mut().insert(epoch) {
            return Err(Refusal::Busy);
        }
        files.epoch = Some(epoch);
        Ok(())
    }

    fn busy(&self, dir: &Path) -> bool {
        self.dirs
            .borrow()
            .get(dir)
            .is_some_and(|(_, lease)| Rc::strong_count(lease) > 1)
    }

    fn allowance(&self, _: &CountedFiles) -> Option<u64> {
        next::observe_open("allowance");
        self.asks.set(self.asks.get() + 1);
        self.allowance.get()
    }
}

struct Driver {
    inner: WebDirectory<TestHost>,
}

impl Driver {
    fn new(host: TestHost) -> Self {
        Self {
            inner: WebDirectory::new(host),
        }
    }

    fn prepare(&self, dir: &Path) -> Files {
        let mut dirs = self.host.dirs.borrow_mut();
        let (disk, _) = dirs.entry(dir.to_owned()).or_default();
        let mut slots = disk.crash().resolve("-").unwrap();
        slots.retain(|&file, _| file <= 1);
        let mut snapshot = Files::from_image(slots);
        // The driver opens handles outside the store call, with independent call indices.
        let first = manifest::latest(&mut snapshot, Defect::None)
            .ok()
            .map(Manifests);
        for number in [Some(0), Some(1), first.and_then(|read| read.first_log())]
            .into_iter()
            .flatten()
        {
            if !disk.present().contains(&number) {
                disk.create(number).unwrap();
            }
        }
        disk.clone()
    }

    fn open_checked(
        &self,
        dir: &Path,
        epoch: Epoch,
    ) -> Result<WebStore<CountedFiles>, OpenFailure> {
        let disk = self.prepare(dir);
        let store = self.inner.open_checked(dir, epoch)?;
        if store.files.borrow().writers.borrow().len() == 1 {
            for &file in store.finished() {
                disk.remove(file).unwrap();
            }
        }
        Ok(store)
    }
}

impl std::ops::Deref for Driver {
    type Target = WebDirectory<TestHost>;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl StoreDirectory for Driver {
    type Handle = WebStore<CountedFiles>;

    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Self::Handle, Refusal> {
        self.open_checked(dir, epoch).map_err(|error| error.refusal)
    }

    fn open_next(&self, dir: &Path) -> Result<(Self::Handle, Epoch), Refusal> {
        if self.host.busy(dir) {
            return Err(Refusal::Busy);
        }
        let disk = self.prepare(dir);
        let (store, epoch) = self.inner.open_next(dir)?;
        for &file in store.finished() {
            disk.remove(file).unwrap();
        }
        Ok((store, epoch))
    }

    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut exact_store_api::Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, Refusal> {
        if self.host.busy(dir) {
            return Err(Refusal::Busy);
        }
        let disk = self.prepare(dir);
        let opened = self.inner.open_next_when(dir, admit)?;
        if let Some((store, _)) = &opened {
            for &file in store.finished() {
                disk.remove(file).unwrap();
            }
        }
        Ok(opened)
    }

    fn close(&self, store: Self::Handle) -> Result<(), Refusal> {
        self.inner.close(store)
    }

    fn destroy(&self, dir: &Path) -> Result<(), Refusal> {
        let disk = self.prepare(dir);
        let requests = self.inner.destroy_checked(dir)?;
        for &file in requests.finished() {
            if !requests.needed().contains(&file) {
                disk.remove(file).unwrap();
            }
        }
        Ok(())
    }
}

fn directory(host: TestHost, defect: Defect) -> Driver {
    Driver {
        inner: WebDirectory {
            host: Rc::new(host),
            leases: Leases::default(),
            defect,
            options: Options::default(),
            commit_slice_limit: 1,
        },
    }
}

/// A job a check chooses in place of maintenance's own (LLP 1172.026.004.000 §6): the
/// frozen memtable over this many of the newest runs, or the two newest or the two oldest
/// runs alone, or this many of the newest runs alone, as the join takes them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Chosen {
    Flush(usize),
    Newest,
    Oldest,
    Join(usize),
}

impl<F: FileLayer + FileInventory> WebStore<F> {
    /// Makes `chosen` the next job, or answers false where a job is under way, the list
    /// does not hold its runs, its output would be a seventh, or the log has no commit.
    pub(super) fn choose_job(&mut self, chosen: Chosen) -> bool {
        let runs = self.runs.len();
        let job = match chosen {
            Chosen::Flush(count) if count <= runs && (count > 0 || runs < manifest::MAX_RUNS) => {
                Job {
                    frozen: true,
                    from: 0,
                    to: count,
                }
            }
            Chosen::Newest | Chosen::Oldest if runs >= 2 => Job {
                frozen: false,
                from: if chosen == Chosen::Newest {
                    0
                } else {
                    runs - 2
                },
                to: if chosen == Chosen::Newest { 2 } else { runs },
            },
            Chosen::Join(count) if (2..=runs).contains(&count) => Job {
                frozen: false,
                from: 0,
                to: count,
            },
            _ => return false,
        };
        // A job leaves the runs of the other job in flight alone.
        let (flush, merge) = (self.rewrite.as_ref(), self.merge.as_ref());
        let free = match job.frozen {
            true => flush.is_none() && merge.is_none_or(|merge| merge.job.from >= job.to),
            false => merge.is_none() && flush.is_none_or(|flush| flush.job.to <= job.from),
        };
        let idle = free && self.retired.is_none() && self.stopped.is_none();
        if !idle || (job.frozen && self.log.end == format::UNIT) {
            return false;
        }
        self.plan = Some(job);
        self.chosen = true;
        true
    }

    /// The numbers of the runs, newest first.
    pub(super) fn listed(&self) -> Vec<FileNumber> {
        self.runs.iter().map(|run| run.file.number).collect()
    }
}

/// The runs a seeded writer asks for a delete's key, of those older than its output.
/// `moved` is whether a run was published above the job since it began.
pub(super) fn asked(defect: Defect, older: &[crate::run::Run], moved: bool) -> &[crate::run::Run] {
    let past = match defect {
        Defect::AsksTheOldestAlone => return &older[older.len().saturating_sub(1)..],
        Defect::AsksPastTheRunBehind => true,
        Defect::AsksAMovedPlaceTwice => moved,
        _ => false,
    };
    &older[usize::from(past && !older.is_empty())..]
}

/// Options under which every run is of the newest level at any size, so that a store at
/// rest keeps one run or two, and no commit is refused as busy: for the laws of one run.
fn one_run() -> Options {
    Options {
        level_bytes: u64::MAX,
        backpressure_bytes: u64::MAX,
        replay_bytes: u64::MAX,
        replay_entries: u64::MAX,
        ..Options::default()
    }
}

/// These options with the logs bounded by their extent alone, for the checks of that
/// bound: their logs hold more records than an open may be left to replay.
fn by_extent(options: Options) -> Options {
    Options {
        replay_bytes: u64::MAX,
        replay_entries: u64::MAX,
        ..options
    }
}

/// Options under which a log is never frozen for its length.
fn never_frozen() -> Options {
    Options {
        freeze_bytes: u64::MAX,
        freeze_entries: u64::MAX,
        freeze_extent: u64::MAX,
        ..one_run()
    }
}

const ALL: Range<'static> = Range {
    lo: exact_store_api::Bound::Unbounded,
    hi: exact_store_api::Bound::Unbounded,
    limit: usize::MAX,
    reverse: false,
};

use crash_schedules::serve;

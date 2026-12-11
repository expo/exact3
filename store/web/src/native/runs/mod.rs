//! Runs as part tables on the native host (LLP 1172.026.004.002.000 K1 to K3, K5 and K6).
//!
//! [`Native`] keeps format 1's log, memtable, freeze and commit in a [`WebStore`] whose
//! list of format 1 runs stays empty, and lists its runs here: each a table of parts in
//! run files the host appends to. A flush, a join, a level merge and a merge into the
//! oldest run walk [`Plan`](super::parts::Plan), feed the merged rows to the
//! [`Cutter`](super::parts::Cutter) and append each part it writes; a part it moves is
//! listed again at its address. The level rules, the join of three, the run limit, the
//! delete figure and what a job drops are format 1's, read from the tables' sums.
//!
//! A job reads its inputs through cursors and writes its output as it goes, holding the
//! rows of at most the cutter's three parts, over as many calls as its appends take
//! (`walk`). A merge between levels is published in slices (`slice`); a flush is published
//! whole.
//!
//! Parts and table pages go to three append streams by expected lifetime (`STREAMS`), each
//! with the file it appends to and spares staged ahead of need by a maintenance call of
//! its own (`spare`). Cleaning (`clean`) copies the live parts and pages of the sparsest sealed
//! file once the run files hold too much that nothing reaches. Not built: the rule for
//! scattered keys, and large values.
//!
//! A host whose [`RunFiles::layout`] answers `None` keeps format 1 throughout: every call
//! goes to the [`WebStore`] as it is.
use super::parts::table::{Ref, Sums};
use super::parts::{Families, Part};
use crate::format::{damage, file_error, UNIT};
use crate::rows::Rows;
use crate::{Pace, WebStore};
use exact_store_api::{validate_key, Batch, Durability, Range, Refusal, Space, Store, Value};
use exact_store_files::{FileInventory, FileLayer, FileNumber, FileRequests};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

mod blocks;
mod budget;
mod clean;
mod hold;
#[cfg(feature = "observe")]
pub use hold::Step as JobStep;
pub use hold::PUBLICATION_CALLS;
pub use hold::SLICE as APPEND_BYTES;
pub mod list;
mod policy;
mod read;
mod relocate;
mod slice;
mod spare;
mod values;
mod walk;
mod write;

#[cfg(feature = "observe")]
thread_local! {
    pub(crate) static TABLE_WORK: Cell<usize> = const { Cell::new(0) };
}

#[cfg(feature = "observe")]
pub use values::write_apart_at;

#[cfg(feature = "observe")]
pub fn take_read_work() -> (usize, [usize; 3]) {
    (
        TABLE_WORK.replace(0),
        crate::format::READ_BYTES.replace([0; 3]),
    )
}

/// A run file is sealed before an append would carry it past this.
pub const SEAL: u64 = 16 << 20;

/// A run file the root slot names: its number, its identity, the end of what is published
/// in it, the bytes reachable from the root that lie in it, and its kind. The identity is
/// 64 random bits drawn when the file is made, which its header unit holds beside the
/// store's (LLP 1172.026.004.002.001 §5). A file of parts holds parts and table pages, and
/// its referenced bytes are theirs; a value file holds values, and its referenced bytes are
/// the lengths its listed pointers name (LLP 1172.026.004.002.002 §2.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunFile {
    pub number: u32,
    pub id: u64,
    pub end: u64,
    pub referenced: u64,
    pub values: bool,
}

/// The bit of a run file's entry that marks a value file, in its published end, which a
/// file of at most 20 MiB never reaches (LLP 1172.026.004.002.002 §5).
pub const VALUES: u64 = 1 << 63;

impl RunFile {
    /// The published end as its entry states it, with the file's kind.
    pub fn stated_end(&self) -> u64 {
        self.end | if self.values { VALUES } else { 0 }
    }

    /// The file an entry names: `stated` is its published end with its kind.
    pub fn stated(number: u32, id: u64, stated: u64, referenced: u64) -> Self {
        Self {
            number,
            id,
            end: stated & !VALUES,
            referenced,
            values: stated & VALUES != 0,
        }
    }
}

/// What the root slot carries beside the logs (§2.6): the table roots, newest first, the
/// run files, and the last commit the runs hold, which the slot's commit field states;
/// and the store's identity, which the slot states before them and each run file's header
/// holds. Format 1's manifest of a store with no format 1 run states first commit 1
/// throughout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    pub store: u128,
    pub tables: Vec<Ref>,
    pub files: Vec<RunFile>,
    /// The entries of `files` that lie past the slot, in list pages.
    pub list: list::Tree,
    pub commit: u64,
}

/// The manifests an open reads, with the first commit its logs hold taken from the root
/// slot where the host gives a layout, so the open checks each log against it.
pub fn opening(
    mut manifests: crate::Manifests,
    files: &impl RunFiles,
) -> Result<crate::Manifests, Refusal> {
    if let (Some(layout), Some((_, state))) = (files.layout(), &mut manifests.0) {
        let first = layout
            .commit
            .checked_add(1)
            .ok_or_else(|| damage("native root commit is at maximum"))?;
        if state.runs().next().is_none() {
            state.first = first;
        }
    }
    Ok(manifests)
}

/// What the native host gives the part layout beside its files.
pub trait RunFiles {
    /// The layout the published root names, or `None` on a host of format 1's files.
    fn layout(&self) -> Option<Layout>;
    /// Writes and syncs the older root slot, naming `layout` and the logs and first commit
    /// of the manifest last written to `slot`. Every run file `layout` names is synced.
    fn publish_layout(
        &mut self,
        layout: &Layout,
        slot: FileNumber,
    ) -> Result<(), exact_store_files::Refusal>;
    /// Stages run files, each a number and its kind (values or parts): each made at its
    /// final name with its header, the store's identity and a fresh one of its own,
    /// written and not synced, then one directory sync naming them all. Answers the files'
    /// identities. Appends begin at a file's second unit; the publication that first
    /// appends to a file syncs its header with them. A refusal stages none of them.
    fn stage_runs(
        &mut self,
        files: &[(FileNumber, bool)],
    ) -> Result<Vec<u64>, exact_store_files::Refusal>;
    /// Reserves the append slice's ends, including a staged file's header, before any
    /// append. The file lengths and published ends are unchanged.
    fn reserve_runs(
        &mut self,
        ends: &[(FileNumber, u64)],
    ) -> Result<(), exact_store_files::Refusal>;
    /// Measures a run file's written length and allocated bytes with one length call.
    fn run_extent(&mut self, file: FileNumber) -> Result<(u64, u64), exact_store_files::Refusal>;
    /// Holds a run file for a cache hit. If its descriptor closed, the host checks the
    /// file's identity on reopening, as it does on a positioned read.
    fn check_run(&mut self, file: FileNumber) -> Result<(), exact_store_files::Refusal>;
    /// Reads a run file's bytes from `at` into each of `outs` in turn, as one positioned read
    /// of their total length would, in one vectored read where the host has it.
    fn read_into(
        &mut self,
        file: FileNumber,
        at: u64,
        outs: &mut [&mut [u8]],
    ) -> Result<(), exact_store_files::Refusal>;
    /// Asks the system to read each extent, a run file, an offset and a length, ahead of
    /// the reads of it that follow. A host without advice does nothing, and a failed
    /// hint leaves the following read to establish whether the file is usable.
    fn advise(
        &mut self,
        extents: &[(FileNumber, u64, u64)],
    ) -> Result<(), exact_store_files::Refusal>;
}

/// A listed run: its parts in key order, its table's root and sums, and its figure of
/// deletes one after another, as format 1 keeps it.
pub(crate) struct Run {
    /// Its parts, once read from its table or written by the job that made it.
    pub(crate) held: RefCell<Option<Rc<Vec<Part>>>>,
    pub(crate) root: Ref,
    pub(crate) sums: Sums,
    pub(crate) adjacent: Cell<u64>,
}

/// The runs as part tables, and the run files they lie in.
pub(crate) struct Parts {
    pub(crate) list: Vec<Run>,
    families: Families,
    /// Each run file: the end of what is published, the end of what is appended, and the
    /// bytes reachable in it as last published.
    files: BTreeMap<u32, RunFile>,
    /// Each run file's physical length as last seen: its length on the medium at its first
    /// use or the session's count of tails, raised by what this session appended.
    lengths: RefCell<BTreeMap<u32, u64>>,
    /// Allocation already held by the file, including reservations beyond a written end.
    allocations: RefCell<BTreeMap<u32, u64>>,
    /// The first run file whose tail the session's count has not reached; `None` once
    /// every file is counted (LLP 1172.026.004.002.002 §2.7). A file's first use asks its
    /// length once the open has read the table roots, which the root's sums certify.
    tails: Option<u32>,
    measuring: bool,
    /// The store's identity, and the run files whose header this session made or checked.
    store: u128,
    checked: RefCell<BTreeSet<u32>>,
    /// Each stream's file appends go to and its staged spares: flushes; joins and level
    /// merges; merges into the oldest run and cleaning; and the values a flush writes apart.
    streams: [spare::Stream; 4],
    /// Set when the volume refused a staging for space; a publication that retires a file
    /// clears it.
    unstaged: bool,
    /// The published list's entries past the slot, and its pages' bytes by file.
    listed: list::Tree,
    list_bytes: BTreeMap<u32, u64>,
    /// The file cleaning empties, and the bytes nothing reached when it was chosen.
    cleaning: Option<(u32, u64)>,
    /// Set when cleaning a file left no fewer dead bytes; an ordinary job clears it.
    stalled: bool,
    /// The value file a relocation empties, value cleaning's own stalled mark, the
    /// pointers each confirmed part names within its listed interval, and whether the
    /// worker serves requests (LLP 1172.026.004.002.002 §2.6).
    relocating: Option<relocate::Relocating>,
    values_stalled: bool,
    summaries: relocate::Summaries,
    pending_summaries: RefCell<relocate::Summaries>,
    confirming: Option<relocate::Confirming>,
    serving: bool,
    /// The value files the last choice found named by more parts than R allows.
    marked: BTreeSet<u32>,
    /// The last commit of the frozen log, from its freeze or from the live log's header.
    frozen_last: Option<u64>,
    /// The last commit the runs hold.
    commit: u64,
    /// A merge published in slices, between two of its slices.
    merging: Option<slice::Merging>,
    /// Where a run file is sealed.
    seal: u64,
    /// Where a check stops a merge's slice; zero for three sixteenths of the seal.
    #[cfg(any(test, feature = "observe"))]
    slice: u64,
    /// The most one call appends; zero for 512 KiB.
    #[cfg(any(test, feature = "observe"))]
    call: u64,
    #[cfg(any(test, feature = "observe"))]
    limits: super::parts::Limits,
    /// The run files a slot lists before its list passes to list pages; zero for 138.
    #[cfg(any(test, feature = "observe"))]
    slot: usize,
    /// Parts opened for reading, by file and offset.
    opened: RefCell<BTreeMap<(u32, u64), Rc<crate::run::Run>>>,
    wide: Rc<crate::format::Wide>,
    /// The decoded pages read from the part tables, held within the index budget.
    pages: RefCell<read::PageCache>,
    /// The part blocks reads went to the files for, held within `blocks::BLOCK_CACHE`.
    blocks: RefCell<blocks::Blocks>,
    #[cfg(any(test, feature = "observe"))]
    pub(crate) counts: Cell<Counts>,
    #[cfg(feature = "observe")]
    maintenance: Maintenance,
    #[cfg(any(test, feature = "observe"))]
    pub(crate) seed: Seed,
    /// The stream that last appended to each file this session.
    #[cfg(any(test, feature = "observe"))]
    pub(crate) origin: RefCell<BTreeMap<u32, usize>>,
    /// The writes a job made that no call has appended, the publication the job last
    /// prepared, and the job that holds appends past published ends (`hold`).
    writes: hold::Writes,
    prepared: Option<hold::Publication>,
    holder: Option<hold::Holder>,
    /// The work a job goes on with in its next call, between the call that left it and the
    /// holder that keeps it.
    building: Option<hold::Building>,
    /// Bytes read from the run files, and their count where the call in progress began.
    read: Cell<u64>,
    call_from: u64,
    read_stalled: Cell<bool>,
    job_pages: RefCell<budget::JobPages>,
    /// Set while a seeded second holder's job is built whole.
    #[cfg(any(test, feature = "observe"))]
    whole: bool,
    /// Seeded: the last reference left a page in the file cleaning empties.
    #[cfg(any(test, feature = "observe"))]
    left: bool,
    /// The files a discarded holder appended to, synced before the next root.
    unsynced: BTreeSet<u32>,
}

/// The work selected by one native maintenance call.
#[cfg(feature = "observe")]
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub enum Maintenance {
    #[default]
    None,
    TailCount,
    Freeze,
    Staging,
    Prepare(Job),
    Job(Job, JobStep),
    Idle,
}

#[cfg(feature = "observe")]
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Job {
    Flush,
    Merge,
    PartCleaning,
    ValueRelocation,
}

#[cfg(feature = "observe")]
impl Job {
    fn from_kind(kind: u64) -> Self {
        match kind {
            1 => Self::Flush,
            2 => Self::Merge,
            3 => Self::PartCleaning,
            4 => Self::ValueRelocation,
            _ => unreachable!("unknown job kind {kind}"),
        }
    }
}

/// What a development build counts of the layout's work.
#[cfg(any(test, feature = "observe"))]
#[derive(Clone, Copy, Debug, Default)]
pub struct Counts {
    /// Bytes appended by cause: flush, join, level merge, merge into the oldest run, table
    /// pages, and values a flush wrote apart.
    pub written: [u64; 6],
    /// Parts written, and parts moved.
    pub parts: [u64; 2],
    /// Table pages read, parts opened for reading (three reads each, two for a query),
    /// values read apart, through an open part's window the index pages and row blocks read
    /// from the files, and those the block cache served.
    pub reads: [u64; 6],
    pub table_visits: u64,
    pub table_peak: usize,
    pub table_retired: usize,
    /// Advice a range or a gather gave the host before reading values apart, and the
    /// extents it named.
    pub advised: [u64; 2],
    /// The block cache's most bytes, and the blocks it holds of files no root lists.
    pub block_peak: usize,
    pub block_retired: usize,
    /// Query block cache insertions and capacity evictions.
    pub block_changes: [u64; 2],
    /// Index probes in older runs to decide whether a delete must be kept.
    pub delete_probes: u64,
    /// Jobs by kind, as `written`.
    pub jobs: [u64; 4],
    /// The most one publication appended, and the most one of each kind of job's did.
    pub largest: u64,
    pub by_kind: [u64; 4],
    /// Publications of jobs: a merge publishes one a slice.
    pub slices: u64,
    /// The most rows, and bytes of keys and values, a job held at once.
    pub held: [u64; 2],
    /// Parts a slice listed with a narrowed interval, and whether a merge is in progress.
    pub narrowed: u64,
    pub merging: bool,
    /// The most a written part's summed charge exceeded its encoded length: the floor's
    /// slack against the real encoder.
    pub slack: i64,
    /// Parts a job wrote under the floor less 128 bytes beyond one a family.
    pub short: u64,
    /// Run files made ahead of need, and appends that found no spare and went on past the
    /// seal.
    pub created: u64,
    pub overrun: u64,
    /// Spares staged, by stream, the calls that staged them, and spares first used.
    pub made: [u64; 4],
    pub stagings: u64,
    pub first_uses: u64,
    /// Bytes cleaning appended, its publications, and the files it emptied.
    pub cleaned: u64,
    pub cleanings: u64,
    pub emptied: u64,
    /// Seeded (`Seed::PartsOnly`): roots written whose tables name a page in the file
    /// cleaning empties without counting it in that file's referenced bytes.
    pub left_publications: u64,
    /// Bytes appended by stream, and at the last publication the bytes nothing reached by
    /// the stream that wrote their file, the last for files an earlier session wrote. A
    /// file is counted at its physical length.
    pub streams: [u64; 4],
    pub dead: [u64; 5],
    /// At the last publication, the run files' published bytes and the bytes reachable in
    /// them.
    pub files: [u64; 2],
    /// Merges begun while a file's cleaning was in progress.
    pub beside: u64,
    /// Bytes of run-file list pages written, the most one publication wrote, the
    /// publications that wrote any, and the barriers on files synced only for them.
    pub list: [u64; 4],
    /// Run files named at the last publication, and those of them past the slot.
    pub run_files: [u64; 2],
    /// Value cleaning: value bytes copied, part bytes rewritten, files retired, slices of
    /// owed merges, part bytes read to confirm candidates, parts rewritten that moved no
    /// pointer, and slices.
    pub values: [u64; 7],
    /// Bytes in ordered file-and-length pairs, and rewrite visits and row scans.
    pub summary_bytes: u64,
    pub relocation_parts: [u64; 2],
    /// The most a retired file's rewritten part bytes exceeded its plan's R, and the most
    /// a plan's R exceeded the bound it was taken under.
    pub plan: i64,
    pub admitted: i64,
    /// What owed merges of marked files wrote, and the bytes of the files they retired.
    pub forced: [u64; 2],
    /// Calls a holder took by step: appends, syncs of the files it appended to, and roots.
    pub steps: [u64; 3],
    /// The kind of the job that holds or last held appends: flush, merge, cleaning and
    /// relocation from 1; the most jobs that held appends at once; and holders discarded.
    pub holding: u64,
    pub holders: u64,
    pub discarded: u64,
    /// One while a job holds appends.
    pub holds: u64,
    /// The most append calls one published job took, by kind as `holding` counts from 1.
    pub spans: [u64; 4],
    /// What jobs read and built, counted from the first: jobs begun; bytes held for
    /// appending, parts built or copied, and entries encoded; and at the end of the last
    /// call, the bytes a holder keeps in memory to append.
    pub begun: [u64; 4],
    pub built: [u64; 3],
    pub memory: u64,
    /// Calls that went on with a job's work after the call that began it, and whether a
    /// job's work goes on in a later call.
    pub builds: u64,
    pub building: bool,
    /// Staged spares discarded holders appended to, handed back to the host.
    pub returned: u64,
}

/// The mutations the layout's checks refuse (LLP 1177.010 W1), compiled only where a
/// check asks for them.
#[cfg(any(test, feature = "observe"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Seed {
    #[default]
    None,
    /// A merge rewrites every part of its inputs.
    RewriteAll,
    /// No gap cut.
    NoGapCut,
    /// A moved part is copied into the output instead of listed at its address.
    CopyMove,
    /// The root slot is written before the appended files are synced.
    SlotBeforeSync,
    /// An append begins below the published end, at the start of its tear unit.
    AppendBelowEnd,
    /// A job makes its run file inline, so its publication renames one.
    FreshFile,
    /// An open reads every leaf of each table.
    OpenReadsLeaves,
    /// A part's read does not compare a block with the sum its leaf entry states.
    UncheckedBlocks,
    /// A part search takes the next part at a boundary key.
    NextAtBoundary,
    /// A merge publishes once, at its end.
    PublishAtEnd,
    /// A job collects a component's rows before it writes them.
    CollectComponent,
    /// A slice lists its output while its inputs still list the part its stop lies within
    /// whole.
    Unnarrowed,
    /// A job drops every delete, though a run older than its output may hold the key.
    DropDeletes,
    /// The plan decides overlap by a part's first key, as a move decided block by block
    /// would by each block's.
    FirstKeyOnly,
    /// The cutter applies no floor.
    NoFloor,
    /// No cleaning.
    NoCleaning,
    /// Cleaning takes the densest sealed file.
    DensestFirst,
    /// Cleaning copies a file's parts, leaves its table pages where they are, and retires
    /// the file once its parts are copied.
    PartsOnly,
    /// A run file's header is checked by its sum alone, not by the identities it holds.
    SumOnly,
    /// A staging makes one spare, under a directory sync of its own.
    StageOne,
    /// An open checks the header of every run file the root names.
    OpenChecksAll,
    /// An open asks one run file's length.
    LengthAtOpen,
    /// A run file's first use asks no length, so a file shorter than its published end is
    /// read short.
    UnmeasuredFiles,
    /// The session's first slice counts every run file's tail.
    WholeCount,
    /// A slice goes on to its job before the count of tails ends.
    JobsBeforeCount,
    /// The slot holds the whole run-file list, as before the list's overflow.
    SlotOnly,
    /// A publication that changes the list's overflow writes every page of it again.
    WholeList,
    /// A publication that first uses a staged spare writes every page of the list again.
    FirstUseRelists,
    /// A publication writes the list's new root over the page the previous root names.
    ListInPlace,
    UnheldTable,
    ScalarGather,
    RowLocalCandidates,
    RetainedRetiredTable,
    PortableReads,
    EagerRangeTable,
    /// No value goes apart: the threshold set to never.
    NeverApart,
    /// Values go apart at 4,096 bytes, the threshold before values of 1 KiB went apart.
    ApartAt4096,
    /// The block cache keeps a retired file's blocks.
    RetainedRetiredBlocks,
    /// The block cache has no bound.
    UnboundedBlocks,
    /// A range or a gather reads its values apart before it advises them.
    ReadsBeforeAdvising,
    /// A window reads each value apart with a positioned read of its own.
    ValuesReadAlone,
    /// A range's windows keep the first window's bounds.
    FixedWindows,
    /// A query opens a part with its footer and root page read apart.
    FooterAndRootApart,
    /// A range joins only the reads of values that lie end to end.
    NoGaps,
    /// A range's window joins reads across gaps without charging them against its bytes.
    GapsUncharged,
    /// A range or a gather reads each value of a joined read the host refused alone.
    RetriesRefused,
    /// A range or a gather takes the values of a joined read that read short as read.
    TrustsShort,
    /// A range advises a window that holds one value apart.
    AdvisesLoneValue,
    /// A range's window holds keys without bound by its bytes.
    UnboundedKeys,
    /// A gather compares a window's values in the order its runs found them.
    WindowOrder,
    /// A gather answers a value alone that reads short at its read, before the requests
    /// before it.
    ShortAtOnce,
    /// A refused read leaves the blocks it read in the block cache.
    KeepsRefusedBlocks,
    /// A read returns a value without comparing its checksum.
    UncheckedValues,
    /// Returns a changed value after checking it, in get, gather and range alike.
    ChangesReadValue,
    /// The root is written before the value files a flush appended to are synced.
    RootBeforeValues,
    /// A relocation's root is published before its value file is synced.
    RelocationBeforeValues,
    /// A run file's tail past its published end is not counted.
    PublishedTails,
    /// A run's level and its deletes are weighed by its part bytes alone.
    PartBytesOnly,
    /// A sliced job changes value files' referenced bytes for every key it met, past its
    /// boundary too.
    DropsAsMet,
    /// An open takes each run file's kind from its header.
    KindFromHeader,
    /// Value cleaning is owed by the flat 16 MiB dead and takes files a quarter dead
    /// while the worker serves requests.
    FlatValueTrigger,
    /// Value files rest with 16 MiB dead whatever they reference.
    FlatRestAllowance,
    /// Value cleaning takes the fullest file with any dead byte, eligible or not.
    FullestValuesFirst,
    /// Value cleaning shares the part streams' stalled mark.
    SharedStalled,
    /// No merge is owed over a marked file's parts.
    NoOwedMerge,
    /// A relocation rewrites every part its file's bit suggests, confirmed or not.
    Unconfirmed,
    /// R is summed from the parts a file's bit suggests, each once.
    SetOnlyR,
    /// A relocation passes over one part naming its file and counts its pointers moved.
    SkipsOnePart,
    /// A relocated pointer names the byte after its value's.
    RelocatedMoved,
    /// A part's first relocated row is dropped from its rewrite.
    RelocatedDropped,
    /// A relocated pointer names the bytes of the pointer relocated before it.
    RelocatedDuplicated,
    /// A job appends, syncs and publishes in the call that begins it.
    WholeCall,
    /// A relocation appends, syncs and publishes in the call that begins it.
    RelocationInOneCall,
    /// Reads the chosen relocation part a second time before it is rewritten.
    RelocationReadsTwice,
    /// A flush begins while another job holds appends.
    TwoHolders,
    /// A holder is kept after a call refused before its first visible write.
    KeptAfterFull,
    /// A value cut at a call's end is published without the rest of its bytes.
    PublishBeforeWhole,
    /// The next root names a discarded holder's files without syncing their tails.
    UnsyncedTails,
    /// A staged spare a discarded holder first used stays staged for the next job.
    SpareKeptAtDiscard,
    /// A job reads and builds everything it appends in the call that begins it.
    BuiltWhole,
    /// A walk that goes on in a later call reads its component's inputs again from their
    /// start.
    ReReads,
    /// A walk ends the part it is writing at the end of each call.
    CutAtCall,
}

/// What a host gives the layout beside its files: the key families, and in a
/// development build the seeded mutation its checks refuse.
#[derive(Clone, Debug, Default)]
pub struct Config {
    pub families: Families,
    #[cfg(any(test, feature = "observe"))]
    pub seed: Seed,
    /// Where a run file is sealed, for a check's short history; zero for 16 MiB.
    #[cfg(any(test, feature = "observe"))]
    pub seal: u64,
    /// The bytes after which a merge's slice stops, for a check's short history; zero for
    /// three sixteenths of the seal.
    #[cfg(any(test, feature = "observe"))]
    pub slice: u64,
    /// The most one call appends, for a check's short history; zero for 512 KiB.
    #[cfg(any(test, feature = "observe"))]
    pub call: u64,
    /// The part limits, scaled down for a check's short history.
    #[cfg(any(test, feature = "observe"))]
    pub limits: super::parts::Limits,
    /// The run files a slot lists before its list passes to list pages, so a store of 16
    /// MiB files takes the list's path at a few files; zero for 138.
    #[cfg(any(test, feature = "observe"))]
    pub slot: usize,
    /// The block cache's bound, for a check's reading of other sizes; zero for 4 MiB.
    #[cfg(any(test, feature = "observe"))]
    pub blocks: usize,
}

/// A store whose runs are part tables where its host gives a layout.
pub struct Native<F> {
    pub store: WebStore<F>,
    pub(crate) parts: Option<Parts>,
}

impl<F: FileLayer + FileInventory + RunFiles> Native<F> {
    /// Takes an opened store. Where the host gives a layout, reads each table's root and
    /// nothing else, and leaves a flush the open began to this layout's maintenance.
    pub fn new(mut store: WebStore<F>, config: Config) -> Result<Self, Refusal> {
        let layout = store.files.get_mut().layout();
        let Some(layout) = layout else {
            return Ok(Self { store, parts: None });
        };
        if !store.runs.is_empty() {
            return Err(damage("a native manifest lists a run of format 1"));
        }
        // The root entry gives each file's kind, so the streams split from the root alone.
        // Seeded: the kind is read from each file's header.
        #[cfg(any(test, feature = "observe"))]
        let layout = match config.seed {
            Seed::KindFromHeader => {
                let mut layout = layout;
                for f in &mut layout.files {
                    let mut header = [0; super::RUN_HEADER];
                    let files = store.files.get_mut();
                    files.read(f.number, 0, &mut header).map_err(file_error)?;
                    f.values = header[16] == 1;
                }
                layout
            }
            _ => layout,
        };
        let wide = crate::format::Wide::for_reads();
        #[cfg(any(test, feature = "observe"))]
        let wide = if config.seed == Seed::PortableReads {
            crate::format::Wide::new()
        } else {
            wide
        };
        let mut parts = Parts {
            list: Vec::new(),
            families: config.families,
            files: layout.files.iter().map(|f| (f.number, *f)).collect(),
            lengths: RefCell::default(),
            allocations: RefCell::default(),
            tails: layout.files.first().map(|f| f.number),
            measuring: false,
            store: layout.store,
            checked: RefCell::default(),
            streams: Default::default(),
            unstaged: false,
            listed: list::Tree::default(),
            list_bytes: BTreeMap::new(),
            cleaning: None,
            stalled: false,
            relocating: None,
            values_stalled: false,
            summaries: BTreeMap::new(),
            pending_summaries: RefCell::default(),
            confirming: None,
            serving: false,
            marked: BTreeSet::new(),
            frozen_last: None,
            commit: layout.commit,
            merging: None,
            seal: SEAL,
            #[cfg(any(test, feature = "observe"))]
            slice: 0,
            #[cfg(any(test, feature = "observe"))]
            call: config.call,
            #[cfg(any(test, feature = "observe"))]
            limits: config.limits,
            #[cfg(any(test, feature = "observe"))]
            slot: config.slot,
            opened: RefCell::default(),
            wide: Rc::new(wide),
            pages: RefCell::default(),
            blocks: RefCell::default(),
            #[cfg(any(test, feature = "observe"))]
            counts: Cell::default(),
            #[cfg(feature = "observe")]
            maintenance: Maintenance::None,
            #[cfg(any(test, feature = "observe"))]
            seed: config.seed,
            #[cfg(any(test, feature = "observe"))]
            origin: RefCell::default(),
            writes: hold::Writes::default(),
            prepared: None,
            holder: None,
            building: None,
            read: Cell::new(0),
            call_from: 0,
            read_stalled: Cell::new(false),
            job_pages: RefCell::default(),
            #[cfg(any(test, feature = "observe"))]
            whole: false,
            #[cfg(any(test, feature = "observe"))]
            left: false,
            unsynced: BTreeSet::new(),
        };
        parts.listed(layout.list.clone());
        #[cfg(any(test, feature = "observe"))]
        {
            parts.pages.get_mut().keep_retired = config.seed == Seed::RetainedRetiredTable;
            let blocks = parts.blocks.get_mut();
            blocks.keep_retired = config.seed == Seed::RetainedRetiredBlocks;
            blocks.limit = match config.seed {
                Seed::UnboundedBlocks => usize::MAX,
                _ => config.blocks,
            };
        }
        #[cfg(any(test, feature = "observe"))]
        if config.seal != 0 {
            parts.seal = config.seal;
        }
        #[cfg(any(test, feature = "observe"))]
        if config.slice != 0 {
            parts.slice = config.slice;
        }
        // An open asks no run file's length and checks no header but those of the files
        // its table roots lie in: a file is checked at its first use, and the session's
        // first slices count every file's tail (`count_tails`). Seeded: more at open.
        #[cfg(any(test, feature = "observe"))]
        for f in &layout.files {
            match parts.seed {
                Seed::OpenChecksAll => parts.check(store.files.get_mut(), f.number, None)?,
                Seed::LengthAtOpen if f.number == layout.files[0].number => {
                    store.files.get_mut().len(f.number).map_err(file_error)?;
                }
                _ => {}
            }
        }
        for &root in &layout.tables {
            let sums = parts.root_sums(store.files.get_mut(), root)?;
            parts.list.push(Run::new(root, sums, None));
        }
        parts.measuring = true;
        // The open began format 1's flush of a frozen log; this layout's maintenance runs it.
        if store.state.frozen.is_some() {
            let live = store.live();
            let head = crate::log::head(store.files.get_mut(), live, false)?;
            let head = head.ok_or_else(|| damage("missing live log"))?;
            parts.frozen_last = Some(head.first - 1);
        }
        // Format 1's view: no run, so the logs begin at the first commit. Its open hands
        // back every file its manifest does not name but the layout's run files (`kept`).
        store.state.first = 1;
        store.rewrite = None;
        store.requests.needed = crate::maintenance::upcoming(store.ahead);
        store.requests.needed.truncate(1);
        #[cfg(any(test, feature = "observe"))]
        parts.count_files();
        Ok(Self {
            store,
            parts: Some(parts),
        })
    }

    #[cfg(any(test, feature = "observe"))]
    pub fn seed(&mut self, seed: Seed) {
        if let Some(parts) = &mut self.parts {
            parts.seed = seed;
        }
    }

    #[cfg(any(test, feature = "observe"))]
    pub fn counts(&self) -> Counts {
        self.parts.as_ref().map_or_else(Counts::default, |p| {
            let mut counts = p.counts.get();
            let pages = p.pages.borrow();
            counts.table_peak = pages.peak;
            // A staged spare a holder first used is listed by the holder's layout alone.
            let listed = |file| p.files.contains_key(&file) || p.held_file(file);
            counts.table_retired = pages.retired(listed);
            let blocks = p.blocks.borrow();
            (counts.block_peak, counts.block_retired) = (blocks.peak, blocks.retired(listed));
            counts.block_changes = blocks.changes;
            let queue = p.writes.borrow();
            (counts.built[0], counts.memory) = (queue.pushed(), queue.memory() + p.walk_held());
            counts.building = p.holder_builds();
            let mut summaries = BTreeSet::new();
            counts.summary_bytes = p
                .summaries
                .values()
                .chain(p.pending_summaries.borrow().values())
                .filter(|summary| summaries.insert(Rc::as_ptr(summary).cast::<relocate::Named>()))
                .map(|summary| std::mem::size_of_val(&summary[..]) as u64)
                .sum();
            counts
        })
    }

    /// Each value file: its number, its bytes past its header unit, its referenced bytes,
    /// and whether the last choice marked it. A check's view.
    #[cfg(any(test, feature = "observe"))]
    pub fn value_files(&self) -> Vec<(u32, u64, u64, bool)> {
        let Some(parts) = &self.parts else {
            return Vec::new();
        };
        let files = parts.files.values().filter(|f| f.values);
        let view = |f: &RunFile| {
            (
                f.number,
                parts.allocated(f).saturating_sub(UNIT),
                f.referenced,
                parts.marked.contains(&f.number),
            )
        };
        files.map(view).collect()
    }

    /// Each file of parts: its number, the stream that appends to it, its bytes past its
    /// header unit and the bytes reachable in it. A staged spare is no run file until its
    /// first use. A check's view.
    #[cfg(any(test, feature = "observe"))]
    pub fn part_files(&self) -> Vec<(u32, Option<usize>, u64, u64)> {
        let Some(parts) = &self.parts else {
            return Vec::new();
        };
        let files = parts.files.values().filter(|f| !f.values);
        let view = |f: &RunFile| {
            let open = |s: &spare::Stream| s.open == Some(f.number);
            let stream = parts.streams.iter().position(open);
            (f.number, stream, parts.used(f), parts.live(f))
        };
        files.map(view).collect()
    }

    /// Each stream's staged spares, the first taken first. A check's view.
    #[cfg(any(test, feature = "observe"))]
    pub fn staged(&self) -> [[Option<u32>; 2]; 4] {
        let staged = self.parts.as_ref().map(|p| p.streams.map(|s| s.spares()));
        staged.unwrap_or_default()
    }

    /// The listed runs' tables: their parts, read whole. A check's view.
    #[cfg(any(test, feature = "observe"))]
    pub fn tables(&mut self) -> Result<Vec<Vec<Part>>, Refusal> {
        let Some(parts) = &mut self.parts else {
            return Ok(Vec::new());
        };
        let files = self.store.files.get_mut();
        (0..parts.list.len())
            .map(|at| parts.load(files, at).map(|list| list.to_vec()))
            .collect()
    }

    /// What a host paces maintenance by: format 1's figures, with the work this layout owes.
    pub fn written(&self) -> Pace {
        let mut pace = self.store.written();
        if let Some(parts) = &self.parts {
            pace.owes = self.owes(parts);
        }
        pace
    }

    pub fn log_occupancy(&self) -> (u64, u64, u64) {
        self.store.log_occupancy()
    }

    /// Replaces the physical live file while retaining the engine's log number and offsets.
    /// The host consumes a fresh file number only on successful publication.
    pub fn move_live_log(
        &mut self,
        publish: impl FnOnce(FileNumber) -> Result<(), Refusal>,
    ) -> Result<(), Refusal> {
        let s = &mut self.store;
        let file = s.ahead;
        let next = file.checked_add(1).ok_or(Refusal::Full)?;
        publish(file)?;
        s.ahead = next;
        s.requests.needed = vec![next];
        Ok(())
    }
    pub fn backpressure_count(&self) -> u64 {
        self.store.backpressure_count()
    }

    fn owes(&self, parts: &Parts) -> bool {
        let s = &self.store;
        s.state.frozen.is_some()
            || parts.holding()
            || s.freeze_due()
            || (s.pressed && s.log.end > UNIT)
            || !s.requests.finished.is_empty()
            || parts.merge_job(&s.options).is_some()
            || parts.tails.is_some()
            || parts.staging_due(s.state.frozen.is_some())
            || parts.values_owed()
            || parts.cleaning_owed()
    }

    /// Record bytes in the full table awaiting a flush, frozen before live.
    pub fn flush_records(&self) -> Option<u64> {
        let s = &self.store;
        [s.frozen_records, s.log.record_bytes]
            .into_iter()
            .find(|&bytes| bytes > s.options.freeze_bytes)
    }

    /// Whether the worker serves requests: value cleaning then takes files half dead and
    /// keeps no rest allowance (LLP 1172.026.004.002.002 §2.6).
    pub fn serving(&mut self, serving: bool) {
        if let Some(parts) = &mut self.parts {
            parts.serving = serving;
        }
    }

    /// The space bound's figures (LLP 1172.026.004.002.002 §3.2): the run files at their
    /// physical length, and the bytes listed parts, pages and pointers name.
    pub fn run_space(&self) -> Option<(u64, u64)> {
        self.parts.as_ref().map(Parts::space)
    }

    /// Whether a bulk commit, or a `light` one, is refused at the space bound: the run
    /// files over it while the worker owes work that can bring them under. A store the
    /// worker can do nothing for is admitted, and its rest is what a check judges.
    pub fn over_space(&self, light: bool) -> bool {
        self.parts
            .as_ref()
            .is_some_and(|p| p.over(light) && self.owes(p))
    }

    /// One worker slice with a freeze owed below the usual bound.
    pub fn maintain_flushing_log(&mut self) -> Result<bool, Refusal> {
        if self.parts.is_none() {
            return self.store.maintain_flushing_log();
        }
        let more = self.slice(true)?;
        Ok(more || self.store.log.end > UNIT)
    }

    #[cfg(feature = "observe")]
    pub fn maintenance(&self) -> Maintenance {
        self.parts
            .as_ref()
            .map_or(Maintenance::None, |p| p.maintenance)
    }

    /// One call's work: count the next run files' tails until every one is counted, then
    /// forget files the host removed, then a freeze where one is owed and no log is frozen,
    /// then the next step of the job that holds appends, then a staging where a stream has
    /// no spare, then the flush of a frozen log, then a merge between levels, then
    /// cleaning. A freeze appends no part, so it goes before the staging and keeps the time
    /// it falls due; no other job begins, and nothing is staged, while a job holds appends.
    /// The latest job step spent the call on reads and left another step owed.
    pub fn read_split(&self) -> bool {
        self.parts
            .as_ref()
            .is_some_and(|parts| parts.read_stalled.get())
    }

    fn slice(&mut self, force: bool) -> Result<bool, Refusal> {
        let parts = self.parts.as_mut().expect("a layout");
        parts.read_stalled.set(false);
        let s = &mut self.store;
        #[cfg(feature = "observe")]
        {
            parts.maintenance = if parts.tails.is_some() {
                Maintenance::TailCount
            } else {
                Maintenance::None
            };
        }
        #[allow(unused_mut)]
        let mut counted = parts.count_tails(s.files.get_mut())?;
        #[cfg(any(test, feature = "observe"))]
        {
            counted |= parts.seed == Seed::JobsBeforeCount;
        }
        if !counted {
            return Ok(true);
        }
        let present = s.files.get_mut().present();
        s.requests.finished.retain(|n| present.contains(n));
        let frozen = s.state.frozen.is_some();
        if !frozen && (force || s.freeze_due() || s.pressed) && s.log.end > UNIT {
            #[cfg(feature = "observe")]
            {
                parts.maintenance = Maintenance::Freeze;
            }
            let last = s.log.number;
            let done = write::freeze(s)?;
            if done {
                parts.frozen_last = Some(last);
            }
            // A freeze not yet made waits on the log it asked the host for.
            return Ok(true);
        }
        if parts.holding() {
            // Seeded: a flush begins beside a holder whose work is built.
            #[cfg(any(test, feature = "observe"))]
            if let (Seed::TwoHolders, Some(job), false) = (
                parts.seed,
                parts.flush_job(&s.options),
                parts.holder_builds(),
            ) {
                if s.state.frozen.is_some() && job.frozen {
                    return parts.second_holder(s, job).map(|()| true);
                }
            }
            let stepped = parts.step(s);
            // A job refused for want of a spare has the next slice try a staging again.
            parts.unstaged &= stepped != Err(Refusal::Full);
            return stepped.map(|()| true);
        }
        if parts.staging_due(s.state.frozen.is_some()) {
            #[cfg(feature = "observe")]
            {
                parts.maintenance = Maintenance::Staging;
            }
            return parts.stage(s).map(|()| true);
        }
        let ran = if s.state.frozen.is_some() {
            let job = parts.flush_job(&s.options);
            let job = job.or_else(|| parts.merge_job(&s.options)).expect("a job");
            parts.begin(s, hold::Work::Runs(job))
        } else if let Some(job) = parts.merge_job(&s.options) {
            parts.begin(s, hold::Work::Runs(job))
        } else if parts.values_owed() {
            parts.begin(s, hold::Work::Relocation)
        } else if parts.cleaning_owed() {
            parts.begin(s, hold::Work::Cleaning)
        } else {
            #[cfg(feature = "observe")]
            if parts.maintenance == Maintenance::None {
                parts.maintenance = Maintenance::Idle;
            }
            s.pressed = false;
            return Ok(!s.requests.finished.is_empty());
        };
        // A job refused for want of a spare has the next slice try a staging again.
        parts.unstaged &= ran != Err(Refusal::Full);
        ran.map(|()| true)
    }
}

impl<F> FileRequests for Native<F> {
    fn needed(&self) -> &[FileNumber] {
        self.store.needed()
    }

    fn finished(&self) -> &[FileNumber] {
        self.store.finished()
    }
}

impl<F: FileLayer + FileInventory + RunFiles> Store for Native<F> {
    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        let Some(parts) = &self.parts else {
            return self.store.get(key);
        };
        validate_key(key)?;
        if let Some(value) = memory(&self.store, key) {
            return Ok(value.map(<[u8]>::to_vec));
        }
        let mut files = self
            .store
            .files
            .try_borrow_mut()
            .map_err(|_| Refusal::Busy)?;
        parts.get(&mut *files, key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        let Some(parts) = &self.parts else {
            return self.store.get_many(keys);
        };
        #[cfg(any(test, feature = "observe"))]
        if parts.seed == Seed::ScalarGather {
            return keys.iter().map(|key| self.get(key)).collect();
        }
        for key in keys {
            validate_key(key)?;
        }
        let mut answers = vec![None; keys.len()];
        let mut requests = Vec::new();
        for (position, &key) in keys.iter().enumerate() {
            if let Some(value) = memory(&self.store, key) {
                answers[position] = value.map(<[u8]>::to_vec);
            } else if !parts.list.is_empty() {
                requests.push((key, position));
            }
        }
        if !requests.is_empty() {
            requests.sort_unstable_by_key(|&(key, _)| key);
            let mut files = self
                .store
                .files
                .try_borrow_mut()
                .map_err(|_| Refusal::Busy)?;
            parts.points(&mut *files, &mut requests, &mut answers)?;
        }
        Ok(answers)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        let Some(parts) = &self.parts else {
            return self.store.range(range, visit);
        };
        let memory = [&self.store.rows, &self.store.frozen];
        parts.range(&self.store.files, memory, range, visit)
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        self.store.commit(batch, durability)
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        if self.parts.is_none() {
            return self.store.maintain();
        }
        self.slice(false)
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.store.space()
    }
}

/// The value the memtables hold for a key: the live one, then the frozen one.
fn memory<'a, F>(store: &'a WebStore<F>, key: &[u8]) -> Option<Option<&'a [u8]>> {
    store.rows.get(key).or_else(|| store.frozen.get(key))
}

impl Parts {
    #[cfg(test)]
    pub(crate) fn for_test(layout: Layout, measuring: bool) -> Self {
        let list = layout
            .tables
            .into_iter()
            .map(|root| Run {
                held: RefCell::new(None),
                root,
                sums: super::parts::table::Sums::default(),
                adjacent: Cell::new(0),
            })
            .collect();
        Parts {
            list,
            families: Families::default(),
            files: layout.files.iter().map(|f| (f.number, *f)).collect(),
            lengths: RefCell::default(),
            allocations: RefCell::default(),
            tails: None,
            measuring,
            store: layout.store,
            checked: RefCell::default(),
            streams: Default::default(),
            unstaged: false,
            listed: list::Tree::default(),
            list_bytes: BTreeMap::new(),
            cleaning: None,
            stalled: false,
            relocating: None,
            values_stalled: false,
            summaries: BTreeMap::new(),
            pending_summaries: RefCell::default(),
            confirming: None,
            serving: false,
            marked: BTreeSet::new(),
            frozen_last: None,
            commit: layout.commit,
            merging: None,
            seal: SEAL,
            slice: 0,
            call: 0,
            limits: super::parts::Limits::default(),
            slot: 0,
            opened: RefCell::default(),
            wide: Rc::new(crate::format::Wide::for_reads()),
            pages: RefCell::default(),
            blocks: RefCell::default(),
            counts: Cell::default(),
            #[cfg(feature = "observe")]
            maintenance: Maintenance::None,
            seed: Seed::None,
            origin: RefCell::default(),
            writes: hold::Writes::default(),
            prepared: None,
            holder: None,
            building: None,
            read: Cell::new(0),
            call_from: 0,
            read_stalled: Cell::new(false),
            job_pages: RefCell::default(),
            whole: false,
            left: false,
            unsynced: BTreeSet::new(),
        }
    }

    /// Checks run file `file` before its first use in the session: its length against its
    /// published end, its header's sum, and the store's identity and its own against the
    /// root's (LLP 1172.026.004.002.001 §5). A file this session made is not read. A read
    /// of a part or page asks for a file of parts, a read of a value for a value file, by
    /// the root's kind, at every use. A file that fails is refused at every use.
    pub(crate) fn check(
        &self,
        files: &mut (impl FileLayer + RunFiles),
        file: u32,
        values: Option<bool>,
    ) -> Result<(), Refusal> {
        let named = self.files.get(&file);
        let named = named.ok_or_else(|| damage("a table names a run file the root does not"))?;
        if values.is_some_and(|values| values != named.values) {
            return Err(damage("a read names a run file of the other kind"));
        }
        if self.measuring && !self.lengths.borrow().contains_key(&file) {
            self.measure(files, named)?;
        }
        if self.checked.borrow().contains(&file) {
            return Ok(());
        }
        let mut header = [0; super::RUN_HEADER];
        files.read(file, 0, &mut header).map_err(file_error)?;
        self.read.set(self.read.get() + header.len() as u64);
        #[allow(unused_mut)]
        let (mut store, mut id) = (self.store, named.id);
        #[cfg(any(test, feature = "observe"))]
        if self.seed == Seed::SumOnly {
            store = u128::from_le_bytes(header[36..52].try_into().expect("16 bytes"));
            id = u64::from_le_bytes(header[52..60].try_into().expect("8 bytes"));
        }
        super::run_file(&header, store, id, named.values)?;
        self.checked.borrow_mut().insert(file);
        Ok(())
    }

    /// Takes `f`'s length on the medium. No published file is truncated, so one shorter
    /// than its published end is damaged.
    fn measure(&self, files: &mut impl RunFiles, f: &RunFile) -> Result<(), Refusal> {
        #[cfg(any(test, feature = "observe"))]
        if self.seed == Seed::UnmeasuredFiles {
            return Ok(());
        }
        let (length, allocated) = files.run_extent(f.number).map_err(file_error)?;
        if length < f.end {
            return Err(damage("a run file is shorter than its published end"));
        }
        let mut lengths = self.lengths.borrow_mut();
        let known = lengths.entry(f.number).or_default();
        *known = (*known).max(length);
        let mut allocations = self.allocations.borrow_mut();
        let known = allocations.entry(f.number).or_default();
        *known = (*known).max(allocated);
        Ok(())
    }

    /// Counts the tails of the next `TAILS` run files: each one's length on the medium, and
    /// the header of each file nothing references, which no read reaches (a file a job
    /// emptied; no root names a staged spare). A file measured at its first use is passed. Answers whether
    /// every file is counted; until then admission counts a file at its published end
    /// (LLP 1172.026.004.002.002 §2.7).
    fn count_tails(&mut self, files: &mut (impl FileLayer + RunFiles)) -> Result<bool, Refusal> {
        let Some(from) = self.tails else {
            return Ok(true);
        };
        #[cfg(any(test, feature = "observe"))]
        let tails = match self.seed {
            Seed::WholeCount => self.files.len(),
            _ => TAILS,
        };
        #[cfg(not(any(test, feature = "observe")))]
        let tails = TAILS;
        let next: Vec<RunFile> = (self.files.range(from..).take(tails + 1))
            .map(|(_, f)| *f)
            .collect();
        for f in next.iter().take(tails) {
            if f.referenced == 0 {
                self.check(files, f.number, None)?;
            } else if !self.lengths.get_mut().contains_key(&f.number) {
                self.measure(files, f)?;
            }
        }
        self.tails = next.get(tails).map(|f| f.number);
        #[cfg(any(test, feature = "observe"))]
        if self.tails.is_none() {
            self.count_files();
        }
        Ok(self.tails.is_none())
    }
}

/// The run files a slice counts the tails of.
const TAILS: usize = 64;

/// Whether a requested file is created and empty, as format 1 asks of a new log.
fn ready(files: &mut impl FileLayer, file: FileNumber) -> Result<bool, Refusal> {
    match files.len(file) {
        Ok(0) => Ok(true),
        Ok(_) => Err(damage("a requested new file is not empty")),
        Err(exact_store_files::Refusal::NotFound) => Ok(false),
        Err(error) => Err(file_error(error)),
    }
}

/// The frozen memtable's keys, as the plan reads them.
pub(crate) struct Frozen<'a>(Vec<(&'a [u8], Option<&'a [u8]>)>);

impl super::parts::Keys for Frozen<'_> {
    fn count(&self) -> usize {
        self.0.len()
    }

    fn key(&self, at: usize) -> &[u8] {
        self.0[at].0
    }
}

impl<'a> Frozen<'a> {
    fn of(rows: &'a Rows) -> Self {
        use std::ops::Bound::Unbounded;
        Self(rows.range(Unbounded, Unbounded).collect())
    }

    /// The keys from the `at`th on.
    fn from(mut self, at: usize) -> Self {
        self.0.drain(..at);
        self
    }
}

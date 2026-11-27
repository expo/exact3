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
//! rows of at most the cutter's three parts. A merge between levels is published in slices
//! (`slice`); a flush is published whole.
//!
//! Parts and table pages go to three append streams by expected lifetime (`STREAMS`), each
//! with the file it appends to and a spare made ahead of need by a maintenance call of its
//! own (`spare`). Cleaning (`clean`) copies the live parts and pages of the sparsest sealed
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

mod clean;
mod policy;
mod read;
mod slice;
mod spare;
mod write;

/// A run file is sealed before an append would carry it past this.
pub const SEAL: u64 = 16 << 20;

/// A run file the root slot names: its number, its identity, the end of what is published
/// in it, and the bytes of parts and table pages reachable from the root that lie in it.
/// The identity is 64 random bits drawn when the file is made, which its header unit holds
/// beside the store's (LLP 1172.026.004.002.001 §5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunFile {
    pub number: u32,
    pub id: u64,
    pub end: u64,
    pub referenced: u64,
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
    /// Creates run file `number` as a log is created: its header, with the store's identity
    /// and a fresh one of its own, written and synced, then renamed into place and its
    /// directory synced. Answers the file's identity. Appends begin at its second unit.
    fn create_run(&mut self, number: FileNumber) -> Result<u64, exact_store_files::Refusal>;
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
    /// The store's identity, and the run files whose header this session made or checked.
    store: u128,
    checked: RefCell<BTreeSet<u32>>,
    /// Each stream's file appends go to and its spare: flushes; joins and level merges;
    /// merges into the oldest run and cleaning.
    streams: [spare::Stream; 3],
    /// The file cleaning empties, and the bytes nothing reached when it was chosen.
    cleaning: Option<(u32, u64)>,
    /// Set when cleaning a file left no fewer dead bytes; an ordinary job clears it.
    stalled: bool,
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
    #[cfg(any(test, feature = "observe"))]
    limits: super::parts::Limits,
    /// Parts opened for reading, by file and offset.
    opened: RefCell<BTreeMap<(u32, u64), Rc<crate::run::Run>>>,
    wide: Rc<crate::format::Wide>,
    /// The pages of every table, by file and offset: the writer holds its tables whole.
    pages: RefCell<BTreeMap<(u32, u64), Rc<Vec<u8>>>>,
    #[cfg(any(test, feature = "observe"))]
    pub(crate) counts: Cell<Counts>,
    #[cfg(any(test, feature = "observe"))]
    pub(crate) seed: Seed,
    /// The stream that last appended to each file this session.
    #[cfg(any(test, feature = "observe"))]
    pub(crate) origin: RefCell<BTreeMap<u32, usize>>,
}

/// What a development build counts of the layout's work.
#[cfg(any(test, feature = "observe"))]
#[derive(Clone, Copy, Debug, Default)]
pub struct Counts {
    /// Bytes appended by cause: flush, join, level merge, merge into the oldest run, and
    /// table pages.
    pub written: [u64; 5],
    /// Parts written, and parts moved.
    pub parts: [u64; 2],
    /// Table pages read, and parts opened for reading.
    pub reads: [u64; 2],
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
    /// Bytes cleaning appended, its publications, and the files it emptied.
    pub cleaned: u64,
    pub cleanings: u64,
    pub emptied: u64,
    /// Bytes appended by stream, and at the last publication the bytes nothing reached by
    /// the stream that wrote their file, the last for files an earlier session wrote.
    pub streams: [u64; 3],
    pub dead: [u64; 4],
    /// At the last publication, the run files' published bytes and the bytes reachable in
    /// them.
    pub files: [u64; 2],
    /// Merges begun while a file's cleaning was in progress.
    pub beside: u64,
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
    /// An open checks the header of every run file the root names.
    OpenChecksAll,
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
    /// The part limits, scaled down for a check's short history.
    #[cfg(any(test, feature = "observe"))]
    pub limits: super::parts::Limits,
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
        let mut parts = Parts {
            list: Vec::new(),
            families: config.families,
            files: layout.files.iter().map(|f| (f.number, *f)).collect(),
            store: layout.store,
            checked: RefCell::default(),
            streams: spare::Stream::of(&layout.files),
            cleaning: None,
            stalled: false,
            frozen_last: None,
            commit: layout.commit,
            merging: None,
            seal: SEAL,
            #[cfg(any(test, feature = "observe"))]
            slice: 0,
            #[cfg(any(test, feature = "observe"))]
            limits: config.limits,
            opened: RefCell::default(),
            wide: Rc::new(crate::format::Wide::new()),
            pages: RefCell::default(),
            #[cfg(any(test, feature = "observe"))]
            counts: Cell::default(),
            #[cfg(any(test, feature = "observe"))]
            seed: config.seed,
            #[cfg(any(test, feature = "observe"))]
            origin: RefCell::default(),
        };
        #[cfg(any(test, feature = "observe"))]
        if config.seal != 0 {
            parts.seal = config.seal;
        }
        #[cfg(any(test, feature = "observe"))]
        if config.slice != 0 {
            parts.slice = config.slice;
        }
        // A spare is appended to without being read: its header is checked here.
        #[allow(unused_mut)]
        let mut checked: Vec<u32> = parts.streams.iter().filter_map(|s| s.spare).collect();
        #[cfg(any(test, feature = "observe"))]
        if parts.seed == Seed::OpenChecksAll {
            checked = layout.files.iter().map(|f| f.number).collect();
        }
        for file in checked {
            parts.check(store.files.get_mut(), file)?;
        }
        for &root in &layout.tables {
            let sums = parts.root_sums(store.files.get_mut(), root)?;
            parts.list.push(Run::new(root, sums, None));
        }
        // The open began format 1's flush of a frozen log; this layout's maintenance runs it.
        if store.state.frozen.is_some() {
            let live = store.live();
            let head = crate::log::head(store.files.get_mut(), live, false)?;
            let head = head.ok_or_else(|| damage("missing live log"))?;
            parts.frozen_last = Some(head.first - 1);
        }
        // Format 1's view: no run, so the logs begin at the first commit. Its open asks the
        // host to remove every file its manifest does not name; the layout's run files stay.
        store.state.first = 1;
        let named = |n: &FileNumber| layout.files.iter().any(|f| f.number == *n);
        store.requests.finished.retain(|n| !named(n));
        store.rewrite = None;
        store.requests.needed = crate::maintenance::upcoming(store.ahead);
        store.requests.needed.truncate(1);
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
        self.parts
            .as_ref()
            .map_or_else(Counts::default, |p| p.counts.get())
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

    pub fn backpressure_count(&self) -> u64 {
        self.store.backpressure_count()
    }

    fn owes(&self, parts: &Parts) -> bool {
        let s = &self.store;
        s.state.frozen.is_some()
            || s.freeze_due()
            || (s.pressed && s.log.end > UNIT)
            || !s.requests.finished.is_empty()
            || parts.merge_job(&s.options).is_some()
            || parts.lacking().is_some()
            || parts.cleaning_owed()
    }

    /// One worker slice with a freeze owed below the usual bound.
    pub fn maintain_flushing_log(&mut self) -> Result<bool, Refusal> {
        if self.parts.is_none() {
            return self.store.maintain_flushing_log();
        }
        let more = self.slice(true)?;
        Ok(more || self.store.log.end > UNIT)
    }

    /// One call's work: forget files the host removed, then a freeze where one is owed and
    /// no log is frozen, then a stream's spare where one is missing, then the flush of a
    /// frozen log, then a merge between levels, then cleaning. A freeze appends no part, so
    /// it goes before the spare and keeps the time it falls due.
    fn slice(&mut self, force: bool) -> Result<bool, Refusal> {
        let parts = self.parts.as_mut().expect("a layout");
        let s = &mut self.store;
        let present = s.files.get_mut().present();
        s.requests.finished.retain(|n| present.contains(n));
        let frozen = s.state.frozen.is_some();
        if !frozen && (force || s.freeze_due() || s.pressed) && s.log.end > UNIT {
            let last = s.log.number;
            let done = write::freeze(s)?;
            if done {
                parts.frozen_last = Some(last);
            }
            // A freeze not yet made waits on the log it asked the host for.
            return Ok(true);
        }
        if let Some(stream) = parts.lacking() {
            return parts.make_spare(s, stream).map(|()| true);
        }
        if s.state.frozen.is_some() {
            let job = parts.flush_job(&s.options);
            let job = job.or_else(|| parts.merge_job(&s.options)).expect("a job");
            return parts.run_job(s, job).map(|()| true);
        }
        if let Some(job) = parts.merge_job(&s.options) {
            return parts.run_job(s, job).map(|()| true);
        }
        if parts.cleaning_owed() {
            return parts.clean(s).map(|()| true);
        }
        s.pressed = false;
        Ok(!s.requests.finished.is_empty())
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
        if self.parts.is_none() {
            return self.store.get_many(keys);
        }
        keys.iter().map(|key| self.get(key)).collect()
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
    /// Checks run file `file` before its first use in the session: its header's sum, and
    /// the store's identity and its own against the root's (LLP 1172.026.004.002.001 §5).
    /// A file this session made is not read.
    pub(crate) fn check(&self, files: &mut impl FileLayer, file: u32) -> Result<(), Refusal> {
        if self.checked.borrow().contains(&file) {
            return Ok(());
        }
        let named = self.files.get(&file);
        let named = named.ok_or_else(|| damage("a table names a run file the root does not"))?;
        let mut header = [0; super::RUN_HEADER];
        files.read(file, 0, &mut header).map_err(file_error)?;
        #[allow(unused_mut)]
        let (mut store, mut id) = (self.store, named.id);
        #[cfg(any(test, feature = "observe"))]
        if self.seed == Seed::SumOnly {
            store = u128::from_le_bytes(header[36..52].try_into().expect("16 bytes"));
            id = u64::from_le_bytes(header[52..60].try_into().expect("8 bytes"));
        }
        super::run_file(&header, store, id)?;
        self.checked.borrow_mut().insert(file);
        Ok(())
    }
}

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
}

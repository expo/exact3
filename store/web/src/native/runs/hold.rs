//! One job holds appends past published ends (LLP 1172.026.004.002.003 §9, C6).
//!
//! A job decides what it appends as it did when it published at once: a flush whole, and a
//! merge, a cleaning or a relocation in slices of 3 MiB, each stopping at a part's end, so
//! every publication writes what it wrote before and no more. Its writes are held in
//! memory, and the worker appends them over the calls that follow: at most 512 KiB a call,
//! ending at the end of a part or page, a value cut where the call's bytes end. The call
//! after the last append syncs the files the job appended to; the next writes the root and
//! hands back the files it retires. A pointer is so published only once its value is whole.
//!
//! The layout the job made is kept aside until its root is written, and every read, every
//! admission and every other step meanwhile sees the newest root's. No other job starts
//! while one holds appends, and nothing is staged: a flush that falls due waits for the
//! holder's root. A freeze, which appends to no run file, still runs. A call refused before
//! its first visible write discards the holder: its layout is dropped, every file it
//! appended to that a root names is sealed with its tail dead at its physical length and
//! synced before the next root names it, a staged spare it first used goes back to the
//! host for removal, and the next job begins from the newest root. A session that ends while a job
//! holds leaves the same tails.
use super::list::Tree;
use super::relocate::Relocating;
use super::slice::Merging;
use super::spare::Stream;
use super::{Layout, Parts, Run, RunFile, RunFiles};
use crate::format::file_error;
use crate::maintenance::Job;
use crate::{advance, manifest, Manifest, WebStore};
use exact_store_api::Refusal;
use exact_store_files::{FileInventory, FileLayer};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

/// The most one call appends before it ends at a part's end; a value is cut here.
pub(crate) const SLICE: u64 = 512 << 10;

/// A write a job made that no call has appended yet: its file, offset and bytes, and
/// whether it is a value, which a call may cut.
pub(crate) struct Write {
    file: u32,
    at: u64,
    bytes: Vec<u8>,
    value: bool,
}

/// The writes jobs hold, in the order they made them.
pub(crate) type Writes = Rc<RefCell<VecDeque<Write>>>;

/// Holds `bytes` at `at` of `file` for the calls that append them.
pub(crate) fn hold(writes: &Writes, file: u32, at: u64, bytes: &[u8], value: bool) {
    let bytes = bytes.to_vec();
    (writes.borrow_mut()).push_back(Write {
        file,
        at,
        bytes,
        value,
    });
}

/// What a job's publication does once its appends are made: the files it syncs before its
/// root, those a seed syncs after it, the layout its root names, the run files it retires
/// and whether it ends a flush.
pub(crate) struct Publication {
    pub(crate) synced: Vec<u32>,
    pub(crate) late: Vec<u32>,
    pub(crate) layout: Layout,
    pub(crate) dead: Vec<u32>,
    pub(crate) job: Job,
}

/// The layout a publication changes, kept aside while a job holds appends.
pub(crate) struct State {
    list: Vec<Run>,
    files: BTreeMap<u32, RunFile>,
    lengths: BTreeMap<u32, u64>,
    streams: [Stream; 4],
    listed: Tree,
    list_bytes: BTreeMap<u32, u64>,
    cleaning: Option<(u32, u64)>,
    stalled: bool,
    relocating: Option<Relocating>,
    values_stalled: bool,
    marked: BTreeSet<u32>,
    commit: u64,
    merging: Option<Merging>,
}

/// The step a holder takes next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "observe", derive(Ord, PartialOrd))]
pub enum Step {
    Append,
    Sync,
    Root,
}

/// The job that holds appends: the layout its root names, what its publication does, its
/// next step, its kind as the counts index calls, the end of what it appended to each
/// file, and the calls that appended.
pub(crate) struct Holder {
    state: State,
    publication: Publication,
    step: Step,
    kind: u64,
    written: BTreeMap<u32, u64>,
    calls: u64,
}

impl Run {
    fn copy(&self) -> Self {
        Self {
            held: RefCell::new(self.held.borrow().clone()),
            root: self.root,
            sums: self.sums,
            adjacent: std::cell::Cell::new(self.adjacent.get()),
        }
    }
}

impl Parts {
    fn state(&self) -> State {
        State {
            list: self.list.iter().map(Run::copy).collect(),
            files: self.files.clone(),
            lengths: self.lengths.borrow().clone(),
            streams: self.streams,
            listed: self.listed.clone(),
            list_bytes: self.list_bytes.clone(),
            cleaning: self.cleaning,
            stalled: self.stalled,
            relocating: self.relocating,
            values_stalled: self.values_stalled,
            marked: self.marked.clone(),
            commit: self.commit,
            merging: self.merging.clone(),
        }
    }

    /// Puts `state` in place and answers the one it replaces.
    fn swap(&mut self, state: State) -> State {
        State {
            list: std::mem::replace(&mut self.list, state.list),
            files: std::mem::replace(&mut self.files, state.files),
            lengths: self.lengths.replace(state.lengths),
            streams: std::mem::replace(&mut self.streams, state.streams),
            listed: std::mem::replace(&mut self.listed, state.listed),
            list_bytes: std::mem::replace(&mut self.list_bytes, state.list_bytes),
            cleaning: std::mem::replace(&mut self.cleaning, state.cleaning),
            stalled: std::mem::replace(&mut self.stalled, state.stalled),
            relocating: std::mem::replace(&mut self.relocating, state.relocating),
            values_stalled: std::mem::replace(&mut self.values_stalled, state.values_stalled),
            marked: std::mem::replace(&mut self.marked, state.marked),
            commit: std::mem::replace(&mut self.commit, state.commit),
            merging: std::mem::replace(&mut self.merging, state.merging),
        }
    }

    /// Runs the job `work` of `kind`; where it publishes, it becomes the holder and the
    /// layout returns to the newest root's, and its first appends are made in this call.
    pub(crate) fn begin<F: FileLayer + FileInventory + RunFiles>(
        &mut self,
        s: &mut WebStore<F>,
        kind: u64,
        work: impl FnOnce(&mut Self, &mut WebStore<F>) -> Result<(), Refusal>,
    ) -> Result<(), Refusal> {
        #[cfg(feature = "observe")]
        {
            self.maintenance = super::Maintenance::Prepare(super::Job::from_kind(kind));
        }
        let before = self.state();
        if let Err(error) = work(self, s) {
            self.swap(before);
            self.writes.borrow_mut().clear();
            self.prepared = None;
            return Err(error);
        }
        let Some(publication) = self.prepared.take() else {
            debug_assert!(
                self.writes.borrow().is_empty(),
                "a job appended and did not publish"
            );
            return Ok(());
        };
        let state = self.swap(before);
        self.holder = Some(Holder {
            state,
            publication,
            step: Step::Append,
            kind,
            written: BTreeMap::new(),
            calls: 0,
        });
        self.count_holder(kind, 1);
        // Seeded: the job appends, syncs and publishes in this call.
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::WholeCall
            || (self.seed == super::Seed::RelocationInOneCall && kind == 4)
        {
            while self.holder.is_some() {
                self.step(s)?;
            }
            return Ok(());
        }
        self.step(s)
    }

    /// The holder's next step: up to 512 KiB of its appends; then the syncs of the files
    /// it appended to; then its root. A step with nothing to do gives way to the next.
    pub(crate) fn step<F: FileLayer + FileInventory + RunFiles>(
        &mut self,
        s: &mut WebStore<F>,
    ) -> Result<(), Refusal> {
        let result = self.advance(s);
        if result.is_err() && self.holder.is_some() {
            #[cfg(any(test, feature = "observe"))]
            if self.seed == super::Seed::KeptAfterFull {
                return result;
            }
            let unnamed = self.discard();
            s.requests.finished.extend(unnamed);
        }
        result
    }

    fn advance<F: FileLayer + FileInventory + RunFiles>(
        &mut self,
        s: &mut WebStore<F>,
    ) -> Result<(), Refusal> {
        let files = s.files.get_mut();
        let step = self.holder.as_ref().expect("a holder").step;
        if step == Step::Append {
            #[cfg(feature = "observe")]
            self.observe_step(Step::Append);
            let wrote = self.append(files)?;
            s.written.1 += wrote;
            self.holder.as_mut().expect("a holder").calls += 1;
            self.count_step(0);
            // Appended bytes past a published end are dead until the root names them.
            #[cfg(any(test, feature = "observe"))]
            self.count_files();
            if !self.writes.borrow().is_empty() {
                return Ok(());
            }
            self.holder.as_mut().expect("a holder").step = Step::Sync;
            if wrote > 0 {
                return Ok(());
            }
        }
        #[cfg(feature = "observe")]
        self.observe_step(Step::Sync);
        let holder = self.holder.as_mut().expect("a holder");
        if holder.step == Step::Sync {
            holder.step = Step::Root;
            for &file in &holder.publication.synced {
                crate::write_span!(Sync, 0, files.flush(file)).map_err(file_error)?;
            }
            if !holder.publication.synced.is_empty() {
                self.count_step(1);
                return Ok(());
            }
        }
        #[cfg(feature = "observe")]
        self.observe_step(Step::Root);
        let holder = self.holder.take().expect("a holder");
        self.swap(holder.state);
        self.count_holder(holder.kind, 0);
        self.count_step(2);
        #[cfg(any(test, feature = "observe"))]
        {
            let mut counts = self.counts.get();
            let span = &mut counts.spans[holder.kind as usize - 1];
            *span = (*span).max(holder.calls);
            self.counts.set(counts);
        }
        self.root(s, holder.publication)
    }

    #[cfg(feature = "observe")]
    fn observe_step(&mut self, step: Step) {
        let kind = self.holder.as_ref().expect("a holder").kind;
        self.maintenance = super::Maintenance::Job(super::Job::from_kind(kind), step);
    }

    /// Appends the held writes in order until 512 KiB are appended, ending at a write's
    /// end; a value is cut where the bytes end. Answers the bytes appended.
    fn append(&mut self, files: &mut impl FileLayer) -> Result<u64, Refusal> {
        let slice = self.slice_bytes();
        let mut wrote = 0;
        loop {
            let mut writes = self.writes.borrow_mut();
            let Some(write) = writes.front_mut() else {
                break;
            };
            if wrote >= slice {
                break;
            }
            let length = write.bytes.len() as u64;
            let take = match write.value {
                true => length.min(slice - wrote),
                false => length,
            };
            let bytes = &write.bytes[..take as usize];
            crate::write_span!(Write, take, files.write(write.file, write.at, bytes))
                .map_err(file_error)?;
            let (file, end) = (write.file, write.at + take);
            // Seeded: a value cut at a call's end is published without its rest.
            #[cfg(any(test, feature = "observe"))]
            let take = match self.seed == super::Seed::PublishBeforeWhole && take < length {
                true => length,
                false => take,
            };
            if take == length {
                writes.pop_front();
            } else {
                write.at = end;
                write.bytes.drain(..take as usize);
            }
            drop(writes);
            wrote += take;
            let holder = self.holder.as_mut().expect("a holder");
            let known = holder.written.entry(file).or_default();
            *known = (*known).max(end);
            let mut lengths = self.lengths.borrow_mut();
            let length = lengths.entry(file).or_default();
            *length = (*length).max(end);
        }
        Ok(wrote)
    }

    /// Drops the holder: its layout and the writes not yet appended. Every file it
    /// appended to is sealed, its tail past its published end dead at its physical length.
    fn discard(&mut self) -> Vec<u32> {
        let Some(holder) = self.holder.take() else {
            return Vec::new();
        };
        self.writes.borrow_mut().clear();
        let mut unnamed = Vec::new();
        for &file in holder.written.keys() {
            // A staged spare it first used leaves its stream and goes back to the host as a
            // file no root names: a failed sync may have dropped its header with its appends,
            // and no later write would put the header back.
            let staged = |s: &Stream| s.spares().contains(&Some(file));
            let staged = self.streams.iter().any(staged);
            // Seeded: the spare stays staged for the next job.
            #[cfg(any(test, feature = "observe"))]
            if staged && self.seed == super::Seed::SpareKeptAtDiscard {
                continue;
            }
            if staged {
                for stream in &mut self.streams {
                    let _ = stream.take(file);
                }
                self.lengths.get_mut().remove(&file);
                unnamed.push(file);
                continue;
            }
            self.unsynced.insert(file);
            for stream in &mut self.streams {
                if stream.open == Some(file) {
                    stream.open = None;
                }
            }
        }
        self.count_holder(holder.kind, 0);
        #[cfg(any(test, feature = "observe"))]
        {
            let mut counts = self.counts.get();
            counts.discarded += 1;
            self.counts.set(counts);
        }
        #[cfg(any(test, feature = "observe"))]
        self.count_files();
        unnamed
    }

    /// Appends and syncs every held write, then the root: a publication in the call that
    /// made it, as a spare's is.
    pub(crate) fn publish_now<F: FileLayer + FileInventory + RunFiles>(
        &mut self,
        s: &mut WebStore<F>,
    ) -> Result<(), Refusal> {
        let publication = self.prepared.take().expect("a publication");
        let files = s.files.get_mut();
        let writes: Vec<Write> = self.writes.borrow_mut().drain(..).collect();
        for w in writes {
            crate::write_span!(Write, w.bytes.len(), files.write(w.file, w.at, &w.bytes))
                .map_err(file_error)?;
        }
        for &file in &publication.synced {
            crate::write_span!(Sync, 0, files.flush(file)).map_err(file_error)?;
        }
        self.root(s, publication)
    }

    /// Writes the root naming `p`'s layout over the manifest last written, and hands back
    /// the files it retires, the frozen log among them where it ends a flush.
    fn root<F: FileLayer + FileInventory + RunFiles>(
        &mut self,
        s: &mut WebStore<F>,
        p: Publication,
    ) -> Result<(), Refusal> {
        let files = s.files.get_mut();
        // A discarded holder's files hold unsynced tails; a root names them synced.
        // Seeded: they are named unsynced.
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::UnsyncedTails {
            self.unsynced.clear();
        }
        for &file in &self.unsynced {
            crate::write_span!(Sync, 0, files.flush(file)).map_err(file_error)?;
        }
        self.unsynced.clear();
        let (state, retired) = if p.job.frozen {
            self.frozen_last = None;
            let state = Manifest {
                frozen: None,
                ..advance(s.state, s.state.epoch, s.state.log)?
            };
            (state, s.state.frozen)
        } else {
            (advance(s.state, s.state.epoch, s.state.log)?, None)
        };
        let slot = 1 - s.slot;
        manifest::write(files, slot, state)?;
        files.publish_layout(&p.layout, slot).map_err(file_error)?;
        for &file in &p.late {
            files.flush(file).map_err(file_error)?;
        }
        s.state = state;
        s.slot = slot;
        s.written.1 += super::super::parts::table::PAGE as u64;
        if p.job.frozen {
            s.frozen = Default::default();
            (s.frozen_extent, s.frozen_records) = (0, 0);
        }
        // A retired file frees space a refused staging may now find.
        self.unstaged &= retired.is_none() && p.dead.is_empty();
        s.requests
            .finished
            .extend(retired.into_iter().chain(p.dead));
        #[cfg(any(test, feature = "observe"))]
        self.count_files();
        Ok(())
    }

    /// Whether a held write covers `out.len()` bytes at `at` of `file`, and if so its
    /// bytes: a job reads back a table page it wrote that the page cache let go.
    pub(crate) fn read_held(&self, file: u32, at: u64, out: &mut [u8]) -> bool {
        let writes = self.writes.borrow();
        let end = at + out.len() as u64;
        let covering = writes
            .iter()
            .find(|w| w.file == file && w.at <= at && end <= w.at + w.bytes.len() as u64);
        if let Some(w) = covering {
            let from = (at - w.at) as usize;
            out.copy_from_slice(&w.bytes[from..from + out.len()]);
        }
        covering.is_some()
    }

    /// The most one call appends: 512 KiB, or a check's own size.
    fn slice_bytes(&self) -> u64 {
        #[cfg(any(test, feature = "observe"))]
        if self.call != 0 {
            return self.call;
        }
        SLICE
    }

    /// Whether the layout a holder keeps aside lists run file `n`.
    #[cfg(any(test, feature = "observe"))]
    pub(crate) fn held_file(&self, n: u32) -> bool {
        let held = self.holder.as_ref();
        held.is_some_and(|h| h.state.files.contains_key(&n))
    }

    /// Whether a job holds appends.
    pub(crate) fn holding(&self) -> bool {
        self.holder.is_some()
    }

    #[inline]
    fn count_holder(&self, _kind: u64, _holders: u64) {
        #[cfg(any(test, feature = "observe"))]
        {
            let mut counts = self.counts.get();
            counts.holding = _kind;
            counts.holders = counts.holders.max(_holders);
            counts.holds = _holders;
            self.counts.set(counts);
        }
    }

    #[inline]
    fn count_step(&self, _step: usize) {
        #[cfg(any(test, feature = "observe"))]
        {
            let mut counts = self.counts.get();
            counts.steps[_step] += 1;
            self.counts.set(counts);
        }
    }

    /// Seeded: a flush begins while another job holds appends, and publishes in its call.
    #[cfg(any(test, feature = "observe"))]
    pub(crate) fn second_holder<F: FileLayer + FileInventory + RunFiles>(
        &mut self,
        s: &mut WebStore<F>,
        job: Job,
    ) -> Result<(), Refusal> {
        let mut counts = self.counts.get();
        counts.holders = counts.holders.max(2);
        self.counts.set(counts);
        let pending: Vec<Write> = self.writes.borrow_mut().drain(..).collect();
        self.run_job(s, job)?;
        let result = self.publish_now(s);
        self.writes.borrow_mut().extend(pending);
        result
    }
}

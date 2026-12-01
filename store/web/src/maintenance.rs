#[cfg(test)]
use super::checks::Defect;
use super::format::{boundary, damage, file_error, header, Wide, ENTRY_HEADER, UNIT};
use super::manifest::FORMAT_RUNS;
#[cfg(feature = "observe")]
use super::observe::write::{self as meter, Cause};
use super::run::{self, BlockBuilder, Cursor, Path, Run, Tree};
use super::{advance, log, publish, required_writer, Rows, WebStore};
use exact_store_api::{Bound, Refusal};
use exact_store_files::{FileInventory, FileLayer, FileNumber};
use std::cmp::Ordering;
use std::ops::Bound::{Excluded, Unbounded};

const RUN_FLUSH_BYTES: usize = 1 << 20;

enum Stage {
    Rows,
    Index,
    Ready { checksum: u32 },
}

/// What a job takes: the frozen memtable or not, and the runs from `from` up to `to` in
/// the list. Its one output takes their place. With the frozen memtable the stretch
/// begins at the newest run, and without it the stretch is two runs or more.
#[derive(Clone, Copy)]
pub(crate) struct Job {
    pub(crate) frozen: bool,
    pub(crate) from: usize,
    pub(crate) to: usize,
}

impl Job {
    /// The frozen memtable and every run of a list of `runs`.
    pub(crate) fn all(runs: usize) -> Self {
        Self {
            frozen: true,
            from: 0,
            to: runs,
        }
    }
}

pub(crate) struct Rewrite {
    pub(crate) file: FileNumber,
    pub(crate) offset: u64,
    pub(crate) job: Job,
    /// What the output may take beyond the standing reservation: nothing for a job of
    /// every run, which that reservation holds, and the bound of any other output.
    pub(crate) reserve: u64,
    /// The deletes the writer met with a run behind its output, those of them it did
    /// not write, and the runs it asked.
    #[cfg(test)]
    pub(crate) spared: [u64; 3],
    last: u64,
    rows: u64,
    deletes: u64,
    /// The deletes the output's last entries are, and the most that followed one another.
    stretch: u64,
    adjacent: u64,
    max_key: usize,
    flushed: u64,
    stage: Stage,
    after: Vec<u8>,
    /// Whether the key after `after` is known to be written: one asked, or a put, whose
    /// block was full and is on its way out. A delete is asked once.
    kept: bool,
    pub(crate) cursors: [Cursor; FORMAT_RUNS],
    /// The checksum's sixteen tables, 16 KiB built when the job begins and dropped with
    /// it: the job checks each block it reads and writes sixteen bytes a step.
    wide: Option<std::rc::Rc<Wide>>,
    block: BlockBuilder,
    tree: Tree,
    pending: Vec<u8>,
    written: usize,
    /// What a slice puts in the file, gathered for its one write: a slice at most, kept
    /// for the job.
    out: Vec<u8>,
}

impl Rewrite {
    /// `wide` is whether the job takes its blocks, and the pages of the index, through
    /// the sixteen tables.
    pub(crate) fn new(file: FileNumber, last: u64, job: Job, wide: [bool; 2], most: usize) -> Self {
        let [wide, pages] = wide;
        let wide = wide.then(|| std::rc::Rc::new(Wide::new()));
        let pages = wide.clone().filter(|_| pages);
        let mut tree = Tree::default();
        tree.wide = pages.clone();
        let tables = [wide.clone(), pages];
        Self {
            file,
            job,
            reserve: 0,
            #[cfg(test)]
            spared: [0; 3],
            last,
            rows: 0,
            deletes: 0,
            stretch: 0,
            adjacent: 0,
            max_key: 0,
            flushed: 0,
            offset: 0,
            stage: Stage::Rows,
            after: Vec::new(),
            kept: false,
            cursors: std::array::from_fn(|_| Cursor::new(false, false, tables.clone(), most)),
            wide,
            block: BlockBuilder::default(),
            tree,
            pending: header(3),
            written: 0,
            out: Vec::new(),
        }
    }

    fn queue_block(&mut self) -> Result<(), Refusal> {
        let wide = self.wide.as_deref();
        self.pending = std::mem::take(&mut self.block).finish(self.offset, &mut self.tree, wide)?;
        Ok(())
    }

    /// One slice of the output, from `runs` and `frozen`. `behind` are the listed runs
    /// older than the output, newest first.
    fn slice(
        &mut self,
        files: &mut impl FileLayer,
        (runs, behind): (&[Run], &[Run]),
        frozen: &Rows,
        budget: usize,
        #[cfg(test)] defect: super::checks::Defect,
    ) -> Result<(), Refusal> {
        #[cfg(test)]
        let _part = crate::checks::span(crate::checks::Part::Merge);
        #[cfg(test)]
        let budget = if defect == super::checks::Defect::OversizeSlice {
            budget.saturating_mul(4)
        } else {
            budget
        };
        #[cfg(test)]
        if defect == super::checks::Defect::SkipResumedRow
            && self.written > 0
            && self.written < self.pending.len()
        {
            self.cursors[0].advance();
        }
        let flush_bytes = RUN_FLUSH_BYTES;
        #[cfg(test)]
        let flush_bytes = if defect == super::checks::Defect::FlushRunAtEnd {
            usize::MAX
        } else {
            flush_bytes
        };
        let mut output = budget.min(flush_bytes - (self.offset - self.flushed) as usize);
        let mut input = budget;
        self.out.clear();
        self.out.reserve(output);
        let after = self.after.clone();
        let mut edits = frozen
            .range(Excluded(after.as_slice()), Unbounded)
            .peekable();
        let mut paths: [Path; FORMAT_RUNS] = Default::default();
        while output > 0 {
            #[cfg(test)]
            if defect == super::checks::Defect::LevelInOneCall && matches!(self.stage, Stage::Index)
            {
                output = usize::MAX / 2;
            }
            if self.written < self.pending.len() {
                let left = &self.pending[self.written..];
                let count = output.min(left.len());
                let next = self.offset.checked_add(count as u64).ok_or(Refusal::Full)?;
                self.out.extend_from_slice(&left[..count]);
                self.offset = next;
                self.written += count;
                output = output.saturating_sub(count);
                continue;
            }
            self.pending.clear();
            self.written = 0;
            match self.stage {
                Stage::Rows => {
                    if input == 0 {
                        break;
                    }
                    for (cursor, run) in self.cursors.iter_mut().zip(runs) {
                        if cursor.lacks() {
                            cursor.load(
                                run,
                                files,
                                (Bound::Unbounded, Bound::Unbounded),
                                #[cfg(test)]
                                defect,
                            )?;
                        }
                    }
                    #[cfg(test)]
                    let compare = crate::checks::span(crate::checks::Part::Compare);
                    // The least key of the inputs in one pass, and the inputs that hold
                    // it: bit 0 is the frozen memtable, then the runs, newest first.
                    let frozen = edits.peek().copied();
                    let mut least = frozen.map(|(key, _)| key);
                    let mut same = u32::from(frozen.is_some());
                    for (at, cursor) in self.cursors.iter().enumerate().take(runs.len()) {
                        let Some((key, _)) = cursor.entry() else {
                            continue;
                        };
                        match least.map_or(Ordering::Less, |least| run::order(key, least)) {
                            Ordering::Less => (least, same) = (Some(key), 2 << at),
                            Ordering::Equal => same |= 2 << at,
                            Ordering::Greater => {}
                        }
                        #[cfg(test)]
                        if defect == Defect::ComparesEachPass {
                            (0..2).for_each(|_| _ = run::order(key, least.unwrap_or(key)));
                        }
                    }
                    let Some(key) = least else {
                        if !self.block.bytes.is_empty() {
                            self.queue_block()?;
                        }
                        self.stage = Stage::Index;
                        continue;
                    };
                    // The newest input that holds the key decides: the frozen memtable,
                    // then the runs newest first. `dead` is what the others hold for it.
                    let frozen = frozen.filter(|_| same & 1 != 0);
                    let holds = |(at, _): &(usize, &Cursor)| same >> (at + 1) & 1 != 0;
                    let mut old = (self.cursors.iter().enumerate().take(runs.len()))
                        .filter(holds)
                        .filter_map(|(_, cursor)| cursor.entry());
                    let older = old.next();
                    let (value, mut dead) = match frozen {
                        Some((_, value)) => (
                            value,
                            older.map_or(0, |(_, value)| value.map_or(0, <[u8]>::len)),
                        ),
                        None => (older.and_then(|(_, value)| value), 0),
                    };
                    dead += old
                        .map(|(_, value)| value.map_or(0, <[u8]>::len))
                        .sum::<usize>();
                    #[cfg(test)]
                    drop(compare);
                    #[cfg(test)]
                    let value = match (defect, frozen, older) {
                        (super::checks::Defect::KeepDeleted, Some((_, None)), Some((_, old))) => {
                            old
                        }
                        (super::checks::Defect::DropFrozen, Some((_, Some(_))), None) => None,
                        _ => value,
                    };
                    // A delete hides an older put. It is written only where a run older
                    // than the output may hold its key, by that run's filter, which is
                    // never no for a key the run holds: where none may, it hides nothing.
                    // A page an ask reads is input of the slice, at the most a page holds,
                    // so the asks of a slice read a page for each `BLOCK_BYTES` of its
                    // budget and no more than one key's beyond that.
                    let mut kept = std::mem::take(&mut self.kept) || value.is_some();
                    for (run, path) in behind.iter().zip(&mut paths) {
                        if kept {
                            break;
                        }
                        #[cfg(test)]
                        let _asks = crate::checks::span(crate::checks::Part::Asks);
                        #[cfg(test)]
                        (self.spared[2] += 1);
                        let held = run.fetched.get();
                        kept = run.may_hold(
                            files,
                            path,
                            key,
                            #[cfg(test)]
                            defect,
                        )?;
                        let read = (run.fetched.get() - held) as usize * run::BLOCK_BYTES;
                        #[cfg(test)]
                        let read = [read, 0][usize::from(defect == Defect::AsksUncharged)];
                        input = input.saturating_sub(read);
                    }
                    #[cfg(test)]
                    let kept = match defect {
                        super::checks::Defect::DropFrozen => value.is_some() || frozen.is_none(),
                        super::checks::Defect::MergeDropsDelete => value.is_some(),
                        super::checks::Defect::DeletesKeptToOldest => {
                            value.is_some() || !behind.is_empty()
                        }
                        _ => kept,
                    };
                    if kept {
                        if !self.block.fits(key, value) {
                            self.kept = true;
                            #[cfg(test)]
                            (self.kept = defect != Defect::AsksAtEachFit);
                            self.queue_block()?;
                            continue;
                        }
                        // A key a run held was summed for its filter when it was read.
                        let first = (same >> 1).trailing_zeros() as usize;
                        let hash = self.cursors.get(first).and_then(Cursor::hash);
                        #[cfg(test)]
                        let hash = hash.filter(|_| defect != Defect::HashesAtEachWrite);
                        self.block.push(key, value, hash, self.wide.as_deref());
                        #[cfg(feature = "observe")]
                        if let Some(value) = value {
                            meter::row(key, value);
                        }
                        self.max_key = self.max_key.max(key.len());
                        self.rows = self.rows.checked_add(1).ok_or(Refusal::Full)?;
                        self.deletes += u64::from(value.is_none());
                        self.stretch = value.map_or(self.stretch + 1, |_| 0);
                        self.adjacent = self.adjacent.max(self.stretch);
                    }
                    #[cfg(test)]
                    if value.is_none() && !behind.is_empty() {
                        self.spared[0] += 1;
                        self.spared[1] += u64::from(!kept);
                    }
                    let charge = ENTRY_HEADER + key.len() + value.map_or(0, <[u8]>::len) + dead;
                    input = input.saturating_sub(charge);
                    self.after.clear();
                    self.after.extend(key);
                    for (at, cursor) in self.cursors.iter_mut().enumerate().take(runs.len()) {
                        if same >> (at + 1) & 1 != 0 {
                            cursor.advance();
                        }
                    }
                    if frozen.is_some() {
                        edits.next();
                    }
                }
                // The leaf level, then a page of a level above for each turn of the loop,
                // so a level is written within the budget as the blocks are.
                Stage::Index => match self.tree.page(self.offset) {
                    Some(page) => self.pending = page,
                    None => {
                        let (footer, checksum) = self
                            .tree
                            .footer(
                                self.offset,
                                (self.rows, self.deletes),
                                self.max_key,
                                self.last,
                            )
                            .ok_or(Refusal::Full)?;
                        self.stage = Stage::Ready { checksum };
                        self.pending = footer;
                    }
                },
                Stage::Ready { .. } => break,
            }
        }
        // The slice's bytes follow one another in the file, so they are one write.
        let mut at = self.offset - self.out.len() as u64;
        let pieces = self.out.len().max(1);
        #[cfg(test)]
        let pieces = [pieces, run::BLOCK_BYTES][usize::from(defect == Defect::WritesByBlock)];
        for piece in self.out.chunks(pieces) {
            crate::write_span!(Write, piece.len(), files.write(self.file, at, piece))
                .map_err(file_error)?;
            at += piece.len() as u64;
        }
        if self.offset - self.flushed == flush_bytes as u64 && self.ready().is_none() {
            crate::write_span!(Sync, 0, files.flush(self.file)).map_err(file_error)?;
            self.flushed = self.offset;
        }
        Ok(())
    }

    pub(crate) fn ready(&self) -> Option<run::File> {
        match self.stage {
            Stage::Ready { checksum } if self.written == self.pending.len() => Some(run::File {
                number: self.file,
                length: self.offset,
                checksum,
            }),
            _ => None,
        }
    }
}

/// The runs of the newest level that one merge joins, once the leading runs are so many.
const JOIN: usize = 3;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Slice {
    Idle,
    More,
    Waiting,
    /// The allowance does not hold the rewrite that is owed.
    Full,
}

impl<F: FileLayer + FileInventory, L> WebStore<F, L> {
    pub(crate) fn owes_work(&self) -> bool {
        #[cfg(test)]
        if self.plan.is_some() {
            return true;
        }
        self.rewrite.is_some()
            || self.merge.is_some()
            || self.retired.is_some()
            || self.freeze_due()
            || (self.pressed && (self.log.end > UNIT || self.runs.len() > 1))
            || self.merge_job().is_some()
    }

    /// Whether the live log has passed its bound in records, entries or extent. The bound
    /// is the same at any store size, so an open replays no more in a large store.
    pub(crate) fn freeze_due(&self) -> bool {
        let options = &self.options;
        let extent = self.log.end.saturating_sub(UNIT);
        let (records, most) = (self.log.record_bytes, options.freeze_extent);
        #[cfg(test)]
        let (records, most) = match self.defect {
            super::checks::Defect::PaddedTrigger => (extent, most),
            super::checks::Defect::LateExtentRewrite => (records, options.backpressure_bytes),
            super::checks::Defect::RewriteTooSoon => return extent > 0,
            super::checks::Defect::FreezeByRun => {
                let runs = self.runs.iter().map(|run| run.file.length).sum::<u64>();
                return records > options.freeze_bytes.max(runs / 8) || extent > most;
            }
            _ => (records, most),
        };
        records > options.freeze_bytes
            || self.rows.entries > options.freeze_entries
            || extent > most
    }

    pub(crate) fn uncompacted(&self) -> u64 {
        self.log
            .end
            .saturating_sub(UNIT)
            .saturating_add(self.frozen_extent.saturating_sub(UNIT))
    }

    /// What an open would replay now: both logs' bytes of records and their entries.
    pub(crate) fn replay(&self) -> (u64, u64) {
        let bytes = self.log.record_bytes + self.frozen_records;
        (bytes, self.rows.entries + self.frozen.entries)
    }

    /// Whether a record of these bytes and entries would leave an open more than the
    /// bound to replay. A record alone in the logs is admitted, whatever its size.
    pub(crate) fn replay_over(&self, (bytes, entries): (u64, u64)) -> bool {
        #[cfg(test)]
        if self.defect == super::checks::Defect::ReplayByExtent {
            return false;
        }
        let (held, count) = self.replay();
        let options = &self.options;
        held != 0
            && (held + bytes > options.replay_bytes || count + entries > options.replay_entries)
    }

    /// The writer check alone. A maintenance call makes it only before it writes, so a
    /// host makes it here before it serves a file request after one.
    pub fn claim(&mut self) -> Result<(), Refusal> {
        if self.stopped.is_none() {
            self.stopped = self.check_writer().err();
        }
        self.stopped.clone().map_or(Ok(()), Err)
    }

    pub(crate) fn maintenance_step(&mut self, force: bool) -> Result<Slice, Refusal> {
        if let Some(refusal) = &self.stopped {
            return Err(refusal.clone());
        }
        #[cfg(feature = "observe")]
        let _span = meter::span(
            if force {
                Cause::InlineSlice
            } else {
                Cause::Slice
            },
            0,
        );
        let result = self.step(force);
        self.stopped = result.as_ref().err().cloned();
        #[cfg(test)]
        if self.defect == Defect::RefusedSliceGoesOn {
            self.stopped = None;
        }
        result
    }

    /// One call's work, in this order. What a publication retired is handed back first:
    /// it writes nothing and returns room. Then the publication of a merge that is
    /// written, where no flush is in flight: it takes no room and returns its inputs'.
    /// Then the flush, which bounds the log, so it is never behind a merge's slices. Then
    /// a merge between levels: of every run where a commit was refused for room and no
    /// record is left to flush, since that one drops what is dead.
    fn step(&mut self, force: bool) -> Result<Slice, Refusal> {
        if !force && !self.owes_work() {
            self.pressed = false;
            return Ok(Slice::Idle);
        }
        if let Some(finished) = self.retired.take() {
            self.prune_finished(finished.iter().flatten().count())?;
            self.requests
                .finished
                .extend(finished.into_iter().flatten());
            return Ok(if self.owes_work() {
                Slice::More
            } else {
                Slice::Idle
            });
        }
        // A merge that is written is published before a new freeze. A freeze the
        // allowance does not hold would abandon it or be refused for ever.
        let written = |merge: &Rewrite| merge.ready().is_some();
        let written = self.rewrite.is_none() && self.merge.as_ref().is_some_and(written);
        #[cfg(test)]
        let written = written && self.defect != super::checks::Defect::FreezeBeforeWritten;
        if written {
            return self.job_step(false);
        }
        let owed = force || self.owed();
        #[cfg(test)]
        let owed = owed
            && !(self.defect == super::checks::Defect::MergeBlocksFlush && self.merge.is_some());
        if self.rewrite.is_some() {
            return self.job_step(true);
        }
        // The host is asked once, where a freeze or a merge may begin in the call, and
        // both are chosen and admitted on the figure it states now: a merge it no longer
        // holds is not begun, so it does not stand ahead of the freeze that is owed. A
        // call in which neither may begin is routed once and asks nothing.
        let stale = self.routed(owed);
        let asked = stale.0.is_some() || stale.1.is_some();
        if asked {
            self.begins()?;
        }
        let (flush, merge) = if asked { self.routed(owed) } else { stale };
        #[cfg(test)]
        let flush = [flush, stale.0]
            [usize::from(self.defect == super::checks::Defect::RoutesOnStaleFigure)];
        if let Some(job) = flush {
            return self.freeze_step(job);
        }
        if merge.is_some() {
            self.abandon();
        }
        if self.merge.is_none() {
            // A merge between levels that the figure does not hold is not begun, and one
            // of every run waits as a freeze.
            let Some(job) = merge else {
                return Ok(Slice::Idle);
            };
            if let Some(short) = self.short()? {
                return Ok(short);
            }
            if self.ahead.checked_add(2).is_none() {
                return Err(Refusal::Full);
            }
            // A merge freezes nothing: it takes the first file asked for ahead.
            #[cfg(feature = "observe")]
            self.observe_job(job, self.pressed);
            self.begin(self.runs[job.from].last, job);
            return Ok(Slice::More);
        }
        self.job_step(false)
    }

    /// Whether a freeze is owed: the live log is past a bound, or a commit was refused
    /// for room.
    fn owed(&self) -> bool {
        #[cfg(test)]
        if self.plan.is_some_and(|job| job.frozen) {
            return true;
        }
        self.freeze_due() || self.pressed
    }

    /// The jobs a call begins where no flush is in flight, by the list, the logs and the
    /// allowance as last read: the flush, where a freeze is owed and has a place, and
    /// the merge it begins where there is no such flush. A freeze with no place in the
    /// list waits for the merge in flight or for the merge that is due. A commit
    /// refused for room owes a merge of every run, which gives up a merge of fewer.
    fn routed(&self, owed: bool) -> (Option<Job>, Option<Job>) {
        let all = Job {
            frozen: false,
            from: 0,
            to: self.runs.len(),
        };
        let pressed = self.pressed && all.to > 1;
        #[cfg(test)]
        let pressed = pressed && self.defect != Defect::RefusedTakesFewer;
        let waits = self.place().is_none() && self.merge.is_some();
        let flush = (owed && !waits && self.log.end > UNIT).then(|| self.flush_job());
        let merge = match &self.merge {
            Some(merge) if !pressed || merge.reserve == 0 => None,
            _ if pressed => Some(all),
            _ => self.merge_job(),
        };
        (flush.flatten(), merge)
    }

    /// One slice of the flush or of the merge, or its publication once it is written.
    fn job_step(&mut self, flush: bool) -> Result<Slice, Refusal> {
        let (job, none) = (
            if flush {
                &mut self.rewrite
            } else {
                &mut self.merge
            },
            Rows::default(),
        );
        let Some(rewrite) = job else {
            return Ok(Slice::Idle);
        };
        #[cfg(feature = "observe")]
        let _job = meter::job(rewrite.file);
        #[cfg(feature = "observe")]
        let _span = meter::span(Cause::Job, 0);
        let files = self.files.get_mut();
        if let Some(file) = rewrite.ready() {
            self.publish_run(flush, file)?;
            return Ok(Slice::More);
        }
        if rewrite.offset == 0
            && !file_ready(
                files,
                rewrite.file,
                #[cfg(test)]
                self.defect,
            )?
        {
            return Ok(Slice::Waiting);
        }
        // A superseded writer's host may hold this file's number over another file.
        required_writer(
            files,
            self.state,
            #[cfg(test)]
            self.defect,
        )?;
        let before = rewrite.offset;
        // The runs older than the output are those behind its inputs in the list as it
        // is now: a flush's publication moves a merge's place with its inputs', a merge
        // publishes while no flush is in flight, and no run is ever listed behind an
        // older one, so no key enters that set while the job runs.
        let (inputs, older) =
            self.runs[rewrite.job.from..].split_at(rewrite.job.to - rewrite.job.from);
        #[cfg(test)]
        let moved = (self.runs.first()).is_some_and(|run| run.file.number > rewrite.file);
        #[cfg(test)]
        let older = super::checks::asked(self.defect, older, moved);
        rewrite.slice(
            files,
            (inputs, older),
            if flush { &self.frozen } else { &none },
            self.options.slice_bytes,
            #[cfg(test)]
            self.defect,
        )?;
        self.written.1 += rewrite.offset - before;
        #[cfg(test)]
        if self.defect == super::checks::Defect::EarlyReclaim && rewrite.ready().is_some() {
            self.requests.finished.extend(
                (self.state.frozen.into_iter()).chain(self.state.runs().map(|run| run.number)),
            );
        }
        Ok(Slice::More)
    }

    /// Forgets finished files the host has removed: as many probes as the publication
    /// retired files, and at least two.
    fn prune_finished(&mut self, retired: usize) -> Result<(), Refusal> {
        let finished = &mut self.requests.finished;
        let count = finished.len();
        if count == 0 {
            return Ok(());
        }
        let mut absent = [None; FORMAT_RUNS + 1];
        let files = self.files.get_mut();
        let probes = count.min(retired.max(2));
        for (offset, missing) in absent.iter_mut().take(probes).enumerate() {
            let index = (self.finished_cursor + offset) % count;
            if super::space::present_length(files, finished[index])?.is_none() {
                *missing = Some(index);
            }
        }
        super::reads::sort(&mut absent);
        for index in absent.into_iter().flatten().rev() {
            self.quota.forget_removed(finished.swap_remove(index));
        }
        self.finished_cursor = (self.finished_cursor + probes) % finished.len().max(1);
        Ok(())
    }

    /// A run's level, from its length: the newest below the first target, the next
    /// below that target times the ratio, and the oldest above.
    pub(crate) fn level(&self, run: &Run) -> u8 {
        let (length, first) = (run.file.length, self.options.level_bytes);
        let next = first.saturating_mul(self.options.level_ratio.get());
        u8::from(length >= first) + u8::from(length >= next)
    }

    /// The leading runs of the newest level, of the first `free` runs of the list.
    fn small(&self, free: usize) -> usize {
        let small = |run: &&Run| self.level(run) == 0;
        self.runs[..free].iter().take_while(small).count()
    }

    /// The runs a flush takes with it: none where the list has a place for its run, and
    /// in a full list the leading runs of the newest level that no merge holds. `None`
    /// where the list is full and has no such run: the freeze has no place.
    pub(crate) fn place(&self) -> Option<usize> {
        let runs = self.runs.len();
        let held = self.merge.as_ref().map_or(runs, |merge| merge.job.from);
        #[cfg(test)]
        if self.defect == super::checks::Defect::NeverMergesDown {
            return Some(runs.min(1));
        }
        #[cfg(test)]
        if self.defect == super::checks::Defect::FlushIntoNewest {
            let grows =
                held > 0 && (self.level(&self.runs[0]) == 0 || runs == self.options.list_runs);
            return (grows || runs < self.options.list_runs).then_some(usize::from(grows));
        }
        match (runs < self.options.list_runs, self.small(held)) {
            (true, _) => Some(0),
            (false, 0) => None,
            (false, small) => Some(small),
        }
    }

    /// The job the next flush takes, from the list alone, so a flush cut short chooses
    /// again and nothing of the choice is recorded. The frozen memtable becomes a run of
    /// its own on top where the list has a place. In a full list it takes the leading
    /// runs of the newest level that no merge holds with it; where there are none the
    /// freeze waits for a merge, in flight or due, and where the allowance holds no
    /// merge the flush takes every run. A flush that leaves an older run keeps its
    /// deletes, so its output is held beyond the standing reservation: where a commit
    /// was refused for room, or the allowance does not hold that, it takes every run.
    pub(crate) fn flush_job(&self) -> Option<Job> {
        #[cfg(test)]
        if let Some(job) = self.plan.filter(|job| job.frozen) {
            return Some(job);
        }
        let runs = self.runs.len();
        let job = match self.place() {
            Some(to) => Job {
                frozen: true,
                from: 0,
                to,
            },
            None if self.merge.is_some() || self.merge_job().is_some() => return None,
            None => Job::all(runs),
        };
        let log = self.frozen_extent.max(self.log.end) - UNIT;
        let pressed = self.pressed;
        #[cfg(test)]
        let pressed = pressed && self.defect != Defect::RefusedTakesFewer;
        if job.to != runs && (pressed || !self.holds(self.job_bound(job, log))) {
            return Some(Job::all(runs));
        }
        Some(job)
    }

    /// The merge between levels that is owed: a run that has reached the level of the
    /// run after it, or is known to hold more deletes that a range passes between two
    /// rows than a run above the oldest may, or holds more deletes than the larger of that figure and its share
    /// of the rows of the run after it, is merged with that run, the oldest such pair
    /// first. The stretch bounds what a range passes and the count bounds the rows the
    /// oldest run keeps under deletes that lie apart. A run the flush holds is left. Two
    /// runs of the newest level are not such a pair: the leading runs of that level are
    /// joined in one merge, all of them, once they are `JOIN`, or once they are two or
    /// more and one of them owes for its deletes, whichever it is: the join writes less
    /// than the merge down, a newer run may undo the deletes of one under it, and the
    /// newest run's deletes go down only through the runs under it. An older pair that
    /// is due goes first.
    pub(crate) fn merge_job(&self) -> Option<Job> {
        #[cfg(test)]
        if let Some(job) = self.plan.filter(|job| !job.frozen) {
            return Some(job);
        }
        #[cfg(test)]
        if self.chosen || self.defect == super::checks::Defect::NeverMergesDown {
            return None;
        }
        if self.merge.is_some() {
            return None;
        }
        let held = self.rewrite.as_ref().map_or(0, |flush| flush.job.to);
        let last = self.runs.len().checked_sub(1)?;
        let deletes = self.options.level_deletes;
        #[cfg(test)]
        let deletes = match self.defect {
            super::checks::Defect::DeletesStay => u64::MAX,
            _ => deletes,
        };
        let owes = |&at: &usize| {
            let (run, next) = (&self.runs[at], &self.runs[at + 1]);
            // Its stretch for what a range passes, and its count for the rows it hides.
            let share = self.options.level_deletes_share;
            let (stretch, count) = (deletes, deletes.max(next.rows / share));
            #[cfg(test)]
            let (stretch, count) = match self.defect {
                super::checks::Defect::OwesByCount => (u64::MAX, count),
                super::checks::Defect::StretchAlone => (stretch, u64::MAX),
                _ => (stretch, count),
            };
            run.adjacent.get() > stretch || run.deletes > count
        };
        let small = if held == 0 { self.small(last + 1) } else { 0 };
        #[cfg(test)]
        let small = match self.defect {
            super::checks::Defect::FlushIntoNewest => 0,
            _ => small,
        };
        // The run at `at` is one of two or more leading runs of the newest level.
        let leads = |at: usize| at < small && small > 1;
        #[cfg(test)]
        let leads = |at| match self.defect {
            Defect::OwingMergesDownFirst => false,
            Defect::NewestOwingPairs => leads(at) && at != 0,
            _ => leads(at),
        };
        let due = |&at: &usize| {
            let level = self.level(&self.runs[at]) >= self.level(&self.runs[at + 1]);
            (level && at + 1 >= small) || (owes(&at) && !leads(at))
        };
        let pair = (held..last).rev().find(due).map(|from| Job {
            frozen: false,
            from,
            to: from + 2,
        });
        let join = JOIN;
        #[cfg(test)]
        let join = join + usize::from(self.defect == super::checks::Defect::JoinsAtFour);
        let joins = small >= join || (0..small.min(last)).any(|at| owes(&at) && leads(at));
        let job = pair.or(joins.then_some(Job {
            frozen: false,
            from: 0,
            to: small,
        }))?;
        self.holds(self.job_bound(job, 0)).then_some(job)
    }

    /// The most bytes the output of `job` takes: the blocks of its input runs and, with
    /// the frozen memtable, `log` bytes of records, under their longest key.
    fn job_bound(&self, job: Job, log: u64) -> u64 {
        let inputs = &self.runs[job.from..job.to];
        let data = log + inputs.iter().map(Run::data_bytes).sum::<u64>();
        let key = inputs.iter().map(|run| run.max_key).max().unwrap_or(0);
        super::space::run_bound(data, key.max(self.rows.longest).max(self.frozen.longest))
    }

    /// The one allowance call of a freeze or a merge, before it begins.
    fn begins(&mut self) -> Result<(), Refusal> {
        #[cfg(test)]
        if self.defect == super::checks::Defect::BeginsUnasked {
            return Ok(());
        }
        self.ask_allowance()
    }

    /// Where the allowance, just read, does not hold the store as it is: waiting while
    /// the host has a file to remove that makes the room, and full otherwise.
    fn short(&mut self) -> Result<Option<Slice>, Refusal> {
        let now = self.charge(self.log.end, 0, 0, false)[0];
        #[cfg(test)]
        let mut asked = self.defect != super::checks::Defect::BeginsUnasked;
        #[cfg(not(test))]
        let mut asked = true;
        if self.fits([now, 0], &mut asked)? {
            return Ok(None);
        }
        Ok(Some(if self.awaits_removal(now) {
            Slice::Waiting
        } else {
            Slice::Full
        }))
    }

    /// Gives up the merge between levels, so that a flush of every run can take its inputs.
    fn abandon(&mut self) {
        if let Some(merge) = self.merge.take() {
            self.quota.retire(merge.file, merge.offset);
            self.requests.finished.push(merge.file);
            self.ask();
        }
    }

    /// Asks the host for each job's output and the two files after them: the next log
    /// and the next output.
    fn ask(&mut self) {
        let outputs = [&self.rewrite, &self.merge].map(|job| job.as_ref().map(|job| job.file));
        self.requests.needed = outputs.into_iter().flatten().collect();
        self.requests.needed.extend(upcoming(self.ahead));
    }

    /// Starts `job` on the next file number, with `last` its output's last commit.
    pub(crate) fn begin(&mut self, last: u64, job: Job) {
        #[cfg(not(test))]
        let wide = [true; 2];
        #[cfg(test)]
        let wide =
            [Defect::BlocksByteAStep, Defect::PagesByteAStep].map(|seed| self.defect != seed);
        let ahead = self.options.slice_bytes.min(RUN_FLUSH_BYTES);
        #[cfg(test)]
        let ahead = [ahead, 0][usize::from(self.defect == Defect::ReadsByBlock)];
        let mut rewrite = Rewrite::new(self.ahead, last, job, wide, ahead);
        if job.from != 0 || job.to != self.runs.len() {
            rewrite.reserve = self.job_bound(job, self.frozen_extent.saturating_sub(UNIT));
        }
        self.ahead = self.ahead.saturating_add(1);
        *(if job.frozen {
            &mut self.rewrite
        } else {
            &mut self.merge
        }) = Some(rewrite);
        #[cfg(test)]
        {
            self.plan = None;
        }
        self.ask();
    }

    /// Gives each listed run its part of the store's bound on index pages, by length.
    pub(crate) fn share_cache(&mut self) {
        let total = self
            .runs
            .iter()
            .map(|run| run.file.length)
            .sum::<u64>()
            .max(1);
        let budget = self.options.index_cache_bytes - self.read_checksum_bytes();
        for run in &self.runs {
            #[cfg(test)]
            let whole = self.defect == super::checks::Defect::CachePerRun;
            #[cfg(test)]
            let total = if whole { run.file.length } else { total };
            run.keep((budget as u64 * run.file.length / total) as usize);
        }
    }

    fn freeze_step(&mut self, job: Job) -> Result<Slice, Refusal> {
        #[cfg(feature = "observe")]
        let _span = meter::span(Cause::Freeze, 0);
        let (file, Some(next)) = (self.ahead, self.ahead.checked_add(2)) else {
            return Err(Refusal::Full);
        };
        let sealed = self
            .merge
            .as_ref()
            .is_some_and(|merge| merge.job.from < job.to);
        #[cfg(test)]
        let sealed = sealed && self.defect != super::checks::Defect::FlushIntoSealed;
        if sealed {
            self.abandon();
        }
        // A rewrite the allowance does not hold stays owed, and nothing changes. What a
        // merge it abandoned wrote is the host's to remove, and the freeze waits for
        // that where the allowance holds it then.
        let short = self.short()?;
        #[cfg(test)]
        let short = short.filter(|_| self.defect != super::checks::Defect::FreezeWithoutRoom);
        if let Some(short) = short {
            return Ok(short);
        }
        let old = self.live();
        let state = super::Manifest {
            next,
            frozen: Some(old),
            ..advance(self.state, self.state.epoch, Some(file))?
        };
        let files = self.files.get_mut();
        required_writer(
            files,
            self.state,
            #[cfg(test)]
            self.defect,
        )?;
        if !file_ready(
            files,
            file,
            #[cfg(test)]
            self.defect,
        )? {
            return Ok(Slice::Waiting);
        }
        #[cfg(test)]
        if self.defect == super::checks::Defect::StallFreeze
            && self.prepared_cut.replace(self.log.number) != Some(self.log.number)
        {
            // Separate calls require a stable cut while commits can advance it.
            return Ok(Slice::More);
        }
        let flush_old = self.log.through != self.log.number;
        #[cfg(test)]
        let flush_old = flush_old && self.defect != super::checks::Defect::FreezeWithoutOldFlush;
        let end = if flush_old {
            let end = boundary(self.log.end)?;
            crate::write_span!(Sync, 0, files.flush(old)).map_err(file_error)?;
            end
        } else {
            self.log.end
        };
        let log = log::initialize(files, file, self.state.epoch, self.log.number)?;
        #[cfg(test)]
        if self.defect == super::checks::Defect::TwoFlushSlice {
            files.flush(file).map_err(file_error)?;
        }
        // The header certifies this cut. Publish it before another append can move it.
        let publish_log = true;
        #[cfg(test)]
        let publish_log = publish_log && self.defect != super::checks::Defect::UnnamedLog;
        let slot = if publish_log {
            publish(
                files,
                self.slot,
                state,
                #[cfg(test)]
                self.defect,
            )?
        } else {
            self.slot
        };
        self.written.1 += UNIT + super::manifest::MAX_BYTES as u64;
        #[cfg(feature = "observe")]
        let pressure = self.pressed;
        self.pressed = false;
        self.frozen = std::mem::take(&mut self.rows);
        self.frozen_extent = end;
        self.frozen_records = self.log.record_bytes;
        self.state = state;
        self.slot = slot;
        self.log = log;
        self.ahead = file + 1;
        #[cfg(feature = "observe")]
        self.observe_job(job, pressure);
        self.begin(log.number, job);
        Ok(Slice::More)
    }

    fn publish_run(&mut self, flush: bool, file: run::File) -> Result<(), Refusal> {
        let (slot, other) = if flush {
            (&mut self.rewrite, &mut self.merge)
        } else {
            (&mut self.merge, &mut self.rewrite)
        };
        let Some(rewrite) = slot else {
            return Ok(());
        };
        let next = self
            .state
            .next
            .max(file.number.checked_add(1).ok_or(Refusal::Full)?);
        // The output takes its inputs' place in the list, in one publish.
        let job = rewrite.job;
        let old = self.state.runs;
        let mut runs = [None; FORMAT_RUNS];
        let output = [Some(file)];
        let list = old[..job.from].iter().chain(&output);
        for (place, run) in runs.iter_mut().zip(list.chain(&old[job.to..])) {
            *place = *run;
        }
        let (first, frozen) = if job.frozen {
            (rewrite.last.checked_add(1).ok_or(Refusal::Full)?, None)
        } else {
            (self.state.first, self.state.frozen)
        };
        let state = super::Manifest {
            next,
            first,
            runs,
            frozen,
            ..advance(self.state, self.state.epoch, self.state.log)?
        };
        let files = self.files.get_mut();
        required_writer(
            files,
            self.state,
            #[cfg(test)]
            self.defect,
        )?;
        if rewrite.flushed != file.length {
            let flush = true;
            #[cfg(test)]
            let flush = flush && self.defect != super::checks::Defect::RunBeforeFlush;
            #[cfg(test)]
            let flush = flush
                && !(self.defect == super::checks::Defect::PublishUnflushed
                    && files.flush(file.number).is_err());
            if flush {
                crate::write_span!(Sync, 0, files.flush(file.number)).map_err(file_error)?;
            }
            rewrite.flushed = file.length;
            return Ok(());
        }
        let slot_file = publish(
            files,
            self.slot,
            state,
            #[cfg(test)]
            self.defect,
        )?;
        #[cfg(feature = "observe")]
        meter::published(file.number, file.length);
        self.written.1 += super::manifest::MAX_BYTES as u64;
        let Some(rewrite) = slot.take() else {
            return Ok(());
        };
        // The other job's runs keep their place under a list this one made shorter or longer.
        if let Some(other) = other.as_mut().filter(|other| other.job.from >= job.to) {
            let taken = job.to - job.from;
            #[cfg(test)]
            let taken = [taken, 0][usize::from(self.defect == Defect::ShiftsByOne)];
            other.job.from = other.job.from + 1 - taken;
            other.job.to = other.job.to + 1 - taken;
        }
        #[cfg(test)]
        (0..3).for_each(|at| self.spared[at] += rewrite.spared[at]);
        let shape = (rewrite.max_key, rewrite.last, rewrite.deletes, rewrite.rows);
        let deletes = rewrite.deletes;
        let mut run = rewrite
            .tree
            .run(file, shape, self.options.index_cache_bytes);
        // The writer saw every entry of its output, so its count is what the output holds
        // one after another. What a range raised above an input's own count the writer
        // cannot see: that stays owed until those deletes reach the oldest run, and for
        // no more deletes than the output holds.
        let learned = |run: &Run| run.adjacent.get() * u64::from(run.adjacent.get() > run.counted);
        #[cfg(test)]
        let learned = |run: &Run| match self.defect {
            super::checks::Defect::InheritsCount => run.adjacent.get(),
            _ => learned(run),
        };
        let inputs = self.runs[job.from..job.to].iter();
        let owed = inputs.map(learned).max().unwrap_or(0);
        let counted = rewrite.adjacent;
        #[cfg(test)]
        let counted =
            [counted, 0][usize::from(self.defect == super::checks::Defect::WriterCountsNoStretch)];
        run.counted = counted;
        let figure = counted.max(owed).min(deletes);
        #[cfg(test)]
        let figure = match self.defect {
            super::checks::Defect::FigureUncapped => counted.max(owed),
            _ => figure,
        };
        run.adjacent.set(figure);
        let mut retired = [None; FORMAT_RUNS + 1];
        if job.frozen {
            // The frozen memtable is a few buffers, so it is dropped here in one step.
            retired[FORMAT_RUNS] = self.state.frozen;
            self.frozen = Rows::default();
            if let Some(file) = self.state.frozen {
                self.quota.retire(file, self.frozen_extent);
            }
            (self.frozen_extent, self.frozen_records) = (0, 0);
        }
        for (place, old) in retired
            .iter_mut()
            .zip(self.runs.splice(job.from..job.to, [run]))
        {
            *place = Some(old.file.number);
            self.quota.retire(old.file.number, old.file.length);
        }
        self.retired = Some(retired);
        self.state = state;
        self.slot = slot_file;
        self.share_cache();
        self.ask();
        Ok(())
    }
    #[cfg(feature = "observe")]
    fn observe_job(&self, job: Job, pressure: bool) {
        let inputs = &self.runs[job.from..job.to];
        let reason = if pressure {
            "space"
        } else if job.frozen {
            if inputs.is_empty() {
                "memtable"
            } else if self.runs.len() == self.options.list_runs {
                "run-limit"
            } else {
                "space"
            }
        } else if inputs.iter().all(|run| self.level(run) == 0) {
            if inputs.len() >= JOIN {
                "join"
            } else {
                "deletes"
            }
        } else if self.level(&inputs[0]) >= self.level(&inputs[1]) {
            "level"
        } else {
            "deletes"
        };
        let frozen = if job.frozen { self.frozen_records } else { 0 };
        meter::begin(
            self.ahead,
            reason,
            inputs.iter().map(|run| run.file.length),
            frozen,
        );
    }
}

fn file_ready(
    files: &mut (impl FileLayer + FileInventory),
    file: FileNumber,
    #[cfg(test)] defect: super::checks::Defect,
) -> Result<bool, Refusal> {
    #[cfg(test)]
    if defect == super::checks::Defect::InventoryReadiness {
        return Ok(files.present().contains(&file));
    }
    match files.len(file) {
        Ok(0) => Ok(true),
        Ok(_) => Err(damage("a requested new file is not empty")),
        Err(exact_store_files::Refusal::NotFound) => Ok(false),
        Err(error) => Err(file_error(error)),
    }
}

/// The next log and the next output, where the high-water mark has room for both.
pub(crate) fn upcoming(ahead: FileNumber) -> Vec<FileNumber> {
    match ahead.checked_add(2) {
        Some(_) => vec![ahead, ahead + 1],
        None => Vec::new(),
    }
}

#[cfg(unix)]
impl<F: FileLayer + FileInventory, L> WebStore<F, L> {
    /// Records, entries and charged extent in both logs for the worker's flush decision.
    pub fn log_occupancy(&self) -> (u64, u64, u64) {
        let (records, entries) = self.replay();
        (records, entries, self.uncompacted())
    }

    /// Runs one worker slice with a freeze owed even below the usual threshold.
    pub fn maintain_flushing_log(&mut self) -> Result<bool, Refusal> {
        if self.log.end <= UNIT {
            return exact_store_api::Store::maintain(self);
        }
        if let Some(refusal) = &self.stopped {
            return Err(refusal.clone());
        }
        #[cfg(feature = "observe")]
        let _span = meter::span(Cause::Slice, 0);
        let result = self.step(true);
        self.stopped = result.as_ref().err().cloned();
        match result? {
            Slice::Full => Err(Refusal::Full),
            step => Ok(step != Slice::Idle || self.log.end > UNIT),
        }
    }
}

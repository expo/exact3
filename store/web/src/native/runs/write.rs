//! What a job writes (LLP 1172.026.004.002.000 §2.1 to §2.3, §2.6): the freeze, format 1's;
//! the job, its components walked by the plan and cut by the cutter; each written part as
//! format 1's run image; the output's table; and the publication, which syncs each run
//! file the job appended to and then writes the root slot.
use crate::format::{boundary, file_error, header, ENTRY_HEADER, UNIT};
use crate::maintenance::Job;
use crate::run::{BlockBuilder, Tree, BLOCK_BYTES};
use crate::{advance, log, manifest, publish, required_writer, Manifest, WebStore};
use exact_store_api::Refusal;
use exact_store_files::{FileInventory, FileLayer};
use std::collections::VecDeque;
use std::rc::Rc;

use super::super::parts::table::{Table, PAGE};
use super::super::parts::{Cutter, Limits, Out, Part, Plan, Source, Step};
use super::read::{Chain, PageIo};
use super::values::{Change, Form};
#[cfg(any(test, feature = "observe"))]
use super::RunFile;
use super::{ready, Frozen, Layout, Parts, Run, RunFiles};

/// What a byte appended is for, as the counts read it.
#[derive(Clone, Copy)]
pub(crate) enum Cause {
    Part,
    Table,
    Value,
}

/// A leaf entry's bytes before its key: its length, offset, block length and filter.
const LEAF: usize = 30;
const CHECKSUM: usize = 4;

/// Format 1's freeze: the live log is named frozen under a fresh log, in one publication.
/// `false` where the fresh log is not yet created.
pub(crate) fn freeze<F: FileLayer + FileInventory>(s: &mut WebStore<F>) -> Result<bool, Refusal> {
    let (file, Some(next)) = (s.ahead, s.ahead.checked_add(2)) else {
        return Err(Refusal::Full);
    };
    let old = s.live();
    let state = Manifest {
        next,
        frozen: Some(old),
        ..advance(s.state, s.state.epoch, Some(file))?
    };
    let files = s.files.get_mut();
    required_writer(
        files,
        s.state,
        #[cfg(test)]
        s.defect,
    )?;
    if !ready(files, file)? {
        s.requests.needed = vec![file];
        return Ok(false);
    }
    let end = if s.log.through != s.log.number {
        let end = boundary(s.log.end)?;
        files.flush(old).map_err(file_error)?;
        end
    } else {
        s.log.end
    };
    let log = log::initialize(files, file, s.state.epoch, s.log.number)?;
    s.slot = publish(
        files,
        s.slot,
        state,
        #[cfg(test)]
        s.defect,
    )?;
    s.written.1 += UNIT + manifest::MAX_BYTES as u64;
    s.pressed = false;
    s.frozen = std::mem::take(&mut s.rows);
    s.frozen_extent = end;
    s.frozen_records = s.log.record_bytes;
    s.state = state;
    s.log = log;
    s.ahead = file + 1;
    s.requests.needed = vec![s.ahead];
    Ok(true)
}

/// Where a job's bytes go: its stream's open file from the next tear unit past its
/// published end, and the stream's next staged spare once an append would carry the open
/// file past its seal. With no spare left, appends go on in the file they are in.
pub(crate) struct Appends {
    file: u32,
    end: u64,
    spares: [Option<u32>; 2],
    /// The files this job appended to, each with the end of what it appended, which its
    /// publication syncs.
    pub(crate) touched: Vec<(u32, u64)>,
    /// Appends past the seal for want of a spare.
    overrun: u64,
    pub(crate) written: [u64; 3],
    seal: u64,
    /// Where a flush writes values apart: the value stream's appends.
    pub(crate) apart: Option<Box<Appends>>,
    /// Whether the stream's files hold values.
    #[cfg_attr(not(any(test, feature = "observe")), allow(dead_code))]
    values: bool,
    /// Where the bytes go until a call appends them (`hold`).
    writes: super::hold::Writes,
    /// A seeded job makes its file inline, at these numbers, with these identities.
    #[cfg(any(test, feature = "observe"))]
    inline: Option<(u32, Vec<(u32, u64)>)>,
}

impl Appends {
    /// Appends `bytes`, going on in the spare where the open file would pass its seal, and
    /// answers their place. A call appends them later (`hold`).
    #[cfg_attr(not(any(test, feature = "observe")), allow(unused_variables))]
    pub(crate) fn append<F: FileLayer + RunFiles>(
        &mut self,
        files: &mut F,
        bytes: &[u8],
        cause: Cause,
    ) -> Result<(u32, u64), Refusal> {
        if self.file == 0 || (self.end + bytes.len() as u64 > self.seal && self.end > UNIT) {
            #[cfg(any(test, feature = "observe"))]
            if let Some((ahead, made)) = &mut self.inline {
                let number = *ahead;
                *ahead = number.checked_add(1).ok_or(Refusal::Full)?;
                let staged = files.stage_runs(&[(number, self.values)]);
                let id = staged.map_err(crate::format::file_error)?[0];
                made.push((number, id));
                self.spares = [Some(number), None];
            }
            match self.spares.iter_mut().find_map(Option::take) {
                Some(number) => (self.file, self.end) = (number, UNIT),
                None if self.file != 0 => self.overrun += 1,
                // A stream with no file and no spare: the volume refused its staging.
                None => return Err(Refusal::Full),
            }
        }
        let (file, at) = (self.file, self.end);
        let value = matches!(cause, Cause::Value);
        super::hold::hold(&self.writes, file, at, bytes, value);
        self.end = at + bytes.len() as u64;
        match self.touched.iter_mut().find(|(f, _)| *f == file) {
            Some((_, end)) => *end = self.end,
            None => self.touched.push((file, self.end)),
        }
        self.written[cause as usize] += bytes.len() as u64;
        Ok((file, at))
    }

    /// Every byte this job appended, values included.
    pub(crate) fn total(&self) -> u64 {
        let apart = self.apart.as_ref().map_or(0, |a| a.total());
        self.written.iter().sum::<u64>() + apart
    }
}

/// A row the cutter has been given and the writer holds until its part is decided.
struct Row {
    key: Vec<u8>,
    value: Option<Vec<u8>>,
    hash: Option<u32>,
    charge: u64,
    pointer: bool,
}

/// The marginal encoded bytes of a row in the part being written: its entry, and where it
/// begins a block, the block's checksum and its leaf entry.
#[derive(Default)]
struct Charge {
    used: usize,
}

impl Charge {
    fn of(&mut self, key: &[u8], value: Option<&[u8]>) -> u64 {
        let entry = ENTRY_HEADER + key.len() + value.map_or(0, <[u8]>::len);
        if self.used == 0 || self.used + entry + CHECKSUM > BLOCK_BYTES {
            self.used = entry;
            (entry + CHECKSUM + LEAF + key.len()) as u64
        } else {
            self.used += entry;
            entry as u64
        }
    }
}

/// A part being encoded as format 1's run image: header, blocks, index and footer, with
/// offsets from its own start.
pub(crate) struct Encoder {
    bytes: Vec<u8>,
    block: BlockBuilder,
    tree: Tree,
    wide: Rc<crate::format::Wide>,
    part: Part,
    max_key: usize,
    /// The deletes at the end so far, and whether a put has been seen.
    run: u64,
    put: bool,
}

impl Encoder {
    pub(crate) fn new(wide: Rc<crate::format::Wide>) -> Self {
        let tree = Tree::part(wide.clone());
        Self {
            bytes: header(3),
            block: BlockBuilder::default(),
            tree,
            wide,
            part: Part::default(),
            max_key: 0,
            run: 0,
            put: false,
        }
    }

    fn end_block(&mut self) -> Result<(), Refusal> {
        if !self.block.bytes.is_empty() {
            let at = self.bytes.len() as u64;
            let block = std::mem::take(&mut self.block);
            let bytes = block.finish_part(at, &mut self.tree, Some(&self.wide))?;
            self.bytes.extend(bytes);
        }
        Ok(())
    }

    pub(crate) fn push(
        &mut self,
        key: &[u8],
        value: Option<&[u8]>,
        hash: Option<u32>,
        pointer: bool,
    ) -> Result<(), Refusal> {
        if !self.block.fits(key, value) {
            self.end_block()?;
        }
        match (value, pointer) {
            (Some(bytes), true) => {
                let named = super::values::Pointer::decode(bytes)?;
                self.part.values += u64::from(named.length);
                self.part.named |= named.bit();
                self.block.push_pointer(key, bytes, hash, Some(&self.wide));
            }
            _ => self.block.push(key, value, hash, Some(&self.wide)),
        }
        if self.part.rows == 0 {
            self.part.first = key.to_vec();
        }
        self.part.last.clear();
        self.part.last.extend_from_slice(key);
        self.part.rows += 1;
        self.max_key = self.max_key.max(key.len());
        if value.is_none() {
            self.part.deletes += 1;
            self.run += 1;
            self.part.stretch = self.part.stretch.max(self.run);
            if !self.put {
                self.part.leading_deletes = self.run;
            }
        } else {
            (self.run, self.put) = (0, true);
        }
        Ok(())
    }

    /// The part's bytes, and the part as a table lists it but for its place.
    pub(crate) fn finish(mut self, last: u64) -> Result<(Vec<u8>, Part), Refusal> {
        self.end_block()?;
        loop {
            let at = self.bytes.len() as u64;
            match self.tree.page(at) {
                Some(page) => self.bytes.extend(page),
                None => break,
            }
        }
        let shape = (self.part.rows, self.part.deletes);
        let at = self.bytes.len() as u64;
        let (footer, checksum) = self
            .tree
            .footer(at, shape, self.max_key, last)
            .ok_or(Refusal::Full)?;
        self.bytes.extend(footer);
        self.part.trailing_deletes = self.run;
        self.part.length = u32::try_from(self.bytes.len()).map_err(|_| Refusal::Full)?;
        self.part.checksum = checksum;
        Ok((self.bytes, self.part))
    }
}

impl Parts {
    /// Runs a flush into a run of its own whole, and a merge one slice at a time, and
    /// publishes what it wrote.
    pub(crate) fn run_job<F: FileLayer + FileInventory + RunFiles>(
        &mut self,
        s: &mut WebStore<F>,
        job: Job,
    ) -> Result<(), Refusal> {
        let files = s.files.get_mut();
        required_writer(
            files,
            s.state,
            #[cfg(test)]
            s.defect,
        )?;
        for at in 0..self.list.len() {
            self.load(files, at)?;
        }
        let lists: Vec<Rc<Vec<Part>>> = (0..self.list.len())
            .map(|at| self.list[at].held.borrow().clone().expect("a loaded run"))
            .collect();
        #[cfg(any(test, feature = "observe"))]
        let kind = self.kind(job, &s.options);
        let stream = self.stream(job);
        let mut out = self.appends(stream, s.ahead);
        if job.frozen {
            out.apart = Some(Box::new(self.appends(super::spare::VALUES, s.ahead)));
        }
        // A merge, and a flush that merges into runs, are published in slices.
        if job.to > job.from {
            let frozen = job.frozen.then(|| Frozen::of(&s.frozen));
            let started = self.merge_slice(files, &lists, job, frozen.as_ref(), &mut out)?;
            drop(frozen);
            let ended = self.merging.is_none();
            let published = Job {
                frozen: job.frozen && ended,
                ..job
            };
            self.finish_job(s, &mut out, published, stream)?;
            #[cfg(any(test, feature = "observe"))]
            self.count_job(kind, &out, started);
            let _ = started;
            return Ok(());
        }
        let frozen = Frozen::of(&s.frozen);
        let last = self.frozen_last.unwrap_or(0);
        let older: Vec<&[Part]> = lists.iter().map(|l| &l[..]).collect();
        let walk = Walk {
            stop: u64::MAX,
            after: None,
            kept: &[],
            fixed: &[],
            to: job.to,
        };
        let written = self.write(files, &[], &older, Some(&frozen), last, &mut out, &walk)?;
        self.account(&written.changes, None)?;
        let output = written.output;
        self.count_short(&output);
        // The output's table, whole; pages appended after its parts.
        let root = {
            let io = PageIo {
                parts: self,
                files,
                out: Some(&mut out),
            };
            Table::new(io).rewrite(None, &[], &output)?
        };
        let run = match root {
            Some(root) => Some(self.run_of(files, root, output)?),
            None => None,
        };
        drop(frozen);
        // A flush of its own lists a run ahead of a merge in progress.
        if let Some(merging) = &mut self.merging {
            let added = usize::from(run.is_some());
            (merging.from, merging.to) = (merging.from + added, merging.to + added);
        }
        self.list.splice(0..0, run);
        self.finish_job(s, &mut out, job, stream)?;
        #[cfg(any(test, feature = "observe"))]
        self.count_job(kind, &out, true);
        Ok(())
    }

    /// Where a job of `stream` appends: its open file from the next tear unit past its end,
    /// unless a third of what it holds past its header is dead, which seals it; then its
    /// staged spares.
    pub(crate) fn appends(&mut self, stream: usize, _ahead: u32) -> Appends {
        let open = self.streams[stream].open.and_then(|n| self.files.get(&n));
        let open = open.filter(|f| self.live(f) * 3 >= self.used(f) * 2);
        #[cfg(any(test, feature = "observe"))]
        let open = open.filter(|_| self.seed != super::Seed::FreshFile);
        let (file, end) = match open {
            Some(f) => (f.number, self.start(f.end)),
            None => (0, 0),
        };
        if file == 0 {
            self.streams[stream].open = None;
        }
        Appends {
            file,
            end,
            spares: self.streams[stream].spares(),
            touched: Vec::new(),
            overrun: 0,
            written: [0; 3],
            seal: self.seal,
            apart: None,
            values: stream == super::spare::VALUES,
            writes: self.writes.clone(),
            #[cfg(any(test, feature = "observe"))]
            inline: (self.seed == super::Seed::FreshFile).then(|| (_ahead, Vec::new())),
        }
    }

    /// A listed run of the table `root`, whose parts are `parts`.
    pub(crate) fn run_of<F: FileLayer + RunFiles>(
        &self,
        files: &mut F,
        root: super::super::parts::table::Ref,
        parts: Vec<Part>,
    ) -> Result<Run, Refusal> {
        let io = PageIo {
            parts: self,
            files,
            out: None,
        };
        let sums = Table::new(io).sums(root)?;
        Ok(Run::new(root, sums, Some(parts)))
    }

    /// Takes the stream's spare where the job went on in it and prepares its publication;
    /// each call charges what it appends.
    pub(crate) fn finish_job<F: FileLayer + FileInventory + RunFiles>(
        &mut self,
        s: &mut WebStore<F>,
        out: &mut Appends,
        job: Job,
        stream: usize,
    ) -> Result<(), Refusal> {
        #[cfg(any(test, feature = "observe"))]
        for appends in std::iter::once(&*out).chain(out.apart.as_deref()) {
            let Some((ahead, made)) = &appends.inline else {
                continue;
            };
            s.ahead = s.ahead.max(*ahead);
            s.requests.needed = vec![s.ahead];
            for &(number, id) in made {
                let end = super::spare::HEADER;
                let file = RunFile {
                    number,
                    id,
                    end,
                    referenced: 0,
                    values: appends.values,
                };
                self.files.insert(number, file);
                self.checked.borrow_mut().insert(number);
                self.lengths.get_mut().insert(number, end);
            }
        }
        (self.stalled, self.values_stalled) = (false, false);
        self.publish(s, out, stream, job)?;
        #[cfg(any(test, feature = "observe"))]
        {
            let mut counts = self.counts.get();
            counts.overrun += out.overrun;
            counts.streams[stream] += out.written[0] + out.written[1];
            let apart = out.apart.as_deref();
            counts.streams[super::spare::VALUES] += apart.map_or(0, |a| a.written[2]);
            self.counts.set(counts);
            let mut origin = self.origin.borrow_mut();
            origin.extend(out.touched.iter().map(|&(file, _)| (file, stream)));
            let values = apart.map_or(&[][..], |a| &a.touched[..]);
            origin.extend(values.iter().map(|&(file, _)| (file, super::spare::VALUES)));
        }
        Ok(())
    }

    #[cfg(any(test, feature = "observe"))]
    fn count_job(&self, kind: usize, out: &Appends, started: bool) {
        let mut counts = self.counts.get();
        counts.written[kind] += out.written[0];
        counts.written[4] += out.written[1];
        counts.written[5] += out.apart.as_ref().map_or(0, |a| a.written[2]);
        counts.jobs[kind] += u64::from(started);
        counts.beside += u64::from(started && kind != 0 && self.cleaning.is_some());
        counts.slices += 1;
        counts.merging = self.merging.is_some();
        counts.largest = counts.largest.max(out.total());
        counts.by_kind[kind] = counts.by_kind[kind].max(out.total());
        self.counts.set(counts);
    }

    /// The part limits: the check's where it scales them down.
    fn limits(&self) -> Limits {
        #[cfg(any(test, feature = "observe"))]
        return self.limits;
        #[cfg(not(any(test, feature = "observe")))]
        Limits::default()
    }

    /// Counts the parts a job wrote under the floor beyond one a family.
    pub(crate) fn count_short(&self, _output: &[Part]) {
        #[cfg(any(test, feature = "observe"))]
        {
            let floor = self.limits().floor - 128;
            let mut seen = Vec::new();
            let mut counts = self.counts.get();
            for part in _output.iter().filter(|p| u64::from(p.length) < floor) {
                let family = self.families.of(&part.first);
                match seen.contains(&family) {
                    true => counts.short += 1,
                    false => seen.push(family),
                }
            }
            self.counts.set(counts);
        }
    }

    /// Flush, join, level merge or merge into the oldest run, as the counts index them.
    #[cfg(any(test, feature = "observe"))]
    fn kind(&self, job: Job, options: &crate::Options) -> usize {
        if job.frozen {
            0
        } else if job.to == self.list.len() {
            3
        } else if (self.list[job.from..job.to].iter()).all(|r| self.level(r, options) == 0) {
            1
        } else {
            2
        }
    }

    /// Where the next append to a file begins: the next tear unit past its published end.
    fn start(&self, end: u64) -> u64 {
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::AppendBelowEnd {
            return end / UNIT * UNIT;
        }
        end.next_multiple_of(UNIT)
    }

    /// The job's output parts, in key order: each component of the plan, rewritten through
    /// the cutter or moved, its rows read through a cursor an input as they are written.
    /// Where `walk.stop` bytes are appended, it stops at the end of a part it has written
    /// and answers that part's last key; rows it holds past it are read again by the next
    /// slice.
    pub(crate) fn write<F: FileLayer + RunFiles>(
        &self,
        files: &mut F,
        inputs: &[&[Part]],
        older: &[&[Part]],
        frozen: Option<&Frozen<'_>>,
        last: u64,
        out: &mut Appends,
        walk: &Walk<'_>,
    ) -> Result<Written, Refusal> {
        let families = self.families.clone();
        let log = frozen.map(|f| f as &dyn super::super::parts::Keys);
        let mut plan = Plan::new(log, inputs, &families);
        plan.fixed = walk.fixed.to_vec();
        #[cfg(any(test, feature = "observe"))]
        {
            plan.seed = match self.seed {
                super::Seed::RewriteAll => super::super::parts::Seed::RewriteAll,
                super::Seed::FirstKeyOnly => super::super::parts::Seed::FirstKeyOnly,
                _ => super::super::parts::Seed::None,
            };
        }
        #[allow(unused_mut)]
        let mut limits = self.limits();
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::NoFloor {
            limits.floor = 0;
        }
        let mut cutter = Cutter::new(limits, &families, older);
        if let Some(after) = walk.after {
            cutter.resume(after, walk.kept);
        }
        #[cfg(any(test, feature = "observe"))]
        {
            cutter.seed = match self.seed {
                super::Seed::NoGapCut => super::super::parts::Seed::NoGapCut,
                _ => super::super::parts::Seed::None,
            };
        }
        let mut writer = Writer {
            held: VecDeque::new(),
            bytes: 0,
            output: Vec::new(),
            charge: Charge::default(),
            family: usize::MAX,
            last,
        };
        let mut changes = Vec::new();
        let stopped = |out: &Appends, writer: &Writer| {
            let done = out.total() >= walk.stop;
            let last = writer.output.last().filter(|_| done);
            last.map(|part| part.last.clone())
        };
        loop {
            let remain = |part: &Part| overlaps(older, part);
            let Some(step) = plan.next(remain) else { break };
            match step {
                Step::Move(input, index) => {
                    #[cfg(any(test, feature = "observe"))]
                    if self.seed == super::Seed::CopyMove {
                        let rows = self.rows(files, &[inputs[input][index].clone()])?;
                        for (key, value, hash, pointer) in rows {
                            writer.row(&mut cutter, &families, key, value, hash, pointer);
                        }
                        self.drain(files, inputs, &mut cutter, &mut writer, out)?;
                        continue;
                    }
                    cutter.moved(input, index, &inputs[input][index]);
                }
                Step::Rewrite { log, parts } => {
                    let log = frozen.map_or(&[][..], |f| &f.0[log]);
                    let mut merge = Merge::new(log, inputs, &parts);
                    #[allow(unused_mut)]
                    let mut collected: Option<VecDeque<Merged>> = None;
                    #[cfg(any(test, feature = "observe"))]
                    if self.seed == super::Seed::CollectComponent {
                        let mut all = VecDeque::new();
                        while let Some(row) = merge.next(self, files, &mut changes)? {
                            all.push_back(row);
                        }
                        let bytes = all.iter().map(|r| row_bytes(&r.0, r.1.as_deref())).sum();
                        self.note_held(all.len() as u64, bytes);
                        collected = Some(all);
                    }
                    loop {
                        let row = match &mut collected {
                            Some(all) => all.pop_front(),
                            None => merge.next(self, files, &mut changes)?,
                        };
                        let Some((key, value, hash, form)) = row else {
                            break;
                        };
                        if value.is_none() && !self.keeps_delete(files, walk.to, &key)? {
                            continue;
                        }
                        let (value, pointer) =
                            self.apart(files, out, &key, value, form, &mut changes)?;
                        writer.row(&mut cutter, &families, key, value, hash, pointer);
                        self.note_held(writer.held.len() as u64, writer.bytes);
                        self.drain(files, inputs, &mut cutter, &mut writer, out)?;
                        if let Some(after) = stopped(out, &writer) {
                            return Ok(Written::stopped(writer, after, &cutter, changes));
                        }
                    }
                }
            }
            self.drain(files, inputs, &mut cutter, &mut writer, out)?;
            if let Some(after) = stopped(out, &writer) {
                return Ok(Written::stopped(writer, after, &cutter, changes));
            }
        }
        cutter.finish();
        self.drain(files, inputs, &mut cutter, &mut writer, out)?;
        Ok(Written {
            output: writer.output,
            stopped: None,
            kept: Vec::new(),
            changes,
        })
    }

    /// Whether a delete is written: where a run older than the output may hold its key.
    fn keeps_delete<F: FileLayer + RunFiles>(
        &self,
        files: &mut F,
        to: usize,
        key: &[u8],
    ) -> Result<bool, Refusal> {
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::DropDeletes {
            return Ok(false);
        }
        self.may_hold(files, to, key)
    }

    /// Raises the high-water mark of rows and bytes a job holds.
    #[inline]
    fn note_held(&self, _rows: u64, _bytes: u64) {
        #[cfg(any(test, feature = "observe"))]
        {
            let mut counts = self.counts.get();
            counts.held[0] = counts.held[0].max(_rows);
            counts.held[1] = counts.held[1].max(_bytes);
            self.counts.set(counts);
        }
    }

    /// Writes the parts the cutter has decided.
    fn drain<F: FileLayer + RunFiles>(
        &self,
        files: &mut F,
        inputs: &[&[Part]],
        cutter: &mut Cutter<'_>,
        writer: &mut Writer,
        out: &mut Appends,
    ) -> Result<(), Refusal> {
        while let Some(decided) = cutter.take() {
            match decided {
                Out::Move(input, index) => {
                    writer.output.push(inputs[input][index].clone());
                    self.count_part(1);
                }
                Out::Write { from, split } => {
                    let mut members: Vec<Vec<Row>> = Vec::new();
                    for source in from {
                        members.push(match source {
                            Source::Rows(n) => {
                                let rows: Vec<Row> = writer.held.drain(..n).collect();
                                let bytes: u64 = rows.iter().map(Row::bytes).sum();
                                writer.bytes -= bytes;
                                rows
                            }
                            Source::Part(input, index) => {
                                let part = inputs[input][index].clone();
                                let mut charge = Charge::default();
                                let rows = self.rows(files, &[part])?;
                                rows.into_iter()
                                    .map(|(key, value, hash, pointer)| Row {
                                        charge: charge.of(&key, value.as_deref()),
                                        key,
                                        value,
                                        hash,
                                        pointer,
                                    })
                                    .collect()
                            }
                        });
                    }
                    let rows: usize = members.iter().map(Vec::len).sum();
                    let bytes: u64 = members.iter().flatten().map(Row::bytes).sum();
                    let held = (writer.held.len() + rows) as u64;
                    self.note_held(held, writer.bytes + bytes);
                    let mut cut = split;
                    let mut encoder = Encoder::new(self.wide.clone());
                    let (mut seen, mut charged) = (0, 0);
                    for member in members {
                        encoder.end_block()?;
                        for row in member {
                            if cut.is_some_and(|split| seen >= split) && encoder.part.rows > 0 {
                                cut = None;
                                let done = std::mem::replace(
                                    &mut encoder,
                                    Encoder::new(self.wide.clone()),
                                );
                                self.place(files, out, done, writer, charged)?;
                                charged = 0;
                            }
                            (seen, charged) = (seen + row.charge, charged + row.charge);
                            let value = row.value.as_deref();
                            encoder.push(&row.key, value, row.hash, row.pointer)?;
                        }
                    }
                    if encoder.part.rows > 0 {
                        self.place(files, out, encoder, writer, charged)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn place<F: FileLayer + RunFiles>(
        &self,
        files: &mut F,
        out: &mut Appends,
        encoder: Encoder,
        writer: &mut Writer,
        _charged: u64,
    ) -> Result<(), Refusal> {
        let (bytes, mut part) = encoder.finish(writer.last)?;
        (part.file, part.offset) = out.append(files, &bytes, Cause::Part)?;
        writer.output.push(part);
        self.count_part(0);
        #[cfg(any(test, feature = "observe"))]
        {
            let mut counts = self.counts.get();
            counts.slack = counts.slack.max(_charged as i64 - bytes.len() as i64);
            self.counts.set(counts);
        }
        Ok(())
    }

    #[inline]
    fn count_part(&self, _kind: usize) {
        #[cfg(any(test, feature = "observe"))]
        {
            let mut counts = self.counts.get();
            counts.parts[_kind] += 1;
            self.counts.set(counts);
        }
    }

    /// Every row of `parts`, which follow one another in key order, with whether it holds a
    /// pointer.
    fn rows<F: FileLayer + RunFiles>(
        &self,
        files: &mut F,
        parts: &[Part],
    ) -> Result<Vec<(Vec<u8>, Option<Vec<u8>>, Option<u32>, bool)>, Refusal> {
        let mut chain = Chain::whole(parts.to_vec(), 256 << 10);
        let unbounded = (std::ops::Bound::Unbounded, std::ops::Bound::Unbounded);
        let mut rows = Vec::new();
        loop {
            chain.fill(self, files, unbounded)?;
            let Some((key, value)) = chain.entry() else {
                break;
            };
            let row = (key.to_vec(), value.map(<[u8]>::to_vec), chain.hash());
            rows.push((row.0, row.1, row.2, chain.pointer()));
            chain.advance();
        }
        Ok(rows)
    }

    /// The stream appending to `out`'s file takes it as its open file, and each staged
    /// spare it appended to into the run files.
    fn adopt(&mut self, out: &Appends, stream: usize) {
        self.take_staged(&out.touched, stream);
        if out.file != 0 {
            self.streams[stream].open = Some(out.file);
        }
        for &(file, end) in &out.touched {
            if let Some(f) = self.files.get_mut(&file) {
                f.end = end;
            }
            let length = self.lengths.get_mut().entry(file).or_default();
            *length = (*length).max(end);
        }
    }

    /// Prepares the publication of what `out` appended: the pages of the run-file list
    /// that changed, appended to `out`; the files to sync before the root, the run files'
    /// values first; and the layout the root names, without the files no root reaches,
    /// which the root hands to the host. The root itself is the holder's (`hold`).
    pub(crate) fn publish<F: FileLayer + FileInventory + RunFiles>(
        &mut self,
        s: &mut WebStore<F>,
        out: &mut Appends,
        stream: usize,
        job: Job,
    ) -> Result<(), Refusal> {
        let files = s.files.get_mut();
        #[cfg(any(test, feature = "observe"))]
        let early = self.seed == super::Seed::SlotBeforeSync;
        #[cfg(not(any(test, feature = "observe")))]
        let early = false;
        #[cfg(any(test, feature = "observe"))]
        let firsts = self.counts.get().first_uses;
        self.adopt(out, stream);
        if let Some(apart) = out.apart.as_deref() {
            self.adopt(apart, super::spare::VALUES);
        }
        self.reference(files)?;
        // A file nothing reaches leaves the layout that retires it.
        let dead: Vec<u32> = self
            .files
            .values()
            .filter(|f| f.referenced == 0 && !self.in_use(f.number))
            .map(|f| f.number)
            .collect();
        let before = (out.written[1], out.touched.len());
        let listed = self.relist(files, out, &dead)?;
        // Seeded: a first use writes the whole list again.
        #[cfg(any(test, feature = "observe"))]
        let listed = match self.seed == super::Seed::FirstUseRelists
            && self.counts.get().first_uses > firsts
        {
            true => {
                let write = &mut |page: &[u8]| out.append(files, page, Cause::Table);
                let all = listed.files().collect();
                super::list::rebuild(&Default::default(), all, self.store, &|_| true, write)?
            }
            false => listed,
        };
        self.adopt(out, stream);
        self.count_list(out.written[1] - before.0, out.touched.len() - before.1);
        // The values a published pointer names are synced before the root that names it.
        let apart = out.apart.as_deref().map_or(&[][..], |a| &a.touched[..]);
        #[cfg(any(test, feature = "observe"))]
        let late = self.seed == super::Seed::RootBeforeValues
            || (self.seed == super::Seed::RelocationBeforeValues && self.relocating.is_some());
        #[cfg(not(any(test, feature = "observe")))]
        let late = false;
        let all: Vec<u32> = apart.iter().chain(&out.touched).map(|t| t.0).collect();
        let (synced, late) = match (early, late) {
            (true, _) => (Vec::new(), all),
            (false, true) => (
                out.touched.iter().map(|t| t.0).collect(),
                apart.iter().map(|t| t.0).collect(),
            ),
            (false, false) => (all, Vec::new()),
        };
        if job.frozen {
            self.commit = self.frozen_last.unwrap_or(self.commit);
        }
        let layout = Layout {
            store: self.store,
            tables: self.list.iter().map(|run| run.root).collect(),
            files: (self.files.values().copied())
                .filter(|f| !dead.contains(&f.number))
                .collect(),
            list: listed,
            commit: self.commit,
        };
        self.listed(layout.list.clone());
        for number in &dead {
            self.files.remove(number);
            self.pages
                .borrow_mut()
                .retain(|place, _| place.0 != *number);
        }
        self.prepared = Some(super::hold::Publication {
            synced,
            late,
            layout,
            dead,
            job,
        });
        Ok(())
    }

    /// The run files' bytes and those reachable, and the dead bytes by stream.
    #[cfg(any(test, feature = "observe"))]
    pub(super) fn count_files(&self) {
        let mut counts = self.counts.get();
        counts.files = [0; 2];
        counts.dead = [0; 5];
        counts.run_files = [self.files.len() as u64, u64::from(self.listed.count)];
        let origin = self.origin.borrow();
        for f in self.files.values() {
            counts.files[0] += f.end;
            counts.files[1] += self.live(f);
            let stream = origin.get(&f.number).copied().unwrap_or(4);
            counts.dead[stream] += self.used(f).saturating_sub(self.live(f));
        }
        self.counts.set(counts);
    }

    /// Each file of parts' referenced bytes: the parts and table pages the list reaches in
    /// it. A value file's are kept by the jobs that write and drop its pointers.
    fn reference<F: FileLayer + RunFiles>(&mut self, files: &mut F) -> Result<(), Refusal> {
        for f in self.files.values_mut().filter(|f| !f.values) {
            f.referenced = 0;
        }
        let (mut reached, mut held) = (Vec::new(), std::collections::BTreeSet::new());
        for at in 0..self.list.len() {
            let parts = self.load(files, at)?;
            reached.extend(parts.iter().map(|p| (p.file, u64::from(p.length))));
            let io = PageIo {
                parts: self,
                files,
                out: None,
            };
            let pages = Table::new(io).pages(self.list[at].root)?;
            // Seeded: cleaning leaves pages behind and retires their file all the same.
            #[cfg(any(test, feature = "observe"))]
            let pages: Vec<_> = match (self.seed, self.emptying()) {
                (super::Seed::PartsOnly, Some(file)) => {
                    pages.into_iter().filter(|r| r.file != file).collect()
                }
                _ => pages,
            };
            reached.extend(pages.iter().map(|r| (r.file, PAGE as u64)));
            held.extend(pages.iter().map(|r| (r.file, r.offset)));
        }
        // The writer keeps the pages its tables reach, not those a slice replaced.
        self.pages
            .borrow_mut()
            .retain(|place, _| held.contains(place));
        for (file, bytes) in reached {
            let f = self.files.get_mut(&file).filter(|f| !f.values);
            let f = f.ok_or_else(|| {
                crate::format::damage("a table names a run file of parts the layout does not list")
            })?;
            f.referenced += bytes;
        }
        Ok(())
    }
}

/// Whether a part of a run older than the output lies within `part`'s interval, so its
/// deletes may hide a key there.
fn overlaps(older: &[&[Part]], part: &Part) -> bool {
    older.iter().any(|list| {
        let at = list.partition_point(|p| p.last < part.first);
        list.get(at).is_some_and(|p| p.first <= part.last)
    })
}

/// The rows given to the cutter and not yet written, and the parts written so far.
struct Writer {
    held: VecDeque<Row>,
    /// The bytes of keys and values `held` holds.
    bytes: u64,
    output: Vec<Part>,
    charge: Charge,
    family: usize,
    last: u64,
}

impl Writer {
    fn row(
        &mut self,
        cutter: &mut Cutter<'_>,
        families: &super::super::parts::Families,
        key: Vec<u8>,
        value: Option<Vec<u8>>,
        hash: Option<u32>,
        pointer: bool,
    ) {
        let family = families.of(&key);
        if family != self.family {
            (self.family, self.charge) = (family, Charge::default());
        }
        let charge = self.charge.of(&key, value.as_deref());
        cutter.row(&key, charge);
        self.bytes += row_bytes(&key, value.as_deref());
        self.held.push_back(Row {
            key,
            value,
            hash,
            charge,
            pointer,
        });
    }
}

fn row_bytes(key: &[u8], value: Option<&[u8]>) -> u64 {
    (key.len() + value.map_or(0, <[u8]>::len)) as u64
}

impl Row {
    fn bytes(&self) -> u64 {
        row_bytes(&self.key, self.value.as_deref())
    }
}

/// A row of a component as a merge yields it: key, value, pointer or a delete, key-checksum
/// and the form its value takes.
type Merged = (Vec<u8>, Option<Vec<u8>>, Option<u32>, Form);

/// How far a job's walk goes: the bytes after which it stops at a part's end, the last key
/// a previous slice's output holds and the families keeping a small part in it, the parts
/// that must be rewritten rather than moved, and the first run older than the output.
pub(crate) struct Walk<'w> {
    pub(crate) stop: u64,
    pub(crate) after: Option<&'w [u8]>,
    pub(crate) kept: &'w [usize],
    pub(crate) fixed: &'w [(u32, u64)],
    pub(crate) to: usize,
}

/// What a walk wrote: its output parts in key order, and where it stopped, the last key
/// they hold and the families keeping a small part; and the pointers it wrote and dropped,
/// which change value files' referenced bytes at the keys the published root holds.
pub(crate) struct Written {
    pub(crate) output: Vec<Part>,
    pub(crate) stopped: Option<Vec<u8>>,
    pub(crate) kept: Vec<usize>,
    pub(crate) changes: Vec<Change>,
}

impl Written {
    fn stopped(writer: Writer, after: Vec<u8>, cutter: &Cutter<'_>, changes: Vec<Change>) -> Self {
        Self {
            output: writer.output,
            stopped: Some(after),
            kept: cutter.kept(),
            changes,
        }
    }
}

/// A component's rows, the newest version of each key winning, read through the frozen
/// log's keys and one cursor an input: what it holds is a block a cursor.
struct Merge<'f> {
    log: &'f [(&'f [u8], Option<&'f [u8]>)],
    chains: Vec<Chain>,
}

impl<'f> Merge<'f> {
    /// `parts` are (input, index), sorted, newest input first.
    fn new(
        log: &'f [(&'f [u8], Option<&'f [u8]>)],
        inputs: &[&[Part]],
        parts: &[(usize, usize)],
    ) -> Self {
        let mut chains = Vec::new();
        let mut at = 0;
        while at < parts.len() {
            let input = parts[at].0;
            let mut list = Vec::new();
            while at < parts.len() && parts[at].0 == input {
                list.push(inputs[input][parts[at].1].clone());
                at += 1;
            }
            chains.push(Chain::whole(list, 256 << 10));
        }
        Self { log, chains }
    }

    /// The next row; each older version of its key it passes that holds a pointer is
    /// dropped, and its length goes to `changes`.
    fn next<F: FileLayer + RunFiles>(
        &mut self,
        parts: &Parts,
        files: &mut F,
        changes: &mut Vec<Change>,
    ) -> Result<Option<Merged>, Refusal> {
        let unbounded = (std::ops::Bound::Unbounded, std::ops::Bound::Unbounded);
        for chain in &mut self.chains {
            chain.fill(parts, files, unbounded)?;
        }
        // The least key, from the newest source that holds it.
        let mut best: Option<(&[u8], usize)> = self.log.first().map(|row| (row.0, 0));
        for (at, chain) in self.chains.iter().enumerate() {
            if let Some((key, _)) = chain.entry() {
                if best.is_none_or(|(least, _)| key < least) {
                    best = Some((key, at + 1));
                }
            }
        }
        let Some((_, from)) = best else {
            return Ok(None);
        };
        let row: Merged = match from {
            0 => {
                let (key, value) = self.log[0];
                (key.to_vec(), value.map(<[u8]>::to_vec), None, Form::Log)
            }
            _ => {
                let chain = &self.chains[from - 1];
                let (key, value) = chain.entry().expect("an entry");
                let form = match chain.pointer() {
                    true => Form::Pointer,
                    false => Form::Inline,
                };
                let row = (key.to_vec(), value.map(<[u8]>::to_vec), chain.hash());
                (row.0, row.1, row.2, form)
            }
        };
        if self.log.first().is_some_and(|r| r.0 == row.0.as_slice()) {
            self.log = &self.log[1..];
        }
        for (at, chain) in self.chains.iter_mut().enumerate() {
            let Some((key, value)) = chain.entry() else {
                continue;
            };
            if key != row.0.as_slice() {
                continue;
            }
            if at + 1 != from && chain.pointer() {
                let pointer = super::values::Pointer::decode(value.unwrap_or_default())?;
                changes.push(Change {
                    key: row.0.clone(),
                    file: pointer.file,
                    bytes: -i64::from(pointer.length),
                });
            }
            chain.advance();
        }
        Ok(Some(row))
    }
}

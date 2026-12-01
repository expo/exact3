//! A job's walk over its components, which goes on across calls (LLP 1172.026.004.002.003
//! §9). Each component of the plan is rewritten through the cutter or moved, its rows read
//! through a cursor an input as they are written. A call walks until the writes held for
//! appending reach a call's appends or its next read would cross the allowance, then
//! keeps where the plan, the cutter, the writer and the component in progress stand, and
//! the next call goes on from there. What a walk reads and writes does not depend on where
//! its calls end, so its output is the output of a walk made in one call.
use super::super::parts::{Cut, Cutter, Keys, Part, Plan, Planned, Step};
use super::read::Chain;
use super::values::{Change, Form};
use super::write::{Appends, Writer};
use super::{Frozen, Parts, RunFiles};
use exact_store_api::Refusal;
use exact_store_files::FileLayer;
use std::collections::VecDeque;
use std::ops::Range;
use std::task::Poll;

/// How far a job's walk goes: the bytes after which it stops at a part's end, the last key
/// a previous slice's output holds and the families keeping a small part in it, the parts
/// that must be rewritten rather than moved, the first run older than the output, and the
/// commit its parts state.
pub(crate) struct Walk {
    pub(crate) stop: u64,
    pub(crate) after: Option<Vec<u8>>,
    pub(crate) kept: Vec<usize>,
    pub(crate) fixed: Vec<(u32, u64)>,
    pub(crate) to: usize,
    pub(crate) last: u64,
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

/// A walk between two of its calls: where its plan and cutter stand, the rows the writer
/// holds and the parts it wrote, the pointers it wrote and dropped, and the component it
/// is rewriting.
pub(crate) struct Walking {
    walk: Walk,
    plan: Option<Planned>,
    cut: Option<Cut>,
    writer: Writer,
    changes: Vec<Change>,
    merge: Option<Merge>,
    pending: Option<(Merged, usize)>,
    finishing: bool,
}

impl Walking {
    pub(crate) fn new(walk: Walk) -> Self {
        let last = walk.last;
        Self {
            walk,
            plan: None,
            cut: None,
            writer: Writer::new(last),
            changes: Vec::new(),
            merge: None,
            pending: None,
            finishing: false,
        }
    }

    /// The bytes of keys and values the walk holds between calls.
    pub(crate) fn held(&self) -> u64 {
        self.writer.bytes
    }
}

pub(crate) const READ_WINDOW: usize = 64 << 10;

/// A row of a component as a merge yields it: key, value, pointer or a delete, key-checksum
/// and the form its value takes.
type Merged = (Vec<u8>, Option<Vec<u8>>, Option<u32>, Form);

impl Parts {
    /// Goes on with the walk `w` over `inputs`, the log `frozen` and the runs `older` than
    /// the output, which are those it began over. Answers what it wrote once it ends, or
    /// once `w.walk.stop` bytes are appended at the end of a part it has written; then the
    /// rows it holds past that part are read again by the next slice. Answers `None` where
    /// the call's share is done and the walk goes on in the next.
    pub(crate) fn walk<F: FileLayer + RunFiles>(
        &self,
        files: &mut F,
        inputs: &[&[Part]],
        older: &[&[Part]],
        frozen: Option<&Frozen<'_>>,
        out: &mut Appends,
        w: &mut Walking,
    ) -> Result<Option<Written>, Refusal> {
        let families = self.families.clone();
        let log = frozen.map(|f| f as &dyn Keys);
        #[cfg(any(test, feature = "observe"))]
        let plan_resumed = w.plan.is_some();
        let mut plan = match w.plan.take() {
            Some(planned) => Plan::restore(log, inputs, &families, planned),
            None => {
                let mut plan = Plan::new(log, inputs, &families);
                plan.fixed = w.walk.fixed.clone();
                #[cfg(any(test, feature = "observe"))]
                {
                    plan.seed = match self.seed {
                        super::Seed::RewriteAll => super::super::parts::Seed::RewriteAll,
                        super::Seed::FirstKeyOnly => super::super::parts::Seed::FirstKeyOnly,
                        _ => super::super::parts::Seed::None,
                    };
                }
                plan
            }
        };
        let mut cutter = match w.cut.take() {
            Some(cut) => Cutter::restore(&families, older, cut),
            None => {
                #[allow(unused_mut)]
                let mut limits = self.limits();
                #[cfg(any(test, feature = "observe"))]
                if self.seed == super::Seed::NoFloor {
                    limits.floor = 0;
                }
                let mut cutter = Cutter::new(limits, &families, older);
                if let Some(after) = &w.walk.after {
                    cutter.resume(after, &w.walk.kept);
                }
                #[cfg(any(test, feature = "observe"))]
                {
                    cutter.seed = match self.seed {
                        super::Seed::NoGapCut => super::super::parts::Seed::NoGapCut,
                        _ => super::super::parts::Seed::None,
                    };
                }
                cutter
            }
        };
        let rows = frozen.map_or(&[][..], |f| &f.0[..]);
        // Seeded: a walk that goes on reads its component's inputs again from their start.
        #[cfg(any(test, feature = "observe"))]
        if let (super::Seed::ReReads, Some(component), true) =
            (self.seed, &mut w.merge, plan_resumed)
        {
            component.reread(self, files)?;
        }
        let walked = self.walk_on(files, inputs, older, rows, out, w, &mut plan, &mut cutter);
        if let Ok(None) = walked {
            // Seeded: a call ends the part it is writing at its end.
            #[cfg(any(test, feature = "observe"))]
            if self.seed == super::Seed::CutAtCall {
                cutter.finish();
                self.drain(files, inputs, &mut cutter, &mut w.writer, out)?;
            }
            (w.plan, w.cut) = (Some(plan.suspend()), Some(cutter.suspend()));
        }
        walked
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_on<F: FileLayer + RunFiles>(
        &self,
        files: &mut F,
        inputs: &[&[Part]],
        older: &[&[Part]],
        rows: &[(&[u8], Option<&[u8]>)],
        out: &mut Appends,
        w: &mut Walking,
        plan: &mut Plan<'_>,
        cutter: &mut Cutter<'_>,
    ) -> Result<Option<Written>, Refusal> {
        let families = self.families.clone();
        let Walking {
            walk,
            writer,
            changes,
            merge,
            pending,
            finishing,
            ..
        } = w;
        while !*finishing {
            if !self.drain(files, inputs, cutter, writer, out)? {
                return Ok(None);
            }
            if let Some(written) = stopped(walk.stop, out, writer, cutter, changes) {
                return Ok(Some(written));
            }
            if self.paused() {
                return Ok(None);
            }
            if let Some(component) = merge {
                loop {
                    if pending.is_none() {
                        let row = match &mut component.collected {
                            Some(all) => Poll::Ready(all.pop_front()),
                            None => component.next(self, files, rows, changes)?,
                        };
                        match row {
                            Poll::Ready(Some(row)) => *pending = Some((row, walk.to)),
                            Poll::Ready(None) => break,
                            Poll::Pending => return Ok(None),
                        }
                    }
                    let ((key, value, _, _), older) = pending.as_mut().unwrap();
                    if value.is_none() {
                        match self.keeps_delete(files, older, key)? {
                            Some(true) => {}
                            Some(false) => {
                                pending.take();
                                continue;
                            }
                            None => return Ok(None),
                        }
                    }
                    let ((key, value, hash, form), _) = pending.take().unwrap();
                    let (value, pointer) = self.apart(files, out, &key, value, form, changes)?;
                    writer.row(cutter, &families, key, value, hash, pointer);
                    self.note_held(writer.held.len() as u64, writer.bytes);
                    if !self.drain(files, inputs, cutter, writer, out)? {
                        return Ok(None);
                    }
                    if let Some(written) = stopped(walk.stop, out, writer, cutter, changes) {
                        return Ok(Some(written));
                    }
                    if self.paused() {
                        return Ok(None);
                    }
                }
                *merge = None;
            } else {
                let remain = |part: &Part| overlaps(older, part);
                let Some(step) = plan.next(remain) else {
                    *finishing = true;
                    break;
                };
                match step {
                    Step::Move(input, index) => {
                        #[cfg(any(test, feature = "observe"))]
                        if self.seed == super::Seed::CopyMove {
                            let part = inputs[input][index].clone();
                            for (key, value, hash, pointer) in self.rows(files, &[part])? {
                                writer.row(cutter, &families, key, value, hash, pointer);
                            }
                            self.drain(files, inputs, cutter, writer, out)?;
                            continue;
                        }
                        cutter.moved(input, index, &inputs[input][index]);
                    }
                    Step::Rewrite { log, parts } => {
                        #[allow(unused_mut)]
                        let mut component = Merge::new(log, inputs, &parts, self.merge_window());
                        #[cfg(any(test, feature = "observe"))]
                        if self.seed == super::Seed::CollectComponent {
                            let mut all = VecDeque::new();
                            while let Poll::Ready(Some(row)) =
                                component.next(self, files, rows, changes)?
                            {
                                all.push_back(row);
                            }
                            let bytes = (all.iter())
                                .map(|r| super::write::row_bytes(&r.0, r.1.as_deref()))
                                .sum();
                            self.note_held(all.len() as u64, bytes);
                            component.collected = Some(all);
                        }
                        *merge = Some(component);
                        continue;
                    }
                }
            }
            self.drain(files, inputs, cutter, writer, out)?;
            if let Some(written) = stopped(walk.stop, out, writer, cutter, changes) {
                return Ok(Some(written));
            }
            if self.paused() {
                return Ok(None);
            }
        }
        cutter.finish();
        if !self.drain(files, inputs, cutter, writer, out)? {
            return Ok(None);
        }
        Ok(Some(Written {
            output: std::mem::take(&mut writer.output),
            stopped: None,
            kept: Vec::new(),
            changes: std::mem::take(changes),
        }))
    }

    fn merge_window(&self) -> usize {
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::BuiltWhole {
            return 256 << 10;
        }
        READ_WINDOW
    }

    /// Whether a delete is written: where a run older than the output may hold its key.
    fn keeps_delete<F: FileLayer + RunFiles>(
        &self,
        files: &mut F,
        to: &mut usize,
        key: &[u8],
    ) -> Result<Option<bool>, Refusal> {
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::DropDeletes {
            return Ok(Some(false));
        }
        self.may_hold(files, to, key)
    }

    /// Raises the high-water mark of rows and bytes a job holds.
    #[inline]
    pub(crate) fn note_held(&self, _rows: u64, _bytes: u64) {
        #[cfg(any(test, feature = "observe"))]
        {
            let mut counts = self.counts.get();
            counts.held[0] = counts.held[0].max(_rows);
            counts.held[1] = counts.held[1].max(_bytes);
            self.counts.set(counts);
        }
    }
}

/// What a walk wrote where `stop` bytes are appended at the end of a part it has written.
fn stopped(
    stop: u64,
    out: &Appends,
    writer: &mut Writer,
    cutter: &Cutter<'_>,
    changes: &mut Vec<Change>,
) -> Option<Written> {
    let done = out.total() >= stop;
    let last = writer.output.last().filter(|_| done);
    let after = last.map(|part| part.last.clone())?;
    Some(Written {
        output: std::mem::take(&mut writer.output),
        stopped: Some(after),
        kept: cutter.kept(),
        changes: std::mem::take(changes),
    })
}

/// Whether a part of a run older than the output lies within `part`'s interval, so its
/// deletes may hide a key there.
fn overlaps(older: &[&[Part]], part: &Part) -> bool {
    older.iter().any(|list| {
        let at = list.partition_point(|p| p.last < part.first);
        list.get(at).is_some_and(|p| p.first <= part.last)
    })
}

/// A component's rows, the newest version of each key winning, read through the frozen
/// log's keys `log` and one cursor an input: what it holds is a block a cursor. Seeded, its
/// rows collected before they are written.
struct Merge {
    log: Range<usize>,
    chains: Vec<Chain>,
    collected: Option<VecDeque<Merged>>,
    /// The last key it yielded, for a seed that reads its parts again.
    #[cfg(any(test, feature = "observe"))]
    last: Option<Vec<u8>>,
}

impl Merge {
    /// `parts` are (input, index), sorted, newest input first.
    fn new(log: Range<usize>, inputs: &[&[Part]], parts: &[(usize, usize)], window: usize) -> Self {
        let mut chains = Vec::new();
        let mut at = 0;
        while at < parts.len() {
            let input = parts[at].0;
            let mut list = Vec::new();
            while at < parts.len() && parts[at].0 == input {
                list.push(inputs[input][parts[at].1].clone());
                at += 1;
            }
            chains.push(Chain::whole(list, window));
        }
        Self {
            log,
            chains,
            collected: None,
            #[cfg(any(test, feature = "observe"))]
            last: None,
        }
    }

    /// Seeded: reads each part it is in again from its start up to the last key it
    /// yielded.
    #[cfg(any(test, feature = "observe"))]
    fn reread<F: FileLayer + RunFiles>(
        &mut self,
        parts: &Parts,
        files: &mut F,
    ) -> Result<(), Refusal> {
        let unbounded = (std::ops::Bound::Unbounded, std::ops::Bound::Unbounded);
        for chain in &mut self.chains {
            chain.reopen();
            loop {
                chain.fill(parts, files, unbounded)?;
                match chain.entry() {
                    Some((key, _)) if Some(key) <= self.last.as_deref() => chain.advance(),
                    _ => break,
                }
            }
        }
        Ok(())
    }

    /// The next row, `rows` the log the plan indexes; each older version of its key it
    /// passes that holds a pointer is dropped, and its length goes to `changes`.
    fn next<F: FileLayer + RunFiles>(
        &mut self,
        parts: &Parts,
        files: &mut F,
        rows: &[(&[u8], Option<&[u8]>)],
        changes: &mut Vec<Change>,
    ) -> Result<Poll<Option<Merged>>, Refusal> {
        let unbounded = (std::ops::Bound::Unbounded, std::ops::Bound::Unbounded);
        for chain in &mut self.chains {
            #[cfg(any(test, feature = "observe"))]
            if matches!(
                parts.seed,
                super::Seed::BuiltWhole | super::Seed::CollectComponent
            ) {
                chain.fill(parts, files, unbounded)?;
                continue;
            }
            if !chain.fill_job(parts, files, unbounded)? {
                return Ok(Poll::Pending);
            }
        }
        let log = &rows[self.log.clone()];
        // The least key, from the newest source that holds it.
        let mut best: Option<(&[u8], usize)> = log.first().map(|row| (row.0, 0));
        for (at, chain) in self.chains.iter().enumerate() {
            if let Some((key, _)) = chain.entry() {
                if best.is_none_or(|(least, _)| key < least) {
                    best = Some((key, at + 1));
                }
            }
        }
        let Some((_, from)) = best else {
            return Ok(Poll::Ready(None));
        };
        let row: Merged = match from {
            0 => {
                let (key, value) = log[0];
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
        if log.first().is_some_and(|r| r.0 == row.0.as_slice()) {
            self.log.start += 1;
        }
        #[cfg(any(test, feature = "observe"))]
        {
            self.last = Some(row.0.clone());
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
        Ok(Poll::Ready(Some(row)))
    }
}

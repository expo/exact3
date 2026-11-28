//! Cleaning of value files (LLP 1172.026.004.002.002 §2.6). A relocation copies a value
//! file's live values to the value stream's open file, rewrites each part that points into
//! it with the new pointers, writes the changed table paths and publishes; the publication
//! that drops the file's last listed pointer retires it.
//!
//! A part's value-file set only suggests that it names a file. Each candidate is confirmed
//! by reading its rows within its listed interval, and what it names is kept by its place
//! and listed interval, so a part is read once however many choices consult it. R, the
//! part bytes a relocation rewrites, is the whole plan's: a slice stops once 3 MiB are
//! appended, and a part that names more of the file than a slice holds is rewritten again
//! by the next. A file is eligible when R is at most half its dead bytes and at most 8 MiB,
//! and the eligible file freeing the most dead bytes less R is taken, older on a tie.
//!
//! A file whose R exceeds that bound is marked. While the run files are over the space
//! bound, or the value files over 1.5 times their referenced bytes with no eligible file, a
//! merge is owed over the parts that name the deadest marked file at least half dead: the
//! same rewrite, taken whatever its R, in slices, each candidate confirmed.
//!
//! Value cleaning has its own `stalled` mark: a choice that finds no file, or a slice that
//! moves nothing, stops it until the next ordinary job. It waits for a merge in progress
//! and for the part streams' cleaning, and they for it.
use super::read::{Chain, PageIo};
use super::spare::VALUES;
use super::values::{Change, Pointer};
use super::write::{Appends, Cause, Encoder};
use super::{Parts, RunFiles};
use crate::format::UNIT;
use crate::maintenance::Job;
use crate::{required_writer, WebStore};
use exact_store_api::Refusal;
use exact_store_files::{FileInventory, FileLayer};
use std::collections::BTreeSet;
use std::ops::Bound;
use std::rc::Rc;

use super::super::parts::table::Table;
use super::super::parts::Part;

/// A row as a relocation reads it: key, value or pointer, key-checksum, and whether it
/// holds a pointer.
type Row = (Vec<u8>, Option<Vec<u8>>, Option<u32>, bool);

/// The value file a relocation empties: whether it is the owed merge of a marked file, and
/// the plan's R and the bound it was taken under.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Relocating {
    pub(crate) file: u32,
    forced: bool,
    plan: u64,
    bound: u64,
    rewritten: u64,
    /// The file's bytes when it was taken.
    used: u64,
    /// Seeded: a part naming the file was passed over, its pointers counted as moved.
    skipped: bool,
}

/// What a choice found.
enum Choice {
    /// Candidates remain unconfirmed: this slice read its share of them.
    Confirming,
    None,
    File(Relocating),
}

impl Parts {
    /// The value files' bytes past their header unit, and their referenced bytes.
    fn value_totals(&self) -> (u64, u64) {
        let files = self.files.values().filter(|f| f.values);
        files.fold((0, 0), |(used, referenced), f| {
            (used + self.used(f), referenced + f.referenced)
        })
    }

    /// The space bound's figures: every run file at its physical length, and the bytes
    /// listed parts, table pages, list pages and pointers name (LLP 1172.026.004.002.002
    /// §3.2).
    pub(crate) fn space(&self) -> (u64, u64) {
        self.files
            .values()
            .fold((0, 0), |(physical, referenced), f| {
                (physical + self.used(f) + UNIT, referenced + self.live(f))
            })
    }

    /// Whether the run files are over the bound a commit is admitted under: twice their
    /// referenced bytes plus 16 MiB for a bulk commit, three times plus 32 MiB for a light
    /// one. The slack is in bytes, not seals, so a store of small seals is not bound while
    /// it is empty.
    pub(crate) fn over(&self, light: bool) -> bool {
        let (physical, referenced) = self.space();
        let (times, slack) = if light { (3, 32 << 20) } else { (2, 16 << 20) };
        physical > times * referenced + slack
    }

    /// Whether the space bound binds: a bulk commit is refused.
    pub(crate) fn binds(&self) -> bool {
        self.over(false)
    }

    /// The dead bytes the value files may hold at rest: an eighth of what they reference,
    /// at least 2 MiB and at most 16 MiB.
    fn rest_allowance(&self, referenced: u64) -> u64 {
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::FlatRestAllowance {
            return self.seal;
        }
        (referenced / 8).clamp(self.seal / 8, self.seal)
    }

    /// How dead a value file must be to be taken: half while the worker serves requests, a
    /// quarter at rest, any dead byte while the space bound binds.
    fn least_dead(&self) -> (u64, u64) {
        #[cfg(any(test, feature = "observe"))]
        match self.seed {
            super::Seed::FlatValueTrigger => return (1, 4),
            super::Seed::FullestValuesFirst => return (0, 1),
            _ => {}
        }
        match (self.binds(), self.serving) {
            (true, _) => (0, 1),
            (false, true) => (1, 2),
            (false, false) => (1, 4),
        }
    }

    /// Value cleaning stops until the next ordinary job; seeded, so does the part streams'.
    fn stall_values(&mut self) {
        (self.values_stalled, self.relocating) = (true, None);
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::SharedStalled {
            self.stalled = true;
        }
    }

    fn value_stalled(&self) -> bool {
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::SharedStalled {
            return self.stalled || self.values_stalled;
        }
        self.values_stalled
    }

    /// Whether value cleaning is owed: one in progress; or the value files over 1.5 times
    /// their referenced bytes with more than 4 MiB dead, over the space bound, or at rest
    /// past the rest allowance, with a file dead enough to take.
    pub(crate) fn values_owed(&self) -> bool {
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::NoCleaning {
            return false;
        }
        if self.merging.is_some() || self.cleaning.is_some() || self.value_stalled() {
            return false;
        }
        if self.relocating.is_some() {
            return true;
        }
        let (used, referenced) = self.value_totals();
        let dead = used.saturating_sub(referenced);
        let over = used * 2 > referenced * 3 && dead > self.seal / 4;
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::FlatValueTrigger {
            return (over || dead > self.seal) && self.candidates().next().is_some();
        }
        let rest = !self.serving && dead > self.rest_allowance(referenced);
        (over || self.binds() || rest) && self.candidates().next().is_some()
    }

    /// The sealed or open value files dead enough to take.
    fn candidates(&self) -> impl Iterator<Item = &super::RunFile> + Clone {
        let (n, d) = self.least_dead();
        self.files.values().filter(move |f| {
            let dead = self.used(f).saturating_sub(f.referenced);
            f.values && dead > 0 && dead * d >= self.used(f) * n
        })
    }

    /// The pointers of `part` within its listed interval, in key order, read once and kept
    /// by its place and interval.
    fn confirm<F: FileLayer + RunFiles>(
        &self,
        files: &mut F,
        part: &Part,
    ) -> Result<Rc<Vec<Pointer>>, Refusal> {
        let place = (part.file, part.offset, part.first.clone());
        if let Some(named) = self.confirmed.borrow().get(&place) {
            return Ok(named.clone());
        }
        let rows = self.listed_rows(files, part)?;
        let mut named = Vec::new();
        for (_, value, _, pointer) in &rows {
            if let (Some(value), true) = (value, pointer) {
                named.push(Pointer::decode(value)?);
            }
        }
        let named = Rc::new(named);
        self.confirmed.borrow_mut().insert(place, named.clone());
        self.count_values(4, u64::from(part.length));
        Ok(named)
    }

    /// The rows of `part` within its listed interval, each with whether it holds a pointer.
    fn listed_rows<F: FileLayer + RunFiles>(
        &self,
        files: &mut F,
        part: &Part,
    ) -> Result<Vec<Row>, Refusal> {
        let bounds = (
            Bound::Included(part.first.as_slice()),
            Bound::Included(part.last.as_slice()),
        );
        let mut chain = Chain::new(Rc::new(vec![part.clone()]), bounds, false, false, 256 << 10);
        let mut rows = Vec::new();
        loop {
            chain.fill(self, files, bounds)?;
            let Some((key, value)) = chain.entry() else {
                break;
            };
            let row = (key.to_vec(), value.map(<[u8]>::to_vec), chain.hash());
            rows.push((row.0, row.1, row.2, chain.pointer()));
            chain.advance();
        }
        Ok(rows)
    }

    /// The listed parts whose set suggests `file`, in the order a relocation takes them.
    fn suggesting(&self, file: u32) -> Vec<Part> {
        let bit = 1u64 << (file % 64);
        let lists = self.list.iter().map(|run| run.held.borrow().clone());
        let lists: Vec<_> = lists.map(|l| l.expect("a loaded run")).collect();
        let parts = lists.iter().flat_map(|l| l.iter());
        parts.filter(|p| p.named & bit != 0).cloned().collect()
    }

    /// The part bytes relocating `file` rewrites, by the plan its slices follow, and the
    /// slices: a slice stops before a value that would carry it past its stop, and a part
    /// it moved values of is rewritten whenever a slice ends within it and again when its
    /// values end.
    fn plan(&self, parts: &[(u64, Vec<u64>)]) -> (u64, u64) {
        let stop = self.stop();
        let (mut r, mut total, mut slices) = (0, 0, 1);
        for (length, values) in parts {
            let mut moved = false;
            for &value in values {
                if total + value > stop && total > 0 {
                    r += if moved { *length } else { 0 };
                    (total, slices) = (0, slices + 1);
                }
                (total, moved) = (total + value, true);
            }
            if moved {
                (r, total) = (r + length, total + length);
            }
        }
        (r, slices)
    }

    /// The file to relocate: the eligible file freeing the most dead bytes less R, older on
    /// a tie; else the owed merge of the deadest marked file at least half dead, where the
    /// space bound binds or the value files are over 1.5 times their referenced bytes.
    fn choose<F: FileLayer + RunFiles>(&mut self, files: &mut F) -> Result<Choice, Refusal> {
        let candidates: Vec<super::RunFile> = self.candidates().copied().collect();
        // Confirm the parts any candidate's bit suggests, within a slice's reading.
        let mut read = 0;
        for f in &candidates {
            for part in self.suggesting(f.number) {
                let place = (part.file, part.offset, part.first.clone());
                if self.confirmed.borrow().contains_key(&place) {
                    continue;
                }
                // A slice reads at most a seal (16 MiB) of candidates.
                if read >= self.seal {
                    return Ok(Choice::Confirming);
                }
                read += u64::from(part.length);
                self.confirm(files, &part)?;
            }
        }
        let listed: BTreeSet<(u32, u64)> = (self.list.iter())
            .flat_map(|run| run.held.borrow().clone().expect("a loaded run").to_vec())
            .map(|p| (p.file, p.offset))
            .collect();
        (self.confirmed.get_mut()).retain(|place, _| listed.contains(&(place.0, place.1)));
        self.marked.clear();
        let mut best: Option<(i128, Relocating)> = None;
        let mut marked: Option<(u64, Relocating)> = None;
        for f in &candidates {
            let dead = self.used(f).saturating_sub(f.referenced);
            let (r, slices) = self.planned(f.number);
            // Each slice's publication pads the destination to a unit, which the relocation
            // leaves dead: a file whose dead bytes are padding is not worth a relocation.
            let pad = slices * UNIT;
            let bound = (dead / 2).min(self.seal / 2);
            let taken = Relocating {
                file: f.number,
                forced: false,
                plan: r,
                bound,
                rewritten: 0,
                used: self.used(f),
                skipped: false,
            };
            // Seeded: the fullest file first, eligible or not.
            #[cfg(any(test, feature = "observe"))]
            let bound = match self.seed {
                super::Seed::FullestValuesFirst => u64::MAX,
                _ => bound,
            };
            if r + pad <= bound {
                let gain = i128::from(dead) - i128::from(r + pad);
                // Seeded: the fullest file first.
                #[cfg(any(test, feature = "observe"))]
                let gain = match self.seed {
                    super::Seed::FullestValuesFirst => -i128::from(dead),
                    _ => gain,
                };
                if best.as_ref().is_none_or(|b| gain > b.0) {
                    best = Some((gain, taken));
                }
                continue;
            }
            self.marked.insert(f.number);
            if marked.as_ref().is_none_or(|m| dead > m.0) {
                marked = Some((dead, taken));
            }
        }
        if let Some((_, taken)) = best {
            return Ok(Choice::File(taken));
        }
        #[cfg(any(test, feature = "observe"))]
        let marked = marked.filter(|_| self.seed != super::Seed::NoOwedMerge);
        Ok(match marked {
            Some((_, taken)) if self.binds() => Choice::File(Relocating {
                forced: true,
                ..taken
            }),
            _ => Choice::None,
        })
    }

    /// R for `file` by the plan, over the parts confirmed to name it, and the plan's
    /// slices; seeded, R over the parts its bit suggests, each counted once.
    fn planned(&self, file: u32) -> (u64, u64) {
        let parts = self.suggesting(file);
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::SetOnlyR {
            return (parts.iter().map(|p| u64::from(p.length)).sum(), 1);
        }
        let confirmed = self.confirmed.borrow();
        let plan: Vec<(u64, Vec<u64>)> = (parts.iter())
            .filter_map(|p| {
                let named = confirmed.get(&(p.file, p.offset, p.first.clone()))?;
                let values: Vec<u64> = (named.iter())
                    .filter(|n| n.file == file)
                    .map(|n| u64::from(n.length))
                    .collect();
                (!values.is_empty()).then_some((u64::from(p.length), values))
            })
            .collect();
        self.plan(&plan)
    }

    /// One slice of value cleaning, published.
    pub(crate) fn clean_values<F: FileLayer + FileInventory + RunFiles>(
        &mut self,
        s: &mut WebStore<F>,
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
        let mut victim = match self.relocating {
            Some(r) if self.files.contains_key(&r.file) => r,
            _ => match self.choose(files)? {
                Choice::Confirming => return Ok(()),
                Choice::None => {
                    self.stall_values();
                    return Ok(());
                }
                Choice::File(r) => r,
            },
        };
        // In progress from its first slice, so a failure resumes it.
        self.relocating = Some(victim);
        // The file is sealed before its values move.
        if self.streams[VALUES].open == Some(victim.file) {
            self.streams[VALUES].open = None;
        }
        let mut out = self.appends(2, s.ahead);
        out.apart = Some(Box::new(self.appends(VALUES, s.ahead)));
        let (mut changes, mut gone, mut moved, mut stopped) = (Vec::new(), Vec::new(), 0, false);
        let bit = 1u64 << (victim.file % 64);
        for at in 0..self.list.len() {
            if stopped {
                break;
            }
            let held = self.list[at].held.borrow().clone().expect("a loaded run");
            let (mut remove, mut insert) = (Vec::new(), Vec::new());
            let mut parts: Vec<Part> = held.to_vec();
            for (index, part) in held.iter().enumerate() {
                if part.named & bit == 0 {
                    continue;
                }
                let names = self.confirm(files, part)?;
                let names_it = names.iter().any(|n| n.file == victim.file);
                // Seeded: every candidate is rewritten, confirmed or not.
                #[cfg(any(test, feature = "observe"))]
                let names_it = names_it || self.seed == super::Seed::Unconfirmed;
                if !names_it {
                    continue;
                }
                // Seeded: the first part naming the file is passed over, its pointers counted
                // as moved.
                #[cfg(any(test, feature = "observe"))]
                if self.seed == super::Seed::SkipsOnePart && !victim.skipped {
                    victim.skipped = true;
                    for n in names.iter().filter(|n| n.file == victim.file) {
                        changes.push(Change {
                            key: part.first.clone(),
                            file: n.file,
                            bytes: -i64::from(n.length),
                        });
                    }
                    continue;
                }
                let before = out.total();
                let (rewritten, done, count) =
                    self.relocate(files, &mut out, part, victim.file, &mut changes)?;
                moved += count;
                if let Some(new) = rewritten {
                    victim.rewritten += u64::from(new.length);
                    self.count_values(1, u64::from(new.length));
                    self.count_values(0, out.total() - before - u64::from(new.length));
                    self.count_values(5, u64::from(count == 0));
                    remove.push(part.first.clone());
                    gone.push((part.file, part.offset));
                    parts[index] = new.clone();
                    insert.push(new);
                }
                if !done {
                    stopped = true;
                    break;
                }
            }
            if insert.is_empty() {
                continue;
            }
            let io = PageIo {
                parts: self,
                files,
                out: Some(&mut out),
            };
            let root = Table::new(io).rewrite(Some(self.list[at].root), &remove, &insert)?;
            let root = root.expect("a relocated table lists its parts");
            let adjacent = self.list[at].adjacent.get();
            let run = self.run_of(files, root, parts)?;
            run.adjacent.set(adjacent);
            self.list[at] = run;
        }
        self.forget(&gone);
        self.account(&changes, None)?;
        let none = Job {
            frozen: false,
            from: 0,
            to: 0,
        };
        let (stalled, values_stalled) = (self.stalled, self.values_stalled);
        let written = out.total();
        self.finish_job(s, &mut out, none, 2)?;
        (self.stalled, self.values_stalled) = (stalled, values_stalled);
        self.count_relocation(written, victim.forced);
        if !self.files.contains_key(&victim.file) {
            self.marked.remove(&victim.file);
        }
        if !self.files.contains_key(&victim.file) {
            self.relocating = None;
            self.count_retired(&victim);
        } else if moved == 0 {
            self.stall_values();
        } else {
            self.relocating = Some(victim);
        }
        Ok(())
    }

    /// Rewrites `part` with each pointer into `file` moved to the value stream, up to the
    /// slice's stop: the rewritten part, whether the part's pointers into it are all moved,
    /// and how many moved. A part none of whose pointers moved is not rewritten.
    fn relocate<F: FileLayer + RunFiles>(
        &self,
        files: &mut F,
        out: &mut Appends,
        part: &Part,
        file: u32,
        changes: &mut Vec<Change>,
    ) -> Result<(Option<Part>, bool, u64), Refusal> {
        let stop = self.stop();
        let rows = self.listed_rows(files, part)?;
        let (mut encoder, mut moved, mut done) = (Encoder::new(self.wide.clone()), 0, true);
        let mut named = Vec::new();
        #[cfg(any(test, feature = "observe"))]
        let mut last: Option<Pointer> = None;
        for (key, value, hash, pointer) in rows {
            let mut value = value;
            if let (Some(bytes), true) = (&value, pointer) {
                let p = Pointer::decode(bytes)?;
                if p.file == file && done {
                    let total = out.total();
                    if total + u64::from(p.length) > stop && total > 0 {
                        done = false;
                    } else {
                        let body = self.value(files, bytes)?;
                        let apart = out.apart.as_mut().expect("a relocation appends values");
                        let (to, offset) = apart.append(files, &body, Cause::Value)?;
                        #[allow(unused_mut)]
                        let mut new = Pointer {
                            file: to,
                            offset,
                            ..p
                        };
                        #[cfg(any(test, feature = "observe"))]
                        if let Some(seeded) = self.seeded_pointer(new, &mut last) {
                            match seeded {
                                Some(seeded) => new = seeded,
                                None => {
                                    moved += 1;
                                    continue;
                                }
                            }
                        }
                        changes.push(Change {
                            key: key.clone(),
                            file,
                            bytes: -i64::from(p.length),
                        });
                        changes.push(Change {
                            key: key.clone(),
                            file: to,
                            bytes: i64::from(p.length),
                        });
                        value = Some(new.encode());
                        moved += 1;
                    }
                }
                named.push(Pointer::decode(value.as_deref().unwrap_or_default())?);
            }
            encoder.push(&key, value.as_deref(), hash, pointer)?;
        }
        #[cfg(any(test, feature = "observe"))]
        let rewrite = moved > 0 || self.seed == super::Seed::Unconfirmed;
        #[cfg(not(any(test, feature = "observe")))]
        let rewrite = moved > 0;
        if !rewrite {
            return Ok((None, done, 0));
        }
        let (bytes, mut new) = encoder.finish(0)?;
        (new.file, new.offset) = out.append(files, &bytes, Cause::Part)?;
        let place = (new.file, new.offset, new.first.clone());
        self.confirmed.borrow_mut().insert(place, Rc::new(named));
        Ok((Some(new), done, moved))
    }

    /// Seeded: the relocated pointer `new` moved one byte on, its row dropped (`None`, its
    /// part's first relocated row alone), or the part's previous relocated pointer in its
    /// place; `None` where no seed applies.
    #[cfg(any(test, feature = "observe"))]
    #[allow(clippy::option_option)]
    fn seeded_pointer(&self, new: Pointer, last: &mut Option<Pointer>) -> Option<Option<Pointer>> {
        let previous = last.replace(new);
        match self.seed {
            super::Seed::RelocatedMoved => Some(Some(Pointer {
                offset: new.offset + 1,
                ..new
            })),
            super::Seed::RelocatedDropped if previous.is_none() => Some(None),
            super::Seed::RelocatedDuplicated => previous.map(Some),
            _ => None,
        }
    }

    #[inline]
    fn count_values(&self, _at: usize, _bytes: u64) {
        #[cfg(any(test, feature = "observe"))]
        {
            let mut counts = self.counts.get();
            counts.values[_at] += _bytes;
            self.counts.set(counts);
        }
    }

    #[inline]
    fn count_relocation(&self, _written: u64, _forced: bool) {
        #[cfg(any(test, feature = "observe"))]
        {
            let mut counts = self.counts.get();
            counts.slices += 1;
            counts.values[6] += 1;
            counts.values[3] += u64::from(_forced);
            counts.forced[0] += if _forced { _written } else { 0 };
            counts.largest = counts.largest.max(_written);
            self.counts.set(counts);
        }
    }

    #[inline]
    fn count_retired(&self, _r: &Relocating) {
        #[cfg(any(test, feature = "observe"))]
        {
            let mut counts = self.counts.get();
            counts.values[2] += 1;
            counts.forced[1] += if _r.forced { _r.used } else { 0 };
            let over = i64::try_from(_r.rewritten).unwrap_or(i64::MAX) - _r.plan as i64;
            counts.plan = counts.plan.max(over);
            if !_r.forced {
                counts.admitted = counts.admitted.max(_r.plan as i64 - _r.bound as i64);
            }
            self.counts.set(counts);
        }
    }
}

//! A merge published in slices (LLP 1172.026.004.002.000 §3, the layout's second slice).
//!
//! A merge between levels writes at most a slice's bytes a maintenance call, then
//! publishes a layout that is whole. Its output grows in the table of its oldest input:
//! that table lists the output's parts up to the last key the output holds, then the
//! oldest input's own parts above it; every newer input loses the range the output holds.
//! A part that straddles that key is listed again with its interval narrowed to the rows
//! above it, unwritten, and reads keep to a part's listed interval. So no run is added, and
//! each key is listed in each run at most once: a key the output holds is in the oldest
//! input's table alone, and a key above it is where it was. The next call goes on from that
//! key; a reopened store goes on from its layout, where the done part of the output meets
//! nothing and moves.
//!
//! While a merge is in progress the level rules choose no other merge. A flush lists a run
//! of its own ahead of it where the list has room, and otherwise waits for the merge to end.
//! A slice is charged to pacing as it is written.
use super::super::parts::table::Table;
use super::super::parts::Part;
use super::read::{Chain, PageIo};
use super::write::{Appends, Walk};
use super::{Frozen, Parts, Run};
use crate::maintenance::Job;
use exact_store_api::Refusal;
use exact_store_files::FileLayer;
use std::collections::BTreeSet;
use std::ops::Bound;
use std::rc::Rc;

/// A merge in progress: its inputs' places in the list, the last key its output holds,
/// the parts it narrowed, which it rewrites rather than moves, and the families keeping a
/// small part in its output.
pub(crate) struct Merging {
    /// Whether the merge is a flush, whose frozen log is retired at its end.
    frozen: bool,
    pub(crate) from: usize,
    pub(crate) to: usize,
    after: Vec<u8>,
    narrowed: Vec<(u32, u64)>,
    kept: Vec<usize>,
}

impl Parts {
    /// The bytes after which a slice stops at a part's end: three quarters of its bound,
    /// a quarter of a run file's seal, so the parts it releases last and its table pages
    /// stay within the bound.
    pub(crate) fn stop(&self) -> u64 {
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::PublishAtEnd {
            return u64::MAX;
        }
        #[cfg(any(test, feature = "observe"))]
        if self.slice != 0 {
            return self.slice;
        }
        self.seal / 16 * 3
    }

    /// One slice of the merge `job`, its tables written and its list in place; whether it
    /// began the merge.
    pub(crate) fn merge_slice<F: FileLayer + super::RunFiles>(
        &mut self,
        files: &mut F,
        lists: &[Rc<Vec<Part>>],
        job: Job,
        frozen: Option<&Frozen<'_>>,
        out: &mut Appends,
    ) -> Result<bool, Refusal> {
        let resume = self.merging.take();
        let resume = resume.filter(|m| (m.frozen, m.from, m.to) == (job.frozen, job.from, job.to));
        let after = resume.as_ref().map(|m| m.after.as_slice());
        // The frozen log's keys above what the output holds; its parts state no commit,
        // as a merge's do, since the runs' commit is the root's until the flush ends.
        let log = frozen.map(|f| {
            let at = after.map_or(0, |b| f.0.partition_point(|row| row.0 <= b));
            Frozen(f.0[at..].to_vec())
        });
        let full = &lists[job.from..job.to];
        let starts: Vec<usize> = full
            .iter()
            .map(|list| after.map_or(0, |b| list.partition_point(|p| p.first.as_slice() <= b)))
            .collect();
        let inputs: Vec<&[Part]> = full.iter().zip(&starts).map(|(l, &s)| &l[s..]).collect();
        let older: Vec<&[Part]> = lists[job.to..].iter().map(|l| &l[..]).collect();
        let walk = Walk {
            stop: self.stop(),
            after,
            kept: resume.as_ref().map_or(&[], |m| &m.kept),
            fixed: resume.as_ref().map_or(&[], |m| &m.narrowed),
            to: job.to,
        };
        let written = self.write(files, &inputs, &older, log.as_ref(), 0, out, &walk)?;
        self.count_short(&written.output);
        let stopped = written.stopped.as_deref();
        let output: BTreeSet<(u32, u64)> =
            written.output.iter().map(|p| (p.file, p.offset)).collect();
        let (mut runs, mut narrowed, mut gone) = (Vec::new(), Vec::new(), Vec::new());
        let oldest = inputs.len() - 1;
        for (k, list) in inputs.iter().enumerate() {
            let taken = stopped.map_or(list.len(), |b| {
                list.partition_point(|p| p.first.as_slice() <= b)
            });
            // The part the stop lies within keeps its rows above it.
            let straddles = stopped.and_then(|b| {
                let part = taken.checked_sub(1).map(|t| &list[t]);
                part.filter(|p| p.last.as_slice() > b).map(|p| (p, b))
            });
            #[cfg(any(test, feature = "observe"))]
            let (whole, straddles) = match self.seed {
                super::Seed::Unnarrowed => (straddles.map(|s| s.0), None),
                _ => (None, straddles),
            };
            #[cfg(not(any(test, feature = "observe")))]
            let whole: Option<&Part> = None;
            let rest = match straddles {
                Some((part, b)) => self.narrow(files, part, b)?,
                None => None,
            };
            let taken_places: BTreeSet<(u32, u64)> =
                list[..taken].iter().map(|p| (p.file, p.offset)).collect();
            let mut remove = Vec::new();
            for part in list[..taken].iter().filter(|p| Some(*p) != whole) {
                let place = (part.file, part.offset);
                if k == oldest && output.contains(&place) {
                    continue;
                }
                remove.push(part.first.clone());
                if rest.as_ref().is_none_or(|r| (r.file, r.offset) != place)
                    && !output.contains(&place)
                {
                    gone.push(place);
                }
            }
            let mut insert: Vec<Part> = Vec::new();
            let mut parts: Vec<Part> = full[k][..starts[k]].to_vec();
            if k == oldest {
                let moved = |p: &&Part| taken_places.contains(&(p.file, p.offset));
                insert.extend(written.output.iter().filter(|p| !moved(p)).cloned());
                parts.extend(written.output.iter().cloned());
            }
            if let Some(rest) = rest {
                #[cfg(any(test, feature = "observe"))]
                {
                    let mut counts = self.counts.get();
                    counts.narrowed += 1;
                    self.counts.set(counts);
                }
                narrowed.push((rest.file, rest.offset));
                insert.push(rest.clone());
                parts.push(rest);
            }
            parts.extend(list[taken..].iter().cloned());
            if let Some(whole) = whole {
                let at = parts.partition_point(|p| p.first < whole.first);
                parts.insert(at, whole.clone());
            }
            let io = PageIo {
                parts: self,
                files,
                out: Some(out),
            };
            let root = self.list[job.from + k].root;
            let root = Table::new(io).rewrite(Some(root), &remove, &insert)?;
            runs.push(match root {
                Some(root) => Some(self.run_of(files, root, parts)?),
                None => None,
            });
        }
        let runs: Vec<Run> = runs.into_iter().flatten().collect();
        let to = job.from + runs.len();
        drop(self.list.splice(job.from..job.to, runs));
        self.forget(&gone);
        self.merging = match written.stopped {
            Some(after) if to > job.from => Some(Merging {
                frozen: job.frozen,
                from: job.from,
                to,
                after,
                narrowed,
                kept: written.kept,
            }),
            _ => None,
        };
        Ok(resume.is_none())
    }

    /// `part` without its rows at or below `after`, listed from its first row above it
    /// with what the level rules sum of the rest; `None` where no row is above it.
    fn narrow<F: FileLayer + super::RunFiles>(
        &self,
        files: &mut F,
        part: &Part,
        after: &[u8],
    ) -> Result<Option<Part>, Refusal> {
        let bounds = (Bound::Excluded(after), Bound::Unbounded);
        let mut chain = Chain::new(Rc::new(vec![part.clone()]), bounds, false, false, 256 << 10);
        let mut rest = Part {
            file: part.file,
            offset: part.offset,
            length: part.length,
            checksum: part.checksum,
            ..Part::default()
        };
        let (mut run, mut put) = (0, false);
        loop {
            chain.fill(self, files, bounds)?;
            let Some((key, value)) = chain.entry() else {
                break;
            };
            if rest.rows == 0 {
                rest.first = key.to_vec();
            }
            rest.last.clear();
            rest.last.extend_from_slice(key);
            rest.rows += 1;
            if value.is_none() {
                rest.deletes += 1;
                run += 1;
                rest.stretch = rest.stretch.max(run);
                if !put {
                    rest.leading_deletes = run;
                }
            } else {
                (run, put) = (0, true);
            }
            chain.advance();
        }
        rest.trailing_deletes = run;
        Ok((rest.rows > 0).then_some(rest))
    }

    /// The merge in progress, as the level rules continue it.
    pub(crate) fn merging(&self) -> Option<Job> {
        self.merging.as_ref().map(|m| Job {
            frozen: m.frozen,
            from: m.from,
            to: m.to,
        })
    }
}

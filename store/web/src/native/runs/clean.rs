//! Cleaning (LLP 1172.026.004.002.000 K4, §2.5). Owed after the ordinary jobs while the run
//! files exceed 1.5 times their referenced bytes with more than a quarter of a seal dead, or
//! hold more than a seal's bytes that nothing reaches, each file counted past its first
//! tear unit, which holds its header. The quarter seal keeps a small store, whose rewritten
//! table pages alone pass 1.5 times, from cleaning after every job. It copies the live parts and table pages of the sparsest sealed file
//! (older on a tie) byte for byte to the third stream, rewrites the table paths that named
//! them, publishes, and retires the file once nothing reachable lies in it. When only open
//! files hold dead bytes, the sparsest is sealed first.
//!
//! Cleaning is sliced as a merge is: a call copies parts until three sixteenths of a seal
//! are appended and publishes, so no publication writes more than a merge's slice and a
//! call holds one part's bytes. It runs only when no merge is in progress, since the level
//! rules' jobs come first; a flush or merge that falls due between its slices runs first,
//! and the next slice reads the file's live parts from the tables as they then stand.
//! Each slice is charged to pacing by the bytes it wrote. A file whose cleaning left no
//! fewer dead bytes stops cleaning until the next ordinary job, so cleaning always ends.
use super::read::PageIo;
use super::write::Cause;
use super::{Parts, RunFiles};
use crate::format::file_error;
use crate::maintenance::Job;
use crate::{required_writer, WebStore};
use exact_store_api::Refusal;
use exact_store_files::{FileInventory, FileLayer};
use std::collections::BTreeMap;

use super::super::parts::table::Table;
use super::super::parts::Part;

impl Parts {
    /// The bytes of every run file past its first unit and the bytes reachable in them, as
    /// last published.
    fn totals(&self) -> (u64, u64) {
        let files = self.files.values();
        files.fold((0, 0), |(end, live), f| {
            (end + used(f), live + f.referenced)
        })
    }

    /// Whether cleaning is owed: the run files over 1.5 times what they reference with a
    /// quarter of a seal dead, or holding more than a seal's bytes dead, with a file whose
    /// cleaning would reduce it.
    pub(crate) fn cleaning_owed(&self) -> bool {
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::NoCleaning {
            return false;
        }
        let (end, live) = self.totals();
        let dead = end.saturating_sub(live);
        let over = (end * 2 > live * 3 && dead > self.seal / 4) || dead > self.seal;
        over && !self.stalled && self.merging.is_none() && self.victim().is_some()
    }

    /// The file cleaning empties: the one in progress, else the sparsest sealed file a
    /// quarter dead or more, older on a tie; else the sparsest such open file.
    fn victim(&self) -> Option<u32> {
        if let Some((number, _)) = self.cleaning {
            if self.files.contains_key(&number) {
                return Some(number);
            }
        }
        // A file is worth cleaning once a quarter of it is dead: copying it then writes at
        // most three bytes a byte it frees.
        let quarter = 4;
        // Seeded: the densest file with any dead bytes.
        #[cfg(any(test, feature = "observe"))]
        let quarter = match self.seed {
            super::Seed::DensestFirst => u64::MAX,
            _ => quarter,
        };
        let dead = |f: &&super::RunFile| {
            let dead = used(f).saturating_sub(f.referenced);
            dead > 0 && dead.saturating_mul(quarter) >= used(f)
        };
        let sparsest = |a: &&super::RunFile, b: &&super::RunFile| {
            let ratio = (u128::from(a.referenced) * u128::from(used(b)))
                .cmp(&(u128::from(b.referenced) * u128::from(used(a))));
            #[cfg(any(test, feature = "observe"))]
            let ratio = match self.seed {
                super::Seed::DensestFirst => ratio.reverse(),
                _ => ratio,
            };
            ratio.then(a.number.cmp(&b.number))
        };
        let files = self.files.values().filter(dead);
        let sealed = files.clone().filter(|f| !self.in_use(f.number));
        let open_files = files.filter(|f| self.streams.iter().any(|s| s.open == Some(f.number)));
        sealed
            .min_by(sparsest)
            .or_else(|| open_files.min_by(sparsest))
            .map(|f| f.number)
    }

    /// One slice of cleaning, published.
    pub(crate) fn clean<F: FileLayer + FileInventory + RunFiles>(
        &mut self,
        s: &mut WebStore<F>,
    ) -> Result<(), Refusal> {
        let victim = self.victim().expect("a file to clean");
        let (end, live) = self.totals();
        if self.cleaning.is_none_or(|(n, _)| n != victim) {
            self.cleaning = Some((victim, end.saturating_sub(live)));
        }
        // A file a stream appends to is sealed before it is cleaned.
        for stream in &mut self.streams {
            if stream.open == Some(victim) {
                stream.open = None;
            }
        }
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
        let mut out = self.appends(2, s.ahead);
        let stop = self.stop();
        let mut copied: BTreeMap<(u32, u64), Part> = BTreeMap::new();
        let mut gone = Vec::new();
        for at in 0..self.list.len() {
            let written = out.written[0] + out.written[1];
            if written >= stop {
                break;
            }
            let held = self.list[at].held.borrow().clone().expect("a loaded run");
            let (mut remove, mut insert) = (Vec::new(), Vec::new());
            for part in held.iter().filter(|p| p.file == victim) {
                if out.written[0] + out.written[1] >= stop {
                    break;
                }
                let place = (part.file, part.offset);
                let copy = match copied.get(&place) {
                    Some(copy) => copy.clone(),
                    None => {
                        let mut bytes = vec![0; part.length as usize];
                        self.check(files, part.file)?;
                        files
                            .read(part.file, part.offset, &mut bytes)
                            .map_err(file_error)?;
                        self.note_copy(part.rows, bytes.len() as u64);
                        let mut copy = part.clone();
                        (copy.file, copy.offset) = out.append(files, &bytes, Cause::Part)?;
                        copied.insert(place, copy.clone());
                        gone.push(place);
                        copy
                    }
                };
                remove.push(part.first.clone());
                insert.push(copy);
            }
            let root = self.list[at].root;
            let pages = self.moves_pages();
            if insert.is_empty() && !(pages && self.reaches(files, root, victim)?) {
                continue;
            }
            let io = PageIo {
                parts: self,
                files,
                out: Some(&mut out),
            };
            let mut table = Table::new(io);
            table.moving = pages.then_some(victim);
            let root = table.rewrite(Some(root), &remove, &insert)?;
            let root = root.expect("a cleaned table lists its parts");
            let mut parts: Vec<Part> = held.to_vec();
            for part in &mut parts {
                if let Some(copy) = copied.get(&(part.file, part.offset)) {
                    *part = copy.clone();
                }
            }
            let adjacent = self.list[at].adjacent.get();
            let run = self.run_of(files, root, parts)?;
            run.adjacent.set(adjacent);
            self.list[at] = run;
        }
        self.forget(&gone);
        let written = out.written[0] + out.written[1];
        let none = Job {
            frozen: false,
            from: 0,
            to: 0,
        };
        let stalled = self.stalled;
        self.finish_job(s, &out, none, 2)?;
        self.stalled = stalled;
        // Retired once nothing reachable lies in it, by the publication that dropped it.
        if !self.files.contains_key(&victim) {
            let (end, live) = self.totals();
            let before = self.cleaning.take().map_or(0, |c| c.1);
            self.stalled = end.saturating_sub(live) >= before;
            self.count_cleaning(written, 1);
        } else {
            self.count_cleaning(written, 0);
        }
        Ok(())
    }

    /// Whether cleaning moves a file's table pages as well as its parts.
    fn moves_pages(&self) -> bool {
        #[cfg(any(test, feature = "observe"))]
        return self.seed != super::Seed::PartsOnly;
        #[cfg(not(any(test, feature = "observe")))]
        true
    }

    /// The file cleaning empties, while it is in progress.
    pub(crate) fn emptying(&self) -> Option<u32> {
        self.cleaning.map(|c| c.0)
    }

    /// Whether a page of the table at `root` lies in `file`.
    fn reaches<F: FileLayer + RunFiles>(
        &self,
        files: &mut F,
        root: super::super::parts::table::Ref,
        file: u32,
    ) -> Result<bool, Refusal> {
        let io = PageIo {
            parts: self,
            files,
            out: None,
        };
        Ok(Table::new(io).pages(root)?.iter().any(|r| r.file == file))
    }

    #[inline]
    fn note_copy(&self, _rows: u64, _bytes: u64) {
        #[cfg(any(test, feature = "observe"))]
        {
            let mut counts = self.counts.get();
            counts.held[0] = counts.held[0].max(_rows);
            counts.held[1] = counts.held[1].max(_bytes);
            self.counts.set(counts);
        }
    }

    #[inline]
    fn count_cleaning(&self, _written: u64, _emptied: u64) {
        #[cfg(any(test, feature = "observe"))]
        {
            let mut counts = self.counts.get();
            counts.cleaned += _written;
            counts.cleanings += 1;
            counts.emptied += _emptied;
            counts.slices += 1;
            counts.largest = counts.largest.max(_written);
            self.counts.set(counts);
        }
    }
}

/// A run file's bytes past its first unit, which holds its header.
pub(crate) fn used(f: &super::RunFile) -> u64 {
    f.end.saturating_sub(crate::format::UNIT)
}

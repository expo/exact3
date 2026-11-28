//! Run files staged ahead of need (LLP 1172.026.004.002.003 §10). When a stream has no
//! spare, the worker stages two for it and tops up every other stream to two, in a call
//! that does nothing else: each file made at its final name with its header written, not
//! synced, and one directory sync naming them all. A job that seals its stream's file, or
//! begins a stream's first file of the session, goes on in the first staged spare; no root
//! names a staged file until the publication that first appends to it, whose sync of the
//! file covers the header. Roots list no spare, so an open stages again, and a staged file
//! a cut or a kill left is one no root names, which the session's first slice removes.
use super::{Parts, RunFile, RunFiles};
use crate::format::file_error;
use crate::maintenance::Job;
use crate::{required_writer, WebStore};
use exact_store_api::Refusal;
use exact_store_files::{FileInventory, FileLayer};

/// A run file's header: a spare's whole length (`native::RUN_HEADER`).
pub(crate) const HEADER: u64 = crate::native::RUN_HEADER as u64;

/// The stream of value files (LLP 1172.026.004.002.002 §2.3): the fourth.
pub(crate) const VALUES: usize = 3;

/// The spares a staging leaves each stream.
const STAGED: usize = 2;

/// A stream's open file and its staged spares, by number and identity, the first taken
/// first.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Stream {
    pub(crate) open: Option<u32>,
    staged: [Option<(u32, u64)>; STAGED],
}

impl Stream {
    /// The staged spares' numbers, in the order a job takes them.
    pub(crate) fn spares(&self) -> [Option<u32>; STAGED] {
        self.staged.map(|s| s.map(|(number, _)| number))
    }

    /// Takes staged spare `number` out of the stream, answering its identity.
    pub(super) fn take(&mut self, number: u32) -> Option<u64> {
        let at = self
            .staged
            .iter()
            .position(|s| s.is_some_and(|s| s.0 == number))?;
        let id = self.staged[at].take().map(|s| s.1);
        self.staged.sort_by_key(Option::is_none);
        id
    }
}

impl Parts {
    /// Whether a stream has no spare and a staging may be tried.
    pub(crate) fn lacking(&self) -> bool {
        !self.unstaged && self.streams.iter().any(|s| s.staged[0].is_none())
    }

    /// Whether a stream appends to `number`.
    pub(crate) fn in_use(&self, number: u32) -> bool {
        self.streams.iter().any(|s| s.open == Some(number))
    }

    /// The stream a job appends to: a merge into the oldest run, a flush that takes every
    /// run among them, to the third; another flush to the first; joins and level merges
    /// to the second.
    pub(crate) fn stream(&self, job: Job) -> usize {
        if job.to > job.from && job.to == self.list.len() {
            2
        } else if job.frozen {
            0
        } else {
            1
        }
    }

    /// Stages two spares for each stream that has none and tops up every other stream to
    /// two, at the next file numbers, under one directory sync. Nothing is published. A
    /// staging the volume refuses for space leaves every stream as it was and is not
    /// tried again until a publication retires a file or a job is refused for want of a
    /// spare: the jobs go on in their open files past the seal, and only a job whose
    /// stream has neither an open file nor a spare is refused.
    pub(crate) fn stage<F: FileLayer + FileInventory + RunFiles>(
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
        let mut wanted = Vec::new();
        for (stream, held) in self.streams.iter().enumerate() {
            for _ in held.staged.iter().filter(|s| s.is_none()) {
                let number = s.ahead.checked_add(wanted.len() as u32);
                wanted.push((number.ok_or(Refusal::Full)?, stream == VALUES));
            }
        }
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::StageOne {
            wanted.truncate(1);
        }
        let next = s.ahead.checked_add(wanted.len() as u32);
        let next = next.ok_or(Refusal::Full)?;
        let ids = match files.stage_runs(&wanted).map_err(file_error) {
            Err(Refusal::Full) => {
                self.unstaged = true;
                return Err(Refusal::Full);
            }
            ids => ids?,
        };
        s.ahead = next;
        s.requests.needed = vec![next];
        let mut staged = wanted.iter().zip(ids).map(|(&(n, _), id)| (n, id));
        #[cfg(any(test, feature = "observe"))]
        let mut counts = self.counts.get();
        for (_stream, held) in self.streams.iter_mut().enumerate() {
            for slot in held.staged.iter_mut().filter(|s| s.is_none()) {
                *slot = staged.next();
                let Some((number, _)) = *slot else { break };
                self.checked.borrow_mut().insert(number);
                self.lengths.get_mut().insert(number, HEADER);
                #[cfg(any(test, feature = "observe"))]
                {
                    counts.created += 1;
                    counts.made[_stream] += 1;
                }
            }
        }
        #[cfg(any(test, feature = "observe"))]
        {
            counts.stagings += 1;
            self.counts.set(counts);
        }
        Ok(())
    }

    /// The stream appending to `touched` takes each staged spare among them out of its
    /// spares and into the run files, at its header's end, for the publication to name.
    pub(crate) fn take_staged(&mut self, touched: &[(u32, u64)], stream: usize) {
        for &(number, _) in touched {
            if let Some(id) = self.streams[stream].take(number) {
                let file = RunFile {
                    number,
                    id,
                    end: HEADER,
                    referenced: 0,
                    values: stream == VALUES,
                };
                self.files.insert(number, file);
                #[cfg(any(test, feature = "observe"))]
                {
                    let mut counts = self.counts.get();
                    counts.first_uses += 1;
                    self.counts.set(counts);
                }
            }
        }
    }
}

//! Run files made ahead of need (LLP 1172.026.004.002.000 §2.6). Each of the three streams
//! keeps a spare: a run file created as a log is, header synced at its final name and its
//! directory synced, then named by a root, by a maintenance call that does nothing else. A
//! job that seals its stream's file goes on in the spare, so no call that appends parts
//! creates a file. A root names each spare as a file with nothing past its header; an open
//! takes such files as the streams' spares, and a spare a cut left unnamed is removed with
//! the other files no root names and made again.
use super::write::Appends;
use super::{Parts, RunFile, RunFiles};
use crate::format::file_error;
use crate::maintenance::Job;
use crate::{required_writer, WebStore};
use exact_store_api::Refusal;
use exact_store_files::{FileInventory, FileLayer};

/// A run file's header: a spare's whole published length (`native::RUN_HEADER`).
pub(crate) const HEADER: u64 = crate::native::RUN_HEADER as u64;

/// A stream's open file and its spare.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Stream {
    pub(crate) open: Option<u32>,
    pub(crate) spare: Option<u32>,
}

impl Stream {
    /// The streams of an opened layout: the files that hold nothing past their header are
    /// the spares, taken in number order; every other file is sealed.
    pub(crate) fn of(files: &[RunFile]) -> [Self; 3] {
        let mut streams = [Self::default(); 3];
        let mut spares = files
            .iter()
            .filter(|f| f.end <= HEADER && f.referenced == 0);
        for stream in &mut streams {
            stream.spare = spares.next().map(|f| f.number);
        }
        streams
    }
}

impl Parts {
    /// The first stream with no spare.
    pub(crate) fn lacking(&self) -> Option<usize> {
        self.streams.iter().position(|s| s.spare.is_none())
    }

    /// Whether a stream appends to `number` or keeps it as its spare.
    pub(crate) fn in_use(&self, number: u32) -> bool {
        let used = |s: &super::spare::Stream| s.open == Some(number) || s.spare == Some(number);
        self.streams.iter().any(used)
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

    /// Makes `stream`'s spare at the next file number and publishes a root naming it.
    pub(crate) fn make_spare<F: FileLayer + FileInventory + RunFiles>(
        &mut self,
        s: &mut WebStore<F>,
        stream: usize,
    ) -> Result<(), Refusal> {
        let number = s.ahead;
        let next = number.checked_add(1).ok_or(Refusal::Full)?;
        let files = s.files.get_mut();
        required_writer(
            files,
            s.state,
            #[cfg(test)]
            s.defect,
        )?;
        let id = files.create_run(number).map_err(file_error)?;
        s.ahead = next;
        s.requests.needed = vec![next];
        let file = RunFile {
            number,
            id,
            end: HEADER,
            referenced: 0,
        };
        self.files.insert(number, file);
        self.checked.borrow_mut().insert(number);
        self.streams[stream].spare = Some(number);
        #[cfg(any(test, feature = "observe"))]
        {
            let mut counts = self.counts.get();
            counts.created += 1;
            self.counts.set(counts);
        }
        let none = Job {
            frozen: false,
            from: 0,
            to: 0,
        };
        self.publish(s, &Appends::none(), none)
    }
}

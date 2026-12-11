//! The read allowance of a maintenance call and the index pages pinned while it builds.
use super::super::parts::table::{Decoded, Pages, Ref, PAGE};
use super::read::PageIo;
use super::{Parts, RunFiles};
use crate::format::file_error;
use exact_store_api::Refusal;
use exact_store_files::FileLayer;
use std::collections::BTreeMap;
use std::rc::Rc;

pub(crate) const READ_BYTES: u64 = 512 << 10;
pub(crate) const WRITER_READ_BYTES: u64 = (2 * crate::manifest::MAX_BYTES) as u64;

#[derive(Default)]
pub(crate) struct JobPages {
    active: bool,
    pending: Vec<(Ref, Option<u8>)>,
    pages: BTreeMap<(u32, u64), Rc<Decoded>>,
}

impl JobPages {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn get(&self, at: Ref) -> Result<Option<Rc<Decoded>>, Refusal> {
        let Some(page) = self.pages.get(&(at.file, at.offset)) else {
            return Ok(None);
        };
        page.matches(at)?;
        Ok(Some(page.clone()))
    }

    pub(crate) fn insert(&mut self, at: (u32, u64), page: Rc<Decoded>) {
        if self.active {
            self.pages.insert(at, page);
        }
    }
}

impl Parts {
    pub(crate) fn start_reading(&mut self) {
        self.call_from = self.read.get();
        self.read_stalled.set(false);
    }

    pub(crate) fn read_room(&self) -> u64 {
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::BuiltWhole || self.whole {
            return u64::MAX;
        }
        READ_BYTES.saturating_sub(self.read.get() - self.call_from)
    }

    pub(crate) fn admits_read(&self, bytes: u64) -> bool {
        let fits = bytes <= self.read_room();
        if !fits {
            self.read_stalled.set(true);
        }
        fits
    }

    pub(crate) fn header_read(&self, file: u32) -> u64 {
        if self.checked.borrow().contains(&file) {
            0
        } else {
            super::super::RUN_HEADER as u64
        }
    }

    /// Pins the job's input tables before it can rewrite or account them. An unfinished
    /// traversal keeps its next page, so a cold index is read once over as many calls as
    /// it needs. The published read cache keeps its own eviction policy.
    pub(crate) fn prepare_tables<F: FileLayer + RunFiles>(
        &self,
        files: &mut F,
    ) -> Result<bool, Refusal> {
        {
            let mut job = self.job_pages.borrow_mut();
            if !job.active {
                job.active = true;
                job.pending
                    .extend(self.list.iter().rev().map(|run| (run.root, None)));
            }
        }
        let mut io = PageIo {
            parts: self,
            files,
            out: None,
        };
        loop {
            let Some((at, expected)) = self.job_pages.borrow().pending.last().copied() else {
                return Ok(true);
            };
            if let Some(page) = self.job_pages.borrow().get(at)? {
                page.check_level(expected)?;
                self.job_pages.borrow_mut().pending.pop();
                continue;
            }
            if !self.admits_read(PAGE as u64 + self.header_read(at.file)) {
                return Ok(false);
            }
            let page = io.checked(at)?;
            page.check_level(expected)?;
            let mut job = self.job_pages.borrow_mut();
            job.pending.pop();
            page.push_children(&mut job.pending);
            job.insert((at.file, at.offset), page);
        }
    }

    /// Reads a contiguous range in chunks. The caller keeps the partial buffer until the
    /// remaining range fits, and consumes the bytes only when the range is complete.
    pub(crate) fn read_chunk(
        &self,
        files: &mut (impl FileLayer + super::RunFiles),
        (file, offset, length): (u32, u64, u64),
        bytes: &mut Vec<u8>,
        values: bool,
    ) -> Result<bool, Refusal> {
        let have = bytes.len() as u64;
        let left = length - have;
        let header = self.header_read(file);
        let room = self.read_room();
        if room <= header || (have == 0 && left <= READ_BYTES - header && left + header > room) {
            self.read_stalled.set(true);
            return Ok(false);
        }
        let take = left.min(room - header);
        self.check(files, file, Some(values))?;
        bytes.resize((have + take) as usize, 0);
        files
            .read(file, offset + have, &mut bytes[have as usize..])
            .map_err(file_error)?;
        self.read.set(self.read.get() + take);
        let complete = left == take;
        if !complete {
            self.read_stalled.set(true);
        }
        Ok(complete)
    }
}

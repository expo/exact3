//! Reads across parts (LLP 1172.026.004.002.000 §2.4): a part is format 1's run image at
//! an offset of a run file, so it is read through format 1's run code over a window of
//! the file. A get reads one leaf of a run's table and one part a run; a range walks each
//! run's parts in key order.
#[cfg(test)]
use crate::checks::Defect;
use crate::format::{checksum_by, damage, file_error, UNIT};
use crate::manifest::FORMAT_RUNS;
use crate::rows::Rows;
use crate::run::{Cursor, Run as Image, BLOCK_BYTES, FOOTER, HELD, POINTED};
use exact_store_api::{Bound, Range, Refusal, Value};
use exact_store_files::{FileLayer, FileNumber, Refusal as FileRefusal};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::ops::RangeBounds;
use std::rc::Rc;

use super::super::parts::table::{
    groups, starting_part, Decoded, Pages, Ref, Sums, Table, Walk, PAGE,
};
use super::super::parts::Part;
use super::values::{
    value_bytes, EARLY_BYTES, EARLY_ROWS, FIRST_BYTES, RANGE_APART, RANGE_ROWS, WINDOW_BYTES,
    WINDOW_ROWS,
};
use super::{Parts, Run};

/// The bytes of index pages each opened part keeps, and the parts kept open.
const PART_CACHE: usize = 8 << 10;
const OPENED: usize = 384;

pub(crate) const TABLE_BYTES: usize = 1 << 20;
const TABLE_SLOTS: usize = 256;

type Place = (u32, u64);

struct Slot {
    place: Place,
    page: Rc<Decoded>,
    last_used: u64,
}

/// Decoded table pages, in address order, evicting the least recently used page when space is needed.
#[derive(Default)]
pub(crate) struct PageCache {
    entries: Vec<Slot>,
    decoded: usize,
    tick: u64,
    #[cfg(any(test, feature = "observe"))]
    pub(crate) peak: usize,
    #[cfg(any(test, feature = "observe"))]
    pub(crate) keep_retired: bool,
}

impl PageCache {
    fn position(&self, place: Place) -> Result<usize, usize> {
        self.entries.binary_search_by_key(&place, |slot| slot.place)
    }

    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    fn get(&mut self, at: Ref) -> Result<Option<Rc<Decoded>>, Refusal> {
        let Ok(index) = self.position((at.file, at.offset)) else {
            return Ok(None);
        };
        self.entries[index].page.matches(at)?;
        let tick = self.next_tick();
        let slot = &mut self.entries[index];
        slot.last_used = tick;
        Ok(Some(slot.page.clone()))
    }

    fn bytes(&self) -> usize {
        self.entries.capacity() * size_of::<Slot>() + self.decoded
    }

    fn lru_index(&self) -> Option<usize> {
        self.entries
            .iter()
            .enumerate()
            .min_by_key(|(_, slot)| slot.last_used)
            .map(|(index, _)| index)
    }

    fn insert(&mut self, place: Place, page: Rc<Decoded>) {
        if self.entries.capacity() == 0 {
            self.entries = Vec::with_capacity(TABLE_SLOTS);
        }
        if let Ok(index) = self.position(place) {
            self.remove(index);
        }
        let charge = page.bytes();
        while self.entries.len() == TABLE_SLOTS || self.bytes() + charge > TABLE_BYTES {
            let Some(victim) = self.lru_index() else {
                break;
            };
            self.remove(victim);
        }
        if self.bytes() + charge > TABLE_BYTES {
            return;
        }
        let tick = self.next_tick();
        let index = self.position(place).expect_err("a new page");
        self.entries.insert(
            index,
            Slot {
                place,
                page,
                last_used: tick,
            },
        );
        self.decoded += charge;
        #[cfg(any(test, feature = "observe"))]
        {
            self.peak = self.peak.max(self.bytes());
        }
    }

    fn remove(&mut self, index: usize) {
        self.decoded -= self.entries.remove(index).page.bytes();
    }

    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&Place, &Rc<Decoded>) -> bool) {
        #[cfg(any(test, feature = "observe"))]
        if self.keep_retired {
            return;
        }
        self.entries.retain(|slot| {
            let held = keep(&slot.place, &slot.page);
            if !held {
                self.decoded -= slot.page.bytes();
            }
            held
        });
    }

    #[cfg(any(test, feature = "observe"))]
    pub(crate) fn retired(&self, listed: impl Fn(u32) -> bool) -> usize {
        self.entries
            .iter()
            .filter(|slot| !listed(slot.place.0))
            .count()
    }
}

/// A part's bytes as format 1 reads a run file: every file number names the part.
pub(crate) struct Window<'a, F> {
    pub(crate) files: &'a mut F,
    pub(crate) file: u32,
    pub(crate) offset: u64,
    pub(crate) length: u64,
    pub(crate) parts: &'a Parts,
    /// Where the part's index begins, once it is open: a read below it is a row block.
    /// Zero while the part is being opened.
    pub(crate) index_at: u64,
    /// Whether a read goes through the store's block cache: a query's, not a job's.
    pub(crate) cached: bool,
    resident: Option<&'a [u8]>,
    /// Whether a query opens the part: its footer is read with the 4 KiB units before it
    /// that hold the root page, kept in `suffix` while the part is opened.
    ahead: bool,
    suffix: Option<(u64, Vec<u8>)>,
}

/// Where within a part at `offset` of `length` bytes its suffix begins: at the start of the
/// 4 KiB unit holding the earliest its root page may begin, `BLOCK_BYTES` before the footer.
fn suffix_from(offset: u64, length: u64) -> u64 {
    let earliest = length.saturating_sub((FOOTER + BLOCK_BYTES) as u64);
    ((offset + earliest) / UNIT * UNIT).max(offset) - offset
}

impl<F: FileLayer + super::RunFiles> Window<'_, F> {
    /// The part's bytes from `suffix_from` to its end: one positioned read that opening the
    /// part takes in place of two.
    fn read_suffix(&mut self) -> Result<(), FileRefusal> {
        let from = suffix_from(self.offset, self.length);
        let mut bytes = vec![0; (self.length - from) as usize];
        self.files.read(self.file, self.offset + from, &mut bytes)?;
        let read = &self.parts.read;
        read.set(read.get() + bytes.len() as u64);
        self.suffix = Some((from, bytes));
        Ok(())
    }
}

impl<F: FileLayer + super::RunFiles> FileLayer for Window<'_, F> {
    fn len(&mut self, _: FileNumber) -> Result<u64, FileRefusal> {
        Ok(self.length)
    }

    fn read(&mut self, _: FileNumber, at: u64, out: &mut [u8]) -> Result<(), FileRefusal> {
        if at + out.len() as u64 > self.length {
            return Err(FileRefusal::ShortRead);
        }
        if let Some(bytes) = self.resident {
            out.copy_from_slice(&bytes[at as usize..at as usize + out.len()]);
            return Ok(());
        }
        let opening = self.index_at == 0 && self.ahead;
        if opening && self.suffix.is_none() && at + out.len() as u64 == self.length {
            self.read_suffix()?;
        }
        if let Some((from, bytes)) = self.suffix.as_ref().filter(|_| opening) {
            let within = at.checked_sub(*from).map(|i| i as usize);
            if let Some(held) = within.and_then(|i| bytes.get(i..i + out.len())) {
                out.copy_from_slice(held);
                return Ok(());
            }
        }
        let place = (self.file, self.offset + at);
        let blocks = (self.cached && self.index_at != 0).then_some(&self.parts.blocks);
        if let Some(blocks) = blocks {
            if blocks
                .borrow_mut()
                .get(place, out, || self.files.check_run(self.file))?
            {
                self.parts.count_read(5);
                return Ok(());
            }
        }
        let read = &self.parts.read;
        read.set(read.get() + out.len() as u64);
        if self.index_at != 0 {
            self.parts
                .count_read(if at < self.index_at { 4 } else { 3 });
        }
        self.files.read(place.0, place.1, out)?;
        if let Some(blocks) = blocks {
            blocks.borrow_mut().insert(place, out);
        }
        Ok(())
    }

    fn write(&mut self, _: FileNumber, _: u64, _: &[u8]) -> Result<(), FileRefusal> {
        Err(FileRefusal::Host("a part is read only".into()))
    }

    fn truncate(&mut self, _: FileNumber, _: u64) -> Result<(), FileRefusal> {
        Err(FileRefusal::Host("a part is read only".into()))
    }

    fn flush(&mut self, _: FileNumber) -> Result<(), FileRefusal> {
        Ok(())
    }
}

impl<F: FileLayer + super::RunFiles> Window<'_, F> {
    fn checked_block(
        &mut self,
        run: &Image,
        block: &crate::run::Entry<'_>,
        next: Option<&[u8]>,
        use_rows: impl FnOnce(&crate::run::PointerRows, &[u8]),
    ) -> Result<bool, Refusal> {
        let held = self
            .parts
            .blocks
            .borrow_mut()
            .with_pointers(
                (self.file, self.offset, self.length),
                run,
                block,
                next,
                || self.files.check_run(self.file),
                use_rows,
            )
            .map_err(file_error)?;
        if held {
            self.parts.count_read(5);
        }
        Ok(held)
    }

    fn points(
        &mut self,
        run: &Image,
        has_values_apart: bool,
        requests: &mut [(&[u8], usize)],
        answers: &mut [Option<Value>],
    ) -> Result<(), Refusal> {
        let wide = self.parts.wide.clone();
        if !has_values_apart {
            let result = run.points(
                self,
                requests,
                answers,
                Some(wide),
                crate::run::read_with!(run, read_points, Defect::None),
                #[cfg(test)]
                Defect::None,
            );
            return self.settle(result);
        }
        let answered = run.points(
            self,
            requests,
            answers,
            Some(wide),
            |read, block, source, group, answers| {
                if read.checked_block(run, block, source.0, |rows, bytes| {
                    rows.answer(bytes, group, answers)
                })? {
                    return Ok(());
                }
                run.read_points(
                    read,
                    block,
                    source,
                    group,
                    answers,
                    #[cfg(test)]
                    Defect::None,
                )?;
                read.parts
                    .blocks
                    .borrow_mut()
                    .checked((read.file, read.offset + block.offset), block);
                Ok(())
            },
            #[cfg(test)]
            Defect::None,
        );
        self.settle(answered)
    }
}

impl<F> Window<'_, F> {
    /// Answers `result`, and where it is a refusal drops every block of the part the cache
    /// holds, so no block a refused read put there outlives it.
    fn settle<T>(&self, result: Result<T, Refusal>) -> Result<T, Refusal> {
        #[cfg(any(test, feature = "observe"))]
        let keep = self.parts.seed == super::Seed::KeepsRefusedBlocks;
        #[cfg(not(any(test, feature = "observe")))]
        let keep = false;
        if result.is_err() && self.cached && !keep {
            let within = self.offset..self.offset + self.length;
            self.parts.blocks.borrow_mut().forget(self.file, within);
        }
        result
    }
}

/// Table pages through the writer's cache, read from the run files on a miss and
/// appended where a job writes them.
pub(crate) struct PageIo<'a, F> {
    pub(crate) parts: &'a Parts,
    pub(crate) files: &'a mut F,
    /// Pages a job writes, in order, with the place each will take.
    pub(crate) out: Option<&'a mut super::write::Appends>,
}

impl<F: FileLayer + super::RunFiles> Pages for PageIo<'_, F> {
    fn read(&mut self, at: Ref) -> Result<Vec<u8>, Refusal> {
        let mut page = vec![0; PAGE];
        self.read_file(at, &mut page)?;
        Ok(page)
    }

    fn checked(&mut self, at: Ref) -> Result<Rc<Decoded>, Refusal> {
        #[cfg(any(test, feature = "observe"))]
        {
            let mut counts = self.parts.counts.get();
            counts.table_visits += 1;
            self.parts.counts.set(counts);
        }
        #[cfg(any(test, feature = "observe"))]
        let hold = self.parts.seed != super::Seed::UnheldTable;
        #[cfg(not(any(test, feature = "observe")))]
        let hold = true;
        if let Some(page) = self.parts.job_pages.borrow().get(at)? {
            return Ok(page);
        }
        if hold {
            if let Some(page) = self.parts.pages.borrow_mut().get(at)? {
                return Ok(page);
            }
        }
        let mut bytes = [0; PAGE];
        self.read_file(at, &mut bytes)?;
        let page = Rc::new(Decoded::read(at, &bytes, |bytes| {
            checksum_by(Some(&self.parts.wide), bytes)
        })?);
        if hold {
            self.parts
                .pages
                .borrow_mut()
                .insert((at.file, at.offset), page.clone());
        }
        Ok(page)
    }

    fn write(&mut self, page: &[u8]) -> Result<(u32, u64), Refusal> {
        let out = self.out.as_mut().expect("a job writes pages");
        let sum = u32::from_le_bytes(page[PAGE - 4..].try_into().expect("a page's checksum"));
        let held = Rc::new(Decoded::written(page, sum)?);
        let at = out.append(self.files, page, super::write::Cause::Table)?;
        self.parts.job_pages.borrow_mut().insert(at, held.clone());
        self.parts.pages.borrow_mut().insert(at, held);
        Ok(at)
    }
}

impl<F: FileLayer + super::RunFiles> PageIo<'_, F> {
    fn read_file(&mut self, at: Ref, page: &mut [u8]) -> Result<(), Refusal> {
        self.parts.check(self.files, at.file, Some(false))?;
        if self.parts.read_held(at.file, at.offset, page) {
            return Ok(());
        }
        self.files
            .read(at.file, at.offset, page)
            .map_err(file_error)?;
        let read = &self.parts.read;
        read.set(read.get() + PAGE as u64);
        self.parts.count_read(0);
        Ok(())
    }
}

impl Parts {
    #[inline]
    pub(crate) fn count_read(&self, _kind: usize) {
        #[cfg(any(test, feature = "observe"))]
        {
            let mut counts = self.counts.get();
            counts.reads[_kind] += 1;
            self.counts.set(counts);
        }
    }

    /// A table's sums, from its root page alone.
    pub(crate) fn root_sums(
        &self,
        files: &mut (impl FileLayer + super::RunFiles),
        root: Ref,
    ) -> Result<Sums, Refusal> {
        let io = PageIo {
            parts: self,
            files,
            out: None,
        };
        let mut table = Table::new(io);
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::OpenReadsLeaves {
            table.parts(root)?;
        }
        table.sums(root)
    }

    /// Run `at`'s parts in key order, read from its table once and held after.
    pub(crate) fn load(
        &self,
        files: &mut (impl FileLayer + super::RunFiles),
        at: usize,
    ) -> Result<Rc<Vec<Part>>, Refusal> {
        let run = &self.list[at];
        if let Some(parts) = &*run.held.borrow() {
            return Ok(parts.clone());
        }
        let io = PageIo {
            parts: self,
            files,
            out: None,
        };
        let parts = Rc::new(Table::new(io).parts(run.root)?);
        *run.held.borrow_mut() = Some(parts.clone());
        Ok(parts)
    }

    /// The part of run `at` whose interval holds `key`.
    fn find(
        &self,
        files: &mut (impl FileLayer + super::RunFiles),
        at: usize,
        key: &[u8],
    ) -> Result<Option<Part>, Refusal> {
        if let Some(parts) = &*self.list[at].held.borrow() {
            return Ok(search(parts, key, self.next_at_boundary()).cloned());
        }
        let io = PageIo {
            parts: self,
            files,
            out: None,
        };
        let mut table = Table::new(io);
        table.lookup(self.list[at].root, key)
    }

    /// How far up a part's pages are read: a part's leaf entries carry their blocks' sums.
    fn lift(&self) -> usize {
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::UncheckedBlocks {
            return 2 * crate::run::LIFT;
        }
        crate::run::LIFT
    }

    /// Seeded: a query opens a part with the footer and the root page read apart.
    fn suffix_off(&self) -> bool {
        #[cfg(any(test, feature = "observe"))]
        return self.seed == super::Seed::FooterAndRootApart;
        #[cfg(not(any(test, feature = "observe")))]
        false
    }

    fn next_at_boundary(&self) -> bool {
        #[cfg(any(test, feature = "observe"))]
        return self.seed == super::Seed::NextAtBoundary;
        #[cfg(not(any(test, feature = "observe")))]
        false
    }

    /// The part as format 1's run, opened once and kept among the last few opened.
    pub(crate) fn open(
        &self,
        files: &mut (impl FileLayer + super::RunFiles),
        part: &Part,
    ) -> Result<Rc<Image>, Refusal> {
        self.open_from(files, part, None, false)
    }

    /// As `open`, for a query: the footer and the root page are read together.
    fn open_ahead(
        &self,
        files: &mut (impl FileLayer + super::RunFiles),
        part: &Part,
    ) -> Result<Rc<Image>, Refusal> {
        self.open_from(files, part, None, true)
    }

    fn open_from(
        &self,
        files: &mut (impl FileLayer + super::RunFiles),
        part: &Part,
        resident: Option<&[u8]>,
        ahead: bool,
    ) -> Result<Rc<Image>, Refusal> {
        let place = (part.file, part.offset);
        if let Some(run) = self.opened.borrow().get(&place) {
            return Ok(run.clone());
        }
        self.count_read(1);
        let ahead = ahead && !self.suffix_off();
        self.check(files, part.file, Some(false))?;
        let mut window = window(files, part, self, None, false);
        window.resident = resident;
        window.ahead = ahead;
        let file = crate::run::File {
            number: part.file,
            length: part.length.into(),
            checksum: part.checksum,
        };
        let run = Rc::new(Image::open(
            &mut window,
            file,
            (Ok(u64::MAX), false, self.lift()),
            PART_CACHE,
            #[cfg(test)]
            Defect::None,
        )?);
        let mut opened = self.opened.borrow_mut();
        if opened.len() >= OPENED {
            opened.clear();
        }
        opened.insert(place, run.clone());
        Ok(run)
    }

    /// Forgets parts and pages that no listed run names, once a job has published.
    pub(crate) fn forget(&mut self, gone: &[(u32, u64)]) {
        let mut opened = self.opened.borrow_mut();
        for place in gone {
            opened.remove(place);
        }
    }

    pub(crate) fn get(
        &self,
        files: &mut (impl FileLayer + super::RunFiles),
        key: &[u8],
    ) -> Result<Option<Value>, Refusal> {
        for at in 0..self.list.len() {
            let Some(part) = self.find(files, at, key)? else {
                continue;
            };
            let run = self.open_ahead(files, &part)?;
            let mut requests = [(key, 0)];
            let mut answer = [None];
            let mut read = window(files, &part, self, Some(&run), true);
            read.points(&run, part.values != 0, &mut requests, &mut answer)?;
            let [answer] = answer;
            match requests[0].1 {
                HELD => return Ok(answer),
                POINTED => {
                    let pointer = answer.ok_or_else(|| damage("a pointer is missing"))?;
                    return self.value(files, &pointer).map(Some);
                }
                _ => {}
            }
        }
        Ok(None)
    }

    /// Answers unresolved requests in key order, newest run first.
    pub(crate) fn points(
        &self,
        files: &mut (impl FileLayer + super::RunFiles),
        requests: &mut Vec<(&[u8], usize)>,
        answers: &mut [Option<Value>],
    ) -> Result<(), Refusal> {
        let mut pending = Vec::new();
        let mut bytes = 0;
        let mut multiple = false;
        for run in &self.list {
            if requests.is_empty() {
                break;
            }
            let mut point = |files: &mut _, part: &Part, group: &mut [(&[u8], usize)]| {
                let image = self.open_ahead(files, part)?;
                let mut read = window(files, part, self, Some(&image), true);
                read.points(&image, part.values != 0, group, answers)
            };
            if let Some(parts) = &*run.held.borrow() {
                groups(parts, requests, |part, group| point(files, part, group))?;
            } else {
                let io = PageIo {
                    parts: self,
                    files,
                    out: None,
                };
                Table::new(io).groups(run.root, requests, &mut |io, part, group| {
                    point(io.files, part, group)
                })?;
            }
            // Keep the window across runs, so one pointer in each of two runs is advised.
            let pointed = requests
                .iter_mut()
                .filter(|(_, position)| *position != HELD && *position > HELD / 2);
            for (_, position) in pointed {
                let at = POINTED - std::mem::replace(position, HELD);
                let next = answers[at].as_deref().map_or(0, value_bytes);
                if !pending.is_empty() {
                    multiple = true;
                    if pending.len() == WINDOW_ROWS || bytes + next > WINDOW_BYTES {
                        self.gather_window(files, answers, &mut pending, multiple)?;
                        pending.clear();
                        bytes = 0;
                    }
                }
                pending.push(at);
                bytes += next;
            }
            requests.retain(|&(_, position)| position != HELD);
        }
        self.gather_window(files, answers, &mut pending, multiple)
    }

    /// Reads a window's values, its requests in request order, so that the first of them
    /// that fails answers as a get of each in turn would.
    fn gather_window(
        &self,
        files: &mut (impl FileLayer + super::RunFiles),
        answers: &mut [Option<Value>],
        window: &mut [usize],
        multiple: bool,
    ) -> Result<(), Refusal> {
        if window.is_empty() {
            return Ok(());
        }
        #[cfg(any(test, feature = "observe"))]
        let ordered = self.seed != super::Seed::WindowOrder;
        #[cfg(not(any(test, feature = "observe")))]
        let ordered = true;
        if ordered {
            window.sort_unstable();
        }
        let pointers = window
            .iter()
            .map(|&at| answers[at].take())
            .collect::<Option<Vec<_>>>();
        let pointers = pointers.ok_or_else(|| damage("a pointer is missing"))?;
        let pointers: Vec<&[u8]> = pointers.iter().map(Vec::as_slice).collect();
        for (&at, value) in window.iter().zip(self.values(files, &pointers, multiple)?) {
            answers[at] = Some(value);
        }
        Ok(())
    }

    /// Steps through older runs without repeating a filter already checked for this key.
    pub(crate) fn may_hold(
        &self,
        files: &mut (impl FileLayer + super::RunFiles),
        at: &mut usize,
        key: &[u8],
    ) -> Result<Option<bool>, Refusal> {
        while *at < self.list.len() {
            let Some(part) = self.find(files, *at, key)? else {
                *at += 1;
                continue;
            };
            if !self.opened.borrow().contains_key(&(part.file, part.offset))
                && !self.admits_read(Image::open_read_bound() + self.header_read(part.file))
            {
                return Ok(None);
            }
            let run = self.open(files, &part)?;
            if !self.admits_read(run.index_read_bound()) {
                return Ok(None);
            }
            #[cfg(any(test, feature = "observe"))]
            {
                let mut counts = self.counts.get();
                counts.delete_probes += 1;
                self.counts.set(counts);
            }
            let mut path = crate::run::Path::default();
            let mut read = window(files, &part, self, Some(&run), false);
            let held = run.may_hold(
                &mut read,
                &mut path,
                key,
                #[cfg(test)]
                Defect::None,
            );
            if read.settle(held)? {
                return Ok(Some(true));
            }
            *at += 1;
        }
        Ok(Some(false))
    }

    pub(crate) fn range(
        &self,
        files: &RefCell<impl FileLayer + super::RunFiles>,
        memory: [&Rows; 2],
        mut range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        if !range.has_entries()? {
            return Ok(());
        }
        let bounds = (range.lo, range.hi);
        let mut sources: Vec<_> = self
            .list
            .iter()
            .map(|run| Chain::for_run(run, bounds, range.reverse))
            .collect();
        #[cfg(any(test, feature = "observe"))]
        if self.seed == super::Seed::EagerRangeTable {
            let mut files = files.try_borrow_mut().map_err(|_| Refusal::Busy)?;
            for (at, source) in sources.iter_mut().enumerate() {
                let parts = self.load(&mut *files, at)?;
                *source = Chain::new(parts, bounds, range.reverse, true, 0);
            }
        }
        let mut live = edits(memory[0], range).peekable();
        let mut frozen = edits(memory[1], range).peekable();
        let mut held = Held::default();
        #[cfg(any(test, feature = "observe"))]
        {
            held.unbounded_keys = self.seed == super::Seed::UnboundedKeys;
        }
        // The window's bounds in rows and bytes, doubled after each window it visits. A range
        // of at most `WINDOW_ROWS` rows reads them in one window; a longer one begins small, so
        // a visitor that stops early has caused at most `EARLY_BYTES` of reads.
        let mut window = if range.limit <= WINDOW_ROWS {
            (WINDOW_ROWS, FIRST_BYTES)
        } else {
            (EARLY_ROWS, EARLY_BYTES)
        };
        let next = |(rows, bytes): (usize, u64)| {
            #[cfg(any(test, feature = "observe"))]
            if self.seed == super::Seed::FixedWindows {
                return (rows, bytes);
            }
            ((rows * 2).min(RANGE_ROWS), (bytes * 2).min(WINDOW_BYTES))
        };
        while range.limit > 0 {
            let filled = {
                let mut files = files.try_borrow_mut().map_err(|_| Refusal::Busy)?;
                sources
                    .iter_mut()
                    .try_for_each(|chain| chain.fill(self, &mut *files, bounds))
            };
            if let Err(refusal) = filled {
                return if self.visit_held(files, &mut held, window.1, visit)? {
                    Err(refusal)
                } else {
                    Ok(())
                };
            }
            let mut entries = [None; 2 + FORMAT_RUNS];
            (entries[0], entries[1]) = (live.peek().copied(), frozen.peek().copied());
            for (entry, chain) in entries[2..].iter_mut().zip(&sources) {
                *entry = chain.entry();
            }
            #[cfg(any(test, feature = "observe"))]
            let row_local;
            #[cfg(any(test, feature = "observe"))]
            let entries = if self.seed == super::Seed::RowLocalCandidates {
                row_local = entries.to_vec();
                &row_local[..]
            } else {
                &entries
            };
            let (mut winner, mut same, mut won) = (None::<(&[u8], Option<&[u8]>)>, 0u64, 0);
            for (at, entry) in entries.iter().enumerate() {
                let Some((key, _)) = entry else { continue };
                let ordering = winner.map_or(Ordering::Less, |(selected, _)| {
                    if range.reverse {
                        selected.cmp(key)
                    } else {
                        key.cmp(&selected)
                    }
                });
                match ordering {
                    Ordering::Less => (winner, same, won) = (*entry, 1 << at, at),
                    Ordering::Equal => same |= 1 << at,
                    Ordering::Greater => {}
                }
            }
            let Some((key, value)) = winner else { break };
            if let Some(value) = value {
                // A row of a part that holds a pointer returns the value it names: from the
                // first such row, rows are held and their values read a window at a time.
                let pointer = won.checked_sub(2).is_some_and(|at| sources[at].pointer());
                let bytes = if pointer {
                    value_bytes(value)
                } else {
                    value.len() as u64
                };
                if !held.admits(key.len(), bytes, pointer, window.1) {
                    if !self.visit_held(files, &mut held, window.1, visit)? {
                        return Ok(());
                    }
                    window = next(window);
                }
                if held.rows.is_empty() && bytes > window.1 {
                    // A value longer than the window is held alone: the slots earlier
                    // windows grew are given back first.
                    held.rows = Vec::new();
                }
                if pointer || !held.rows.is_empty() {
                    held.hold(key, value, pointer, bytes);
                    range.limit -= 1;
                    if held.rows.len() >= window.0 || held.full(window.1) {
                        if !self.visit_held(files, &mut held, window.1, visit)? {
                            return Ok(());
                        }
                        window = next(window);
                    }
                } else {
                    if !visit(key, value) {
                        break;
                    }
                    range.limit -= 1;
                }
            }
            if same & 1 != 0 {
                live.next();
            }
            if same & 2 != 0 {
                frozen.next();
            }
            for (at, chain) in sources.iter_mut().enumerate() {
                if same >> (at + 2) & 1 != 0 {
                    chain.advance_range();
                }
            }
        }
        self.visit_held(files, &mut held, window.1, visit)?;
        Ok(())
    }

    /// Visits the rows a range holds in a window of `window` bytes, in key order, each
    /// pointer's value read after the host was asked to read them all ahead where the window
    /// holds two or more. Answers whether the visitor goes on.
    fn visit_held(
        &self,
        files: &RefCell<impl FileLayer + super::RunFiles>,
        held: &mut Held,
        window: u64,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<bool, Refusal> {
        if held.rows.is_empty() {
            return Ok(true);
        }
        (held.bytes, held.keys, held.apart) = (0, 0, 0);
        let pointers: Vec<&[u8]> = (held.rows.iter())
            .filter(|row| row.2)
            .map(|row| row.1.as_slice())
            .collect();
        let multiple = pointers.len() > 1;
        #[cfg(any(test, feature = "observe"))]
        let multiple = multiple || self.seed == super::Seed::AdvisesLoneValue;
        let mut gather = self.plan_reads(&pointers, Some(window));
        let extents = gather.extents.clone();
        let advise = || {
            if let Ok(mut files) = files.try_borrow_mut() {
                self.advise(&mut *files, &extents, multiple);
            }
        };
        let mut late = self.advice_late();
        if !late {
            advise();
        }
        let mut next = 0;
        for (key, bytes, pointer) in &held.rows {
            let got;
            let bytes = if *pointer {
                let mut files = files.try_borrow_mut().map_err(|_| Refusal::Busy)?;
                got = self.resolve(&mut *files, &mut gather, next, bytes)?;
                next += 1;
                got.as_slice()
            } else {
                bytes.as_slice()
            };
            if late && *pointer {
                advise();
                late = false;
            }
            if !visit(key, bytes) {
                return Ok(false);
            }
            gather.free_spent();
        }
        drop(pointers);
        held.rows.clear();
        Ok(true)
    }
}

/// The rows a range holds from its first value apart until a window fills: each key, its
/// inline value or pointer, and whether a pointer; and the bytes of values and of keys they
/// hold, each bounded by the window's bytes.
#[derive(Default)]
struct Held {
    rows: Vec<(Vec<u8>, Vec<u8>, bool)>,
    bytes: u64,
    keys: u64,
    /// The pointers among `rows`.
    apart: usize,
    #[cfg(any(test, feature = "observe"))]
    unbounded_keys: bool,
}

impl Held {
    fn hold(&mut self, key: &[u8], value: &[u8], pointer: bool, bytes: u64) {
        self.bytes += bytes;
        self.keys += key.len() as u64;
        self.apart += usize::from(pointer);
        self.rows.push((key.to_vec(), value.to_vec(), pointer));
    }

    /// Whether a row of a `key` this long and a value of `bytes`, apart where `pointer`, fits
    /// beside those held in a window of `window` bytes, with at most `RANGE_APART` values
    /// apart: the first always does.
    fn admits(&self, key: usize, bytes: u64, pointer: bool, window: u64) -> bool {
        #[cfg(any(test, feature = "observe"))]
        let unbounded = self.unbounded_keys;
        #[cfg(not(any(test, feature = "observe")))]
        let unbounded = false;
        self.rows.is_empty()
            || (self.bytes + bytes <= window
                && (unbounded || self.keys + key as u64 <= window)
                && (!pointer || self.apart < RANGE_APART))
    }

    /// Whether its values or its keys reach the window's `bytes`.
    fn full(&self, bytes: u64) -> bool {
        #[cfg(any(test, feature = "observe"))]
        if self.unbounded_keys {
            return self.bytes >= bytes;
        }
        self.bytes >= bytes || self.keys >= bytes
    }
}

/// The part of a list whose interval holds `key`.
pub(crate) fn search<'p>(
    parts: &'p [Part],
    key: &[u8],
    next_at_boundary: bool,
) -> Option<&'p Part> {
    let below = if next_at_boundary {
        parts.partition_point(|p| p.first.as_slice() < key)
    } else {
        parts.partition_point(|p| p.first.as_slice() <= key)
    };
    let part = below.checked_sub(1).map(|at| &parts[at]);
    part.filter(|p| key <= p.last.as_slice())
}

/// `bounds` within `part`'s listed interval.
fn clamp<'k>(
    (lo, hi): (Bound<&'k [u8]>, Bound<&'k [u8]>),
    part: &'k Part,
) -> (Bound<&'k [u8]>, Bound<&'k [u8]>) {
    let lo = match lo {
        Bound::Included(key) | Bound::Excluded(key) if key >= part.first.as_slice() => lo,
        _ => Bound::Included(part.first.as_slice()),
    };
    let hi = match hi {
        Bound::Included(key) | Bound::Excluded(key) if key <= part.last.as_slice() => hi,
        _ => Bound::Included(part.last.as_slice()),
    };
    (lo, hi)
}

/// Whether `key` lies below the lower bound `lo`.
fn below(lo: Bound<&[u8]>, key: &[u8]) -> bool {
    match lo {
        Bound::Included(lo) => key < lo,
        Bound::Excluded(lo) => key <= lo,
        Bound::Unbounded => false,
    }
}

/// `part`'s bytes in its run file, for opening it (`None`) or for reading its `image`,
/// through the block cache where `cached`.
pub(crate) fn window<'a, F>(
    files: &'a mut F,
    part: &Part,
    parts: &'a Parts,
    image: Option<&Image>,
    cached: bool,
) -> Window<'a, F> {
    Window {
        files,
        file: part.file,
        offset: part.offset,
        length: part.length.into(),
        parts,
        index_at: image.map_or(0, |image| crate::run::HEADER + image.data_bytes()),
        cached,
        resident: None,
        ahead: false,
        suffix: None,
    }
}

mod chain;
use chain::edits;
pub(crate) use chain::{Chain, PartRow, RowsOfPart};

#[cfg(test)]
#[path = "../../../tests/native_parts/cache.rs"]
mod cache_tests;

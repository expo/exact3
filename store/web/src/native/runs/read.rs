//! Reads across parts (LLP 1172.026.004.002.000 §2.4): a part is format 1's run image at
//! an offset of a run file, so it is read through format 1's run code over a window of
//! the file. A get reads one leaf of a run's table and one part a run; a range walks each
//! run's parts in key order.
#[cfg(test)]
use crate::checks::Defect;
use crate::format::file_error;
use crate::rows::Rows;
use crate::run::{Cursor, Run as Image, HELD};
use exact_store_api::{Bound, Range, Refusal, Value};
use exact_store_files::{FileLayer, FileNumber, Refusal as FileRefusal};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::ops::RangeBounds;
use std::rc::Rc;

use super::super::parts::table::{Pages, Ref, Sums, Table, PAGE};
use super::super::parts::Part;
use super::{Parts, Run};

/// The bytes of index pages each opened part keeps, and the parts kept open.
const PART_CACHE: usize = 8 << 10;
const OPENED: usize = 512;

/// A part's bytes as format 1 reads a run file: every file number names the part.
pub(crate) struct Window<'a, F> {
    pub(crate) files: &'a mut F,
    pub(crate) file: u32,
    pub(crate) offset: u64,
    pub(crate) length: u64,
}

impl<F: FileLayer> FileLayer for Window<'_, F> {
    fn len(&mut self, _: FileNumber) -> Result<u64, FileRefusal> {
        Ok(self.length)
    }

    fn read(&mut self, _: FileNumber, at: u64, out: &mut [u8]) -> Result<(), FileRefusal> {
        if at + out.len() as u64 > self.length {
            return Err(FileRefusal::ShortRead);
        }
        self.files.read(self.file, self.offset + at, out)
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
        if let Some(page) = self.parts.pages.borrow().get(&(at.file, at.offset)) {
            return Ok(page.to_vec());
        }
        let mut page = vec![0; PAGE];
        self.parts.check(self.files, at.file)?;
        self.files
            .read(at.file, at.offset, &mut page)
            .map_err(file_error)?;
        self.parts.count_read(0);
        let held = Rc::new(page.clone());
        self.parts
            .pages
            .borrow_mut()
            .insert((at.file, at.offset), held);
        Ok(page)
    }

    fn write(&mut self, page: &[u8]) -> Result<(u32, u64), Refusal> {
        let out = self.out.as_mut().expect("a job writes pages");
        let at = out.append(self.files, page, super::write::Cause::Table)?;
        let held = Rc::new(page.to_vec());
        self.parts.pages.borrow_mut().insert(at, held);
        Ok(at)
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
        let place = (part.file, part.offset);
        if let Some(run) = self.opened.borrow().get(&place) {
            return Ok(run.clone());
        }
        self.count_read(1);
        self.check(files, part.file)?;
        let mut window = window(files, part);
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
            let run = self.open(files, &part)?;
            let mut requests = [(key, 0)];
            let mut answer = [None];
            run.points(
                &mut window(files, &part),
                &mut requests,
                &mut answer,
                Some(self.wide.clone()),
                #[cfg(test)]
                Defect::None,
            )?;
            if requests[0].1 == HELD {
                let [answer] = answer;
                return Ok(answer);
            }
        }
        Ok(None)
    }

    /// Whether run `at`, or a run after it, may hold `key`: its filter's answer, which is
    /// never no for a key it holds.
    pub(crate) fn may_hold(
        &self,
        files: &mut (impl FileLayer + super::RunFiles),
        from: usize,
        key: &[u8],
    ) -> Result<bool, Refusal> {
        for at in from..self.list.len() {
            let Some(part) = self.find(files, at, key)? else {
                continue;
            };
            let run = self.open(files, &part)?;
            let mut path = crate::run::Path::default();
            if run.may_hold(
                &mut window(files, &part),
                &mut path,
                key,
                #[cfg(test)]
                Defect::None,
            )? {
                return Ok(true);
            }
        }
        Ok(false)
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
        let mut sources = {
            let mut files = files.try_borrow_mut().map_err(|_| Refusal::Busy)?;
            let mut sources = Vec::with_capacity(self.list.len());
            for at in 0..self.list.len() {
                let parts = self.load(&mut *files, at)?;
                sources.push(Chain::new(parts, bounds, range.reverse, true, 0));
            }
            sources
        };
        let mut live = edits(memory[0], range).peekable();
        let mut frozen = edits(memory[1], range).peekable();
        while range.limit > 0 {
            {
                let mut files = files.try_borrow_mut().map_err(|_| Refusal::Busy)?;
                for chain in &mut sources {
                    chain.fill(self, &mut *files, bounds)?;
                }
            }
            let mut entries = vec![live.peek().copied(), frozen.peek().copied()];
            entries.extend(sources.iter().map(Chain::entry));
            let (mut winner, mut same) = (None::<(&[u8], Option<&[u8]>)>, 0u64);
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
                    Ordering::Less => (winner, same) = (*entry, 1 << at),
                    Ordering::Equal => same |= 1 << at,
                    Ordering::Greater => {}
                }
            }
            let Some((key, value)) = winner else { break };
            if let Some(value) = value {
                if !visit(key, value) {
                    break;
                }
                range.limit -= 1;
            }
            drop(entries);
            if same & 1 != 0 {
                live.next();
            }
            if same & 2 != 0 {
                frozen.next();
            }
            for (at, chain) in sources.iter_mut().enumerate() {
                if same >> (at + 2) & 1 != 0 {
                    chain.advance();
                }
            }
        }
        Ok(())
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

pub(crate) fn window<'a, F>(files: &'a mut F, part: &Part) -> Window<'a, F> {
    Window {
        files,
        file: part.file,
        offset: part.offset,
        length: part.length.into(),
    }
}

/// A walk over the entries of a run's parts in key order, either way, within bounds.
pub(crate) struct Chain {
    parts: Rc<Vec<Part>>,
    /// The next part to open, counted from the start of the walk's direction.
    next: usize,
    reverse: bool,
    cached: bool,
    most: usize,
    open: Option<(Rc<Image>, Part, Cursor)>,
    ended: bool,
}

impl Chain {
    pub(crate) fn new(
        parts: Rc<Vec<Part>>,
        (lo, hi): (Bound<&[u8]>, Bound<&[u8]>),
        reverse: bool,
        cached: bool,
        most: usize,
    ) -> Self {
        let next = if reverse {
            let below = match hi {
                Bound::Included(key) => parts.partition_point(|p| p.first.as_slice() <= key),
                Bound::Excluded(key) => parts.partition_point(|p| p.first.as_slice() < key),
                Bound::Unbounded => parts.len(),
            };
            parts.len() - below
        } else {
            match lo {
                Bound::Included(key) => parts.partition_point(|p| p.last.as_slice() < key),
                Bound::Excluded(key) => parts.partition_point(|p| p.last.as_slice() <= key),
                Bound::Unbounded => 0,
            }
        };
        Self {
            parts,
            next,
            reverse,
            cached,
            most,
            open: None,
            ended: false,
        }
    }

    /// A walk over the given parts whole, forward, for a job.
    pub(crate) fn whole(parts: Vec<Part>, most: usize) -> Self {
        let unbounded = (Bound::Unbounded, Bound::Unbounded);
        Self::new(Rc::new(parts), unbounded, false, false, most)
    }

    fn part(&self) -> Option<&Part> {
        let at = if self.reverse {
            self.parts.len().checked_sub(self.next + 1)?
        } else {
            self.next
        };
        self.parts.get(at)
    }

    /// Loads the next entry within the bounds, opening parts as the walk reaches them.
    pub(crate) fn fill(
        &mut self,
        parts: &Parts,
        files: &mut (impl FileLayer + super::RunFiles),
        bounds: (Bound<&[u8]>, Bound<&[u8]>),
    ) -> Result<(), Refusal> {
        while !self.ended {
            if self.open.is_none() {
                let Some(part) = self.part().cloned() else {
                    self.ended = true;
                    break;
                };
                let outside = if self.reverse {
                    match bounds.0 {
                        Bound::Included(key) => part.last.as_slice() < key,
                        Bound::Excluded(key) => part.last.as_slice() <= key,
                        Bound::Unbounded => false,
                    }
                } else {
                    match bounds.1 {
                        Bound::Included(key) => part.first.as_slice() > key,
                        Bound::Excluded(key) => part.first.as_slice() >= key,
                        Bound::Unbounded => false,
                    }
                };
                if outside {
                    self.ended = true;
                    break;
                }
                let run = parts.open(files, &part)?;
                let wide = Some(parts.wide.clone());
                let cursor =
                    Cursor::new(self.reverse, self.cached, [wide.clone(), wide], self.most);
                self.open = Some((run, part, cursor));
                self.next += 1;
            }
            let (run, part, cursor) = self.open.as_mut().expect("an open part");
            // A part is read within its listed interval: a merge in progress narrows a
            // part whose lower rows its output already holds.
            let within = clamp(bounds, part);
            if cursor.lacks() {
                cursor.load(
                    run,
                    &mut window(files, part),
                    within,
                    #[cfg(test)]
                    Defect::None,
                )?;
                continue;
            }
            match cursor.entry() {
                Some((key, _)) if within.contains(&key) => break,
                Some((key, _)) if self.reverse != below(within.0, key) => cursor.advance(),
                _ => self.open = None,
            }
        }
        Ok(())
    }

    pub(crate) fn entry(&self) -> Option<(&[u8], Option<&[u8]>)> {
        self.open.as_ref().and_then(|(_, _, cursor)| cursor.entry())
    }

    /// The key-checksum of the entry the walk is on.
    pub(crate) fn hash(&self) -> Option<u32> {
        self.open.as_ref().and_then(|(_, _, cursor)| cursor.hash())
    }

    pub(crate) fn advance(&mut self) {
        if let Some((_, _, cursor)) = &mut self.open {
            cursor.advance();
        }
    }
}

fn edits<'a>(
    rows: &'a Rows,
    range: Range<'a>,
) -> impl Iterator<Item = (&'a [u8], Option<&'a [u8]>)> {
    let mut iter = rows.range(range.lo, range.hi);
    std::iter::from_fn(move || {
        if range.reverse {
            iter.next_back()
        } else {
            iter.next()
        }
    })
}

impl Run {
    pub(crate) fn new(root: Ref, sums: Sums, parts: Option<Vec<Part>>) -> Self {
        Self {
            held: std::cell::RefCell::new(parts.map(Rc::new)),
            root,
            sums,
            adjacent: std::cell::Cell::new(sums.stretch.min(sums.deletes)),
        }
    }
}

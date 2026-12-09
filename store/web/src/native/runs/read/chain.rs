//! Multi-part range walks and bounded part readers (split from `read.rs`).
use super::*;

enum Source {
    Listed(Rc<Vec<Part>>, usize),
    Table(Walk),
}

/// A walk over the entries of a run's parts in key order, either way, within bounds.
pub(crate) struct Chain {
    source: Source,
    reverse: bool,
    cached: bool,
    most: usize,
    open: Option<(Rc<Image>, Part, Cursor)>,
    ended: bool,
    positioned: bool,
    /// Eligible rows remaining in a cached cursor's current block.
    range_left: usize,
    resident: Vec<u8>,
}

impl Chain {
    pub(crate) fn new(
        parts: Rc<Vec<Part>>,
        (lo, hi): (Bound<&[u8]>, Bound<&[u8]>),
        reverse: bool,
        cached: bool,
        most: usize,
    ) -> Self {
        let next = starting_part(&parts, if reverse { hi } else { lo }, reverse);
        Self::with_source(Source::Listed(parts, next), reverse, cached, most)
    }

    pub(super) fn for_run(run: &Run, bounds: (Bound<&[u8]>, Bound<&[u8]>), reverse: bool) -> Self {
        if let Some(parts) = &*run.held.borrow() {
            return Self::new(parts.clone(), bounds, reverse, true, 0);
        }
        Self::with_source(Source::Table(Walk::new(run.root)), reverse, true, 0)
    }

    fn with_source(source: Source, reverse: bool, cached: bool, most: usize) -> Self {
        Self {
            source,
            reverse,
            cached,
            most,
            open: None,
            ended: false,
            positioned: false,
            range_left: 0,
            resident: Vec::new(),
        }
    }

    /// A walk over the given parts whole, forward, for a job.
    pub(crate) fn whole(parts: Vec<Part>, most: usize) -> Self {
        let unbounded = (Bound::Unbounded, Bound::Unbounded);
        Self::new(Rc::new(parts), unbounded, false, false, most)
    }

    fn next_part(
        &mut self,
        parts: &Parts,
        files: &mut (impl FileLayer + super::super::RunFiles),
        bounds: (Bound<&[u8]>, Bound<&[u8]>),
    ) -> Result<Option<Part>, Refusal> {
        match &mut self.source {
            Source::Listed(parts, next) => {
                let at = if self.reverse {
                    parts.len().checked_sub(*next + 1)
                } else {
                    Some(*next)
                };
                *next += 1;
                Ok(at.and_then(|at| parts.get(at)).cloned())
            }
            Source::Table(walk) => walk.next(
                &mut PageIo {
                    parts,
                    files,
                    out: None,
                },
                if self.reverse { bounds.1 } else { bounds.0 },
                self.reverse,
            ),
        }
    }

    /// Loads the next entry within the bounds, opening parts as the walk reaches them.
    pub(crate) fn fill(
        &mut self,
        parts: &Parts,
        files: &mut (impl FileLayer + super::super::RunFiles),
        bounds: (Bound<&[u8]>, Bound<&[u8]>),
    ) -> Result<(), Refusal> {
        self.fill_from(parts, files, bounds, false).map(|_| ())
    }

    pub(crate) fn fill_job(
        &mut self,
        parts: &Parts,
        files: &mut (impl FileLayer + super::super::RunFiles),
        bounds: (Bound<&[u8]>, Bound<&[u8]>),
    ) -> Result<bool, Refusal> {
        self.fill_from(parts, files, bounds, true)
    }

    fn fill_from(
        &mut self,
        parts: &Parts,
        files: &mut (impl FileLayer + super::super::RunFiles),
        bounds: (Bound<&[u8]>, Bound<&[u8]>),
        bounded: bool,
    ) -> Result<bool, Refusal> {
        if self.range_left != 0 {
            return Ok(true);
        }
        while !self.ended {
            if self.open.is_none() {
                let Some(part) = self.next_part(parts, files, bounds)? else {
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
                if bounded
                    && !parts
                        .opened
                        .borrow()
                        .contains_key(&(part.file, part.offset))
                    && !parts.admits_read(Image::open_read_bound() + parts.header_read(part.file))
                {
                    let Source::Listed(_, next) = &mut self.source else {
                        unreachable!("a maintenance cursor follows a part list");
                    };
                    *next -= 1;
                    return Ok(false);
                }
                let resident =
                    if bounded && u64::from(part.length) > super::super::budget::READ_BYTES {
                        if !parts.read_chunk(
                            files,
                            (part.file, part.offset, u64::from(part.length)),
                            &mut self.resident,
                            false,
                        )? {
                            let Source::Listed(_, next) = &mut self.source else {
                                unreachable!("a maintenance cursor follows a part list");
                            };
                            *next -= 1;
                            return Ok(false);
                        }
                        Some(&self.resident[..])
                    } else {
                        None
                    };
                let run = parts.open_from(files, &part, resident, !bounded)?;
                let wide = Some(parts.wide.clone());
                let cursor =
                    Cursor::new(self.reverse, self.cached, [wide.clone(), wide], self.most);
                self.open = Some((run, part, cursor));
            }
            let (run, part, cursor) = self.open.as_mut().expect("an open part");
            // A part is read within its listed interval: a merge in progress narrows a
            // part whose lower rows its output already holds.
            let within = clamp(bounds, part);
            if cursor.lacks() {
                let mut read = window(files, part, parts, Some(run), self.cached);
                read.resident = (!self.resident.is_empty()).then_some(&self.resident[..]);
                if bounded && read.resident.is_none() {
                    let loaded =
                        cursor.load_forward(run, &mut read, within, &mut self.positioned, || {
                            parts.read_room()
                        });
                    if !read.settle(loaded)? {
                        parts.read_stalled.set(true);
                        return Ok(false);
                    }
                } else if self.cached && part.values != 0 {
                    let loaded = cursor.load(
                        run,
                        &mut read,
                        within,
                        |read, block, source, data, cached| {
                            if read.checked_block(run, block, source.0, |rows, bytes| {
                                rows.load(bytes, data)
                            })? {
                                return Ok(());
                            }
                            run.read_block(
                                read,
                                block,
                                source,
                                data,
                                cached,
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
                    read.settle(loaded)?;
                } else {
                    let loaded = cursor.load(
                        run,
                        &mut read,
                        within,
                        crate::run::read_with!(run, read_block, Defect::None),
                        #[cfg(test)]
                        Defect::None,
                    );
                    read.settle(loaded)?;
                }
                if self.cached {
                    self.range_left = cursor.limit_block(within);
                    if self.range_left != 0 {
                        break;
                    }
                }
                continue;
            }
            if !self.cached {
                match cursor.entry() {
                    Some((key, _)) if within.contains(&key) => break,
                    Some((key, _)) if self.reverse != below(within.0, key) => {
                        cursor.advance();
                        continue;
                    }
                    _ => {}
                }
            }
            self.open = None;
            self.resident.clear();
        }
        Ok(true)
    }

    pub(crate) fn entry(&self) -> Option<(&[u8], Option<&[u8]>)> {
        self.open.as_ref().and_then(|(_, _, cursor)| cursor.entry())
    }

    /// Seeded: the part a forward walk over listed parts is in is opened again at its
    /// next fill and read from its start.
    #[cfg(any(test, feature = "observe"))]
    pub(crate) fn reopen(&mut self) {
        if let (Source::Listed(_, next), Some(_), false) =
            (&mut self.source, &self.open, self.reverse)
        {
            (*next, self.open) = (*next - 1, None);
            self.positioned = false;
            self.resident.clear();
        }
    }

    /// Whether the entry the walk is on holds a pointer.
    pub(crate) fn pointer(&self) -> bool {
        self.open
            .as_ref()
            .is_some_and(|(_, _, cursor)| cursor.pointer())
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

    pub(super) fn advance_range(&mut self) {
        self.range_left -= 1;
        let (_, _, cursor) = self.open.as_mut().expect("a range on a loaded block");
        if self.range_left == 0 {
            cursor.finish_block();
        } else {
            cursor.advance();
        }
    }
}

pub(crate) type PartRow = (Vec<u8>, Option<Vec<u8>>, Option<u32>, bool);

/// Holds one part's rows while a bounded read goes on across calls.
pub(crate) struct RowsOfPart {
    chain: Chain,
    rows: Vec<PartRow>,
}

impl RowsOfPart {
    pub(crate) fn new(part: &Part, window: usize) -> Self {
        Self {
            chain: Chain::whole(vec![part.clone()], window),
            rows: Vec::new(),
        }
    }

    pub(crate) fn read(
        &mut self,
        parts: &Parts,
        files: &mut (impl FileLayer + super::super::RunFiles),
        lower: Bound<&[u8]>,
    ) -> Result<Option<Vec<PartRow>>, Refusal> {
        loop {
            if !self
                .chain
                .fill_job(parts, files, (lower, Bound::Unbounded))?
            {
                return Ok(None);
            }
            let Some((key, value)) = self.chain.entry() else {
                return Ok(Some(std::mem::take(&mut self.rows)));
            };
            self.rows.push((
                key.to_vec(),
                value.map(<[u8]>::to_vec),
                self.chain.hash(),
                self.chain.pointer(),
            ));
            self.chain.advance();
        }
    }
}

pub(super) fn edits<'a>(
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

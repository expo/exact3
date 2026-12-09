//! Run index building, data blocks, and cursors (split from `run.rs`).
use super::*;

/// An entry of a page: a leaf's with its block's filter, or one above with its page's
/// checksum.
fn put(out: &mut Vec<u8>, first: &[u8], offset: u64, length: usize, named: &[u8]) {
    out.extend((first.len() as u16).to_le_bytes());
    out.extend(offset.to_le_bytes());
    out.extend((length as u32).to_le_bytes());
    out.extend(named);
    out.extend(first);
}

/// The index of a run being written (LLP 1172.026.004.000 §7). Leaf pages are made as the
/// blocks are and written after the last block. Each level above is made from the pages
/// of the level below, a page a call, until a level is one page: the root.
#[derive(Default)]
pub(crate) struct Tree {
    /// The leaf pages, each with its checksum but the one that begins at `open`.
    pub(super) leaves: Vec<u8>,
    pub(super) open: usize,
    pub(crate) index_at: u64,
    /// An entry for each page of the newest whole level, its offset counted from `base`,
    /// where that level begins, and how far those entries have been put in pages.
    pub(super) below: Vec<u8>,
    pub(super) base: u64,
    pub(super) paged: usize,
    pub(super) pages: u64,
    /// The same for the level being made, which begins at `start`.
    pub(super) above: Vec<u8>,
    pub(super) start: u64,
    pub(super) made: u64,
    pub(super) depth: usize,
    /// The entries of the last page made.
    pub(super) root: Vec<u8>,
    /// A job's tables, by which it sums the pages it makes sixteen bytes a step.
    pub(crate) wide: Option<Rc<Wide>>,
}

impl Tree {
    pub(super) fn push(&mut self, first: &[u8], offset: u64, length: usize, filter: &[u8]) {
        #[cfg(test)]
        let _part = crate::checks::span(crate::checks::Part::Index);
        if self.leaves.len() - self.open + before!(filter) + first.len() + CHECKSUM > BLOCK_BYTES {
            self.seal();
        }
        put(&mut self.leaves, first, offset, length, filter);
    }

    fn seal(&mut self) {
        let page = &self.leaves[self.open..];
        let first = entry(page, 0, bottom!(self.depth)).map_or(&[][..], |(first, _)| first.first);
        let sum = checksum_by(self.wide.as_deref(), page);
        let length = page.len() + CHECKSUM;
        let named = sum.to_le_bytes();
        put(&mut self.above, first, self.open as u64, length, &named);
        self.root.clear();
        self.root.extend(page);
        self.leaves.extend(sum.to_le_bytes());
        self.open = self.leaves.len();
        self.made += 1;
    }

    /// The next bytes of the index, which the writer puts at `offset`: the leaf level
    /// first, then one page of a level above. None once the root is written.
    pub(crate) fn page(&mut self, offset: u64) -> Option<Vec<u8>> {
        #[cfg(test)]
        let _part = crate::checks::span(crate::checks::Part::Index);
        let leaves = real!(self.depth) == 0;
        if leaves {
            self.seal();
            (self.index_at, self.start) = (offset, offset);
        }
        if leaves || self.paged == self.below.len() {
            self.below = std::mem::take(&mut self.above);
            (self.paged, self.pages, self.made) = (0, self.made, 0);
            (self.base, self.start) = (self.start, offset);
            self.depth += 1;
        }
        if leaves {
            self.start += self.leaves.len() as u64;
            return Some(std::mem::take(&mut self.leaves));
        }
        if self.pages == 1 {
            return None;
        }
        let mut page = Vec::with_capacity(BLOCK_BYTES);
        while let Some((child, after)) = entry(&self.below, self.paged, 2) {
            if page.len() + after - self.paged + CHECKSUM > BLOCK_BYTES {
                break;
            }
            let offset = self.base + child.offset;
            let named = child.sum.to_le_bytes();
            put(
                &mut page,
                child.first,
                offset,
                child.length as usize,
                &named,
            );
            self.paged = after;
        }
        let sum = checksum_by(self.wide.as_deref(), &page);
        let first = entry(&page, 0, 2)?.0.first;
        let length = page.len() + CHECKSUM;
        let named = sum.to_le_bytes();
        put(&mut self.above, first, offset - self.start, length, &named);
        self.made += 1;
        self.root.clear();
        self.root.extend(&page);
        page.extend(sum.to_le_bytes());
        Some(page)
    }

    /// The footer of the run whose index ends at `end`, and the footer's checksum.
    pub(crate) fn footer(
        &self,
        end: u64,
        (rows, deletes): (u64, u64),
        max_key: usize,
        last: u64,
    ) -> Option<(Vec<u8>, u32)> {
        let (root, _) = entry(&self.below, 0, 2).filter(|_| real!(self.depth) <= MAX_DEPTH)?;
        let mut bytes = Vec::with_capacity(FOOTER);
        bytes.extend(u32::try_from(end - self.index_at).ok()?.to_le_bytes());
        bytes.extend((root.length as u16).to_le_bytes());
        bytes.extend((real!(self.depth) as u16).to_le_bytes());
        bytes.extend(root.sum.to_le_bytes());
        // The index has a 32-bit byte length, so 48 bits suffice for the row count.
        let shape = rows | ((max_key as u64) << ROW_BITS);
        bytes.extend(shape.to_le_bytes());
        bytes.extend(deletes.to_le_bytes());
        bytes.extend(last.to_le_bytes());
        let crc = append_checksum(&mut bytes, None);
        Some((bytes, crc))
    }

    /// The run this tree indexes, once its footer is written. It holds the root.
    pub(crate) fn run(&self, file: File, shape: (usize, u64, u64, u64), cache: usize) -> Run {
        let root = Page {
            entries: Rc::from(&self.root[..]),
            offset: file.length - (FOOTER + self.root.len() + CHECKSUM) as u64,
            level: self.depth,
        };
        Run::new(file, shape, self.index_at, root, cache)
    }
}

/// The most bytes the index of `blocks` blocks takes under first keys of at most `key`
/// bytes: each level's entries, and a checksum for each of the most pages they fill.
pub(crate) fn index_bound(blocks: u64, key: u64) -> u64 {
    let (mut entries, mut entry, mut bytes) = (blocks, LEAF as u64 + key, 0);
    loop {
        let pages = entries
            .div_ceil((BLOCK_BYTES - CHECKSUM) as u64 / entry)
            .max(1);
        bytes += entries * entry + pages * CHECKSUM as u64;
        if pages == 1 {
            return bytes;
        }
        (entries, entry) = (pages, UPPER as u64 + key);
    }
}

#[cfg(unix)]
type RowHash = Option<u32>;
#[cfg(not(unix))]
type RowHash = u32;

#[derive(Default)]
pub(crate) struct DataBlock {
    pub(super) bytes: Vec<u8>,
    /// Where each key begins, its length, its value's length or none for a delete, and
    /// the key's checksum when computed by the decoder.
    pub(super) entries: Vec<(usize, usize, Option<usize>, RowHash)>,
}

impl DataBlock {
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn entry(&self, index: usize) -> (&[u8], Option<&[u8]>) {
        let (start, key, value, _) = self.entries[index];
        let end = untag!(start) + key;
        let value = value.map(|value| &self.bytes[end..end + value]);
        (&self.bytes[end - key..end], value)
    }
}

// Used by the bounded writer to enqueue one complete block at a time.
#[derive(Default)]
pub(crate) struct BlockBuilder {
    pub(crate) bytes: Vec<u8>,
    pub(super) filter: [u8; FILTER],
}

impl BlockBuilder {
    pub(crate) fn fits(&self, key: &[u8], value: Option<&[u8]>) -> bool {
        let entry = ENTRY_HEADER + key.len() + value.map_or(0, <[u8]>::len);
        self.bytes.is_empty() || self.bytes.len() + entry + CHECKSUM <= BLOCK_BYTES
    }

    /// Adds an entry. `hash` is its key's checksum where the block it was read from gave it.
    pub(crate) fn push(
        &mut self,
        key: &[u8],
        value: Option<&[u8]>,
        hash: Option<u32>,
        wide: Option<&Wide>,
    ) {
        #[cfg(test)]
        let _part = crate::checks::span(crate::checks::Part::Blocks);
        encode_entry(&mut self.bytes, key, value);
        mark(&mut self.filter, hash.unwrap_or_else(|| hashed(key, wide)));
    }

    pub(crate) fn finish(
        mut self,
        at: u64,
        tree: &mut Tree,
        wide: Option<&Wide>,
    ) -> Result<Vec<u8>, Refusal> {
        append_checksum(&mut self.bytes, wide);
        let (first, _) = decode_entry(&mut self.bytes.as_slice())
            .ok_or_else(|| damage("missing first run block entry"))?;
        tree.push(first, at, self.bytes.len(), &self.filter);
        Ok(self.bytes)
    }
}

pub(crate) fn append_checksum(bytes: &mut Vec<u8>, wide: Option<&Wide>) -> u32 {
    #[cfg(test)]
    let _part = crate::checks::span(crate::checks::Part::Checksum);
    let crc = checksum_by(wide, bytes);
    bytes.extend(crc.to_le_bytes());
    crc
}

/// A job's tables for its blocks and for the pages of the index.
pub(crate) type Tables = [Option<Rc<Wide>>; 2];

/// Where the bytes of a run's blocks that a job's cursor holds begin, those bytes, and
/// the most it reads at once: the blocks follow one another in the file, so a job reads
/// a slice of them in one call.
pub(crate) struct Ahead(pub(super) u64, pub(super) Vec<u8>, pub(super) usize);

/// A walk over a run's blocks in key order, either way.
pub(crate) struct Cursor {
    pub(super) path: Path,
    pub(super) reverse: bool,
    /// A range reads pages through the cache. A rewrite reads them from the file.
    pub(super) cached: bool,
    /// A job's tables, by which it checks the blocks it reads sixteen bytes a step.
    pub(super) wide: Option<Rc<Wide>>,
    /// What a job has read ahead of its run's blocks, a slice at most.
    pub(super) ahead: Ahead,
    pub(super) started: bool,
    #[cfg(feature = "observe")]
    pub(super) participated: bool,
    pub(super) done: bool,
    pub(super) data: DataBlock,
    pub(super) index: Option<usize>,
}

impl Cursor {
    pub(crate) fn new(reverse: bool, cached: bool, wide: Tables, most: usize) -> Self {
        let [wide, pages] = wide;
        Self {
            path: Path {
                wide: pages,
                ..Path::default()
            },
            reverse,
            cached,
            wide,
            ahead: Ahead(0, Vec::new(), most),
            started: false,
            #[cfg(feature = "observe")]
            participated: false,
            done: false,
            data: DataBlock::default(),
            index: None,
        }
    }

    /// Reads the next block between the bounds once the one before is passed: from the
    /// block that brackets the lower bound through the last whose first key satisfies the
    /// upper one.
    pub(crate) fn load<F: FileLayer>(
        &mut self,
        run: &Run,
        files: &mut F,
        (lo, hi): (Bound<&[u8]>, Bound<&[u8]>),
        #[cfg(unix)] read: impl FnOnce(
            &mut F,
            &Entry<'_>,
            Source<'_>,
            &mut DataBlock,
            bool,
        ) -> Result<(), Refusal>,
        #[cfg(test)] defect: Defect,
    ) -> Result<(), Refusal> {
        if !self.lacks() {
            return Ok(());
        }
        #[cfg(test)]
        let _part = crate::checks::span(crate::checks::Part::Load);
        let key = |bound| match bound {
            Bound::Included(key) | Bound::Excluded(key) => Some(key),
            Bound::Unbounded => None,
        };
        let prune = !self.started && self.cached;
        #[cfg(test)]
        let prune = prune && defect != Defect::ScanEveryRun;
        if prune
            && entry(&run.root.entries, 0, run.root.level).is_none_or(|(first, _)| match hi {
                Bound::Included(key) => first.first > key,
                Bound::Excluded(key) => first.first >= key,
                Bound::Unbounded => false,
            })
        {
            self.done = true;
            return Ok(());
        }
        let (reverse, cached) = (self.reverse, self.cached);
        let mut seek = |path: &mut Path, seek| {
            run.seek(
                files,
                path,
                seek,
                cached,
                #[cfg(test)]
                defect,
            )
        };
        let mut moved = if self.started {
            None
        } else if reverse {
            Some(seek(&mut self.path, key(hi).map_or(Seek::Last, Seek::Key))?)
        } else {
            let found = match key(lo) {
                Some(key) => seek(&mut self.path, Seek::Key(key))?,
                None => false,
            };
            Some(found || seek(&mut self.path, Seek::First)?)
        };
        // Backward from an excluded bound, the block that begins at the bound is passed.
        let at_bound = |path: &Path| matches!(hi, Bound::Excluded(key) if path.block().is_some_and(|(block, _)| block.first == key));
        if moved.is_none() || (moved == Some(true) && reverse && at_bound(&self.path)) {
            moved = Some(run.step(
                files,
                &mut self.path,
                reverse,
                cached,
                #[cfg(test)]
                defect,
            )?);
        }
        #[cfg(feature = "observe")]
        if !self.started {
            crate::observe::run();
        }
        self.started = true;
        let within = |first: &[u8]| match hi {
            Bound::Included(key) => first <= key,
            Bound::Excluded(key) => first < key,
            Bound::Unbounded => true,
        };
        let block = self
            .path
            .block()
            .filter(|(block, _)| moved == Some(true) && within(block.first));
        let Some((block, next)) = block else {
            self.done = true;
            return Ok(());
        };
        // Backward, no block before the one that brackets the lower bound is in the range.
        self.done = reverse && key(lo).is_some_and(|key| block.first <= key);
        #[cfg(test)]
        if defect == Defect::ExtraRangeBlock {
            run.read_block(
                files,
                &block,
                (next, None, None),
                &mut DataBlock::default(),
                false,
                defect,
            )?;
        }
        #[cfg(test)]
        if self.cached && defect == Defect::AllocateBlockPerStep {
            self.data = DataBlock::default();
        }
        #[cfg(feature = "observe")]
        if !self.participated && self.cached {
            crate::observe::merged_run();
            self.participated = true;
        }
        let ahead = Some(&mut self.ahead).filter(|ahead| ahead.2 > 0);
        #[cfg(not(unix))]
        run.read_block(
            files,
            &block,
            (next, self.wide.as_deref(), ahead),
            &mut self.data,
            cached,
            #[cfg(test)]
            defect,
        )?;
        #[cfg(unix)]
        read(
            files,
            &block,
            (next, self.wide.as_deref(), ahead),
            &mut self.data,
            cached,
        )?;
        self.index = Some(if reverse { self.data.len() - 1 } else { 0 });
        Ok(())
    }

    /// The bytes the cursor keeps of what it read ahead.
    #[cfg(test)]
    pub(crate) fn kept(&self) -> usize {
        self.ahead.1.capacity()
    }

    /// Whether the cursor has passed its block and may have another: a job asks before
    /// it calls `load`, which it would otherwise call for each key of each input.
    #[inline]
    pub(crate) fn lacks(&self) -> bool {
        self.index.is_none() && !self.done
    }

    pub(crate) fn entry(&self) -> Option<(&[u8], Option<&[u8]>)> {
        self.index.map(|index| self.data.entry(index))
    }

    /// The checksum of the key the cursor is on.
    pub(crate) fn hash(&self) -> Option<u32> {
        self.index
            .and_then(|index| self.data.entries[index].3.into())
    }

    pub(crate) fn advance(&mut self) {
        let Some(index) = self.index else { return };
        self.index = if self.reverse {
            index.checked_sub(1)
        } else {
            Some(index + 1).filter(|&next| next < self.data.len())
        };
        if self.index.is_none() && !self.cached {
            self.data = DataBlock::default();
        }
    }
}

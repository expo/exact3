use crate::format::{
    checksum, checksum_by, damage, decode_entry, encode_entry, file_error, kind, u32_at, u64_at,
    word, Wide, ENTRY_HEADER,
};
#[cfg(feature = "observe")]
use crate::observe::{span, Part};
use exact_store_api::{validate_key, Bound, Refusal, MAX_BATCH_BYTES, MAX_KEY_BYTES};
use exact_store_files::{FileLayer, FileNumber};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The most bytes of a block of several entries, and of a page of the index.
pub(crate) const BLOCK_BYTES: usize = 4096;
const HEADER: u64 = 16;
const FOOTER: usize = 40;
const CHECKSUM: usize = 4;
/// A run with no entry: the header, a root that is its checksum, and the footer.
pub(crate) const EMPTY: u64 = HEADER + (CHECKSUM + FOOTER) as u64;
/// A block's filter, 128 bits.
const FILTER: usize = 16;
/// What a leaf page's entry holds before its key: the key's length, a block's offset,
/// the block's length and its filter.
const LEAF: usize = 14 + FILTER;
/// An entry of a page above the leaves also holds its child's checksum.
const UPPER: usize = 18;
const ROW_BITS: u32 = 48;
/// A page holds three entries at any key length, so 32 levels index any run.
const MAX_DEPTH: usize = 32;
/// The position of a request whose key a run held, as a put or a delete.
pub(crate) const HELD: usize = usize::MAX;

#[cfg(test)]
use crate::checks::Defect;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct File {
    pub(crate) number: FileNumber,
    pub(crate) length: u64,
    pub(crate) checksum: u32,
}

pub(crate) struct Run {
    pub(crate) file: File,
    pub(crate) max_key: usize,
    /// The last commit the run holds, how many of its entries are deletes, and its entries.
    pub(crate) last: u64,
    pub(crate) deletes: u64,
    pub(crate) rows: u64,
    /// The most of its deletes known to be passed between two rows a range returns: its
    /// writer's longest stretch of deletes with no put of the run's own between them, in
    /// this handle, and more where a range passed more. Never more than `deletes`.
    /// `counted` is the writer's part of it: a run written from this one inherits only
    /// what a range raised above that.
    pub(crate) adjacent: Cell<u64>,
    pub(crate) counted: u64,
    /// The index pages the run's reads through its cache took from the file.
    pub(crate) fetched: Cell<u64>,
    /// Where the data blocks end and the index's pages begin.
    index_at: u64,
    root: Page,
    cache: RefCell<Cache>,
}

/// A verified page of the index.
#[derive(Clone)]
struct Page {
    /// Its entries, without its checksum.
    entries: Rc<[u8]>,
    offset: u64,
    /// One for a page of blocks, and one more for each level above.
    level: usize,
}

/// What a page's entry names: a data block, or a page of the level below.
pub(crate) struct Entry<'a> {
    pub(crate) first: &'a [u8],
    offset: u64,
    pub(crate) length: u32,
    sum: u32,
    filter: &'a [u8],
}

/// A key's checksum, which names its bits in a block's filter.
fn hashed(key: &[u8], wide: Option<&Wide>) -> u32 {
    #[cfg(test)]
    let _part = crate::checks::span(crate::checks::Part::Filter);
    checksum_by(wide, key)
}

/// The six bits a key of this checksum sets in its block's filter (LLP 1172.026.004.000 §7).
fn bits(hash: u32) -> impl Iterator<Item = usize> {
    (0..6).map(move |probe| ((hash & 0xffff) + probe * (hash >> 16 | 1)) as usize % 128)
}

fn mark(filter: &mut [u8; FILTER], hash: u32) {
    bits(hash).for_each(|bit| filter[bit / 8] |= 1 << (bit % 8));
}

/// Two keys in order. A job's law counts these (LLP 1172.026.004 §5).
#[inline]
pub(crate) fn order(a: &[u8], b: &[u8]) -> std::cmp::Ordering {
    #[cfg(test)]
    crate::checks::compared();
    #[cfg(feature = "observe")]
    let _part = span(Part::Compare);
    a.cmp(b)
}

/// Whether a filter has every bit of a key.
fn admits(filter: &[u8], key: &[u8]) -> bool {
    bits(checksum_by(None, key)).all(|bit| {
        filter
            .get(bit / 8)
            .is_some_and(|byte| byte >> (bit % 8) & 1 != 0)
    })
}

/// The entry at `at` of a page's entries, and where the next begins.
fn entry(entries: &[u8], at: usize, level: usize) -> Option<(Entry<'_>, usize)> {
    let head = head!(level);
    let end = at + head + u16::from_le_bytes(word(entries, at)?) as usize;
    let found = Entry {
        offset: u64_at(entries, at + 2)?,
        length: u32_at(entries, at + 10)?,
        sum: if level > 1 {
            u32_at(entries, at + sum_at!(level))?
        } else {
            0
        },
        filter: entries.get(at + 14..at + filter_end!(level, head))?,
        first: entries.get(at + head..end)?,
    };
    Some((found, end))
}

fn invalid() -> Refusal {
    damage("run index page failed validation")
}

/// Checks a page against what names it (LLP 1172.026.004.000 §7): its checksum, its first
/// key, the key that bounds it, and that what its entries name follows in order inside the
/// span below the page. Answers its longest key and the span its entries name.
#[allow(clippy::too_many_arguments)]
fn verify(
    page: &[u8],
    at: u64,
    level: usize,
    index_at: u64,
    sum: u32,
    first: Option<&[u8]>,
    next: Option<&[u8]>,
    wide: Option<&Wide>,
    #[cfg(test)] defect: Defect,
) -> Result<(usize, Option<(u64, u64)>), Refusal> {
    #[cfg(not(test))]
    let checked = true;
    #[cfg(test)]
    let (checked, first, next) = match defect {
        Defect::UncheckedPage => (false, first, next),
        Defect::LooseSeparator => (true, None, next),
        Defect::LooseBracket => (true, first, None),
        _ => (true, first, next),
    };
    let entries = payload(page, checked, wide)
        .filter(|entries| !checked || u32_at(page, entries.len()) == Some(sum))
        .ok_or_else(|| damage("run index page checksum failed"))?;
    // A page of one entry under a one-byte key: a leaf page below level 2, or a page above.
    let (span, sizes) = if upper!(level) {
        let entry = child!(level);
        (index_at..=at, entry + 1 + CHECKSUM..=BLOCK_BYTES)
    } else {
        (HEADER..=index_at, 11..=MAX_BATCH_BYTES + CHECKSUM)
    };
    let (mut pos, mut previous, mut named, mut longest) = (0, None, None, 0);
    while pos < entries.len() {
        let (child, after) = entry(entries, pos, level).ok_or_else(invalid)?;
        let end = child.offset.checked_add(child.length.into());
        let end = end.filter(|end| span.contains(end)).ok_or_else(invalid)?;
        let ordered = match previous {
            Some(previous) => previous < child.first,
            None => first.is_none_or(|first| first == child.first),
        };
        let (start, follows) = named.map_or((child.offset, true), |(start, end)| {
            (start, end == child.offset)
        });
        if !ordered
            || !follows
            || next.is_some_and(|next| child.first >= next)
            || validate_key(child.first).is_err()
            || !span.contains(&child.offset)
            || !sizes.contains(&(child.length as usize))
        {
            return Err(invalid());
        }
        longest = longest.max(child.first.len());
        (previous, named, pos) = (Some(child.first), Some((start, end)), after);
    }
    // Only the root of a run with no rows holds no entry.
    if first.is_some() && previous.is_none() {
        return Err(invalid());
    }
    Ok((longest, named))
}

/// What a block is read with: the first key of the block after it, a job's tables and
/// what its cursor has read ahead.
type Source<'a> = (Option<&'a [u8]>, Option<&'a Wide>, Option<&'a mut Ahead>);
type EntryVisitor<'a> = dyn FnMut(usize, &[u8], Option<&[u8]>, u32) + 'a;

/// Which leaf entry a path is stood on: the first, the last, or the last whose first key
/// is at or below a key.
#[derive(Clone, Copy)]
enum Seek<'a> {
    First,
    Last,
    Key(&'a [u8]),
}

fn find(page: &Page, seek: Seek<'_>) -> Option<usize> {
    #[cfg(feature = "observe")]
    let _part = span(Part::Index);
    let (mut at, mut found) = (0, None);
    while let Some((child, after)) = entry(&page.entries, at, page.level) {
        if matches!(seek, Seek::Key(key) if child.first > key) {
            break;
        }
        found = Some(at);
        if matches!(seek, Seek::First) {
            break;
        }
        at = after;
    }
    found
}

/// The entry beside the one at `at`.
fn beside(page: &Page, at: usize, reverse: bool) -> Option<usize> {
    #[cfg(feature = "observe")]
    let _part = span(Part::Index);
    if !reverse {
        let after = entry(&page.entries, at, page.level)?.1;
        return Some(after).filter(|&after| after < page.entries.len());
    }
    let (mut pos, mut previous) = (0, None);
    while pos < at {
        previous = Some(pos);
        pos = entry(&page.entries, pos, page.level)?.1;
    }
    previous
}

/// The pages a read holds from the root down, each with the entry the read is in. A read
/// keeps a page while it is inside the page's bracket, so it reads no page twice.
#[derive(Default)]
pub(crate) struct Path {
    steps: [Option<(Page, usize)>; MAX_DEPTH],
    len: usize,
    /// A job's tables, by which it checks the pages it reads sixteen bytes a step.
    wide: Option<Rc<Wide>>,
}

impl Path {
    fn top(&mut self) -> Option<&mut (Page, usize)> {
        self.steps[..self.len].last_mut()?.as_mut()
    }

    fn push(&mut self, page: Page, at: usize) {
        if let Some(step) = self.steps.get_mut(self.len) {
            *step = Some((page, at));
            self.len += 1;
        }
    }

    fn pop(&mut self) {
        self.len -= 1;
        self.steps[self.len] = None;
    }

    /// The first key after the entries the first `len` pages are in.
    fn next(&self, len: usize) -> Option<&[u8]> {
        self.steps[..len]
            .iter()
            .rev()
            .flatten()
            .find_map(|(page, at)| {
                let after = entry(&page.entries, *at, page.level)?.1;
                Some(entry(&page.entries, after, page.level)?.0.first)
            })
    }

    /// The block the path is stood on, and the first key of the block after it.
    pub(crate) fn block(&self) -> Option<(Entry<'_>, Option<&[u8]>)> {
        let (page, at) = self.steps[..self.len].last()?.as_ref()?;
        let block = entry(&page.entries, *at, page.level)?.0;
        leaf!(page.level).then(|| (block, self.next(self.len)))
    }
}

/// The index pages a run keeps, in order of offset, each with a mark that a read of it
/// sets. To make room the cache passes over them in turn from where it last stopped,
/// clears each mark it finds and drops the first page without one. Each step clears a
/// mark a read set or drops a page, so the steps are at most the pages put twice over
/// and the pages found: the choice costs the same at any bound.
struct Cache {
    limit: usize,
    held: usize,
    hand: usize,
    #[cfg(test)]
    steps: u64,
    pages: Vec<(bool, Page)>,
}

impl Cache {
    fn get(&mut self, offset: u64) -> Option<Page> {
        #[cfg(test)]
        let _part = crate::checks::span(crate::checks::Part::Cache);
        let at = self
            .pages
            .binary_search_by_key(&offset, |(_, page)| page.offset);
        let (used, page) = &mut self.pages[at.ok()?];
        *used = true;
        Some(page.clone())
    }

    fn put(&mut self, page: Page, #[cfg(test)] defect: Defect) {
        #[cfg(test)]
        let _part = crate::checks::span(crate::checks::Part::Cache);
        let size = page.entries.len() + CHECKSUM;
        let limit = self.limit;
        #[cfg(test)]
        let limit = match defect {
            Defect::UnboundedCache => usize::MAX,
            _ => limit,
        };
        #[cfg(test)]
        if defect == Defect::VictimByScan {
            self.steps += self.pages.len() as u64;
        }
        if !self.trim(size, limit) {
            return;
        }
        let at = self
            .pages
            .partition_point(|(_, held)| held.offset < page.offset);
        // The hand stays on the page it had reached.
        self.hand += usize::from(at <= self.hand);
        self.held += size;
        self.pages.insert(at, (true, page));
    }
}

impl Cache {
    /// Drops pages no read has marked since the hand passed them until `size` more
    /// bytes fit under `limit`, or says that they cannot.
    fn trim(&mut self, size: usize, limit: usize) -> bool {
        while self.held + size > limit {
            if self.pages.is_empty() {
                return false;
            }
            self.hand %= self.pages.len();
            #[cfg(test)]
            {
                self.steps += 1;
            }
            if std::mem::take(&mut self.pages[self.hand].0) {
                self.hand += 1;
            } else {
                self.held -= self.pages.remove(self.hand).1.entries.len() + CHECKSUM;
            }
        }
        true
    }
}

impl Run {
    /// Sets the most bytes of pages the run keeps, and drops what is over it.
    pub(crate) fn keep(&self, limit: usize) {
        let mut cache = self.cache.borrow_mut();
        cache.limit = limit;
        cache.trim(0, limit);
    }

    fn new(
        file: File,
        (max_key, last, deletes, rows): (usize, u64, u64, u64),
        index_at: u64,
        root: Page,
        cache: usize,
    ) -> Self {
        let cache = Cache {
            limit: cache,
            held: 0,
            hand: 0,
            #[cfg(test)]
            steps: 0,
            pages: Vec::new(),
        };
        Self {
            file,
            max_key,
            last,
            deletes,
            rows,
            adjacent: Cell::new(0),
            counted: 0,
            fetched: Cell::new(0),
            index_at,
            root,
            cache: RefCell::new(cache),
        }
    }

    /// Reads the header, the footer and the root, and nothing else.
    pub(crate) fn open(
        files: &mut impl FileLayer,
        file: File,
        order!(newer, oldest, lift): Order,
        cache: usize,
        #[cfg(test)] defect: Defect,
    ) -> Result<Self, Refusal> {
        if files.len(file.number).map_err(file_error)? != file.length {
            return Err(damage("run length differs from its manifest"));
        }
        let footer_at = file
            .length
            .checked_sub(FOOTER as u64)
            .filter(|&offset| offset >= HEADER + CHECKSUM as u64)
            .ok_or_else(|| damage("run footer is missing"))?;
        let mut header = [0; HEADER as usize];
        files
            .read(file.number, 0, &mut header)
            .map_err(file_error)?;
        let kind = kind(&header).map_err(|error| match error {
            Refusal::NotAByteStore => damage("manifest names a file with a damaged run header"),
            other => other,
        })?;
        if kind != 3 {
            return Err(damage("manifest names a file that is not a run"));
        }
        let mut footer = [0; FOOTER];
        files
            .read(file.number, footer_at, &mut footer)
            .map_err(file_error)?;
        let (index_at, root, depth, sum, shape, deletes, last) = (|| {
            let index_at = footer_at.checked_sub(u32_at(&footer, 0)?.into())?;
            let root = u16::from_le_bytes(word(&footer, 4)?) as usize;
            let depth = u16::from_le_bytes(word(&footer, 6)?) as usize;
            if u32_at(&footer, 36)? != file.checksum
                || checksum(&[&footer[..36]]) != file.checksum
                || index_at < HEADER
                || !(CHECKSUM..=BLOCK_BYTES).contains(&root)
                || root as u64 > footer_at - index_at
                || !(1..=MAX_DEPTH).contains(&depth)
            {
                return None;
            }
            Some((
                index_at,
                root,
                lifted!(depth, lift),
                u32_at(&footer, 8)?,
                u64_at(&footer, 12)?,
                u64_at(&footer, 20)?,
                u64_at(&footer, 28)?,
            ))
        })()
        .ok_or_else(|| damage("run footer failed validation"))?;
        let rows = shape & ((1 << ROW_BITS) - 1);
        let max_key = (shape >> ROW_BITS) as usize;
        #[cfg(test)]
        let oldest = oldest && defect != Defect::UnorderedList;
        if deletes > rows {
            return Err(damage("run footer counts more deletes than rows"));
        } else if oldest && deletes != 0 {
            return Err(damage("the oldest run holds deletes"));
        }
        // The newest run ends where the logs begin, and each other below the run before it.
        let ordered = match newer {
            Err(first) => last.checked_add(1) == Some(first),
            Ok(newer) => last < newer,
        };
        #[cfg(test)]
        let ordered = ordered || defect == Defect::UnorderedList;
        if !ordered && newer.is_err() {
            return Err(damage(
                "run footer disagrees with its manifest's first commit",
            ));
        } else if !ordered {
            return Err(damage("runs are out of order"));
        }
        let root_at = footer_at - root as u64;
        let mut buffer = [0; BLOCK_BYTES];
        let page = &mut buffer[..root];
        files.read(file.number, root_at, page).map_err(file_error)?;
        let (longest, named) = verify(
            page,
            root_at,
            depth,
            index_at,
            sum,
            None,
            None,
            None,
            #[cfg(test)]
            defect,
        )?;
        // The root is the last page of its level, so what it names ends where it begins.
        // The root of a run of one page names every block.
        let whole = match named {
            Some((_, end)) if upper!(depth) => end == root_at,
            Some(named) => named == (HEADER, index_at) && root_at == index_at,
            None => leaf!(depth) && (index_at, root_at) == (HEADER, HEADER),
        };
        if !whole || (rows == 0) != named.is_none() {
            return Err(invalid());
        }
        if max_key > MAX_KEY_BYTES || max_key < longest {
            return Err(damage("run maximum key length is invalid"));
        }
        let root = Page {
            entries: Rc::from(&page[..root - CHECKSUM]),
            offset: root_at,
            level: depth,
        };
        Ok(Self::new(
            file,
            (max_key, last, deletes, rows),
            index_at,
            root,
            cache,
        ))
    }

    /// The bytes of the run's data blocks with their checksums.
    pub(crate) fn data_bytes(&self) -> u64 {
        self.index_at - HEADER
    }

    /// The page a parent's entry names, from the cache or read and verified against the
    /// entry before anything in it is used.
    fn page(
        &self,
        files: &mut impl FileLayer,
        level: usize,
        child: &Entry<'_>,
        next: Option<&[u8]>,
        (cached, wide): (bool, Option<&Wide>),
        #[cfg(test)] defect: Defect,
    ) -> Result<Page, Refusal> {
        #[cfg(feature = "observe")]
        let _part = span(Part::Index);
        if cached {
            if let Some(page) = self.cache.borrow_mut().get(child.offset) {
                return Ok(page);
            }
            self.fetched.set(self.fetched.get() + 1);
        }
        let mut buffer = [0; BLOCK_BYTES];
        let bytes = buffer
            .get_mut(..child.length as usize)
            .ok_or_else(invalid)?;
        {
            #[cfg(feature = "observe")]
            let _part = span(Part::File);
            crate::write_span!(
                Read,
                bytes.len(),
                files.read(self.file.number, child.offset, bytes)
            )
            .map_err(file_error)?;
        }
        #[cfg(test)]
        if defect == Defect::PageTwice {
            files
                .read(self.file.number, child.offset, bytes)
                .map_err(file_error)?;
        }
        let (longest, _) = verify(
            bytes,
            child.offset,
            level,
            self.index_at,
            child.sum,
            Some(child.first),
            next,
            wide,
            #[cfg(test)]
            defect,
        )?;
        if longest > self.max_key {
            return Err(invalid());
        }
        let page = Page {
            entries: Rc::from(&bytes[..bytes.len() - CHECKSUM]),
            offset: child.offset,
            level,
        };
        if cached {
            self.cache.borrow_mut().put(
                page.clone(),
                #[cfg(test)]
                defect,
            );
        }
        Ok(page)
    }

    /// Stands the path on the leaf entry `seek` names, or answers false where the root has
    /// none. A key is sought at or after every key the path sought before, and the path
    /// keeps the pages whose brackets hold it.
    fn seek(
        &self,
        files: &mut impl FileLayer,
        path: &mut Path,
        seek: Seek<'_>,
        cached: bool,
        #[cfg(test)] defect: Defect,
    ) -> Result<bool, Refusal> {
        while path.len > 1
            && !matches!(seek, Seek::Key(key) if path.next(path.len - 1).is_none_or(|next| key < next))
        {
            path.pop();
        }
        if path.len == 0 {
            path.push(self.root.clone(), 0);
        }
        let Some((page, at)) = path.top() else {
            return Ok(false);
        };
        let Some(found) = find(page, seek) else {
            return Ok(false);
        };
        *at = found;
        self.descend(
            files,
            path,
            seek,
            cached,
            #[cfg(test)]
            defect,
        )
    }

    /// Follows the entry the path's last page is in down to a leaf.
    fn descend(
        &self,
        files: &mut impl FileLayer,
        path: &mut Path,
        seek: Seek<'_>,
        cached: bool,
        #[cfg(test)] defect: Defect,
    ) -> Result<bool, Refusal> {
        loop {
            let child = {
                let Some((page, at)) = path.steps[..path.len].last().and_then(Option::as_ref)
                else {
                    return Ok(false);
                };
                if leaf!(page.level) {
                    return Ok(true);
                }
                let (child, _) = entry(&page.entries, *at, page.level).ok_or_else(invalid)?;
                self.page(
                    files,
                    page.level - 1,
                    &child,
                    path.next(path.len),
                    (cached, path.wide.as_deref()),
                    #[cfg(test)]
                    defect,
                )?
            };
            let at = find(&child, seek).ok_or_else(invalid)?;
            path.push(child, at);
        }
    }

    /// Moves the path to the leaf entry beside the one it is stood on.
    fn step(
        &self,
        files: &mut impl FileLayer,
        path: &mut Path,
        reverse: bool,
        cached: bool,
        #[cfg(test)] defect: Defect,
    ) -> Result<bool, Refusal> {
        loop {
            let Some((page, at)) = path.top() else {
                return Ok(false);
            };
            if let Some(beside) = beside(page, *at, reverse) {
                *at = beside;
                break;
            }
            path.pop();
        }
        let seek = if reverse { Seek::Last } else { Seek::First };
        self.descend(
            files,
            path,
            seek,
            cached,
            #[cfg(test)]
            defect,
        )
    }

    /// Whether the run may hold `key`, as a put or as a delete: the answer of the filter
    /// of the block its index names for the key, which is never no for a key the run
    /// holds, and reads no block. Keys are asked in rising order along `path`.
    pub(crate) fn may_hold(
        &self,
        files: &mut impl FileLayer,
        path: &mut Path,
        key: &[u8],
        #[cfg(test)] defect: Defect,
    ) -> Result<bool, Refusal> {
        let found = self.seek(
            files,
            path,
            Seek::Key(key),
            true,
            #[cfg(test)]
            defect,
        )?;
        if !found {
            return Ok(false);
        }
        let (block, _) = path.block().ok_or_else(invalid)?;
        // A block above 4,096 bytes holds one key, its first.
        Ok(if block.length as usize > BLOCK_BYTES {
            key == block.first
        } else {
            admits(block.filter, key)
        })
    }

    /// Answers requests in key order, each a key and the position of its answer, and
    /// marks each request whose key the run holds, as a put or a delete, with `HELD`. Each
    /// page the requests reach is read once, and each block whose filter admits one.
    pub(crate) fn points(
        &self,
        files: &mut impl FileLayer,
        mut requests: &mut [(&[u8], usize)],
        answers: &mut [Option<Vec<u8>>],
        wide: Option<Rc<Wide>>,
        #[cfg(test)] defect: Defect,
    ) -> Result<(), Refusal> {
        let mut path = Path {
            wide,
            ..Path::default()
        };
        while let Some(&(key, _)) = requests.first() {
            let mut count = 1;
            if self.seek(
                files,
                &mut path,
                Seek::Key(key),
                true,
                #[cfg(test)]
                defect,
            )? {
                let (block, next) = path.block().ok_or_else(invalid)?;
                let inside = |limit: &dyn Fn(&[u8]) -> bool| {
                    requests.iter().take_while(|(key, _)| limit(key)).count()
                };
                count = inside(&|key| next.is_none_or(|next| key < next)).max(1);
                // A block above 4,096 bytes holds one key, so the run holds no other key
                // there: the block is not read and an older run is asked for that key.
                let reached = if block.length as usize > BLOCK_BYTES {
                    inside(&|key| key == block.first)
                } else {
                    count
                };
                #[cfg(test)]
                if defect == Defect::LongBlockHolds {
                    for request in &mut requests[reached..count] {
                        request.1 = HELD;
                    }
                }
                let group = &mut requests[..reached];
                let admitted = group.iter().any(|(key, _)| admits(block.filter, key));
                #[cfg(test)]
                let admitted = admitted || (defect == Defect::NoFilter && reached != 0);
                if admitted {
                    self.read_points(
                        files,
                        &block,
                        (next, path.wide.as_deref(), None),
                        group,
                        answers,
                        #[cfg(test)]
                        defect,
                    )?;
                }
            }
            requests = &mut std::mem::take(&mut requests)[count..];
        }
        Ok(())
    }

    fn read_block(
        &self,
        files: &mut impl FileLayer,
        block: &Entry<'_>,
        source: Source<'_>,
        data: &mut DataBlock,
        cached: bool,
        #[cfg(test)] defect: Defect,
    ) -> Result<(), Refusal> {
        let length = block.length as usize;
        let DataBlock { bytes, entries } = data;
        if length > bytes.len() {
            #[cfg(feature = "observe")]
            let _part = span(Part::Buffer);
            let size = if cached {
                length.max(BLOCK_BYTES)
            } else {
                length
            };
            // A growing block can reach the format's maximum, but its buffer never
            // doubles past it when it grows.
            bytes.reserve_exact(size - bytes.len());
            bytes.resize(size, 0);
        }
        entries.clear();
        self.read_entries(
            files,
            block,
            source,
            &mut bytes[..length],
            &mut |at, key, value, hash| {
                #[cfg(feature = "observe")]
                let _part = span(Part::Buffer);
                entries.push((at, key.len(), value.map(<[u8]>::len), hash));
            },
            #[cfg(test)]
            defect,
        )
    }

    /// Answers the requests of one block, in key order, and marks those it holds.
    fn read_points(
        &self,
        files: &mut impl FileLayer,
        block: &Entry<'_>,
        source: Source<'_>,
        group: &mut [(&[u8], usize)],
        answers: &mut [Option<Vec<u8>>],
        #[cfg(test)] defect: Defect,
    ) -> Result<(), Refusal> {
        let length = block.length as usize;
        let mut small = [0; BLOCK_BYTES];
        let mut large = Vec::new();
        let bytes = if length <= BLOCK_BYTES {
            &mut small[..length]
        } else {
            large.resize(length, 0);
            &mut large[..]
        };
        let (mut asked, mut whole) = (0, None);
        self.read_entries(
            files,
            block,
            source,
            bytes,
            &mut |at, candidate, value, _| {
                while let Some((key, position)) = group.get_mut(asked) {
                    if *key > candidate {
                        break;
                    }
                    asked += 1;
                    if *key != candidate {
                        continue;
                    }
                    // A delete is held as a put is: no older run is asked for the key.
                    #[cfg(not(test))]
                    let held = true;
                    #[cfg(test)]
                    let held = value.is_some() || defect != Defect::ReadPastDelete;
                    match value {
                        Some(value) if length > BLOCK_BYTES => {
                            let start = at + candidate.len();
                            whole = Some(start..start + value.len());
                        }
                        Some(value) => {
                            #[cfg(feature = "observe")]
                            let _part = span(Part::Buffer);
                            answers[*position] = Some(value.to_vec());
                        }
                        None => {}
                    }
                    if held && length <= BLOCK_BYTES {
                        *position = HELD;
                    }
                }
            },
            #[cfg(test)]
            defect,
        )?;
        // A block above 4,096 bytes has one entry, so every query names it and the
        // block's buffer becomes one of the answers.
        if let (Some(range), Some(((_, last), others))) = (whole, group.split_last_mut()) {
            #[cfg(feature = "observe")]
            let _part = span(Part::Buffer);
            let size = range.len();
            large.copy_within(range, 0);
            large.truncate(size);
            for (_, position) in others {
                answers[*position] = Some(large.clone());
                *position = HELD;
            }
            answers[*last] = Some(large);
            *last = HELD;
        }
        Ok(())
    }

    fn read_entries(
        &self,
        files: &mut impl FileLayer,
        block: &Entry<'_>,
        (next, wide, ahead): Source<'_>,
        bytes: &mut [u8],
        visit: &mut EntryVisitor<'_>,
        #[cfg(test)] defect: Defect,
    ) -> Result<(), Refusal> {
        let (file, at) = (self.file.number, block.offset);
        let length = bytes.len();
        #[cfg(test)]
        let length = [length, 0][usize::from(defect == Defect::LongBlockKept)];
        #[cfg(test)]
        let mut trusted = false;
        match ahead {
            // A block that is not all in what was read ahead begins the next read, which
            // ends with the blocks, where the index begins. A block as long as a read is
            // read alone into its own buffer, so a cursor keeps a read's bytes at most.
            Some(Ahead(start, held, most)) if length < *most => {
                if at < *start || at + bytes.len() as u64 > *start + held.len() as u64 {
                    let length = (self.index_at - at).min((*most).max(bytes.len()) as u64);
                    held.resize(length as usize, 0);
                    crate::write_span!(Read, held.len(), files.read(file, at, held))
                        .map_err(file_error)?;
                    *start = at;
                }
                let from = (at - *start) as usize;
                #[cfg(test)]
                (trusted = from != 0 && defect == Defect::ReadAheadTrusted);
                bytes.copy_from_slice(&held[from..from + bytes.len()]);
            }
            _ => {
                #[cfg(feature = "observe")]
                let _part = span(Part::File);
                crate::write_span!(Read, bytes.len(), files.read(file, at, bytes))
                    .map_err(file_error)?;
            }
        }
        let verify = true;
        #[cfg(test)]
        let verify = verify && defect != Defect::UncheckedRunBlock && !trusted;
        let mut left =
            payload(bytes, verify, wide).ok_or_else(|| damage("run block checksum failed"))?;
        #[cfg(feature = "observe")]
        let _part = span(Part::Decode);
        let (mut previous, mut filter) = (None, [0; FILTER]);
        let bounds = || damage("run block entries are out of bounds");
        while !left.is_empty() {
            let at = bytes.len() - CHECKSUM - left.len() + ENTRY_HEADER;
            let (key, value) =
                decode_entry(&mut left).ok_or_else(|| damage("run block has an invalid entry"))?;
            // Keys rise, so one comparison an entry orders them: the first is the key that
            // names the block, and the last is held below the block after, behind the loop.
            #[cfg(test)]
            if defect == Defect::ComparesEachPass
                && next.is_some_and(|next| order(key, next).is_ge())
            {
                return Err(bounds());
            }
            let ordered = match previous {
                None => order(block.first, key).is_eq(),
                Some(previous) => order(previous, key).is_lt(),
            };
            #[cfg(test)]
            let ordered = ordered
                || (defect == Defect::FirstKeyBelowItsName
                    && previous.is_none()
                    && key < block.first);
            // A run whose footer counts no delete holds none: the oldest run of a list.
            if !ordered
                || key.len() > self.max_key
                || (value.is_none() && self.deletes == 0)
                || ENTRY_HEADER + key.len() + value.map_or(0, <[u8]>::len) > MAX_BATCH_BYTES
                || (bytes.len() > BLOCK_BYTES && !left.is_empty())
            {
                return Err(bounds());
            }
            let hash = hashed(key, wide);
            mark(&mut filter, hash);
            visit(at, key, value, hash);
            previous = Some(key);
        }
        #[cfg(test)]
        let next = next.filter(|_| defect != Defect::BlockPastTheNext);
        if previous.is_some_and(|last| next.is_some_and(|next| order(last, next).is_ge())) {
            return Err(bounds());
        }
        let same = same!(filter == block.filter, self, block, bytes);
        #[cfg(test)]
        let same = same || defect == Defect::UncheckedFilter;
        if previous.is_none() || !same {
            return Err(damage("run block is empty or its filter is not its keys'"));
        }
        Ok(())
    }

    /// The first key and length of every block, in order.
    #[cfg(test)]
    pub(crate) fn blocks(&self, files: &mut impl FileLayer) -> Vec<(Vec<u8>, u32)> {
        let (mut path, mut blocks) = (Path::default(), Vec::new());
        let mut more = self.seek(files, &mut path, Seek::First, false, Defect::None);
        while more.unwrap() {
            let (block, _) = path.block().unwrap();
            blocks.push((block.first.to_vec(), block.length));
            more = self.step(files, &mut path, false, false, Defect::None);
        }
        blocks
    }

    /// The bytes the run holds for its index: the root and the cache's pages and table.
    #[cfg(test)]
    pub(crate) fn held(&self) -> (usize, usize) {
        let cache = self.cache.borrow();
        (self.root.entries.len(), cache.held)
    }

    /// The steps the cache has taken over its pages to choose what to drop.
    #[cfg(test)]
    pub(crate) fn passed(&self) -> u64 {
        self.cache.borrow().steps
    }

    #[cfg(test)]
    pub(crate) fn depth(&self) -> usize {
        self.root.level
    }
}

fn payload<'a>(bytes: &'a [u8], verify: bool, wide: Option<&Wide>) -> Option<&'a [u8]> {
    #[cfg(test)]
    let _part = crate::checks::span(crate::checks::Part::Checksum);
    #[cfg(feature = "observe")]
    let _part = span(Part::Checksum);
    let end = bytes.len().checked_sub(CHECKSUM)?;
    let (data, _) = bytes.split_at(end);
    (!verify || checksum_by(wide, data) == u32_at(bytes, end)?).then_some(data)
}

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
    leaves: Vec<u8>,
    open: usize,
    pub(crate) index_at: u64,
    /// An entry for each page of the newest whole level, its offset counted from `base`,
    /// where that level begins, and how far those entries have been put in pages.
    below: Vec<u8>,
    base: u64,
    paged: usize,
    pages: u64,
    /// The same for the level being made, which begins at `start`.
    above: Vec<u8>,
    start: u64,
    made: u64,
    depth: usize,
    /// The entries of the last page made.
    root: Vec<u8>,
    /// A job's tables, by which it sums the pages it makes sixteen bytes a step.
    pub(crate) wide: Option<Rc<Wide>>,
}

impl Tree {
    fn push(&mut self, first: &[u8], offset: u64, length: usize, filter: &[u8]) {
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

#[derive(Default)]
pub(crate) struct DataBlock {
    bytes: Vec<u8>,
    /// Where each key begins, its length, its value's length or none for a delete, and
    /// the key's checksum, which a job that writes the entry sets in its block's filter.
    entries: Vec<(usize, usize, Option<usize>, u32)>,
}

impl DataBlock {
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn entry(&self, index: usize) -> (&[u8], Option<&[u8]>) {
        let (start, key, value, _) = self.entries[index];
        let end = start + key;
        let value = value.map(|value| &self.bytes[end..end + value]);
        (&self.bytes[start..end], value)
    }
}

// Used by the bounded writer to enqueue one complete block at a time.
#[derive(Default)]
pub(crate) struct BlockBuilder {
    pub(crate) bytes: Vec<u8>,
    filter: [u8; FILTER],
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
pub(crate) struct Ahead(u64, Vec<u8>, usize);

/// A walk over a run's blocks in key order, either way.
pub(crate) struct Cursor {
    path: Path,
    reverse: bool,
    /// A range reads pages through the cache. A rewrite reads them from the file.
    cached: bool,
    /// A job's tables, by which it checks the blocks it reads sixteen bytes a step.
    wide: Option<Rc<Wide>>,
    /// What a job has read ahead of its run's blocks, a slice at most.
    ahead: Ahead,
    started: bool,
    #[cfg(feature = "observe")]
    participated: bool,
    done: bool,
    data: DataBlock,
    index: Option<usize>,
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
    pub(crate) fn load(
        &mut self,
        run: &Run,
        files: &mut impl FileLayer,
        (lo, hi): (Bound<&[u8]>, Bound<&[u8]>),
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
        run.read_block(
            files,
            &block,
            (next, self.wide.as_deref(), ahead),
            &mut self.data,
            cached,
            #[cfg(test)]
            defect,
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
        self.index.map(|index| self.data.entries[index].3)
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

// A part of native format 2 reads its pages higher up (`levels`).
mod levels;
pub(crate) use levels::*;

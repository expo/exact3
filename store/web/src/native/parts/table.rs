//! A run's part table (LLP 1172.026.004.002.000 §2.4): a tree of immutable 4 KiB pages,
//! one root a run, leaves listing parts in key order and each page above them listing its
//! children with their sums, so the root states what the level rules sum.
//!
//! A page is its level, its count of entries and its sums, its entries, and a checksum of
//! everything before it in its last four bytes. An entry is little-endian: a leaf's first
//! and last keys, each after a two-byte length, then file, offset, length, checksum, rows,
//! deletes, longest, leading and trailing delete stretches, value bytes and the set of
//! value files its pointers name. An inner entry holds the child's first key after its
//! length, file, offset, checksum and seven sums. A reference carries the page's checksum,
//! so torn and foreign pages are refused.
use super::Part;
#[cfg(any(test, feature = "observe"))]
use super::Seed;
use crate::format::{checksum, damage};
use exact_store_api::{Bound, Refusal};
use std::rc::Rc;

pub const PAGE: usize = 4096;
const HEAD: usize = 60;
const ROOM: usize = PAGE - HEAD - 4;
const LEAF_ENTRY: usize = 80;
const INNER_ENTRY: usize = 74;
const MAX_LEVEL: u8 = 32;

/// Where a page lies and its checksum: a root as the root slot names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ref {
    pub file: u32,
    pub offset: u64,
    pub checksum: u32,
}

/// A contiguous list's bytes, rows, deletes, delete stretches and the bytes of the values
/// its pointers name. A list is all deletes when `rows == deletes`, including the empty
/// list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sums {
    pub bytes: u64,
    pub rows: u64,
    pub deletes: u64,
    pub stretch: u64,
    pub leading_deletes: u64,
    pub trailing_deletes: u64,
    pub values: u64,
}

impl Sums {
    pub fn of(part: &Part) -> Self {
        Self {
            bytes: part.length.into(),
            rows: part.rows,
            deletes: part.deletes,
            stretch: part.stretch,
            leading_deletes: part.leading_deletes,
            trailing_deletes: part.trailing_deletes,
            values: part.values,
        }
    }

    /// Appends the summary immediately after this one in key order.
    pub fn add(&mut self, other: Self) {
        let across = self.trailing_deletes + other.leading_deletes;
        self.stretch = self.stretch.max(other.stretch).max(across);
        if self.rows == self.deletes {
            self.leading_deletes = across;
        }
        self.trailing_deletes = if other.rows == other.deletes {
            across
        } else {
            other.trailing_deletes
        };
        self.bytes += other.bytes;
        self.rows += other.rows;
        self.deletes += other.deletes;
        self.values += other.values;
    }

    fn words(self) -> [u64; 7] {
        [
            self.bytes,
            self.rows,
            self.deletes,
            self.stretch,
            self.leading_deletes,
            self.trailing_deletes,
            self.values,
        ]
    }
}

/// Where a table's pages are kept: the caller's run files.
pub trait Pages {
    /// The page at `at` as it was written, without checking it.
    fn read(&mut self, at: Ref) -> Result<Vec<u8>, Refusal>;
    /// The verified page. A file-backed caller can hold the decoded entries.
    fn checked(&mut self, at: Ref) -> Result<Rc<Decoded>, Refusal> {
        let page = self.read(at)?;
        Decoded::read(at, &page, |bytes| checksum(&[bytes])).map(Rc::new)
    }
    /// Appends a page, and answers its file and offset.
    fn write(&mut self, page: &[u8]) -> Result<(u32, u64), Refusal>;
}

/// A child of a page above the leaves.
#[derive(Clone)]
struct Child {
    key: Vec<u8>,
    at: Ref,
    sums: Sums,
}

enum Node {
    Leaf(Vec<Part>),
    Inner(Vec<Child>),
}

/// A table page with its reference checksum and decoded entries.
pub struct Decoded {
    level: u8,
    sum: u32,
    sums: Sums,
    node: Node,
}

impl Decoded {
    pub(crate) fn read(
        at: Ref,
        page: &[u8],
        sum: impl FnOnce(&[u8]) -> u32,
    ) -> Result<Self, Refusal> {
        #[cfg(feature = "observe")]
        crate::native::runs::TABLE_WORK.with(|work| work.set(work.get() + 1));
        let body = page
            .get(..PAGE - 4)
            .filter(|_| page.len() == PAGE)
            .ok_or_else(bad_checksum)?;
        let sum = sum(body);
        if page[PAGE - 4..] != sum.to_le_bytes() || sum != at.checksum {
            return Err(bad_checksum());
        }
        Self::written(page, sum)
    }

    pub(crate) fn written(page: &[u8], sum: u32) -> Result<Self, Refusal> {
        let malformed = || damage("a part table page is malformed");
        let sums = Reader(&page[4..HEAD]).sums().ok_or_else(malformed)?;
        let count = u16::from_le_bytes([page[2], page[3]]) as usize;
        let mut r = Reader(&page[HEAD..PAGE - 4]);
        let level = page[0];
        if level > MAX_LEVEL {
            return Err(malformed());
        }
        let node = if level == 0 {
            Node::Leaf(
                r.entries(count, LEAF_ENTRY, Reader::part)
                    .ok_or_else(malformed)?,
            )
        } else {
            Node::Inner(
                r.entries(count, INNER_ENTRY, Reader::child)
                    .ok_or_else(malformed)?,
            )
        };
        Ok(Self {
            level,
            sum,
            sums,
            node,
        })
    }

    pub(crate) fn matches(&self, at: Ref) -> Result<(), Refusal> {
        (self.sum == at.checksum)
            .then_some(())
            .ok_or_else(bad_checksum)
    }

    pub(crate) fn check_level(&self, expected: Option<u8>) -> Result<(), Refusal> {
        if expected.is_some_and(|level| self.level != level) {
            return Err(damage("a part table child has an invalid level"));
        }
        Ok(())
    }

    pub(crate) fn push_children(&self, stack: &mut Vec<(Ref, Option<u8>)>) {
        if let Node::Inner(children) = &self.node {
            let child_level = self.level.checked_sub(1);
            stack.extend(children.iter().rev().map(|child| (child.at, child_level)));
        }
    }

    /// Resident allocation, including Rc's two reference counts and owned keys.
    pub(crate) fn bytes(&self) -> usize {
        size_of::<Self>()
            + 2 * size_of::<usize>()
            + match &self.node {
                Node::Leaf(parts) => {
                    parts.capacity() * size_of::<Part>()
                        + parts
                            .iter()
                            .map(|p| p.first.capacity() + p.last.capacity())
                            .sum::<usize>()
                }
                Node::Inner(children) => {
                    children.capacity() * size_of::<Child>()
                        + children.iter().map(|c| c.key.capacity()).sum::<usize>()
                }
            }
    }
}

fn bad_checksum() -> Refusal {
    damage("a part table page fails its checksum")
}

/// A run's table over the caller's pages. A lookup reads one page a level and one leaf;
/// a rewrite reads and writes the leaves it changes and their ancestors, and keeps
/// every other page at its address.
pub struct Table<P> {
    pub pages: P,
    /// A file a rewrite empties of this table's pages: a page in it is rewritten with its
    /// ancestors even where none of its parts changes.
    pub moving: Option<u32>,
    #[cfg(any(test, feature = "observe"))]
    pub(crate) seed: Seed,
}

impl<P: Pages> Table<P> {
    pub fn new(pages: P) -> Self {
        Self {
            pages,
            moving: None,
            #[cfg(any(test, feature = "observe"))]
            seed: Seed::None,
        }
    }

    /// The run's sums, from its root alone.
    pub fn sums(&mut self, root: Ref) -> Result<Sums, Refusal> {
        Ok(self.pages.checked(root)?.sums)
    }

    fn checked_level(&mut self, at: Ref, expected: Option<u8>) -> Result<Rc<Decoded>, Refusal> {
        let page = self.pages.checked(at)?;
        page.check_level(expected)?;
        Ok(page)
    }

    /// The part whose interval holds `key`.
    pub fn lookup(&mut self, root: Ref, key: &[u8]) -> Result<Option<Part>, Refusal> {
        let mut at = root;
        let mut expected = None;
        loop {
            let page = self.checked_level(at, expected)?;
            match &page.node {
                Node::Inner(children) => {
                    let below = children.partition_point(|c| c.key.as_slice() <= key);
                    let Some(child) = below.checked_sub(1) else {
                        return Ok(None);
                    };
                    let child_level = page.level.checked_sub(1);
                    #[cfg(any(test, feature = "observe"))]
                    if self.seed == Seed::ScanLeaves {
                        for before in &children[..child] {
                            self.checked_level(before.at, child_level)?;
                        }
                    }
                    at = children[child].at;
                    expected = child_level;
                }
                Node::Leaf(parts) => {
                    let at_or_below = |p: &Part| p.first.as_slice() <= key;
                    #[cfg(any(test, feature = "observe"))]
                    let at_or_below = |p: &Part| match self.seed {
                        Seed::NextAtBoundary => p.first.as_slice() < key,
                        _ => at_or_below(p),
                    };
                    let below = parts.partition_point(at_or_below);
                    let part = below.checked_sub(1).map(|at| &parts[at]);
                    return Ok(part.filter(|p| key <= p.last.as_slice()).cloned());
                }
            }
        }
    }

    /// Visits the part of each sorted request, sharing its path with the rest of its group.
    pub(crate) fn groups<'k>(
        &mut self,
        at: Ref,
        keys: &mut [(&'k [u8], usize)],
        visit: &mut impl FnMut(&mut P, &Part, &mut [(&'k [u8], usize)]) -> Result<(), Refusal>,
    ) -> Result<(), Refusal> {
        self.groups_at(at, None, keys, visit)
    }

    fn groups_at<'k>(
        &mut self,
        at: Ref,
        expected: Option<u8>,
        mut keys: &mut [(&'k [u8], usize)],
        visit: &mut impl FnMut(&mut P, &Part, &mut [(&'k [u8], usize)]) -> Result<(), Refusal>,
    ) -> Result<(), Refusal> {
        let page = self.checked_level(at, expected)?;
        match &page.node {
            Node::Leaf(parts) => groups(parts, keys, |part, group| {
                visit(&mut self.pages, part, group)
            }),
            Node::Inner(children) => {
                let child_level = page.level.checked_sub(1);
                while let Some(&(key, _)) = keys.first() {
                    let next = children.partition_point(|c| c.key.as_slice() <= key);
                    let count = keys.partition_point(|(key, _)| {
                        children.get(next).is_none_or(|c| *key < c.key.as_slice())
                    });
                    let (group, more) = keys.split_at_mut(count);
                    keys = more;
                    if let Some(child) = next.checked_sub(1) {
                        self.groups_at(children[child].at, child_level, group, visit)?;
                    }
                }
                Ok(())
            }
        }
    }

    /// Every part, in key order: what a writer holds of its runs after an open.
    pub fn parts(&mut self, root: Ref) -> Result<Vec<Part>, Refusal> {
        let (mut parts, mut stack) = (Vec::new(), vec![(root, None)]);
        while let Some((at, expected)) = stack.pop() {
            let page = self.checked_level(at, expected)?;
            match &page.node {
                Node::Leaf(leaf) => parts.extend_from_slice(leaf),
                Node::Inner(_) => page.push_children(&mut stack),
            }
        }
        Ok(parts)
    }

    /// Every page the table reaches, the root first: what its run file holds of it.
    pub fn pages(&mut self, root: Ref) -> Result<Vec<Ref>, Refusal> {
        let (mut pages, mut stack) = (Vec::new(), vec![(root, None)]);
        while let Some((at, expected)) = stack.pop() {
            pages.push(at);
            let page = self.checked_level(at, expected)?;
            if let Node::Inner(children) = &page.node {
                let child_level = page.level.checked_sub(1);
                stack.extend(children.iter().map(|c| (c.at, child_level)));
            }
        }
        Ok(pages)
    }

    /// The table of a job's output from the table `root` of the input it keeps pages of:
    /// the parts first keyed in `remove` taken out and `insert` put in, both ascending.
    /// `None` is an empty table. A key in `remove` that names no part is refused.
    pub fn rewrite(
        &mut self,
        root: Option<Ref>,
        remove: &[Vec<u8>],
        insert: &[Part],
    ) -> Result<Option<Ref>, Refusal> {
        let (mut level, mut pages) = match root {
            None => (0, self.leaves(insert.to_vec())?),
            Some(root) => self.edit(root, None, remove, insert)?,
        };
        while pages.len() > 1 {
            level += 1;
            pages = self.inner(level, pages)?;
        }
        Ok(pages.pop().map(|page| page.at))
    }

    fn edit(
        &mut self,
        at: Ref,
        expected: Option<u8>,
        remove: &[Vec<u8>],
        insert: &[Part],
    ) -> Result<(u8, Vec<Child>), Refusal> {
        let page = self.checked_level(at, expected)?;
        let children = match &page.node {
            Node::Leaf(parts) => {
                let before = parts.len();
                let kept = parts
                    .iter()
                    .filter(|p| remove.binary_search(&p.first).is_err())
                    .cloned();
                let mut kept: Vec<Part> = kept.collect();
                if kept.len() + remove.len() != before {
                    return Err(damage(
                        "a part table edit removes a part the table does not list",
                    ));
                }
                kept.extend_from_slice(insert);
                kept.sort_by(|a, b| a.first.cmp(&b.first));
                return Ok((0, self.leaves(kept)?));
            }
            Node::Inner(children) => children,
        };
        let child_level = page.level.checked_sub(1);
        let (mut remove, mut insert, mut out) = (remove, insert, Vec::new());
        for (at, child) in children.iter().enumerate() {
            let end = children.get(at + 1).map(|next| next.key.as_slice());
            let below = |key: &[u8]| end.is_none_or(|end| key < end);
            let (mine, rest) = remove.split_at(remove.partition_point(|k| below(k)));
            let (new, more) = insert.split_at(insert.partition_point(|p| below(&p.first)));
            (remove, insert) = (rest, more);
            let keep = mine.is_empty() && new.is_empty() && !self.reaches(child.at, child_level)?;
            #[cfg(any(test, feature = "observe"))]
            let keep = keep && self.seed != Seed::WholeTable;
            match keep {
                true => out.push(child.clone()),
                false => out.append(&mut self.edit(child.at, child_level, mine, new)?.1),
            }
        }
        Ok((page.level, self.inner(page.level, out)?))
    }

    /// Whether a page of the subtree at `at` lies in the file being emptied.
    fn reaches(&mut self, at: Ref, expected: Option<u8>) -> Result<bool, Refusal> {
        let Some(file) = self.moving else {
            return Ok(false);
        };
        if at.file == file {
            return Ok(true);
        }
        let page = self.checked_level(at, expected)?;
        if let Node::Inner(children) = &page.node {
            let child_level = page.level.checked_sub(1);
            for child in children {
                if self.reaches(child.at, child_level)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn leaves(&mut self, parts: Vec<Part>) -> Result<Vec<Child>, Refusal> {
        let entries = parts.iter().map(|part| {
            let mut entry = Vec::with_capacity(LEAF_ENTRY + part.first.len() + part.last.len());
            for key in [&part.first, &part.last] {
                entry.extend((key.len() as u16).to_le_bytes());
                entry.extend(key.as_slice());
            }
            entry.extend(part.file.to_le_bytes());
            entry.extend(part.offset.to_le_bytes());
            entry.extend(part.length.to_le_bytes());
            entry.extend(part.checksum.to_le_bytes());
            let sums = Sums::of(part);
            for n in &sums.words()[1..] {
                entry.extend(n.to_le_bytes());
            }
            entry.extend(part.named.to_le_bytes());
            (entry, sums, part.first.clone())
        });
        self.pack(0, entries.collect())
    }

    fn inner(&mut self, level: u8, children: Vec<Child>) -> Result<Vec<Child>, Refusal> {
        let entries = children.into_iter().map(|child| {
            let mut entry = Vec::with_capacity(INNER_ENTRY + child.key.len());
            entry.extend((child.key.len() as u16).to_le_bytes());
            entry.extend(child.key.as_slice());
            entry.extend(child.at.file.to_le_bytes());
            entry.extend(child.at.offset.to_le_bytes());
            entry.extend(child.at.checksum.to_le_bytes());
            for n in child.sums.words() {
                entry.extend(n.to_le_bytes());
            }
            (entry, child.sums, child.key)
        });
        self.pack(level, entries.collect())
    }

    /// Entries into as few pages as hold them, filled evenly, each written.
    fn pack(
        &mut self,
        level: u8,
        entries: Vec<(Vec<u8>, Sums, Vec<u8>)>,
    ) -> Result<Vec<Child>, Refusal> {
        let total: usize = entries.iter().map(|(entry, ..)| entry.len()).sum();
        let target = total.div_ceil(total.div_ceil(ROOM).max(1));
        let mut pages: Vec<(Vec<u8>, Sums, Vec<u8>, u16)> = Vec::new();
        for (entry, sums, key) in entries {
            assert!(entry.len() <= ROOM, "a key is at most 1,024 bytes");
            let used = pages.last().map(|(page, ..)| page.len() - HEAD);
            if used.is_none_or(|used| used + entry.len() > ROOM || used >= target) {
                pages.push((vec![0; HEAD], Sums::default(), key, 0));
            }
            let (page, page_sums, _, count) = pages.last_mut().expect("a page");
            page.extend(entry);
            #[cfg(any(test, feature = "observe"))]
            let within = page_sums.stretch.max(sums.stretch);
            page_sums.add(sums);
            #[cfg(any(test, feature = "observe"))]
            if self.seed == Seed::PartStretchOnly {
                page_sums.stretch = within;
            }
            *count += 1;
        }
        let mut children = Vec::with_capacity(pages.len());
        for (mut page, sums, key, count) in pages {
            page[0] = level;
            page[2..4].copy_from_slice(&count.to_le_bytes());
            for (at, n) in sums.words().into_iter().enumerate() {
                page[4 + 8 * at..12 + 8 * at].copy_from_slice(&n.to_le_bytes());
            }
            page.resize(PAGE - 4, 0);
            let sum = checksum(&[&page]);
            page.extend(sum.to_le_bytes());
            let (file, offset) = self.pages.write(&page)?;
            let at = Ref {
                file,
                offset,
                checksum: sum,
            };
            children.push(Child { key, at, sums });
        }
        Ok(children)
    }
}

/// A range keeps one path into the table and asks for another part only when needed.
pub(crate) struct Walk {
    root: Option<Ref>,
    path: Vec<(Rc<Decoded>, usize)>,
}

impl Walk {
    pub(crate) fn new(root: Ref) -> Self {
        Self {
            root: Some(root),
            path: Vec::new(),
        }
    }

    pub(crate) fn next(
        &mut self,
        pages: &mut impl Pages,
        bound: Bound<&[u8]>,
        reverse: bool,
    ) -> Result<Option<Part>, Refusal> {
        let mut read = self.root.take();
        loop {
            if let Some(at) = read.take() {
                let page = pages.checked(at)?;
                if self
                    .path
                    .last()
                    .is_some_and(|(parent, _)| parent.level.checked_sub(1) != Some(page.level))
                {
                    return Err(damage("a part table child has an invalid level"));
                }
                let start = match &page.node {
                    Node::Leaf(parts) => starting_part(parts, bound, reverse),
                    Node::Inner(children) => starting_child(children, bound, reverse),
                };
                self.path.push((page, start));
            }
            let Some((page, next)) = self.path.last_mut() else {
                return Ok(None);
            };
            match &page.node {
                Node::Leaf(parts) => {
                    if let Some(part) = take(parts, next, reverse) {
                        return Ok(Some(part.clone()));
                    }
                }
                Node::Inner(children) => {
                    if let Some(child) = take(children, next, reverse) {
                        read = Some(child.at);
                        continue;
                    }
                }
            }
            self.path.pop();
        }
    }
}

fn take<'a, T>(items: &'a [T], next: &mut usize, reverse: bool) -> Option<&'a T> {
    let at = if reverse {
        items.len().checked_sub(*next + 1)?
    } else {
        *next
    };
    let item = items.get(at)?;
    *next += 1;
    Some(item)
}

fn starting_child(children: &[Child], bound: Bound<&[u8]>, reverse: bool) -> usize {
    match (reverse, bound) {
        (_, Bound::Unbounded) => 0,
        (false, Bound::Included(key) | Bound::Excluded(key)) => children
            .partition_point(|c| c.key.as_slice() <= key)
            .saturating_sub(1),
        (true, Bound::Included(key)) => {
            children.len() - children.partition_point(|c| c.key.as_slice() <= key)
        }
        (true, Bound::Excluded(key)) => {
            children.len() - children.partition_point(|c| c.key.as_slice() < key)
        }
    }
}

pub(crate) fn starting_part(parts: &[Part], bound: Bound<&[u8]>, reverse: bool) -> usize {
    match (reverse, bound) {
        (_, Bound::Unbounded) => 0,
        (false, Bound::Included(key)) => parts.partition_point(|p| p.last.as_slice() < key),
        (false, Bound::Excluded(key)) => parts.partition_point(|p| p.last.as_slice() <= key),
        (true, Bound::Included(key)) => {
            parts.len() - parts.partition_point(|p| p.first.as_slice() <= key)
        }
        (true, Bound::Excluded(key)) => {
            parts.len() - parts.partition_point(|p| p.first.as_slice() < key)
        }
    }
}

/// Visits the part intervals that hold requests. Gaps advance to the next interval.
pub(crate) fn groups<'k>(
    parts: &[Part],
    mut keys: &mut [(&'k [u8], usize)],
    mut visit: impl FnMut(&Part, &mut [(&'k [u8], usize)]) -> Result<(), Refusal>,
) -> Result<(), Refusal> {
    while let Some(&(key, _)) = keys.first() {
        let next = parts.partition_point(|p| p.last.as_slice() < key);
        let Some(part) = parts.get(next) else { break };
        let skip = keys.partition_point(|(key, _)| *key < part.first.as_slice());
        keys = &mut keys[skip..];
        let count = keys.partition_point(|(key, _)| *key <= part.last.as_slice());
        if count > 0 {
            let (group, more) = keys.split_at_mut(count);
            visit(part, group)?;
            keys = more;
        }
    }
    Ok(())
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn entries<T>(
        &mut self,
        count: usize,
        width: usize,
        read: fn(&mut Self) -> Option<T>,
    ) -> Option<Vec<T>> {
        if count > self.0.len() / width {
            return None;
        }
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            entries.push(read(self)?);
        }
        Some(entries)
    }

    fn bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*head)
    }

    fn key(&mut self) -> Option<Vec<u8>> {
        let len = u16::from_le_bytes(self.bytes()?).into();
        let (key, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(key.to_vec())
    }

    fn u32(&mut self) -> Option<u32> {
        self.bytes().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.bytes().map(u64::from_le_bytes)
    }

    fn sums(&mut self) -> Option<Sums> {
        let bytes = self.u64()?;
        self.sums_after_length(bytes)
    }

    fn sums_after_length(&mut self, bytes: u64) -> Option<Sums> {
        Some(Sums {
            bytes,
            rows: self.u64()?,
            deletes: self.u64()?,
            stretch: self.u64()?,
            leading_deletes: self.u64()?,
            trailing_deletes: self.u64()?,
            values: self.u64()?,
        })
    }

    fn part(&mut self) -> Option<Part> {
        let (first, last) = (self.key()?, self.key()?);
        let (file, offset, length, checksum) = (self.u32()?, self.u64()?, self.u32()?, self.u32()?);
        let sums = self.sums_after_length(length.into())?;
        let named = self.u64()?;
        Some(Part {
            first,
            last,
            file,
            offset,
            length,
            checksum,
            rows: sums.rows,
            deletes: sums.deletes,
            stretch: sums.stretch,
            leading_deletes: sums.leading_deletes,
            trailing_deletes: sums.trailing_deletes,
            values: sums.values,
            named,
        })
    }

    fn child(&mut self) -> Option<Child> {
        Some(Child {
            key: self.key()?,
            at: Ref {
                file: self.u32()?,
                offset: self.u64()?,
                checksum: self.u32()?,
            },
            sums: self.sums()?,
        })
    }
}

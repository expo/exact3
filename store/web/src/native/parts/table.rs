//! A run's part table (LLP 1172.026.004.002.000 §2.4): a tree of immutable 4 KiB pages,
//! one root a run, leaves listing parts in key order and each page above them listing its
//! children with their sums, so the root states what the level rules sum.
//!
//! A page is its level, its count of entries and its sums, its entries, and a checksum of
//! everything before it in its last four bytes. An entry is little-endian: a leaf's first
//! and last keys, each after a two-byte length, then file, offset, length, checksum, rows,
//! deletes and longest, leading and trailing delete stretches. An inner entry holds
//! the child's first key after its length, file, offset, checksum and six sums. A
//! reference carries the page's checksum, so torn and foreign pages are refused.
use super::Part;
#[cfg(any(test, feature = "observe"))]
use super::Seed;
use crate::format::{checksum, damage};
use exact_store_api::Refusal;

pub const PAGE: usize = 4096;
const HEAD: usize = 52;
const ROOM: usize = PAGE - HEAD - 4;
const LEAF_ENTRY: usize = 64;
const INNER_ENTRY: usize = 66;

/// Where a page lies and its checksum: a root as the root slot names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ref {
    pub file: u32,
    pub offset: u64,
    pub checksum: u32,
}

/// A contiguous list's bytes, rows, deletes and delete stretches. A list is all
/// deletes when `rows == deletes`, including the empty list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sums {
    pub bytes: u64,
    pub rows: u64,
    pub deletes: u64,
    pub stretch: u64,
    pub leading_deletes: u64,
    pub trailing_deletes: u64,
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
    }

    fn words(self) -> [u64; 6] {
        [
            self.bytes,
            self.rows,
            self.deletes,
            self.stretch,
            self.leading_deletes,
            self.trailing_deletes,
        ]
    }
}

/// Where a table's pages are kept: the caller's run files.
pub trait Pages {
    /// The page at `at` as it was written, without checking it.
    fn read(&mut self, at: Ref) -> Result<Vec<u8>, Refusal>;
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
        Ok(self.read(root)?.1)
    }

    /// The part whose interval holds `key`.
    pub fn lookup(&mut self, root: Ref, key: &[u8]) -> Result<Option<Part>, Refusal> {
        let mut at = root;
        loop {
            match self.read(at)?.2 {
                Node::Inner(children) => {
                    let below = children.partition_point(|c| c.key.as_slice() <= key);
                    let Some(child) = below.checked_sub(1) else {
                        return Ok(None);
                    };
                    #[cfg(any(test, feature = "observe"))]
                    if self.seed == Seed::ScanLeaves {
                        for before in &children[..child] {
                            self.read(before.at)?;
                        }
                    }
                    at = children[child].at;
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

    /// Every part, in key order: what a writer holds of its runs after an open.
    pub fn parts(&mut self, root: Ref) -> Result<Vec<Part>, Refusal> {
        let (mut parts, mut stack) = (Vec::new(), vec![root]);
        while let Some(at) = stack.pop() {
            match self.read(at)?.2 {
                Node::Leaf(mut leaf) => parts.append(&mut leaf),
                Node::Inner(children) => stack.extend(children.iter().rev().map(|c| c.at)),
            }
        }
        Ok(parts)
    }

    /// Every page the table reaches, the root first: what its run file holds of it.
    pub fn pages(&mut self, root: Ref) -> Result<Vec<Ref>, Refusal> {
        let (mut pages, mut stack) = (Vec::new(), vec![root]);
        while let Some(at) = stack.pop() {
            pages.push(at);
            if let Node::Inner(children) = self.read(at)?.2 {
                stack.extend(children.iter().map(|c| c.at));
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
            Some(root) => self.edit(root, remove, insert)?,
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
        remove: &[Vec<u8>],
        insert: &[Part],
    ) -> Result<(u8, Vec<Child>), Refusal> {
        let (level, _, node) = self.read(at)?;
        let children = match node {
            Node::Leaf(parts) => {
                let before = parts.len();
                let kept = parts
                    .into_iter()
                    .filter(|p| remove.binary_search(&p.first).is_err());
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
        let (mut remove, mut insert, mut out) = (remove, insert, Vec::new());
        for (at, child) in children.iter().enumerate() {
            let end = children.get(at + 1).map(|next| next.key.as_slice());
            let below = |key: &[u8]| end.is_none_or(|end| key < end);
            let (mine, rest) = remove.split_at(remove.partition_point(|k| below(k)));
            let (new, more) = insert.split_at(insert.partition_point(|p| below(&p.first)));
            (remove, insert) = (rest, more);
            let keep = mine.is_empty() && new.is_empty() && !self.reaches(child.at)?;
            #[cfg(any(test, feature = "observe"))]
            let keep = keep && self.seed != Seed::WholeTable;
            match keep {
                true => out.push(child.clone()),
                false => out.append(&mut self.edit(child.at, mine, new)?.1),
            }
        }
        Ok((level, self.inner(level, out)?))
    }

    /// Whether a page of the subtree at `at` lies in the file being emptied.
    fn reaches(&mut self, at: Ref) -> Result<bool, Refusal> {
        let Some(file) = self.moving else {
            return Ok(false);
        };
        if at.file == file {
            return Ok(true);
        }
        if let Node::Inner(children) = self.read(at)?.2 {
            for child in children {
                if self.reaches(child.at)? {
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

    fn read(&mut self, at: Ref) -> Result<(u8, Sums, Node), Refusal> {
        let page = self.pages.read(at)?;
        let refused = || damage("a part table page fails its checksum");
        let body = page
            .get(..PAGE - 4)
            .filter(|_| page.len() == PAGE)
            .ok_or_else(refused)?;
        let sum = checksum(&[body]);
        if page[PAGE - 4..] != sum.to_le_bytes() || sum != at.checksum {
            return Err(refused());
        }
        let malformed = || damage("a part table page is malformed");
        let sums = Reader(&page[4..HEAD]).sums().ok_or_else(malformed)?;
        let count = u16::from_le_bytes([page[2], page[3]]);
        let mut r = Reader(&page[HEAD..PAGE - 4]);
        let node = match page[0] {
            0 => Node::Leaf(
                (0..count)
                    .map(|_| r.part())
                    .collect::<Option<_>>()
                    .ok_or_else(malformed)?,
            ),
            _ => Node::Inner(
                (0..count)
                    .map(|_| r.child())
                    .collect::<Option<_>>()
                    .ok_or_else(malformed)?,
            ),
        };
        Ok((page[0], sums, node))
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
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
        })
    }

    fn part(&mut self) -> Option<Part> {
        let (first, last) = (self.key()?, self.key()?);
        let (file, offset, length, checksum) = (self.u32()?, self.u64()?, self.u32()?, self.u32()?);
        let sums = self.sums_after_length(length.into())?;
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

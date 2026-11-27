//! Independent decoding of the native selector, root and group envelopes.
use super::*;
use alloc::{format, string::String};

type Image = BTreeMap<String, Vec<u8>>;
fn record_header(b: &[u8], kind: u8) -> bool {
    b.get(..8) == Some(&MAGIC)
        && b.get(8..12) == Some(&[2, 0, kind, if kind == LOG { 12 } else { 0 }])
        && b.get(..16).and_then(sealed).is_some()
}
fn fixed(b: &[u8], kind: u8, n: usize, fields: usize) -> bool {
    b.len() == n
        && record_header(b, kind)
        && sealed(b).is_some()
        && b[fields..n - 4].iter().all(|v| *v == 0)
}
fn common(mut b: Vec<u8>, kind: u8) -> Result<Vec<u8>, Outcome> {
    if !record_header(&b, kind) {
        return refuse(Rule::Header);
    }
    b[8] = 1;
    let sum = crc(&b[..12]);
    b[12..16].copy_from_slice(&sum.to_le_bytes());
    Ok(b)
}
pub fn native_directory(partition: u128, selector: &[u8]) -> Option<String> {
    (fixed(selector, 4, 64, 60)
        && bytes_at(selector, 16) == Some(partition.to_le_bytes())
        && u32_at(selector, 56) == Some(2))
    .then(|| {
        format!(
            "{:032x}",
            u128::from_le_bytes(bytes_at(selector, 32).unwrap())
        )
    })
}

/// The image contains names relative to the selected incarnation directory.
pub fn read_native(partition: u128, selector: &[u8], files: &BTreeMap<String, Vec<u8>>) -> Outcome {
    decode(partition, selector, files).unwrap_or_else(|e| e)
}
fn decode(partition: u128, selector: &[u8], files: &Image) -> Result<Outcome, Outcome> {
    native_directory(partition, selector).ok_or(Outcome::CannotRecover(Rule::Missing))?;
    let file = |s: &str| files.get(s).ok_or(Outcome::CannotRecover(Rule::Missing));
    let slots = file("0")?;
    if slots.len() != 4 * UNIT {
        return refuse(Rule::Manifest);
    }
    // A root's generation names its slot by parity; it names a manifest and a live log,
    // and a version exactly where it names a log.
    let mut roots = slots[..2 * UNIT]
        .chunks_exact(UNIT)
        .zip(0..)
        .filter(|(b, i)| {
            let at = |o: usize| u64_at(b, o).unwrap_or(0);
            let log = |j: usize| u32_at(b, 48 + 4 * j).unwrap_or(0);
            layout(b).is_some_and(|l| fixed(b, 5, UNIT, l.used))
                && at(32).checked_sub(1).is_some_and(|g| g % 2 == *i)
                && at(40) != 0
                && log(1) != 0
                && (0..2).all(|j| (log(j) == 0) == (at(56 + 8 * j) == 0))
        })
        .map(|(b, _)| b)
        .collect::<Vec<_>>();
    roots.sort_by_key(|b| u64_at(b, 32));
    let root = roots
        .pop()
        .ok_or(Outcome::CannotRecover(Rule::NoManifest))?;
    if roots.last().is_some_and(|b| b[32..40] == root[32..40]) || root[16..32] != selector[32..48] {
        return refuse(Rule::Manifest);
    }
    if u64_at(root, 88) == Some(u64::MAX) {
        return refuse(Rule::Sequence);
    }
    let manifest = common(
        file(&format!("m{}", u64_at(root, 40).unwrap()))?.clone(),
        MANIFEST,
    )?;
    if let Some(m) = bare(&manifest) {
        return parted(root, selector, &m, files);
    }
    let Slot::Valid(m) = slot(&manifest, Seed::Sound) else {
        return refuse(Rule::Manifest);
    };
    let logs = [u32_at(root, 48).unwrap(), u32_at(root, 52).unwrap()];
    if m.logs.is_empty()
        || logs
            .iter()
            .copied()
            .filter(|x| *x != 0)
            .ne(m.logs.iter().copied())
        || m.first.checked_sub(1) != u64_at(root, 88)
    {
        return refuse(Rule::Manifest);
    }
    let mut virtual_files = Files::new();
    for &(n, _, _) in &m.runs {
        virtual_files.insert(n, common(file(&format!("r{n}"))?.clone(), RUN)?);
    }
    logs_of(root, files, &mut virtual_files)?;
    let mut store = recover(&virtual_files, &m, Seed::Sound)?;
    store.epoch = store.epoch.max(u64_at(selector, 48).unwrap());
    Ok(Outcome::Store(store))
}

/// The logs a root names, each unpacked to format 1's log, into `virtual_files`.
fn logs_of(root: &[u8], files: &Image, virtual_files: &mut Files) -> Result<Vec<u32>, Outcome> {
    let mut named = Vec::new();
    for i in 0..2 {
        let n = u32_at(root, 48 + 4 * i).unwrap();
        if n == 0 {
            continue;
        }
        let version = u64_at(root, 56 + 8 * i).unwrap();
        let mut id = root[16..32].to_vec();
        id.extend(n.to_le_bytes());
        id.extend(version.to_le_bytes());
        let bytes = files
            .get(&format!("l{n}-{version}"))
            .ok_or(Outcome::CannotRecover(Rule::Missing))?;
        virtual_files.insert(n, unpack_log(bytes, &id)?);
        named.push(n);
    }
    Ok(named)
}

struct Record2 {
    next: usize,
    offset: usize,
    data: Vec<u8>,
}
fn field(data: &[u8], mut at: usize, start: usize, count: usize) -> Option<(usize, Vec<u8>)> {
    let mut b = Vec::new();
    while b.len() < count {
        if at != start && at.is_multiple_of(UNIT) {
            if data.get(at..at + 8)? != [0; 8] {
                return None;
            }
            at += 8;
        }
        let n = (UNIT - at % UNIT).min(count - b.len());
        b.extend(data.get(at..at + n)?);
        at += n;
    }
    Some((at, b))
}
/// A frame is summed by CRC-32 (reflected 0xEDB88320), not the CRC-32C its records end in:
/// under one polynomial a record followed by its own checksum would cancel.
fn frame_crc(bytes: &[u8]) -> u32 {
    let mut c = !0u32;
    for &byte in bytes {
        c ^= u32::from(byte);
        for _ in 0..8 {
            c = if c & 1 == 1 {
                (c >> 1) ^ 0xEDB8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}
fn entry(data: &[u8], id: &[u8], at: usize, origin: usize, tag: &[u8]) -> Option<Record2> {
    let (cursor, mut h) = field(data, at, at, 32)?;
    if &h[..8] != tag || u64_at(&h, 8)? != origin as u64 {
        return None;
    }
    let n = u32_at(&h, 24)? as usize;
    if n > 5 * 1024 * 1024 || (n == 0) != (tag == b"ExFloor2") {
        return None;
    }
    let offset = usize::try_from(u64_at(&h, 16)?).ok()?;
    let (next, payload) = field(data, cursor, at, n)?;
    let sum = u32_at(&h, 28)?;
    h.truncate(28);
    h.extend(id);
    h.extend(&payload);
    (frame_crc(&h) == sum).then_some(Record2 {
        next,
        offset,
        data: payload,
    })
}
/// A log's first unit carries the incarnation, number and version its frames are sealed under.
fn unpack_log(b: &[u8], id: &[u8]) -> Result<Vec<u8>, Outcome> {
    let mut out = common(
        b.get(..UNIT)
            .ok_or(Outcome::CannotRecover(Rule::FirstUnit))?
            .to_vec(),
        LOG,
    )?;
    if out[36..64] != *id {
        return refuse(Rule::FirstUnit);
    }
    out[36..64].fill(0);
    let mut groups = BTreeMap::<usize, Vec<usize>>::new();
    let mut floors = BTreeMap::new();
    for at in (UNIT..b.len()).step_by(UNIT) {
        if let Some(s) = entry(b, id, at, at, b"ExFloor2") {
            floors.insert(at, s.offset);
            continue;
        }
        if b.get(at..at + 8) != Some(b"ExGroup2") {
            continue;
        }
        let Some(origin) = u64_at(b, at + 8)
            .and_then(|v| usize::try_from(v).ok())
            .filter(|v| *v >= UNIT && *v <= at && v.is_multiple_of(UNIT))
        else {
            continue;
        };
        if entry(b, id, at, origin, b"ExGroup2").is_some() {
            groups.entry(origin).or_default().push(at);
        }
    }
    let mut expected = UNIT;
    let mut proven = true;
    for (origin, locations) in groups {
        if let Some(floor) = floors.remove(&expected) {
            if floor != out.len() {
                return refuse(Rule::LostFlushed);
            }
            expected += UNIT;
        }
        if !proven || origin != expected {
            return refuse(Rule::LostFlushed);
        }
        // The copy counts only where the length it holds puts it.
        let second = locations.iter().copied().find(|&s| {
            let mut used = 0;
            while let Some(r) = entry(
                b,
                id,
                s + used,
                origin,
                if used == 0 { b"ExGroup2" } else { b"ExEntry2" },
            ) {
                used = r.next - s;
            }
            s != origin && (origin + used).next_multiple_of(UNIT) == s
        });
        out.resize(out.len().next_multiple_of(UNIT), 0);
        let start = out.len();
        let mut used = 0;
        proven = true;
        loop {
            let tag = if used == 0 { b"ExGroup2" } else { b"ExEntry2" };
            let left = entry(b, id, origin + used, origin, tag);
            let right = second.and_then(|s| entry(b, id, s + used, origin, tag));
            if let (Some(a), Some(c)) = (&left, &right) {
                if a.offset != c.offset || a.data != c.data {
                    return refuse(Rule::Sequence);
                }
            }
            let chosen = match (left, right) {
                (None, None) => break,
                (Some(a), Some(_)) => (a, origin),
                (Some(a), None) => {
                    proven = false;
                    (a, origin)
                }
                (None, Some(c)) => {
                    proven = false;
                    (c, second.unwrap())
                }
            };
            if chosen.0.offset != out.len() {
                return refuse(Rule::Sequence);
            }
            used = chosen.0.next - chosen.1;
            out.extend(chosen.0.data);
        }
        let boundary = (origin + used).next_multiple_of(UNIT);
        if out.len() - start > 65536 {
            if second.is_some() {
                return refuse(Rule::Sequence);
            }
            expected = boundary;
            proven = true;
        } else {
            if second.is_some_and(|s| s < boundary) {
                return refuse(Rule::Sequence);
            }
            proven &= second == Some(boundary);
            expected = (boundary + used).next_multiple_of(UNIT);
        }
    }
    if !floors.is_empty() && (floors.len() != 1 || floors.get(&expected) != Some(&out.len())) {
        return refuse(Rule::LostFlushed);
    }
    Ok(out)
}

/// The most recent complete advertisement, for offline inspection of the slots file.
#[derive(Debug, PartialEq, Eq)]
pub struct NativeHead {
    pub generation: u64,
    pub manifest: u64,
    pub logs: [u32; 2],
    pub versions: [u64; 2],
    pub ends: [u64; 2],
    pub commit: u64,
}
pub fn native_head(selector: &[u8], slots: &[u8]) -> Option<NativeHead> {
    if !fixed(selector, 4, 64, 60) || slots.len() != 4 * UNIT {
        return None;
    }
    slots[2 * UNIT..]
        .chunks_exact(UNIT)
        .enumerate()
        .filter_map(|(i, b)| {
            if !layout(b).is_some_and(|l| fixed(b, 6, UNIT, l.used))
                || b[16..32] != selector[32..48]
            {
                return None;
            }
            let generation = u64_at(b, 32)?;
            if generation.checked_sub(1)? % 2 != i as u64 {
                return None;
            }
            Some(NativeHead {
                generation,
                manifest: u64_at(b, 40)?,
                logs: [u32_at(b, 48)?, u32_at(b, 52)?],
                versions: [u64_at(b, 56)?, u64_at(b, 64)?],
                ends: [u64_at(b, 72)?, u64_at(b, 80)?],
                commit: u64_at(b, 88)?,
            })
        })
        .max_by_key(|h| h.generation)
}

/// The root slot's layout after its first 96 bytes (LLP 1172.026.004.002.000 §2.6): six
/// table roots, newest run first, then the run files with their published ends and
/// referenced bytes.
struct Layout {
    tables: Vec<(u32, u64, u32)>,
    files: Vec<(u32, u64, u64)>,
    used: usize,
}

fn layout(b: &[u8]) -> Option<Layout> {
    let mut tables = Vec::new();
    for at in (96..192).step_by(16) {
        let root = (u32_at(b, at)?, u64_at(b, at + 4)?, u32_at(b, at + 12)?);
        match root {
            (0, 0, 0) => {}
            (0, ..) => return None,
            _ if 96 + 16 * tables.len() == at => tables.push(root),
            _ => return None,
        }
    }
    let count = u32_at(b, 192)? as usize;
    let used = 196usize.checked_add(count.checked_mul(20)?)?;
    let files = (196..used.min(UNIT - 4))
        .step_by(20)
        .map(|at| Some((u32_at(b, at)?, u64_at(b, at + 4)?, u64_at(b, at + 12)?)))
        .collect::<Option<Vec<_>>>()?;
    (used <= UNIT - 4).then_some(Layout {
        tables,
        files,
        used,
    })
}

/// A manifest that lists no run of format 1, as format 1 reads one but for its logs and
/// first commit, which the root names (§2.6): its generation, epoch and next.
fn bare(bytes: &[u8]) -> Option<Manifest> {
    let count = u32_at(bytes, 40).filter(|&n| n <= 2)? as usize;
    let end = 56 + 4 * count;
    (matches!(head(bytes), Head::Good(MANIFEST))
        && bytes.len() == SLOT
        && u32_at(bytes, 36) == Some(0)
        && bytes.get(..end).and_then(sealed).is_some()
        && bytes[end..].iter().all(|&b| b == 0))
    .then_some(Manifest {
        generation: u64_at(bytes, 16).filter(|&g| g != 0)?,
        epoch: u64_at(bytes, 24)?,
        next: u32_at(bytes, 32).filter(|&n| n >= 3)?,
        runs: Vec::new(),
        logs: Vec::new(),
        first: 0,
    })
}

/// A part as its run's table names it (§2.4).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Named {
    first: Vec<u8>,
    last: Vec<u8>,
    file: u32,
    offset: u64,
    length: u32,
    checksum: u32,
    rows: u64,
    deletes: u64,
}

/// What a check of the parts is wrong in, kept so its check is seen to refuse it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Checks {
    Sound,
    #[cfg(test)]
    OverlapUnchecked,
}

const PAGE: usize = 4096;
const PAGE_HEAD: usize = 52;

struct Cursor<'a>(&'a [u8]);

impl Cursor<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }
    fn u32(&mut self) -> Option<u32> {
        u32_at(self.take(4)?, 0)
    }
    fn u64(&mut self) -> Option<u64> {
        u64_at(self.take(8)?, 0)
    }
    fn key(&mut self) -> Option<Vec<u8>> {
        let n = usize::from(u16_at(self.take(2)?, 0)?);
        Some(self.take(n)?.to_vec())
    }
}

/// A run's parts in key order: every page from `root` down, each a listed file's within
/// its published end and sealed by the checksum its reference states, recorded in
/// `pages`.
fn table(
    image: &BTreeMap<u32, &[u8]>,
    ends: &BTreeMap<u32, u64>,
    root: (u32, u64, u32),
    level: Option<u8>,
    pages: &mut Vec<(u32, u64, u64)>,
) -> Option<Vec<Named>> {
    let (file, offset, sum) = root;
    let start = usize::try_from(offset).ok()?;
    let page = image.get(&file)?.get(start..start.checked_add(PAGE)?)?;
    if offset.checked_add(PAGE as u64)? > *ends.get(&file)?
        || crc(&page[..PAGE - 4]) != sum
        || u32_at(page, PAGE - 4) != Some(sum)
        || level.is_some_and(|l| page[0] != l)
        || page[0] > 32
    {
        return None;
    }
    pages.push((file, offset, PAGE as u64));
    let count = u16_at(page, 2)?;
    let mut r = Cursor(&page[PAGE_HEAD..PAGE - 4]);
    let mut parts = Vec::new();
    for _ in 0..count {
        if page[0] == 0 {
            let (first, last) = (r.key()?, r.key()?);
            let (file, offset, length, checksum) = (r.u32()?, r.u64()?, r.u32()?, r.u32()?);
            let (rows, deletes) = (r.u64()?, r.u64()?);
            r.take(24)?;
            parts.push(Named {
                first,
                last,
                file,
                offset,
                length,
                checksum,
                rows,
                deletes,
            });
        } else {
            r.key()?;
            let child = (r.u32()?, r.u64()?, r.u32()?);
            r.take(48)?;
            parts.extend(table(image, ends, child, Some(page[0] - 1), pages)?);
        }
    }
    Some(parts)
}

/// §2.6: each part in a file the slot lists and within its published end, no two named
/// ranges overlapping, each run's intervals disjoint and in key order, and each file's
/// referenced bytes those of the parts and pages named in it.
fn checked(
    files: &[(u32, u64, u64)],
    runs: &[Vec<Named>],
    pages: &[(u32, u64, u64)],
    checks: Checks,
) -> bool {
    let ends: BTreeMap<u32, u64> = files.iter().map(|&(n, end, _)| (n, end)).collect();
    let mut ranges: Vec<(u32, u64, u64)> = pages.to_vec();
    for run in runs {
        for (at, part) in run.iter().enumerate() {
            let ordered = part.first <= part.last && (at == 0 || run[at - 1].last < part.first);
            let within = part.offset >= 16
                && ends
                    .get(&part.file)
                    .is_some_and(|&end| part.offset + u64::from(part.length) <= end);
            if !ordered || !within {
                return false;
            }
            ranges.push((part.file, part.offset, part.length.into()));
        }
    }
    ranges.sort_unstable();
    let apart = ranges
        .windows(2)
        .all(|w| w[0].0 != w[1].0 || w[0].1 + w[0].2 <= w[1].1);
    #[cfg(test)]
    let apart = apart || checks == Checks::OverlapUnchecked;
    #[cfg(not(test))]
    let _ = checks;
    let referenced = files.iter().all(|&(n, _, referenced)| {
        let named: u64 = ranges.iter().filter(|r| r.0 == n).map(|r| r.2).sum();
        named == referenced
    });
    let listed = files.windows(2).all(|w| w[0].0 < w[1].0);
    apart && referenced && listed
}

/// A store whose manifest lists no run of format 1: the runs the root slot's layout names,
/// each part read as format 1 reads a run, newest run first, then the logs the root names.
fn parted(root: &[u8], selector: &[u8], m: &Manifest, files: &Image) -> Result<Outcome, Outcome> {
    let l = layout(root).ok_or(Outcome::CannotRecover(Rule::Manifest))?;
    let mut image = BTreeMap::new();
    for &(n, end, _) in &l.files {
        let bytes = files
            .get(&format!("r{n}"))
            .ok_or(Outcome::CannotRecover(Rule::Missing))?;
        let header = bytes
            .get(..16)
            .filter(|h| h[..8] == MAGIC && h[8..12] == [2, 0, RUN, 12] && sealed(h).is_some());
        if header.is_none() || (bytes.len() as u64) < end {
            return refuse(Rule::Header);
        }
        image.insert(n, bytes.as_slice());
    }
    let ends = l.files.iter().map(|&(n, end, _)| (n, end)).collect();
    let mut pages = Vec::new();
    let runs = l
        .tables
        .iter()
        .map(|&root| table(&image, &ends, root, None, &mut pages))
        .collect::<Option<Vec<_>>>()
        .ok_or(Outcome::CannotRecover(Rule::RunIndex))?;
    if !checked(&l.files, &runs, &pages, Checks::Sound) {
        return refuse(Rule::RunFooter);
    }
    let commit = u64_at(root, 88).unwrap();
    let mut rows = Rows::new();
    for part in runs.iter().flatten() {
        let at = part.offset as usize;
        let bytes = image[&part.file][at..at + part.length as usize].to_vec();
        let Some((_, _, last)) = footer(&bytes, part.checksum, false) else {
            return refuse(Rule::RunFooter);
        };
        if last > commit {
            return refuse(Rule::Sequence);
        }
        let one = Manifest {
            generation: 1,
            epoch: 0,
            next: 3,
            runs: alloc::vec![(2, bytes.len() as u64, part.checksum), (2, 0, 0)],
            logs: Vec::new(),
            first: last + 1,
        };
        let mut own = Rows::new();
        run(
            &Files::from([(2, bytes)]),
            &one,
            0,
            &mut (last + 1),
            &mut own,
            Seed::Sound,
        )?;
        // A merge in progress lists a part it stopped within from its first row above
        // what its output holds: the rows below its interval are not the part's.
        own.retain(|key, _| part.first <= *key && *key <= part.last);
        let deletes = own.values().filter(|v| v.is_none()).count() as u64;
        let ends = own.first_key_value().map(|e| e.0) == Some(&part.first)
            && own.last_key_value().map(|e| e.0) == Some(&part.last);
        if !ends || (own.len() as u64, deletes) != (part.rows, part.deletes) {
            return refuse(Rule::RunFooter);
        }
        for (key, value) in own {
            rows.entry(key).or_insert(value);
        }
    }
    let mut virtual_files = Files::new();
    let logs = logs_of(root, files, &mut virtual_files)?;
    let (mut epoch, mut last_commit) = (m.epoch, commit);
    for (index, n) in logs.iter().enumerate() {
        let bytes = &virtual_files[n];
        check_header(bytes, LOG)?;
        let first = last_commit
            .checked_add(1)
            .ok_or(Outcome::CannotRecover(Rule::Sequence))?;
        let (log_epoch, last) = log(
            bytes,
            first,
            false,
            index + 1 < logs.len(),
            &mut rows,
            Seed::Sound,
        )?;
        (epoch, last_commit) = (epoch.max(log_epoch), last);
    }
    let rows = rows
        .into_iter()
        .filter_map(|(k, v)| Some((k, v?)))
        .collect();
    Ok(Outcome::Store(Store {
        rows,
        epoch: epoch.max(u64_at(selector, 48).unwrap()),
        last_commit,
        // Each run by the file holding its table's root, newest first.
        runs: l.tables.iter().map(|t| t.0).collect(),
        logs,
        reserved: None,
        debris: Vec::new(),
    }))
}

#[cfg(test)]
mod part_checks {
    use super::*;

    fn part(first: u8, last: u8, file: u32, offset: u64, length: u32) -> Named {
        Named {
            first: alloc::vec![first],
            last: alloc::vec![last],
            file,
            offset,
            length,
            ..Named::default()
        }
    }

    /// Two runs in two files, a table page in each; then each damage §2.6 names.
    fn cases() -> Vec<(&'static str, Vec<(u32, u64, u64)>, Vec<Vec<Named>>)> {
        let files = alloc::vec![(2, 20_000, 9_000 + 4_096), (3, 12_000, 7_000 + 4_096)];
        let runs = alloc::vec![
            alloc::vec![part(1, 3, 2, 4_096, 4_000), part(5, 9, 2, 8_096, 5_000)],
            alloc::vec![part(0, 9, 3, 4_096, 7_000)],
        ];
        let mut out = alloc::vec![("sound", files.clone(), runs.clone())];
        let mut damaged =
            |name, change: &dyn Fn(&mut Vec<(u32, u64, u64)>, &mut Vec<Vec<Named>>)| {
                let (mut f, mut r) = (files.clone(), runs.clone());
                change(&mut f, &mut r);
                out.push((name, f, r));
            };
        damaged("a part in a file the slot does not list", &|_, r| {
            r[1][0].file = 4
        });
        damaged("a part past its file's published end", &|f, _| {
            f[1].1 = 11_000
        });
        damaged("two named ranges that overlap", &|f, r| {
            r[0][1].offset = 7_096;
            f[0].1 = 20_000;
        });
        damaged("intervals out of order in a run", &|_, r| {
            r[0][1].first = alloc::vec![2]
        });
        damaged("referenced bytes the parts do not sum to", &|f, _| {
            f[0].2 += 1
        });
        out
    }

    fn pages() -> Vec<(u32, u64, u64)> {
        alloc::vec![(2, 16_000, 4_096), (3, 0x2c00, 4_096)]
    }

    fn refused(checks: Checks) -> Vec<&'static str> {
        cases()
            .into_iter()
            .filter(|(_, files, runs)| !checked(files, runs, &pages(), checks))
            .map(|(name, ..)| name)
            .collect()
    }

    #[test]
    fn each_part_check_refuses_its_damage() {
        let names: Vec<_> = cases().iter().map(|c| c.0).collect();
        assert_eq!(refused(Checks::Sound), names[1..]);
    }

    #[test]
    fn seeded_reader_that_does_not_check_overlap_accepts_two_named_ranges_that_overlap() {
        let missed = refused(Checks::OverlapUnchecked);
        assert!(
            !missed.contains(&"two named ranges that overlap"),
            "{missed:?}"
        );
    }
}

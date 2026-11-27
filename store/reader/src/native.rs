//! Independent decoding of the native selector, slots, manifest file and log chain (LLP
//! 1172.026.004.002.001 §2, §5 and §6).
use super::*;
use alloc::{format, string::String};

type Image = BTreeMap<String, Vec<u8>>;
const SELECTOR: u8 = 4;
const ROOT: u8 = 5;
const HEAD: u8 = 6;
/// The slots file: three roots, then two heads.
const SLOTS: usize = 5;
/// The run files a slot names: what fits a head, whose layout begins at byte 120, at 28
/// bytes a file.
const SLOT_FILES: usize = (UNIT - 4 - 220) / 28;
/// A run file's header: format 2's header of a run, the store and file identities at
/// bytes 36 to 60, as a log's first unit holds them, and a CRC-32 of the bytes before it.
const RUN_HEADER: usize = 64;
/// The engine's manifest slot, the store and file identities and a CRC-32.
const MANIFEST_FILE: usize = SLOT + 28;
const FRAME: usize = 64;
const COPY_LIMIT: usize = 65536;
const MAX_FRAME: usize = 5 * 1024 * 1024;
const FIRST: &[u8; 8] = b"ExGroup2";
const MORE: &[u8; 8] = b"ExEntry2";
const FLOOR: &[u8; 8] = b"ExFloor2";

fn record_header(b: &[u8], kind: u8) -> bool {
    b.get(..8) == Some(&MAGIC)
        && b.get(8..12) == Some(&[2, 0, kind, if kind == LOG { 12 } else { 0 }])
        && b.get(..16).and_then(sealed).is_some()
}

/// CRC-32 (reflected 0xEDB88320), the sum that encloses a self-summed region: under the
/// CRC-32C its records and headers end in, a region and its own sum would cancel.
fn crc32(parts: &[&[u8]]) -> u32 {
    let mut c = !0u32;
    for &byte in parts.iter().flat_map(|p| p.iter()) {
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

/// Bytes closed by a CRC-32 of everything before their last four.
fn closed(b: &[u8]) -> bool {
    let Some(at) = b.len().checked_sub(4) else {
        return false;
    };
    u32_at(b, at) == Some(crc32(&[&b[..at]]))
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

/// The store identity a valid selector names, whatever its partition.
fn selector_store(selector: &[u8]) -> Option<[u8; 16]> {
    let valid = selector.len() == 64
        && record_header(selector, SELECTOR)
        && u32_at(selector, 48) == Some(2)
        && selector[52..60].iter().all(|v| *v == 0)
        && closed(selector);
    bytes_at(selector, 32).filter(|s| valid && *s != [0; 16])
}

pub fn native_directory(partition: u128, selector: &[u8]) -> Option<String> {
    let store = selector_store(selector)?;
    (bytes_at(selector, 16) == Some(partition.to_le_bytes()))
        .then(|| format!("{:032x}", u128::from_le_bytes(store)))
}

/// A valid root's generation: its fields as §2 states them and its layout within the slot.
fn root_generation(b: &[u8]) -> Option<u64> {
    if b.len() != UNIT || !record_header(b, ROOT) || !closed(b) {
        return None;
    }
    let l = layout(b)?;
    let flags = u32_at(b, 52)?;
    let log = |j: usize| u32_at(b, 64 + 4 * j).unwrap_or(0);
    let id = |j: usize| u64_at(b, 72 + 8 * j).unwrap_or(0);
    // The one flag is `selected`.
    let named = |j: usize| (log(j) == 0) == (id(j) == 0);
    let generation = u64_at(b, 32)?;
    (generation >= 1
        && u32_at(b, 48)? >= 1
        && u64_at(b, 56)? != 0
        && flags & !1 == 0
        && log(1) != 0
        && named(0)
        && named(1)
        && l.files.len() <= SLOT_FILES
        && b[l.used..UNIT - 4].iter().all(|v| *v == 0))
    .then_some(generation)
}

/// The most recent complete advertisement, for offline inspection of the slots file.
#[derive(Debug, PartialEq, Eq)]
pub struct NativeHead {
    pub generation: u64,
    /// The generation of the root the head was written under.
    pub root: u64,
    pub manifest: u32,
    pub logs: [u32; 2],
    pub identities: [u64; 2],
    /// Each log's synced end.
    pub ends: [u64; 2],
    pub commit: u64,
}

/// A head of this store whose generation can still advance; any other is ignored.
fn head_slot(b: &[u8], store: &[u8; 16]) -> Option<NativeHead> {
    if b.len() != UNIT || !record_header(b, HEAD) || !closed(b) || b[16..32] != store[..] {
        return None;
    }
    let generation = u64_at(b, 32).filter(|&g| g >= 1 && g != u64::MAX)?;
    Some(NativeHead {
        generation,
        root: u64_at(b, 96)?,
        manifest: u32_at(b, 48)?,
        logs: [u32_at(b, 64)?, u32_at(b, 68)?],
        identities: [u64_at(b, 72)?, u64_at(b, 80)?],
        ends: [u64_at(b, 104)?, u64_at(b, 112)?],
        commit: u64_at(b, 88)?,
    })
}

/// The newer valid head; `Err` when the two valid heads share a generation.
fn newer_head(store: &[u8; 16], slots: &[u8]) -> Result<Option<NativeHead>, Outcome> {
    let mut heads: Vec<NativeHead> = slots[3 * UNIT..SLOTS * UNIT]
        .chunks_exact(UNIT)
        .filter_map(|b| head_slot(b, store))
        .collect();
    heads.sort_by_key(|h| h.generation);
    if heads.len() == 2 && heads[0].generation == heads[1].generation {
        return refuse(Rule::Manifest);
    }
    Ok(heads.pop())
}

pub fn native_head(selector: &[u8], slots: &[u8]) -> Option<NativeHead> {
    let store = selector_store(selector)?;
    if slots.len() != SLOTS * UNIT {
        return None;
    }
    newer_head(&store, slots).ok()?
}

/// The image contains names relative to the selected incarnation directory.
pub fn read_native(partition: u128, selector: &[u8], files: &BTreeMap<String, Vec<u8>>) -> Outcome {
    decode(partition, selector, files).unwrap_or_else(|e| e)
}

/// What a reader in another process reads: each log the selected root names only to the
/// synced end the newer valid head gives it, or to its header where no head names it
/// (LLP 1172.026.004.002.001 §2, the slots), so no row it returns rests on a page a
/// failed writeback can drop.
pub fn read_native_synced(partition: u128, selector: &[u8], files: &Image) -> Outcome {
    let mut synced = files.clone();
    let owner = selector_store(selector);
    let slots = files.get("0").filter(|s| s.len() == SLOTS * UNIT);
    if let (Some(owner), Some(slots)) = (owner, slots) {
        let root = slots[..3 * UNIT]
            .chunks_exact(UNIT)
            .filter_map(|b| Some((root_generation(b)?, b)))
            .max_by_key(|r| r.0);
        let head = newer_head(&owner, slots).ok().flatten();
        if let Some((_, b)) = root {
            for i in 0..2 {
                let (n, id) = (
                    u32_at(b, 64 + 4 * i).unwrap(),
                    u64_at(b, 72 + 8 * i).unwrap(),
                );
                let named = head.as_ref().and_then(|h| {
                    (0..2)
                        .find(|&j| (h.logs[j], h.identities[j]) == (n, id))
                        .map(|j| h.ends[j])
                });
                let end = usize::try_from(named.unwrap_or(UNIT as u64)).unwrap_or(usize::MAX);
                if let Some(log) = synced.get_mut(&format!("l{n}")) {
                    log.truncate(end);
                }
            }
        }
    }
    read_native(partition, selector, &synced)
}

/// The epoch the root records; an open at a higher epoch publishes a root that carries it.
fn epoch_of(root: &[u8], _selector: &[u8]) -> u64 {
    u64_at(root, 40).unwrap_or(0)
}

fn decode(partition: u128, selector: &[u8], files: &Image) -> Result<Outcome, Outcome> {
    native_directory(partition, selector).ok_or(Outcome::CannotRecover(Rule::Missing))?;
    let owner = selector_store(selector).ok_or(Outcome::CannotRecover(Rule::Missing))?;
    let file = |s: &str| files.get(s).ok_or(Outcome::CannotRecover(Rule::Missing));
    let slots = file("0")?;
    if slots.len() != SLOTS * UNIT {
        return refuse(Rule::Manifest);
    }
    // Every valid root is this store's; the newest is selected, and no two share a generation.
    let mut roots = Vec::new();
    for b in slots[..3 * UNIT].chunks_exact(UNIT) {
        if let Some(generation) = root_generation(b) {
            if b[16..32] != owner {
                return refuse(Rule::Manifest);
            }
            roots.push((generation, b));
        }
    }
    roots.sort_by_key(|r| r.0);
    if roots.windows(2).any(|w| w[0].0 == w[1].0) {
        return refuse(Rule::Manifest);
    }
    let (generation, root) = roots
        .pop()
        .ok_or(Outcome::CannotRecover(Rule::NoManifest))?;
    // A head follows its root's sync, and the anchor's slot is not written while a head is
    // under it: a head above every valid root says that root was damaged after its sync.
    if newer_head(&owner, slots)?.is_some_and(|h| h.root > generation) {
        return refuse(Rule::Manifest);
    }
    // A counter that cannot advance is damage (§6, Counters): the last commit, the root
    // generation, the epoch, and the generation of the next root, which names a manifest.
    let stuck = [u64_at(root, 88), Some(generation), u64_at(root, 40)];
    if stuck.contains(&Some(u64::MAX)) || u32::try_from(generation + 1).is_err() {
        return refuse(Rule::Sequence);
    }
    let named = file(&format!("m{}", u32_at(root, 48).unwrap()))?;
    if named.len() != MANIFEST_FILE
        || !closed(named)
        || named[SLOT..SLOT + 16] != owner
        || named[SLOT + 16..SLOT + 24] != root[56..64]
    {
        return refuse(Rule::Manifest);
    }
    let manifest = common(named[..SLOT].to_vec(), MANIFEST)?;
    // The next file number, which the writer refuses at its maximum.
    if u32_at(&manifest, 32) == Some(u32::MAX) {
        return refuse(Rule::Sequence);
    }
    if let Some(m) = bare(&manifest) {
        return parted(root, selector, &m, files);
    }
    let Slot::Valid(m) = slot(&manifest, Seed::Sound) else {
        return refuse(Rule::Manifest);
    };
    let logs = [u32_at(root, 64).unwrap(), u32_at(root, 68).unwrap()];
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
    store.epoch = store.epoch.max(epoch_of(root, selector));
    Ok(Outcome::Store(store))
}

/// The logs a root names, each unpacked to format 1's log, into `virtual_files`. A log is
/// `l<n>`, its file number.
fn logs_of(root: &[u8], files: &Image, virtual_files: &mut Files) -> Result<Vec<u32>, Outcome> {
    let mut named = Vec::new();
    for i in 0..2 {
        let n = u32_at(root, 64 + 4 * i).unwrap();
        if n == 0 {
            continue;
        }
        let id = u64_at(root, 72 + 8 * i).unwrap();
        let name = format!("l{n}");
        let bytes = files
            .get(&name)
            .ok_or(Outcome::CannotRecover(Rule::Missing))?;
        let mut ids = [0; 24];
        ids[..16].copy_from_slice(&root[16..32]);
        ids[16..].copy_from_slice(&id.to_le_bytes());
        virtual_files.insert(n, unpack_log(bytes, &ids, Chain::Sound)?);
        named.push(n);
    }
    Ok(named)
}

/// `count` bytes from `at`, skipping the eight zero bytes that begin each later unit.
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

struct Frame {
    tag: [u8; 8],
    session: u64,
    origin: usize,
    offset: usize,
    data: Vec<u8>,
    next: usize,
}

/// A whole frame of this log (`ids`: its store and file identities) at `at`.
fn frame(b: &[u8], ids: &[u8; 24], at: usize) -> Option<Frame> {
    let (cursor, h) = field(b, at, at, FRAME)?;
    let tag: [u8; 8] = h[..8].try_into().ok()?;
    if ![FIRST, MORE, FLOOR].contains(&&tag) || h[8..32] != ids[..] {
        return None;
    }
    let n = u32_at(&h, 56)? as usize;
    if n > MAX_FRAME || n > b.len() - at || (tag == *FLOOR) != (n == 0) {
        return None;
    }
    let (next, data) = field(b, cursor, at, n)?;
    let offset = usize::try_from(u64_at(&h, 48)?).ok()?;
    if crc32(&[&h[..60], &data]) != u32_at(&h, 60)? || (tag != *FLOOR && !one_record(offset, &data))
    {
        return None;
    }
    Some(Frame {
        tag,
        session: u64_at(&h, 32)?,
        origin: usize::try_from(u64_at(&h, 40)?).ok()?,
        offset,
        data,
        next,
    })
}

/// Whether a group frame's data at the view offset `offset` is exactly one format 1
/// record: its 28-byte prefix opens with a length and that length's complement, then the
/// entries and a 4-byte sum, with eight zero bytes at each later unit of the view.
fn one_record(offset: usize, data: &[u8]) -> bool {
    let boundary = UNIT - offset % UNIT;
    let word = |i: usize| i >= boundary && (i - boundary) % UNIT < 8;
    let prefix: Option<Vec<u8>> = (0..)
        .filter(|&i| !word(i))
        .take(8)
        .map(|i| data.get(i).copied())
        .collect();
    let Some(prefix) = prefix else {
        return false;
    };
    let length = u32_at(&prefix, 0).unwrap_or(0);
    if u32_at(&prefix, 4) != Some(!length) {
        return false;
    }
    let bytes = 32usize.saturating_add(length as usize);
    let first = UNIT - offset % UNIT;
    let words = bytes.saturating_sub(first).div_ceil(UNIT - 8);
    data.len() == bytes.saturating_add(8 * words)
}

/// A frame of `tag` at a unit boundary `at`, tested by its first bytes before it is read.
fn frame_at(b: &[u8], ids: &[u8; 24], at: usize, tag: &[u8; 8]) -> Option<Frame> {
    if b.get(at..at + 8) != Some(&tag[..]) {
        return None;
    }
    frame(b, ids, at).filter(|f| f.tag == *tag)
}

/// What a chain admits as a change of session.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Chain {
    /// Only at unit 1 or directly after a floor's copy.
    Sound,
    /// At any place: a seeded chain the session check refuses.
    #[cfg(test)]
    AnySession,
}

/// A group read at `place`: its session, data at the view offset `start`, whether it was
/// read whole with its copy where it has one, and the place after it.
struct Group {
    session: u64,
    data: Vec<u8>,
    whole: bool,
    next: usize,
}

fn group(
    b: &[u8],
    ids: &[u8; 24],
    place: usize,
    allowed: Option<u64>,
    start: usize,
) -> Result<Option<Group>, Outcome> {
    let fits = |s: u64, want: Option<u64>| want.is_none_or(|w| w == s);
    let first =
        frame_at(b, ids, place, FIRST).filter(|f| f.origin == place && fits(f.session, allowed));
    let want = first.as_ref().map(|f| f.session).or(allowed);
    // The copy counts only at the unit boundary after the end its own frames describe.
    let limit = place.saturating_add(4 * COPY_LIMIT + UNIT);
    let copy = (place + UNIT..=limit)
        .step_by(UNIT)
        .take_while(|&c| c < b.len())
        .find_map(|c| {
            let f = frame_at(b, ids, c, FIRST)
                .filter(|f| f.origin == place && fits(f.session, want))?;
            let mut used = f.next - c;
            while let Some(g) = frame(b, ids, c + used)
                .filter(|g| g.tag == *MORE && g.origin == place && g.session == f.session)
            {
                used = g.next - c;
            }
            ((place + used).next_multiple_of(UNIT) == c).then_some((c, f.session))
        });
    let Some(session) = first.as_ref().map(|f| f.session).or(copy.map(|c| c.1)) else {
        return Ok(None);
    };
    let copy = copy.map(|c| c.0);
    let (mut used, mut both, mut data) = (0, true, Vec::new());
    loop {
        let tag = if used == 0 { FIRST } else { MORE };
        let read = |base: usize| {
            frame(b, ids, base + used)
                .filter(|f| f.tag == *tag && f.origin == place && f.session == session)
        };
        let (left, right) = (read(place), copy.and_then(read));
        if let (Some(a), Some(c)) = (&left, &right) {
            if a.offset != c.offset || a.data != c.data {
                return refuse(Rule::Sequence);
            }
        }
        let (f, base) = match (left, right) {
            (None, None) => break,
            (Some(a), right) => {
                both &= right.is_some();
                (a, place)
            }
            (None, Some(c)) => {
                both = false;
                (c, copy.unwrap())
            }
        };
        if f.offset != start + data.len() {
            return refuse(Rule::Sequence);
        }
        used = f.next - base;
        data.extend(f.data);
    }
    let boundary = (place + used).next_multiple_of(UNIT);
    let (whole, next) = if data.len() > COPY_LIMIT {
        if copy.is_some() {
            return refuse(Rule::Sequence);
        }
        (true, boundary)
    } else {
        if copy.is_some_and(|c| c < boundary) {
            return refuse(Rule::Sequence);
        }
        let next = (boundary + used).next_multiple_of(UNIT);
        (both && copy == Some(boundary), next)
    };
    Ok(Some(Group {
        session,
        data,
        whole,
        next,
    }))
}

/// The chain of §2, from unit 1: groups of the current session, or of any session at unit
/// 1 or directly after a floor's copy, and floors of the current session after one of its
/// groups. Past the end, a group's first frame or a floor at its own origin that the
/// session rule would place is a later barrier's witness, and the log is refused.
fn walk(b: &[u8], ids: &[u8; 24], out: &mut Vec<u8>, chain: Chain) -> Result<usize, Outcome> {
    let (mut place, mut session, mut fresh) = (UNIT, None::<u64>, true);
    let (mut since, mut whole) = (false, true);
    loop {
        let allowed = if fresh || chain != Chain::Sound {
            None
        } else {
            session
        };
        let start = out.len().next_multiple_of(UNIT);
        if let Some(g) = group(b, ids, place, allowed, start)? {
            if !whole {
                return refuse(Rule::LostFlushed);
            }
            out.resize(start, 0);
            out.extend(g.data);
            (session, fresh, since, whole, place) = (Some(g.session), false, true, g.whole, g.next);
            continue;
        }
        if since {
            let length = out.len();
            let floor = |at: usize| {
                frame(b, ids, at).filter(|f| {
                    f.tag == *FLOOR
                        && f.origin == place
                        && Some(f.session) == session
                        && f.offset == length
                })
            };
            let stands = floor(place).is_some()
                || (frame(b, ids, place).is_none() && floor(place + UNIT).is_some());
            if stands {
                if !whole {
                    return refuse(Rule::LostFlushed);
                }
                (place, fresh, since, whole) = (place + 2 * UNIT, true, false, true);
                continue;
            }
        }
        break;
    }
    for at in (place..b.len()).step_by(UNIT) {
        let witness = [FIRST, FLOOR].into_iter().any(|tag| {
            frame_at(b, ids, at, tag)
                .is_some_and(|f| f.origin == at && (fresh || Some(f.session) == session))
        });
        if witness {
            return refuse(Rule::LostFlushed);
        }
    }
    Ok(place)
}

/// A log's first unit carries the store and file identities its frames are sealed under,
/// closed by a CRC-32; the engine's view of it is format 1's unit.
fn unpack_log(b: &[u8], ids: &[u8; 24], chain: Chain) -> Result<Vec<u8>, Outcome> {
    let first = b
        .get(..UNIT)
        .ok_or(Outcome::CannotRecover(Rule::FirstUnit))?;
    let mut out = common(first.to_vec(), LOG)?;
    if !closed(first) || first[36..60] != ids[..] || first[60..UNIT - 4].iter().any(|v| *v != 0) {
        return refuse(Rule::FirstUnit);
    }
    out[36..].fill(0);
    walk(b, ids, &mut out, chain)?;
    Ok(out)
}

/// Where a log's chain ends, and whether every byte from there to the file's end reads
/// zero: the zero read past the floor that tells a clean log (§2).
pub fn native_log_end(store: [u8; 16], file: u64, b: &[u8]) -> Result<(usize, bool), Outcome> {
    let mut ids = [0; 24];
    ids[..16].copy_from_slice(&store);
    ids[16..].copy_from_slice(&file.to_le_bytes());
    let first = b
        .get(..UNIT)
        .ok_or(Outcome::CannotRecover(Rule::FirstUnit))?;
    let mut out = common(first.to_vec(), LOG)?;
    if !closed(first) || first[36..60] != ids[..] {
        return refuse(Rule::FirstUnit);
    }
    out[36..].fill(0);
    let end = walk(b, &ids, &mut out, Chain::Sound)?;
    Ok((end, b[end.min(b.len())..].iter().all(|&x| x == 0)))
}

/// The root slot's layout after its first 96 bytes (LLP 1172.026.004.002.000 §2.6): six
/// table roots, newest run first, then the run files with their published ends and
/// referenced bytes, and each one's identity.
struct Layout {
    tables: Vec<(u32, u64, u32)>,
    files: Vec<(u32, u64, u64)>,
    ids: Vec<u64>,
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
    let used = 196usize.checked_add(count.checked_mul(28)?)?;
    let at = || (196..used.min(UNIT - 4)).step_by(28);
    let files = at()
        .map(|at| Some((u32_at(b, at)?, u64_at(b, at + 12)?, u64_at(b, at + 20)?)))
        .collect::<Option<Vec<_>>>()?;
    let ids = at().map(|at| u64_at(b, at + 4)).collect::<Option<_>>()?;
    (used <= UNIT - 4).then_some(Layout {
        tables,
        files,
        ids,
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
        || start < UNIT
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
            let within = part.offset >= UNIT as u64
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
    for (&(n, end, _), id) in l.files.iter().zip(&l.ids) {
        let bytes = files
            .get(&format!("r{n}"))
            .ok_or(Outcome::CannotRecover(Rule::Missing))?;
        // A run file of another store, or another of this store's files at the same
        // number, is refused by the identities it holds, not only by its sum.
        let header = bytes.get(..RUN_HEADER).filter(|h| {
            h[..8] == MAGIC
                && h[8..12] == [2, 0, RUN, 12]
                && sealed(&h[..16]).is_some()
                && h[16..36].iter().all(|&b| b == 0)
                && h[36..52] == root[16..32]
                && h[52..60] == id.to_le_bytes()
                && u32_at(h, 60) == Some(crc32(&[&h[..60]]))
        });
        if header.is_none() || (bytes.len() as u64) < end.max(RUN_HEADER as u64) {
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
            (true, Seed::Sound),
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
        epoch: epoch.max(epoch_of(root, selector)),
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

#[cfg(test)]
#[path = "native_chain_tests.rs"]
mod chain_checks;

//! Independent decoding of the native selector, slots and log chain (LLP
//! 1172.026.004.002.001 §2, §5 and §6; LLP 1172.026.004.002.003 §15).
use super::*;
use alloc::{format, string::String};

type Image = BTreeMap<String, Vec<u8>>;
const SELECTOR: u8 = 4;
const ROOT: u8 = 5;
const HEAD: u8 = 6;
/// The slots file: three roots, then two heads.
const SLOTS: usize = 5;
/// The run files a slot names: what fits a head, whose layout begins at byte 112, at 28
/// bytes a file.
const SLOT_FILES: usize = (UNIT - 4 - 212) / 28;
/// The header version of the slots and of every log; the selector and run files state 2.
const VERSION: u8 = 3;
/// A run file's header: format 2's header of a run, its kind at byte 16 (1 for values), the
/// store and file identities at bytes 36 to 60, as a log's first unit holds them, and a
/// CRC-32 of the bytes before it.
const RUN_HEADER: usize = 64;
/// The bit of a run file's published end, in its root entry, that marks a value file.
const VALUES: u64 = 1 << 63;
const FRAME: usize = 64;
const COPY_LIMIT: usize = 65536;
const MAX_FRAME: usize = 5 * 1024 * 1024;
const FIRST: &[u8; 8] = b"ExGroup2";
const MORE: &[u8; 8] = b"ExEntry2";
const FLOOR: &[u8; 8] = b"ExFloor2";

fn record_header(b: &[u8], kind: u8) -> bool {
    let version = if matches!(kind, LOG | ROOT | HEAD) {
        VERSION
    } else {
        2
    };
    b.get(..8) == Some(&MAGIC)
        && b.get(8..12) == Some(&[version, 0, kind, if kind == LOG { 12 } else { 0 }])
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
    let log = |j: usize| u32_at(b, 56 + 4 * j).unwrap_or(0);
    let id = |j: usize| u64_at(b, 64 + 8 * j).unwrap_or(0);
    // The one flag is `selected`.
    let named = |j: usize| (log(j) == 0) == (id(j) == 0);
    let generation = u64_at(b, 32)?;
    // The next file number is above both logs (§15).
    (generation >= 1
        && u32_at(b, 48)? > log(0).max(log(1))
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
    /// The next file number.
    pub next: u32,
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
        root: u64_at(b, 88)?,
        next: u32_at(b, 48)?,
        logs: [u32_at(b, 56)?, u32_at(b, 60)?],
        identities: [u64_at(b, 64)?, u64_at(b, 72)?],
        ends: [u64_at(b, 96)?, u64_at(b, 104)?],
        commit: u64_at(b, 80)?,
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
    decode(partition, selector, files, None).unwrap_or_else(|e| e)
}

/// The attempts a reader in another process makes while the writer moves under it.
pub const NATIVE_READ_ATTEMPTS: usize = 8;

/// What a reader in another process reads from a still image (LLP 1172.026.004.002 §4):
/// the newest valid head, the root slot holding the generation that head was written under,
/// every file that root names, and each log only to the synced end the head gives, so no
/// row it returns rests on a page a failed writeback can drop (LLP 1172.026.004.002.001
/// §2, the slots). A newer root that no head is under has promised nothing to a reader and
/// is not read. Where no valid head exists, the newest valid root is read with each log to
/// its header. A head whose root slot no longer holds its generation, or a file the root
/// names that is missing, is `CannotRecover(Missing)`: a still image has no newer head.
pub fn read_native_synced(partition: u128, selector: &[u8], files: &Image) -> Outcome {
    under_head(partition, selector, files, files)
}

/// The same reader over a partition a writer may change between reads: `now` reads the
/// partition as it is at that moment. The reader takes the slots from one read, opens the
/// files of the next, and on a missing root or file reads the slots again; it retries with
/// that read only when it holds a newer head, making at most `attempts` attempts, which a
/// reader sets to `NATIVE_READ_ATTEMPTS`. When the head has not moved, which is every case
/// where no writer comes back, it returns the refusal after three reads; a writer that
/// moves at every read ends it after `2 * attempts` reads with the last refusal.
pub fn read_native_moving(
    partition: u128,
    selector: &[u8],
    attempts: usize,
    mut now: impl FnMut() -> Image,
) -> Outcome {
    let mut slots = now();
    let mut made = 1;
    loop {
        let outcome = under_head(partition, selector, &slots, &now());
        if outcome != Outcome::CannotRecover(Rule::Missing) || made >= attempts {
            return outcome;
        }
        let again = now();
        if head_of(selector, &again) == head_of(selector, &slots) {
            return outcome;
        }
        slots = again;
        made += 1;
    }
}

/// The newest valid head's generation in `image`'s slots file.
fn head_of(selector: &[u8], image: &Image) -> Option<u64> {
    native_head(selector, image.get("0")?).map(|h| h.generation)
}

/// The view under the newest valid head of `slots`' file `0`, over the other files of
/// `files`.
fn under_head(partition: u128, selector: &[u8], slots: &Image, files: &Image) -> Outcome {
    let mut view = files.clone();
    let owner = selector_store(selector);
    let slots = slots.get("0").filter(|s| s.len() == SLOTS * UNIT);
    let (Some(owner), Some(slots)) = (owner, slots) else {
        return read_native(partition, selector, files);
    };
    view.insert("0".into(), slots.clone());
    let head = match newer_head(&owner, slots) {
        Ok(head) => head,
        Err(refused) => return refused,
    };
    let roots: Vec<(u64, &[u8])> = slots[..3 * UNIT]
        .chunks_exact(UNIT)
        .filter_map(|b| Some((root_generation(b)?, b)))
        .collect();
    let root = match &head {
        // A head above every valid root is damage, which the decoder refuses as such.
        Some(h) if roots.iter().all(|r| r.0 < h.root) => None,
        Some(h) => match roots.iter().find(|r| r.0 == h.root) {
            Some(r) => Some(*r),
            None => return Outcome::CannotRecover(Rule::Missing),
        },
        None => roots.iter().max_by_key(|r| r.0).copied(),
    };
    if let Some((_, b)) = root {
        for i in 0..2 {
            let (n, id) = (
                u32_at(b, 56 + 4 * i).unwrap(),
                u64_at(b, 64 + 8 * i).unwrap(),
            );
            let named = head.as_ref().and_then(|h| {
                (0..2)
                    .find(|&j| (h.logs[j], h.identities[j]) == (n, id))
                    .map(|j| h.ends[j])
            });
            let end = usize::try_from(named.unwrap_or(UNIT as u64)).unwrap_or(usize::MAX);
            if let Some(log) = view.get_mut(&format!("l{n}")) {
                log.truncate(end);
            }
        }
    }
    let under = head.filter(|_| root.is_some()).map(|h| h.root);
    decode(partition, selector, &view, under).unwrap_or_else(|e| e)
}

/// The epoch the root records; an open at a higher epoch publishes a root that carries it.
fn epoch_of(root: &[u8], _selector: &[u8]) -> u64 {
    u64_at(root, 40).unwrap_or(0)
}

/// The store under the newest valid root, or under the root of generation `under`.
fn decode(
    partition: u128,
    selector: &[u8],
    files: &Image,
    under: Option<u64>,
) -> Result<Outcome, Outcome> {
    native_directory(partition, selector).ok_or(Outcome::CannotRecover(Rule::Missing))?;
    let owner = selector_store(selector).ok_or(Outcome::CannotRecover(Rule::Missing))?;
    let file = |s: &str| files.get(s).ok_or(Outcome::CannotRecover(Rule::Missing));
    let slots = file("0")?;
    if slots.len() != SLOTS * UNIT {
        return refuse(Rule::Manifest);
    }
    // A slot whose header holds under another version is a format this reader does not
    // read: version 2's slots named a manifest file (§15).
    let version = |u: &[u8]| {
        let h = u.get(..16).filter(|h| h[..8] == MAGIC)?;
        sealed(h).map(|_| u16::from_le_bytes([h[8], h[9]]))
    };
    let other = slots.chunks_exact(UNIT).filter_map(version);
    if let Some(format) = other.into_iter().find(|&v| v != u16::from(VERSION)) {
        return Err(Outcome::Unsupported { format });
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
    if let Some(g) = under {
        roots.retain(|r| r.0 <= g);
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
    // generation, the epoch and the next file number.
    let stuck = [u64_at(root, 80), Some(generation), u64_at(root, 40)];
    if stuck.contains(&Some(u64::MAX)) || u32_at(root, 48) == Some(u32::MAX) {
        return refuse(Rule::Sequence);
    }
    parted(root, selector, files)
}

/// The logs a root names, each unpacked to format 1's log, into `virtual_files`. A log is
/// `l<n>`, its file number.
fn logs_of(root: &[u8], files: &Image, virtual_files: &mut Files) -> Result<Vec<u32>, Outcome> {
    let mut named = Vec::new();
    for i in 0..2 {
        let n = u32_at(root, 56 + 4 * i).unwrap();
        if n == 0 {
            continue;
        }
        let id = u64_at(root, 64 + 8 * i).unwrap();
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
/// referenced bytes, and each one's identity; and where the list outgrows the slot, the
/// root of its overflow's pages and the count of entries they hold.
struct Layout {
    tables: Vec<(u32, u64, u32)>,
    /// Each run file's number, published end with its kind's bit, and referenced bytes.
    files: Vec<(u32, u64, u64)>,
    ids: Vec<u64>,
    list: Option<((u32, u64, u32), u32)>,
    used: usize,
}

/// A run-file list page: its level with bit 6 set, its count, the store's identity, its
/// entries, and a checksum (§2.6).
const LIST_HEAD: usize = 20;

/// The overflow's entries under `root`, level by level, each page this store's, within a
/// file the image holds and sealed by the checksum its reference states; the pages are
/// recorded in `pages`.
fn list(
    files: &Image,
    store: &[u8],
    root: (u32, u64, u32),
    level: Option<u8>,
    pages: &mut Vec<(u32, u64, u64)>,
) -> Option<Vec<(u32, u64, u64, u64)>> {
    let (file, offset, sum) = root;
    let start = usize::try_from(offset).ok()?;
    let page = files
        .get(&format!("r{file}"))?
        .get(start..start.checked_add(PAGE)?)?;
    let at = page[0]
        .checked_sub(0x40)
        .filter(|&l| l <= 8 && level.is_none_or(|w| w == l))?;
    let count = usize::from(u16_at(page, 2)?);
    let entry = if at == 0 { 28 } else { 20 };
    let end = LIST_HEAD + count * entry;
    if crc(&page[..PAGE - 4]) != sum
        || u32_at(page, PAGE - 4) != Some(sum)
        || page[4..20] != *store
        || page[1] != 0
        || count == 0
        || end > PAGE - 4
        || page[end..PAGE - 4].iter().any(|&b| b != 0)
    {
        return None;
    }
    pages.push((file, offset, PAGE as u64));
    let mut out = Vec::new();
    for e in (LIST_HEAD..end).step_by(entry) {
        if at == 0 {
            out.push((
                u32_at(page, e)?,
                u64_at(page, e + 4)?,
                u64_at(page, e + 12)?,
                u64_at(page, e + 20)?,
            ));
        } else {
            let child = (
                u32_at(page, e + 4)?,
                u64_at(page, e + 8)?,
                u32_at(page, e + 16)?,
            );
            let below = list(files, store, child, Some(at - 1), pages)?;
            if below.first().map(|f| f.0) != u32_at(page, e) {
                return None;
            }
            out.extend(below);
        }
    }
    Some(out)
}

fn layout(b: &[u8]) -> Option<Layout> {
    let mut tables = Vec::new();
    for at in (88..184).step_by(16) {
        let root = (u32_at(b, at)?, u64_at(b, at + 4)?, u32_at(b, at + 12)?);
        match root {
            (0, 0, 0) => {}
            (0, ..) => return None,
            _ if 88 + 16 * tables.len() == at => tables.push(root),
            _ => return None,
        }
    }
    let count = u32_at(b, 184)? as usize;
    let used = 188usize.checked_add(count.checked_mul(28)?)?;
    let at = || (188..used.min(UNIT - 4)).step_by(28);
    let files = at()
        .map(|at| Some((u32_at(b, at)?, u64_at(b, at + 12)?, u64_at(b, at + 20)?)))
        .collect::<Option<Vec<_>>>()?;
    let ids = at().map(|at| u64_at(b, at + 4)).collect::<Option<_>>()?;
    let reference = b.get(used..(used + 20).min(UNIT - 4))?;
    let (list, used) = match reference.iter().all(|&x| x == 0) {
        true => (None, used),
        false => {
            let root = (
                u32_at(b, used)?,
                u64_at(b, used + 4)?,
                u32_at(b, used + 12)?,
            );
            let count = u32_at(b, used + 16)?;
            let named = root.0 != 0 && count > 0 && files.len() <= SLOT_FILES - 1;
            (Some((root, count)).filter(|_| named)?.into(), used + 20)
        }
    };
    (used <= UNIT - 4).then_some(Layout {
        tables,
        files,
        ids,
        list,
        used,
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
    /// The bytes the pointers in its interval name, and the value files they name.
    values: u64,
    named: u64,
}

/// What a check of the parts is wrong in, kept so its check is seen to refuse it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Checks {
    Sound,
    #[cfg(test)]
    OverlapUnchecked,
}

const PAGE: usize = 4096;
const PAGE_HEAD: usize = 60;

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
            let (values, named) = (r.u64()?, r.u64()?);
            parts.push(Named {
                first,
                last,
                file,
                offset,
                length,
                checksum,
                rows,
                deletes,
                values,
                named,
            });
        } else {
            r.key()?;
            let child = (r.u32()?, r.u64()?, r.u32()?);
            r.take(56)?;
            parts.extend(table(image, ends, child, Some(page[0] - 1), pages)?);
        }
    }
    Some(parts)
}

/// §2.6: each part and list page in a file of parts the slot lists and within its
/// published end, no two named ranges overlapping, each run's intervals disjoint and in key
/// order, and each file of parts' referenced bytes those of the parts and table pages named
/// in it. No part or page lies in a value file.
fn checked(
    files: &[(u32, u64, u64)],
    runs: &[Vec<Named>],
    pages: &[(u32, u64, u64)],
    listed: &[(u32, u64, u64)],
    checks: Checks,
) -> bool {
    let ends: BTreeMap<u32, u64> = (files.iter())
        .filter(|f| f.1 & VALUES == 0)
        .map(|&(n, end, _)| (n, end))
        .collect();
    let within = |&(file, offset, length): &(u32, u64, u64)| {
        offset >= UNIT as u64 && ends.get(&file).is_some_and(|&end| offset + length <= end)
    };
    if !listed.iter().all(within) || !pages.iter().all(|p| ends.contains_key(&p.0)) {
        return false;
    }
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
    ranges.extend_from_slice(listed);
    ranges.sort_unstable();
    let apart = ranges
        .windows(2)
        .all(|w| w[0].0 != w[1].0 || w[0].1 + w[0].2 <= w[1].1);
    #[cfg(test)]
    let apart = apart || checks == Checks::OverlapUnchecked;
    #[cfg(not(test))]
    let _ = checks;
    // A list page is counted from the tree, not in its file's referenced bytes.
    let referenced = files
        .iter()
        .filter(|f| f.1 & VALUES == 0)
        .all(|&(n, _, referenced)| {
            let parts = ranges.iter().filter(|r| r.0 == n && !listed.contains(r));
            parts.map(|r| r.2).sum::<u64>() == referenced
        });
    let listed = files.windows(2).all(|w| w[0].0 < w[1].0);
    apart && referenced && listed
}

/// LLP 1172.026.004.002.002 §2.7: each pointer in a listed interval names a value file the
/// slot lists, past its header unit and within its published end; no two such ranges
/// overlap; and each value file's referenced bytes are the lengths its pointers name.
fn values_checked(files: &[(u32, u64, u64)], values: &[(u32, u64, u64)]) -> bool {
    let ends: BTreeMap<u32, u64> = (files.iter())
        .filter(|f| f.1 & VALUES != 0)
        .map(|&(n, end, _)| (n, end & !VALUES))
        .collect();
    let within = |&(file, offset, length): &(u32, u64, u64)| {
        offset >= UNIT as u64 && ends.get(&file).is_some_and(|&end| offset + length <= end)
    };
    let mut ranges = values.to_vec();
    ranges.sort_unstable();
    let apart = ranges
        .windows(2)
        .all(|w| w[0].0 != w[1].0 || w[0].1 + w[0].2 <= w[1].1);
    let referenced = files
        .iter()
        .filter(|f| f.1 & VALUES != 0)
        .all(|&(n, _, referenced)| {
            let named = ranges.iter().filter(|r| r.0 == n);
            named.map(|r| r.2).sum::<u64>() == referenced
        });
    values.iter().all(within) && apart && referenced
}

/// The runs the root slot's layout names, each part read as format 1 reads a run, newest
/// run first, then the logs the root names.
fn parted(root: &[u8], selector: &[u8], files: &Image) -> Result<Outcome, Outcome> {
    let mut l = layout(root).ok_or(Outcome::CannotRecover(Rule::Manifest))?;
    let mut listed = Vec::new();
    if let Some((at, count)) = l.list {
        let over = list(files, &root[16..32], at, None, &mut listed)
            .filter(|o| o.len() == count as usize)
            .ok_or(Outcome::CannotRecover(Rule::RunIndex))?;
        let mut all: Vec<_> = (l.files.iter().zip(&l.ids))
            .map(|(&(n, end, referenced), &id)| (n, id, end, referenced))
            .chain(over)
            .collect();
        all.sort_unstable_by_key(|f| f.0);
        l.files = all.iter().map(|&(n, _, end, r)| (n, end, r)).collect();
        l.ids = all.iter().map(|f| f.1).collect();
    }
    let mut image = BTreeMap::new();
    for (&(n, stated, _), id) in l.files.iter().zip(&l.ids) {
        let bytes = files
            .get(&format!("r{n}"))
            .ok_or(Outcome::CannotRecover(Rule::Missing))?;
        let (end, kind) = (stated & !VALUES, u8::from(stated & VALUES != 0));
        // A run file of another store, or another of this store's files at the same
        // number, is refused by the identities it holds, not only by its sum; and one
        // whose header and root entry differ on its kind, by that.
        let header = bytes.get(..RUN_HEADER).filter(|h| {
            h[..8] == MAGIC
                && h[8..12] == [2, 0, RUN, 12]
                && sealed(&h[..16]).is_some()
                && h[16] == kind
                && h[17..36].iter().all(|&b| b == 0)
                && h[36..52] == root[16..32]
                && h[52..60] == id.to_le_bytes()
                && u32_at(h, 60) == Some(crc32(&[&h[..60]]))
        });
        if header.is_none() || (bytes.len() as u64) < end.max(RUN_HEADER as u64) {
            return refuse(Rule::Header);
        }
        image.insert(n, bytes.as_slice());
    }
    let ends = l
        .files
        .iter()
        .map(|&(n, end, _)| (n, end & !VALUES))
        .collect();
    let mut pages = Vec::new();
    let runs = l
        .tables
        .iter()
        .map(|&root| table(&image, &ends, root, None, &mut pages))
        .collect::<Option<Vec<_>>>()
        .ok_or(Outcome::CannotRecover(Rule::RunIndex))?;
    if !checked(&l.files, &runs, &pages, &listed, Checks::Sound) {
        return refuse(Rule::RunFooter);
    }
    let commit = u64_at(root, 80).unwrap();
    let mut rows = Rows::new();
    let mut values = Vec::new();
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
        let mut pointers = Vec::new();
        run(
            &Files::from([(2, bytes)]),
            &one,
            0,
            &mut (last + 1),
            &mut own,
            (true, Seed::Sound),
            &mut pointers,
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
        // Each pointer in the interval is replaced by the value it names, whose checksum
        // it states; the part's entry states their bytes and the files they name.
        let (mut bytes, mut named) = (0u64, 0u64);
        for key in &pointers {
            let Some(value) = own.get_mut(key) else {
                continue;
            };
            let Some(value) = value else {
                return refuse(Rule::RunBlock);
            };
            let (file, at) = (u32_at(value, 0).unwrap(), u64_at(value, 4).unwrap());
            let (length, sum) = (u32_at(value, 12).unwrap(), u32_at(value, 16).unwrap());
            let held = usize::try_from(at).ok().and_then(|at| {
                let source = image.get(&file)?;
                source.get(at..at.checked_add(length as usize)?)
            });
            match held {
                Some(held) if crc(held) == sum => *value = held.to_vec(),
                _ => return refuse(Rule::RunBlock),
            }
            values.push((file, at, u64::from(length)));
            (bytes, named) = (bytes + u64::from(length), named | 1 << (file % 64));
        }
        if (bytes, named) != (part.values, part.named) {
            return refuse(Rule::RunFooter);
        }
        for (key, value) in own {
            rows.entry(key).or_insert(value);
        }
    }
    if !values_checked(&l.files, &values) {
        return refuse(Rule::RunFooter);
    }
    let mut virtual_files = Files::new();
    let logs = logs_of(root, files, &mut virtual_files)?;
    let (mut epoch, mut last_commit) = (epoch_of(root, selector), commit);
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
            .filter(|(_, files, runs)| !checked(files, runs, &pages(), &[], checks))
            .map(|(name, ..)| name)
            .collect()
    }

    #[test]
    fn each_part_check_refuses_its_damage() {
        let names: Vec<_> = cases().iter().map(|c| c.0).collect();
        assert_eq!(refused(Checks::Sound), names[1..]);
    }

    /// A file of parts and a value file with two pointers into it; then each damage §2.7
    /// names.
    fn value_cases() -> Vec<(&'static str, Vec<(u32, u64, u64)>, Vec<(u32, u64, u64)>)> {
        let files = alloc::vec![(2, 20_000, 9_000), (5, 12_000 | VALUES, 7_904)];
        let values = alloc::vec![(5, 4_096, 4_000), (5, 8_096, 3_904)];
        let mut out = alloc::vec![("sound", files.clone(), values.clone())];
        let mut damaged =
            |name, change: &dyn Fn(&mut Vec<(u32, u64, u64)>, &mut Vec<(u32, u64, u64)>)| {
                let (mut f, mut v) = (files.clone(), values.clone());
                change(&mut f, &mut v);
                out.push((name, f, v));
            };
        damaged("a pointer into a file of parts", &|_, v| v[0].0 = 2);
        damaged("a pointer into a file the slot does not list", &|_, v| {
            v[0].0 = 7
        });
        damaged("a pointer past its file's published end", &|f, _| {
            f[1].1 = 11_000 | VALUES
        });
        damaged("a pointer into the header unit", &|_, v| v[0].1 = 96);
        damaged("two pointers that overlap", &|_, v| v[1].1 = 7_096);
        damaged("referenced bytes the pointers do not sum to", &|f, _| {
            f[1].2 += 1
        });
        out
    }

    #[test]
    fn each_value_check_refuses_its_damage() {
        let cases = value_cases();
        let refused: Vec<_> = (cases.iter())
            .filter(|(_, files, values)| !values_checked(files, values))
            .map(|c| c.0)
            .collect();
        let names: Vec<_> = cases.iter().map(|c| c.0).collect();
        assert_eq!(refused, names[1..]);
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

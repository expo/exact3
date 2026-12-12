use super::{change_header, crc32, damage, u32_at, u64_at, Refusal, COPY_LIMIT, UNIT, VERSION};
use std::collections::BTreeMap;

const FIRST: &[u8; 8] = b"ExGroup2";
const MORE: &[u8; 8] = b"ExEntry2";
const FLOOR: &[u8; 8] = b"ExFloor2";
/// A frame's header: tag, store, file, session, origin, logical offset, length, CRC-32.
pub const FRAME: usize = 64;
const MAX_FRAME: usize = 5 * 1024 * 1024;
/// A copy lies at most this many units past its group's origin: 64 KiB of records, a
/// header for each record of at least 24 bytes, and a unit.
const PROBE: usize = COPY_LIMIT / UNIT;

/// What a log's frames are read under (LLP 1172.026.004.002.001 §2, §5): the store's and
/// the file's identities, and the session that writes them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ids {
    pub store: u128,
    pub file: u64,
    pub session: u64,
}

/// A log file's first unit: format 2's header of a log under `VERSION`, the store and file
/// identities at 36 and 52, and a CRC-32 of the unit in its last four bytes. The engine's
/// headers are in its segments' frames (LLP 1172.026.004.002.003 §4).
pub fn log_first(store: u128, file: u64) -> Vec<u8> {
    let mut b = super::header(2);
    b[11] = 12;
    let sum = super::checksum(&[&b[..12]]);
    b[12..16].copy_from_slice(&sum.to_le_bytes());
    b.resize(UNIT, 0);
    b[36..52].copy_from_slice(&store.to_le_bytes());
    b[52..60].copy_from_slice(&file.to_le_bytes());
    let sum = crc32(&[&b[..UNIT - 4]]);
    b[UNIT - 4..].copy_from_slice(&sum.to_le_bytes());
    b
}

/// Checks a log file's first unit: this store's file `file`, as `log_first` writes it.
pub fn log_view(b: &[u8], store: u128, file: u64) -> Result<(), Refusal> {
    let mut out = b
        .get(..UNIT)
        .ok_or_else(|| damage("missing initial log unit"))?
        .to_vec();
    if u32_at(&out, UNIT - 4) != Some(crc32(&[&out[..UNIT - 4]])) {
        return Err(damage("invalid native log header"));
    }
    if change_header(&mut out, VERSION, 1)? != 2 {
        return Err(damage("expected native log"));
    }
    if out[36..52] != store.to_le_bytes() || out[52..60] != file.to_le_bytes() {
        return Err(damage("log header names another file"));
    }
    if out[16..36]
        .iter()
        .chain(&out[60..UNIT - 4])
        .any(|&x| x != 0)
    {
        return Err(damage("invalid native log header"));
    }
    Ok(())
}

/// A host frame's data: one unit with the frame's header (LLP 1172.026.004.002.003 §4).
pub const HOST: usize = UNIT - FRAME;
/// A host frame's logical offset.
const HOST_OFFSET: u64 = u64::MAX;
/// The kind of a segment frame.
const SEGMENT: u8 = 1;
/// Where a host frame's data says it is its primary's copy, in the next unit.
const COPY: usize = 1;
/// A segment's engine header: format 1's header of a log, its epoch, first commit and sum.
const ENGINE_HEADER: usize = 36;
/// Where a host frame's data holds the group's charge before it, the engine's log number
/// and the engine's header.
const BEFORE: usize = 16;
const NUMBER: usize = 24;
const ENGINE: usize = 32;
/// A walk that finds no segment frame.
pub const NO_SEGMENT: &str = "a root names a segment frame that is not there";

/// A segment frame's data for the engine's log `number`, whose first unit `engine` the
/// engine wrote: its kind, then (filled where it is placed) the offset of its primary and
/// the group's charge before it, the log number and the engine's header.
pub fn segment_data(number: u32, engine: &[u8]) -> Result<Vec<u8>, Refusal> {
    let header = engine
        .get(..ENGINE_HEADER)
        .ok_or_else(|| damage("short log header"))?;
    if engine[ENGINE_HEADER..].iter().any(|&x| x != 0) {
        return Err(damage("an engine log header holds more than its fields"));
    }
    let mut data = vec![0; HOST];
    data[0] = SEGMENT;
    data[NUMBER..NUMBER + 4].copy_from_slice(&number.to_le_bytes());
    data[ENGINE..ENGINE + ENGINE_HEADER].copy_from_slice(header);
    Ok(data)
}

#[derive(Clone, Debug)]
pub struct Group {
    ids: Ids,
    start: u64,
    end: u64,
    copy: Vec<u8>,
    /// Whether the group a barrier closed was uncopied, until that barrier succeeds.
    closed: Option<bool>,
    /// The last group whose barrier succeeded was uncopied: a floor is owed.
    owes: bool,
    /// A group's barrier succeeded since the session began or its last floor.
    since: bool,
}
impl Group {
    pub fn new(ids: Ids) -> Self {
        Self::at(ids, UNIT as u64)
    }
    /// A session that appends from `place`, unit 1 or directly after a floor's copy.
    pub fn at(ids: Ids, place: u64) -> Self {
        Self {
            ids,
            start: place,
            end: place,
            copy: Vec::new(),
            closed: None,
            owes: false,
            since: false,
        }
    }
    /// Reconstructs the last writer's closed group at a synced end, for its closing floor.
    pub fn after_group(ids: Ids, place: u64) -> Self {
        Self {
            since: true,
            ..Self::at(ids, place)
        }
    }
    pub fn owes(&self) -> bool {
        self.owes
    }
    /// Where the session's next group begins, at a unit boundary.
    pub fn place(&self) -> u64 {
        self.end
    }
    /// Unit boundary after the open group and the copy its next barrier will write.
    pub fn covered_end(&self) -> u64 {
        (self.end.next_multiple_of(UNIT as u64) + self.copy.len() as u64)
            .next_multiple_of(UNIT as u64)
    }
    /// Whether a group is open: records written that no barrier has covered.
    pub fn open(&self) -> bool {
        self.end != self.start
    }
}

// At a unit boundary only the start of a frame can begin with a tag.
fn part(at: &mut usize, count: usize, start: usize) -> (usize, usize) {
    let pad = 8 * usize::from(*at != start && at.is_multiple_of(UNIT));
    *at += pad;
    let size = count.min(UNIT - *at % UNIT);
    *at += size;
    (pad, size)
}

impl Group {
    fn frame(&self, out: &mut Vec<u8>, tag: &[u8; 8], logical: u64, data: &[u8]) {
        let mut header = [0; FRAME];
        header[..8].copy_from_slice(tag);
        header[8..24].copy_from_slice(&self.ids.store.to_le_bytes());
        header[24..32].copy_from_slice(&self.ids.file.to_le_bytes());
        header[32..40].copy_from_slice(&self.ids.session.to_le_bytes());
        header[40..48].copy_from_slice(&self.start.to_le_bytes());
        header[48..56].copy_from_slice(&logical.to_le_bytes());
        header[56..60].copy_from_slice(&(data.len() as u32).to_le_bytes());
        let sum = crc32(&[&header[..60], data]);
        header[60..].copy_from_slice(&sum.to_le_bytes());
        let start = self.end as usize + out.len();
        let mut pos = start;
        for mut bytes in [&header[..], data] {
            while !bytes.is_empty() {
                let (pad, size) = part(&mut pos, bytes.len(), start);
                out.resize(out.len() + pad, 0);
                out.extend_from_slice(&bytes[..size]);
                bytes = &bytes[size..];
            }
        }
    }
    pub fn append(&mut self, logical: u64, data: &[u8]) -> (u64, Vec<u8>) {
        let at = self.end;
        let tag = if self.start == at { FIRST } else { MORE };
        let mut bytes = Vec::with_capacity(crate::log::framed_length(at, FRAME + data.len()));
        self.frame(&mut bytes, tag, logical, data);
        self.charge(bytes.len(), Some(&bytes));
        (at, bytes)
    }
    fn charge(&mut self, length: usize, record: Option<&[u8]>) {
        self.end += length as u64;
        if self.end - self.start > COPY_LIMIT as u64 {
            self.copy.clear();
        } else if let Some(record) = record {
            self.copy.extend(record);
        } else {
            // Keep record copies at their original offsets. Host frames have replicas
            // next to their primaries and are skipped here.
            self.copy.resize((self.end - self.start) as usize, 0);
        }
    }
    /// A host frame with `data` in the open group, or opening one: zeros to the next unit,
    /// the frame filling that unit, its copy the next (LLP 1172.026.004.002.003 §4). Its
    /// data names its primary's offset and the group's charge before it. Answers where its
    /// bytes begin, the bytes, and the primary's offset.
    pub fn host(&mut self, mut data: Vec<u8>) -> (u64, Vec<u8>, u64) {
        let at = self.end;
        let primary = at.next_multiple_of(UNIT as u64);
        let tag = if self.start == at { FIRST } else { MORE };
        data.resize(HOST, 0);
        data[8..16].copy_from_slice(&primary.to_le_bytes());
        data[BEFORE..BEFORE + 8].copy_from_slice(&(primary - self.start).to_le_bytes());
        let pad = (primary - at) as usize;
        let mut bytes = Vec::with_capacity(pad + 2 * UNIT);
        bytes.resize(pad, 0);
        self.frame(&mut bytes, tag, HOST_OFFSET, &data);
        data[COPY] = 1;
        self.frame(&mut bytes, tag, HOST_OFFSET, &data);
        self.charge(bytes.len(), None);
        (at, bytes, primary)
    }
    pub fn barrier(&mut self) -> Option<(u64, Vec<u8>)> {
        if self.end == self.start {
            return None;
        }
        let at = self.end.next_multiple_of(UNIT as u64);
        let bytes = std::mem::take(&mut self.copy);
        self.closed = Some(bytes.is_empty());
        self.start = (at + bytes.len() as u64).next_multiple_of(UNIT as u64);
        self.end = self.start;
        (!bytes.is_empty()).then_some((at, bytes))
    }
    /// The group's barrier succeeded: a copied group pays an owed floor, an uncopied one
    /// owes it (LLP 1172.026.004.002.001 §2, groups after an uncopied group).
    pub fn settled(&mut self) {
        if let Some(uncopied) = self.closed.take() {
            self.owes = uncopied;
            self.since = true;
        }
    }
    /// The owed floor and its copy in the next unit, written under a barrier of their own;
    /// none while a group is open.
    pub fn floor(&mut self, logical: u64) -> Option<(u64, Vec<u8>)> {
        self.floor_if(self.owes, logical)
    }
    /// The floor a close writes after any group of its session since the last floor, so
    /// the log ends where the next open may begin a session (§3, what other calls write).
    pub fn close(&mut self, logical: u64) -> Option<(u64, Vec<u8>)> {
        self.floor_if(self.since, logical)
    }
    /// A floor whether or not a group precedes it: a seed the clean test refuses.
    #[cfg(any(test, feature = "observe"))]
    pub fn floor_anyway(&mut self, logical: u64) -> Option<(u64, Vec<u8>)> {
        self.floor_if(true, logical)
    }
    fn floor_if(&mut self, due: bool, logical: u64) -> Option<(u64, Vec<u8>)> {
        if !due || self.end != self.start {
            return None;
        }
        let at = self.end;
        let mut bytes = Vec::with_capacity(UNIT + FRAME);
        self.frame(&mut bytes, FLOOR, logical, &[]);
        bytes.resize(UNIT, 0);
        bytes.extend_from_within(..FRAME);
        self.start = at + 2 * UNIT as u64;
        self.end = self.start;
        (self.owes, self.since) = (false, false);
        Some((at, bytes))
    }
}

/// One of the engine's logs, as a walk read it from its segment frame.
#[derive(Clone, Debug)]
pub struct Segment {
    /// The engine's log number.
    pub number: u32,
    /// The offset of its frame's primary.
    pub frame: usize,
    /// The engine's view: its first unit, then its records from 4,096.
    pub logical: Vec<u8>,
    /// The logical offset and length of every whole engine record, for fresh-log repair.
    pub records: Vec<(usize, usize)>,
    /// The logical offset of each group's first record.
    pub group_starts: Vec<usize>,
}

impl Segment {
    fn new(p: &Packet) -> Self {
        let mut logical = p.data[ENGINE..ENGINE + ENGINE_HEADER].to_vec();
        logical.resize(UNIT, 0);
        Self {
            number: u32_at(&p.data, NUMBER).unwrap_or(0),
            frame: p.primary(),
            logical,
            records: Vec::new(),
            group_starts: Vec::new(),
        }
    }
    /// An empty segment the root describes, whose frame no write reached.
    pub fn empty(number: u32, frame: usize, epoch: u64, first: u64) -> Result<Self, Refusal> {
        let mut engine = crate::format::header(2).to_vec();
        engine.extend(epoch.to_le_bytes());
        engine.extend(first.to_le_bytes());
        engine.extend(super::checksum(&[&engine[16..]]).to_le_bytes());
        engine.resize(UNIT, 0);
        Ok(Self {
            number,
            frame,
            logical: engine,
            records: Vec::new(),
            group_starts: Vec::new(),
        })
    }
    /// The epoch the segment was begun under and its first commit, from its engine header.
    pub fn epoch(&self) -> u64 {
        u64_at(&self.logical, 16).unwrap_or(0)
    }
    pub fn first(&self) -> u64 {
        u64_at(&self.logical, 24).unwrap_or(0)
    }
}

#[derive(Clone)]
pub struct Replay {
    /// The segments read, oldest first.
    pub segments: Vec<Segment>,
    /// Where the chain ended, and whether every byte from there to the file's end is zero.
    pub end: usize,
    pub zero: bool,
    /// Whether the chain ended where a session may begin: unit 1 or after a floor's copy.
    pub fresh: bool,
    /// The session and logical end of a complete final group verified in both copies.
    /// A matching synced head can certify this group's closing floor.
    pub copied_end: Option<(u64, u64)>,
    /// The end of the first floor's copy, which a barrier covered with all before it.
    pub floor: Option<usize>,
}

impl Replay {
    /// Every segment's records, oldest first.
    pub fn records(&self) -> Vec<(usize, usize)> {
        self.segments
            .iter()
            .flat_map(|s| s.records.clone())
            .collect()
    }
}

#[derive(Clone)]
struct Packet {
    tag: [u8; 8],
    session: u64,
    origin: usize,
    /// The record's offset in its segment's view; none for a host frame.
    logical: Option<usize>,
    data: Vec<u8>,
    end: usize,
}

impl Packet {
    fn host(&self) -> bool {
        self.logical.is_none()
    }
    /// Whether a host frame is its primary's copy.
    fn copy(&self) -> bool {
        self.data[COPY] == 1
    }
    /// A host frame's primary offset and the group's charge before it.
    fn primary(&self) -> usize {
        u64_at(&self.data, 8).map_or(usize::MAX, |v| v as usize)
    }
    fn before(&self) -> usize {
        u64_at(&self.data, BEFORE).map_or(usize::MAX, |v| v as usize)
    }
}

fn packet(b: &[u8], ids: &Ids, chain: Chain, start: usize) -> Option<Packet> {
    #[cfg(any(test, feature = "observe"))]
    let (any, lengths) = (chain == Chain::ForeignFrames, chain != Chain::AnyLength);
    #[cfg(not(any(test, feature = "observe")))]
    let (any, lengths) = (false, chain == Chain::Sound);
    // At a unit boundary a frame's tag is its first eight bytes: anything else is no frame,
    // known before any byte is copied or summed.
    let tagged = |t: &[u8]| [FIRST, MORE, FLOOR].iter().any(|tag| t == &tag[..]);
    if start.is_multiple_of(UNIT) && !b.get(start..start + 8).is_some_and(tagged) {
        return None;
    }
    let mut pos = start;
    let mut take = |mut count| {
        let mut out = Vec::with_capacity(count);
        while count != 0 {
            let old = pos;
            let (pad, size) = part(&mut pos, count, start);
            if b.get(old..old + pad)?.iter().any(|&x| x != 0) {
                return None;
            }
            out.extend(b.get(old + pad..pos)?);
            count -= size;
        }
        Some(out)
    };
    // A tag can straddle a unit boundary: it is read through the continuation word.
    let header = take(FRAME)?;
    let tag: [u8; 8] = header[..8].try_into().ok()?;
    if ![FIRST, MORE, FLOOR].contains(&&tag) {
        return None;
    }
    let named =
        header[8..24] == ids.store.to_le_bytes() && header[24..32] == ids.file.to_le_bytes();
    if !named && !any {
        return None;
    }
    let n = u32_at(&header, 56)? as usize;
    if n > MAX_FRAME || n > b.len() - start || (tag == *FLOOR) != (n == 0) {
        return None;
    }
    let mut data = take(n)?;
    let raw = u64_at(&header, 48)?;
    let logical = match raw {
        HOST_OFFSET => None,
        _ => Some(usize::try_from(raw).ok()?),
    };
    if u32_at(&header, 60)? != crc32(&[&header[..60], &data]) {
        return None;
    }
    match logical {
        // A host frame fills its unit from a boundary, a segment's kind first.
        None if tag == *FLOOR
            || n != HOST
            || !start.is_multiple_of(UNIT)
            || data[0] != SEGMENT
            || data[COPY] > 1
            || data[2..8].iter().any(|&x| x != 0)
            || data[NUMBER + 4..ENGINE].iter().any(|&x| x != 0)
            || data[ENGINE + ENGINE_HEADER..].iter().any(|&x| x != 0) =>
        {
            return None;
        }
        Some(at) if lengths && tag != *FLOOR && !one_record(at, &data) => return None,
        _ => {}
    }
    if logical.is_none() {
        data.truncate(ENGINE + ENGINE_HEADER);
    }
    Some(Packet {
        tag,
        session: u64_at(&header, 32)?,
        origin: u64_at(&header, 40)?.try_into().ok()?,
        logical,
        data,
        end: pos,
    })
}

/// Whether a group frame's data, at `logical` in the engine's view, is exactly one engine
/// record by the record's own length field and its complement (§6, One record a frame).
fn one_record(logical: usize, data: &[u8]) -> bool {
    // The record's first eight bytes, read through the engine's word at a unit boundary.
    let (mut prefix, mut at) = (Vec::with_capacity(8), 0);
    while prefix.len() < 8 {
        if at != 0 && (logical + at).is_multiple_of(UNIT) {
            at += 8;
        }
        let Some(&x) = data.get(at) else {
            return false;
        };
        prefix.push(x);
        at += 1;
    }
    let length = u32::from_le_bytes(prefix[..4].try_into().unwrap());
    let bytes = crate::log::RECORD_OVERHEAD.saturating_add(length as usize);
    u32::from_le_bytes(prefix[4..].try_into().unwrap()) == !length
        && data.len() == crate::log::framed_length(logical as u64, bytes)
}

/// The chain as the design reads it, or a seeded reading its checks refuse.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Chain {
    Sound,
    /// A session may begin at any place, not only at unit 1 or after a floor's copy.
    #[cfg(any(test, feature = "observe"))]
    SessionAnywhere,
    /// Nothing past the chain's end witnesses damage before it.
    #[cfg(any(test, feature = "observe"))]
    NoWitness,
    /// A frame is read whatever store and file it names.
    #[cfg(any(test, feature = "observe"))]
    ForeignFrames,
    /// A group frame is read whatever its data holds past or short of one engine record.
    #[cfg(any(test, feature = "observe"))]
    AnyLength,
    /// A copy's frames are read again after the reading that found the copy.
    #[cfg(any(test, feature = "observe"))]
    CopyTwice,
    /// A walk from a named segment frame inside a group begins at the group's origin.
    #[cfg(any(test, feature = "observe"))]
    FromOrigin,
}

/// Replays the log file `ids.file` of store `ids.store` by its chain from the segment frame
/// at `from` (§2; LLP 1172.026.004.002.003 §4, §6), to `until` where given: a frozen
/// segment's named end, which its chain must reach. The session is read from the frames.
pub fn replay(b: &[u8], ids: &Ids, from: usize, until: Option<usize>) -> Result<Replay, Refusal> {
    replay_by(b, ids, from, until, Chain::Sound)
}

/// A group read at a place: its frames, where it continues, and whether it is whole.
struct Read {
    session: u64,
    records: Vec<Packet>,
    next: usize,
    whole: bool,
    copied: bool,
}

/// Where a group is read: a segment frame may start the walk inside its group.
#[derive(Clone, Copy)]
struct At {
    place: usize,
    origin: usize,
}

/// Reads a record at its primary or group copy. A host frame is read at its original
/// position even where the rest of the group was read from its copy.
#[allow(clippy::too_many_arguments)]
fn item(
    b: &[u8],
    ids: &Ids,
    chain: Chain,
    base: usize,
    o: usize,
    at: At,
    session: Option<u64>,
    hosts: &mut BTreeMap<usize, Option<Packet>>,
) -> Option<(usize, Packet)> {
    let tag = if o == 0 && at.place == at.origin {
        FIRST
    } else {
        MORE
    };
    let fits = |p: &Packet| {
        p.tag == *tag && p.origin == at.origin && session.is_none_or(|s| s == p.session)
    };
    let header = |pos: usize, host: bool| {
        b.get(pos..pos + FRAME).is_some_and(|h| {
            h[..8] == tag[..]
                && h[40..48] == (at.origin as u64).to_le_bytes()
                && (h[48..56] == HOST_OFFSET.to_le_bytes()) == host
        })
    };
    let pos = base + o;
    let inside = o == 0 && at.place != at.origin;
    if !inside && (!pos.is_multiple_of(UNIT) || header(pos, false)) {
        if let Some(p) = packet(b, ids, chain, pos).filter(|p| !p.host() && fits(p)) {
            return Some((p.end - base, p));
        }
    }
    let unit = pos.next_multiple_of(UNIT);
    let padding = if base == at.place {
        unit
    } else {
        unit + 2 * UNIT
    };
    if !b.get(pos..padding).is_some_and(zeros) {
        return None;
    }
    let named = at.place + (unit - base);
    let p = hosts
        .entry(named)
        .or_insert_with(|| {
            [(named, false), (named + UNIT, true)]
                .into_iter()
                .find_map(|(c, copy)| {
                    let p = header(c, true)
                        .then(|| packet(b, ids, chain, c))
                        .flatten()?;
                    (p.copy() == copy && p.primary() == named && p.before() == named - at.origin)
                        .then_some(p)
                })
        })
        .as_ref()?;
    fits(p).then(|| (unit - base + 2 * UNIT, p.clone()))
}

fn group_at(
    b: &[u8],
    ids: &Ids,
    chain: Chain,
    at: At,
    session: Option<u64>,
    named: Option<Packet>,
) -> Result<Option<Read>, Refusal> {
    let bad = || damage("a group's copy disagrees with its primary");
    // The walk's named segment frame, already read, is its first group's first frame.
    let mut hosts = BTreeMap::new();
    let primary = match named {
        Some(p) => {
            hosts.insert(at.place, Some(p.clone()));
            Some((2 * UNIT, p))
        }
        None => item(b, ids, chain, at.place, 0, at, session, &mut hosts),
    };
    let known = primary.as_ref().map(|p| p.1.session).or(session);
    // A copy is read only where its own frames place it: at their aligned end, as far past
    // `place` as `place` is past the group's origin. The copy's frames read while finding
    // it are kept by offset, so each is summed once.
    let mut kept: Vec<(usize, Packet)> = Vec::new();
    let copy = (1..=PROBE)
        .map(|k| at.place + k * UNIT)
        .take_while(|&c| c < b.len())
        .find_map(|c| {
            let (mut o, p) = item(b, ids, chain, c, 0, at, known, &mut hosts)?;
            let session = p.session;
            let mut frames = vec![(0, p)];
            while let Some((next, q)) = item(b, ids, chain, c, o, at, Some(session), &mut hosts) {
                frames.push((o, q));
                o = next;
            }
            let found = (at.place + o).next_multiple_of(UNIT) + (at.place - at.origin) == c;
            #[cfg(any(test, feature = "observe"))]
            let found_kept = found && chain != Chain::CopyTwice;
            #[cfg(not(any(test, feature = "observe")))]
            let found_kept = found;
            if found_kept {
                kept = frames;
            }
            found.then_some((c, session))
        });
    let Some(session) = primary.as_ref().map(|p| p.1.session).or(copy.map(|c| c.1)) else {
        return Ok(None);
    };
    let copy = copy.map(|c| c.0);
    let (mut records, mut offset, mut equal) = (Vec::new(), 0, true);
    let mut first = primary;
    loop {
        let mut read = |base: usize| {
            if base == at.place {
                if let Some(p) = first.take() {
                    return Some(p);
                }
            }
            let held = (base != at.place)
                .then(|| kept.iter().position(|(k, _)| *k == offset))
                .flatten();
            match held {
                Some(i) => Some((offset, kept.swap_remove(i).1)).map(|(o, p)| {
                    let next = match p.logical {
                        Some(_) => p.end - base,
                        None => o.next_multiple_of(UNIT) + 2 * UNIT,
                    };
                    (next, p)
                }),
                None => item(b, ids, chain, base, offset, at, Some(session), &mut hosts),
            }
        };
        let one = read(at.place);
        let two = copy.and_then(&mut read);
        if let (Some((_, a)), Some((_, c))) = (&one, &two) {
            if a.logical != c.logical || a.data != c.data {
                return Err(bad());
            }
        }
        let both = one.is_some() && two.is_some();
        let Some((next, p)) = one.or(two) else {
            break;
        };
        equal &= both;
        offset = next;
        records.push(p);
    }
    let copy_at = (at.place + offset).next_multiple_of(UNIT);
    let span = at.place + offset - at.origin;
    let named = copy_at + (at.place - at.origin);
    let (next, whole) = if span <= COPY_LIMIT {
        // An incomplete final copy can begin beyond the last whole primary record.
        if copy.is_some_and(|c| c < named) {
            return Err(bad());
        }
        let next = (copy_at + span).next_multiple_of(UNIT);
        (next, equal && copy == Some(named))
    } else {
        if copy.is_some() {
            return Err(bad());
        }
        (copy_at, true)
    };
    Ok(Some(Read {
        session,
        records,
        next,
        whole,
        copied: copy.is_some(),
    }))
}

/// A floor of `session` at `place` naming `logical`, or its copy in the next unit where
/// this unit holds no whole frame of the log.
fn floor_at(b: &[u8], ids: &Ids, chain: Chain, place: usize, session: u64, logical: usize) -> bool {
    let fits = |p: &Packet| {
        p.tag == *FLOOR && p.origin == place && p.session == session && p.logical == Some(logical)
    };
    match packet(b, ids, chain, place) {
        Some(p) => fits(&p),
        None => packet(b, ids, chain, place + UNIT).is_some_and(|p| fits(&p)),
    }
}

/// The segment frame at `from`, from its primary or its copy: the group it lies in and the
/// charge before it there.
fn named_frame(b: &[u8], ids: &Ids, chain: Chain, from: usize) -> Option<(At, Packet)> {
    [(from, false), (from + UNIT, true)]
        .into_iter()
        .find_map(|(at, copy)| {
            let p = packet(b, ids, chain, at)?;
            let sound = p.host()
                && p.copy() == copy
                && p.primary() == from
                && p.origin <= from
                && (p.origin == from) == (p.tag == *FIRST)
                && p.before() == from - p.origin;
            let at = At {
                place: from,
                origin: p.origin,
            };
            sound.then_some((at, p))
        })
}

pub fn replay_by(
    b: &[u8],
    ids: &Ids,
    from: usize,
    until: Option<usize>,
    chain: Chain,
) -> Result<Replay, Refusal> {
    let witness = || damage("a later barrier witnesses damage before it");
    log_view(b, ids.store, ids.file)?;
    // A live segment whose frame no barrier covered may be absent: the chain then ends
    // at `from`, and the root describes the segment, empty.
    let found = named_frame(b, ids, chain, from);
    #[cfg(any(test, feature = "observe"))]
    if chain == Chain::FromOrigin {
        if let Some((at, _)) = &found {
            if at.origin < from {
                let origin = At {
                    place: at.origin,
                    origin: at.origin,
                };
                let reached = group_at(b, ids, chain, origin, None, None)?
                    .is_some_and(|g| g.records.iter().any(|p| p.host() && p.primary() == from));
                if !reached {
                    return Err(damage("the group origin could not reach the named segment"));
                }
            }
        }
    }
    let named = found.as_ref().map(|f| f.1.primary());
    let (mut at, mut first) = match found {
        Some((at, p)) => (at, Some(p)),
        None => (
            At {
                place: from,
                origin: from,
            },
            None,
        ),
    };
    let mut segments: Vec<Segment> = Vec::new();
    let (mut session_of, mut fresh, mut since, mut whole) = (None, true, false, true);
    let mut first_floor = None;
    let mut copied = false;
    while until.is_none_or(|u| at.place < u) {
        #[cfg(any(test, feature = "observe"))]
        let open = fresh || chain == Chain::SessionAnywhere;
        #[cfg(not(any(test, feature = "observe")))]
        let open = fresh;
        let session = if open { None } else { session_of };
        if let Some(g) = group_at(b, ids, chain, at, session, first.take())? {
            if !whole {
                return Err(witness());
            }
            for (i, p) in g.records.into_iter().enumerate() {
                let Some(l) = p.logical else {
                    segments.push(Segment::new(&p));
                    continue;
                };
                let seg = segments.last_mut().ok_or_else(|| damage(NO_SEGMENT))?;
                let end = seg.logical.len();
                let opens = i == 0;
                if l != end && !(opens && l == end.next_multiple_of(UNIT)) {
                    return Err(damage("a frame's logical offset breaks the log"));
                }
                if opens {
                    seg.group_starts.push(l);
                }
                seg.logical.resize(l, 0);
                seg.records.push((l, p.data.len()));
                seg.logical.extend(p.data);
            }
            if named.is_some() && segments.first().is_none_or(|s| Some(s.frame) != named) {
                return Err(damage(NO_SEGMENT));
            }
            (session_of, since, whole) = (Some(g.session), true, g.whole);
            at = At {
                place: g.next,
                origin: g.next,
            };
            fresh = false;
            copied = g.copied;
            continue;
        }
        if named.is_some() && segments.is_empty() {
            return Err(damage(NO_SEGMENT));
        }
        let logical = segments.last().map_or(0, |s| s.logical.len());
        if let Some(s) = session_of.filter(|_| since) {
            if floor_at(b, ids, chain, at.place, s, logical) {
                if !whole {
                    return Err(witness());
                }
                let next = at.place + 2 * UNIT;
                (at, fresh, since) = (
                    At {
                        place: next,
                        origin: next,
                    },
                    true,
                    false,
                );
                first_floor.get_or_insert(next);
                continue;
            }
        }
        break;
    }
    let place = at.place;
    if let Some(u) = until {
        if place != u {
            return Err(damage(
                "a frozen segment's chain ends short of the end its root names",
            ));
        }
    }
    // Beyond the end, a group's first frame or a floor at its own origin is a later
    // barrier's witness, where its session could have continued the chain. A frozen
    // segment's file ends at its named end.
    #[cfg(any(test, feature = "observe"))]
    let scanned = if chain == Chain::NoWitness || until.is_some() {
        b.len()
    } else {
        place
    };
    #[cfg(not(any(test, feature = "observe")))]
    let scanned = if until.is_some() { b.len() } else { place };
    // Bytes that read zero hold no frame, so a zero tail has no witness to look for.
    let zero = b.get(place..).is_none_or(zeros);
    for at in (scanned..b.len()).step_by(UNIT).filter(|_| !zero) {
        if let Some(p) = packet(b, ids, chain, at) {
            let own = p.tag != *MORE && p.origin == at;
            if own && (fresh || Some(p.session) == session_of) {
                return Err(witness());
            }
        }
    }
    let copied_end = if !fresh && copied && whole && zero {
        session_of.zip(segments.last().map(|s| s.logical.len() as u64))
    } else {
        None
    };
    Ok(Replay {
        segments,
        end: place,
        zero,
        fresh,
        copied_end,
        floor: first_floor,
    })
}

/// Whether every byte of `b` is zero, a word at a time: the clean test's read of a log's
/// allocated extent past its chain (§2, Clean).
fn zeros(b: &[u8]) -> bool {
    let (words, rest) = b.as_chunks::<8>();
    words.iter().all(|w| u64::from_ne_bytes(*w) == 0) && rest.iter().all(|&x| x == 0)
}

impl Group {
    /// Additional log extent a commit can occupy, including its copy and continuation words.
    pub fn reservation(&self, end: u64, extent: u64, prefix: u64, record: usize) -> u64 {
        let at = self.end + prefix;
        let physical = |logical| {
            let framed = crate::log::framed_length(logical, record);
            let size = crate::log::framed_length(at, FRAME + framed) as u64;
            let written = at + size;
            let last = if written - self.start <= COPY_LIMIT as u64 {
                written.next_multiple_of(UNIT as u64) + self.copy.len() as u64 + prefix + size
            } else {
                written
            };
            last.next_multiple_of(UNIT as u64)
        };
        let mut need = physical(end);
        if !self.open() {
            need = need.max(physical(end.next_multiple_of(UNIT as u64)));
        }
        need.saturating_sub(extent.next_multiple_of(UNIT as u64))
    }
}

#[cfg(test)]
#[path = "group_tests.rs"]
mod tests;

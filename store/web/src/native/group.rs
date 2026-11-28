use super::{change_header, crc32, damage, u32_at, u64_at, Refusal, COPY_LIMIT, UNIT, VERSION};

const FIRST: &[u8; 8] = b"ExGroup2";
const MORE: &[u8; 8] = b"ExEntry2";
const FLOOR: &[u8; 8] = b"ExFloor2";
/// A frame's header: tag, store, file, session, origin, logical offset, length, CRC-32.
pub const FRAME: usize = 64;
const MAX_FRAME: usize = 5 * 1024 * 1024;
/// A copy lies at most this many units past its group's origin: 64 KiB of records, a
/// header for each record of at least 24 bytes, and a unit.
const PROBE: usize = 65;

/// What a log's frames are read under (LLP 1172.026.004.002.001 §2, §5): the store's and
/// the file's identities, and the session that writes them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ids {
    pub store: u128,
    pub file: u64,
    pub session: u64,
}

/// A log's first unit: format 1's fields under `VERSION`, the store and file identities
/// at 36 and 52, and a CRC-32 of the unit in its last four bytes.
pub fn log_first(engine: &[u8], store: u128, file: u64) -> Result<Vec<u8>, Refusal> {
    let mut b = engine
        .get(..UNIT)
        .ok_or_else(|| damage("short log header"))?
        .to_vec();
    change_header(&mut b, 1, VERSION)?;
    b[36..52].copy_from_slice(&store.to_le_bytes());
    b[52..60].copy_from_slice(&file.to_le_bytes());
    let sum = crc32(&[&b[..UNIT - 4]]);
    b[UNIT - 4..].copy_from_slice(&sum.to_le_bytes());
    Ok(b)
}

/// The engine's view of a log's first unit, where it is this store's file `file`.
pub fn log_view(b: &[u8], store: u128, file: u64) -> Result<Vec<u8>, Refusal> {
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
    if out[60..UNIT - 4].iter().any(|&x| x != 0) {
        return Err(damage("invalid native log header"));
    }
    out[36..].fill(0);
    Ok(out)
}

#[derive(Debug)]
pub struct Group {
    ids: Ids,
    start: u64,
    end: u64,
    payload: usize,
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
            payload: 0,
            copy: Vec::new(),
            closed: None,
            owes: false,
            since: false,
        }
    }
    pub fn owes(&self) -> bool {
        self.owes
    }
    /// Where the session's next group begins, at a unit boundary.
    pub fn place(&self) -> u64 {
        self.end
    }
    /// Whether a group is open: records written that no barrier has covered.
    pub fn open(&self) -> bool {
        self.payload != 0
    }
}

// At a unit boundary only the start of a frame can begin with a tag.
fn part(at: &mut usize, count: usize, first: bool) -> (usize, usize) {
    let pad = if !first && at.is_multiple_of(UNIT) {
        8
    } else {
        0
    };
    *at += pad;
    let size = count.min(UNIT - *at % UNIT);
    *at += size;
    (pad, size)
}
fn frame(ids: &Ids, tag: &[u8; 8], origin: u64, logical: u64, data: &[u8], at: u64) -> Vec<u8> {
    let mut header = tag.to_vec();
    header.extend(ids.store.to_le_bytes());
    header.extend(ids.file.to_le_bytes());
    header.extend(ids.session.to_le_bytes());
    header.extend(origin.to_le_bytes());
    header.extend(logical.to_le_bytes());
    header.extend((data.len() as u32).to_le_bytes());
    header.extend(crc32(&[&header, data]).to_le_bytes());
    let mut out = Vec::with_capacity(header.len() + data.len());
    let mut pos = at as usize;
    for mut bytes in [&header[..], data] {
        while !bytes.is_empty() {
            let (pad, size) = part(&mut pos, bytes.len(), out.is_empty());
            out.resize(out.len() + pad, 0);
            out.extend(&bytes[..size]);
            bytes = &bytes[size..];
        }
    }
    out
}

impl Group {
    pub fn append(&mut self, logical: u64, data: &[u8]) -> (u64, Vec<u8>) {
        let at = self.end;
        let tag = if self.start == at { FIRST } else { MORE };
        let bytes = frame(&self.ids, tag, self.start, logical, data, at);
        self.payload += data.len();
        if self.payload <= COPY_LIMIT {
            self.copy.extend(&bytes);
        } else {
            self.copy.clear();
        }
        self.end += bytes.len() as u64;
        (at, bytes)
    }
    pub fn barrier(&mut self) -> Option<(u64, Vec<u8>)> {
        if self.payload == 0 {
            return None;
        }
        let at = self.end.next_multiple_of(UNIT as u64);
        let bytes = std::mem::take(&mut self.copy);
        self.closed = Some(bytes.is_empty());
        self.start = (at + bytes.len() as u64).next_multiple_of(UNIT as u64);
        self.end = self.start;
        self.payload = 0;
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
        if !due || self.payload != 0 {
            return None;
        }
        let at = self.end;
        let one = frame(&self.ids, FLOOR, at, logical, &[], at);
        let mut bytes = one.clone();
        bytes.resize(UNIT, 0);
        bytes.extend(one);
        self.start = at + 2 * UNIT as u64;
        self.end = self.start;
        (self.owes, self.since) = (false, false);
        Some((at, bytes))
    }
}

#[derive(Clone)]
pub struct Replay {
    pub logical: Vec<u8>,
    /// The logical offset and length of every whole engine record, for fresh-log repair.
    pub records: Vec<(usize, usize)>,
    pub group_starts: Vec<usize>,
    /// Where the chain ended, and whether every byte from there to the file's end is zero.
    pub end: usize,
    pub zero: bool,
    /// Whether the chain ended where a session may begin: unit 1 or after a floor's copy.
    pub fresh: bool,
    /// The end of the first floor's copy, which a barrier covered with all before it.
    pub floor: Option<usize>,
}
struct Packet {
    tag: [u8; 8],
    session: u64,
    origin: usize,
    logical: usize,
    data: Vec<u8>,
    end: usize,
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
            let (pad, size) = part(&mut pos, count, old == start);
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
    let data = take(n)?;
    let logical: usize = u64_at(&header, 48)?.try_into().ok()?;
    if u32_at(&header, 60)? != crc32(&[&header[..60], &data])
        || (lengths && tag != *FLOOR && !one_record(logical, &data))
    {
        return None;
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
}

/// Replays the log `ids.file` of store `ids.store` by its chain (§2); the session is
/// read from the frames.
pub fn replay(b: &[u8], ids: &Ids) -> Result<Replay, Refusal> {
    replay_by(b, ids, Chain::Sound)
}

/// A group read at a place: its records, where it continues, and whether it is whole.
struct Read {
    session: u64,
    records: Vec<Packet>,
    next: usize,
    whole: bool,
}

fn group_at(
    b: &[u8],
    ids: &Ids,
    chain: Chain,
    place: usize,
    session: Option<u64>,
) -> Result<Option<Read>, Refusal> {
    let bad = || damage("a group's copy disagrees with its primary");
    let fits = |p: &Packet, tag: &[u8; 8], s: Option<u64>| {
        p.tag == *tag && p.origin == place && s.is_none_or(|s| s == p.session)
    };
    let primary = packet(b, ids, chain, place).filter(|p| fits(p, FIRST, session));
    let known = primary.as_ref().map(|p| p.session).or(session);
    // A copy is read only where its own frames place it: at their aligned end.
    // The copy's frames read while finding it are kept by place, so each is summed once.
    let mut kept: Vec<(usize, Packet)> = Vec::new();
    let copy = (1..=PROBE)
        .map(|k| place + k * UNIT)
        .take_while(|&c| c < b.len())
        .find_map(|c| {
            let p = packet(b, ids, chain, c).filter(|p| fits(p, FIRST, known))?;
            let (mut end, session) = (p.end, p.session);
            let mut frames = vec![(c, p)];
            while let Some(q) = packet(b, ids, chain, end).filter(|q| fits(q, MORE, Some(session)))
            {
                let at = std::mem::replace(&mut end, q.end);
                frames.push((at, q));
            }
            let found = (place + end - c).next_multiple_of(UNIT) == c;
            #[cfg(any(test, feature = "observe"))]
            let found_kept = found && chain != Chain::CopyTwice;
            #[cfg(not(any(test, feature = "observe")))]
            let found_kept = found;
            if found_kept {
                kept = frames;
            }
            found.then_some((c, session))
        });
    let Some(session) = primary.as_ref().map(|p| p.session).or(copy.map(|c| c.1)) else {
        return Ok(None);
    };
    let copy = copy.map(|c| c.0);
    let (mut records, mut offset, mut equal) = (Vec::new(), 0, true);
    loop {
        let tag = if offset == 0 { FIRST } else { MORE };
        let mut read = |base: usize| {
            let at = base + offset;
            let held = (base != place)
                .then(|| kept.iter().position(|(k, _)| *k == at))
                .flatten();
            let p = match held {
                Some(i) => Some(kept.swap_remove(i).1),
                None => packet(b, ids, chain, at),
            };
            p.filter(|p| fits(p, tag, Some(session)))
        };
        let one = read(place);
        let two = copy.and_then(&mut read);
        if let (Some(a), Some(c)) = (&one, &two) {
            if a.logical != c.logical || a.data != c.data {
                return Err(bad());
            }
        }
        let both = one.is_some() && two.is_some();
        let physical = if one.is_some() {
            place
        } else {
            copy.unwrap_or(place)
        };
        let Some(p) = one.or(two) else {
            break;
        };
        equal &= both;
        offset = p.end - physical;
        records.push(p);
    }
    let copy_at = (place + offset).next_multiple_of(UNIT);
    let data: usize = records.iter().map(|p| p.data.len()).sum();
    let (next, whole) = if data <= COPY_LIMIT {
        // An incomplete final copy can begin beyond the last whole primary record.
        if copy.is_some_and(|at| at < copy_at) {
            return Err(bad());
        }
        let next = (copy_at + offset).next_multiple_of(UNIT);
        (next, equal && copy == Some(copy_at))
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
    }))
}

/// A floor of `session` at `place` naming `logical`, or its copy in the next unit where
/// this unit holds no whole frame of the log.
fn floor_at(b: &[u8], ids: &Ids, chain: Chain, place: usize, session: u64, logical: usize) -> bool {
    let fits = |p: &Packet| {
        p.tag == *FLOOR && p.origin == place && p.session == session && p.logical == logical
    };
    match packet(b, ids, chain, place) {
        Some(p) => fits(&p),
        None => packet(b, ids, chain, place + UNIT).is_some_and(|p| fits(&p)),
    }
}

pub fn replay_by(b: &[u8], ids: &Ids, chain: Chain) -> Result<Replay, Refusal> {
    let witness = || damage("a later barrier witnesses damage before it");
    let mut logical = log_view(b, ids.store, ids.file)?;
    let (mut records, mut group_starts) = (Vec::new(), Vec::new());
    let (mut place, mut session, mut fresh, mut since, mut whole) = (UNIT, None, true, false, true);
    let mut first_floor = None;
    loop {
        #[cfg(any(test, feature = "observe"))]
        let open = fresh || chain == Chain::SessionAnywhere;
        #[cfg(not(any(test, feature = "observe")))]
        let (open, _) = (fresh, chain);
        if let Some(g) = group_at(b, ids, chain, place, if open { None } else { session })? {
            if !whole {
                return Err(witness());
            }
            let start = logical.len().next_multiple_of(UNIT);
            group_starts.push(start);
            for (i, p) in g.records.into_iter().enumerate() {
                let at = if i == 0 { start } else { logical.len() };
                if p.logical != at {
                    return Err(damage("a frame's logical offset breaks the log"));
                }
                logical.resize(at, 0);
                records.push((at, p.data.len()));
                logical.extend(p.data);
            }
            (place, session, since, whole) = (g.next, Some(g.session), true, g.whole);
            fresh = false;
            continue;
        }
        if let Some(s) = session.filter(|_| since) {
            if floor_at(b, ids, chain, place, s, logical.len()) {
                if !whole {
                    return Err(witness());
                }
                (place, fresh, since) = (place + 2 * UNIT, true, false);
                first_floor.get_or_insert(place);
                continue;
            }
        }
        break;
    }
    // Beyond the end, a group's first frame or a floor at its own origin is a later
    // barrier's witness, where its session could have continued the chain.
    #[cfg(any(test, feature = "observe"))]
    let place = if chain == Chain::NoWitness {
        b.len()
    } else {
        place
    };
    // Bytes that read zero hold no frame, so a zero tail has no witness to look for.
    let zero = b.get(place..).is_none_or(zeros);
    for at in (place..b.len()).step_by(UNIT).filter(|_| !zero) {
        if let Some(p) = packet(b, ids, chain, at) {
            let own = p.tag != *MORE && p.origin == at;
            if own && (fresh || Some(p.session) == session) {
                return Err(witness());
            }
        }
    }
    Ok(Replay {
        logical,
        records,
        group_starts,
        end: place,
        zero,
        fresh,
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
    pub fn reservation(
        &self,
        end: u64,
        extent: u64,
        batch: &exact_store_api::Batch,
        strict: bool,
    ) -> u64 {
        let start = if self.payload == 0 {
            end.next_multiple_of(UNIT as u64)
        } else {
            end
        };
        let payload = crate::log::framed_length(start, crate::log::measure(batch).0 as usize);
        let at = self.end;
        let size = crate::log::framed_length(at, FRAME + payload) as u64;
        let written = at + size;
        let last = if strict && self.payload + payload <= COPY_LIMIT {
            written.next_multiple_of(UNIT as u64) + self.copy.len() as u64 + size
        } else {
            written
        };
        last.next_multiple_of(UNIT as u64)
            .saturating_sub(extent.next_multiple_of(UNIT as u64))
    }
}

#[cfg(test)]
#[path = "group_tests.rs"]
mod tests;

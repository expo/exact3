//! Native partition records (LLP 1172.026.004.002 §2).
use super::format::{checksum, damage, u32_at, u64_at, word};
use exact_store_api::Refusal;

mod group;
pub mod parts;
pub mod runs;
pub use group::{
    log_first, log_view, replay, replay_by, segment_data, Chain, Group, Ids, Replay, Segment,
    FRAME, HOST, NO_SEGMENT,
};
pub const UNIT: usize = 4096;
pub const COPY_LIMIT: usize = 65536;

/// A self-checksummed header has the same CRC residue for either version.
/// Changing only this codeword preserves every enclosing record checksum.
pub fn change_header(bytes: &mut [u8], from: u8, to: u8) -> Result<u8, Refusal> {
    let kind = version_kind(bytes, from)?;
    bytes[8] = to;
    let sum = checksum(&[&bytes[..12]]);
    bytes[12..16].copy_from_slice(&sum.to_le_bytes());
    Ok(kind)
}

fn version_kind(b: &[u8], version: u8) -> Result<u8, Refusal> {
    if b.get(..8) != Some(b"ExBS\r\n\x1a\0")
        || b.len() < 16
        || u32_at(b, 12) != Some(checksum(&[&b[..12]]))
    {
        return Err(damage("invalid native file header"));
    }
    let v = u16::from_le_bytes([b[8], b[9]]);
    if v != u16::from(version) {
        return Err(Refusal::UnsupportedFormat {
            version: u32::from(v),
        });
    }
    // A log states its tear unit, and so does a run file holding parts (LLP
    // 1172.026.004.002.000 §2.6); a run of format 1 states none.
    if b[11] != if b[10] == 2 { 12 } else { 0 } && (b[10], b[11]) != (3, 12) {
        return Err(damage("invalid native tear unit"));
    }
    Ok(b[10])
}

/// A header's version, read only where its checksum holds.
pub fn header_version(b: &[u8]) -> Option<u16> {
    // Every length is checked before use: a header cut inside its checksum is none.
    (b.len() >= 16 && b[..8] == *b"ExBS\r\n\x1a\0" && u32_at(b, 12) == Some(checksum(&[&b[..12]])))
        .then(|| u16::from_le_bytes([b[8], b[9]]))
}

/// The header version of the slots file and of every log (LLP 1172.026.004.002.003 §15):
/// 4 since one log file holds the engine's logs as segments, a root names each segment
/// by its frame, and the slots file holds four heads. The selector and run files keep
/// version 2.
pub const VERSION: u8 = 4;

/// The version a file of `kind` states: the slots' (5, 6) and a log's (2) `VERSION`.
fn version_of(kind: u8) -> u8 {
    match kind {
        2 | 5 | 6 => VERSION,
        _ => 2,
    }
}

fn header(kind: u8) -> Vec<u8> {
    let mut b = b"ExBS\r\n\x1a\0".to_vec();
    b.extend([version_of(kind), 0, kind, 0]);
    b.extend(checksum(&[&b]).to_le_bytes());
    b
}

/// CRC-32 under the reflected IEEE polynomial. Every sum that encloses a self-summed
/// region is CRC-32, and every enclosed one CRC-32C: a CRC-32C over a region and its own
/// CRC-32C is the same for every region of that length (LLP 1172.026.004.002.001 §6).
const CRC32: [u32; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let (mut c, mut bit) = (i as u32, 0);
        while bit < 8 {
            c = (c >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(c & 1));
            bit += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};
/// The table and seven more, each a byte further on, so that a step takes eight bytes.
#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
const CRC32_EIGHT: [[u32; 256]; 8] = {
    let mut tables = [CRC32; 8];
    let mut t = 1;
    while t < 8 {
        let mut i = 0;
        while i < 256 {
            let prior = tables[t - 1][i];
            tables[t][i] = (prior >> 8) ^ CRC32[(prior & 0xFF) as usize];
            i += 1;
        }
        t += 1;
    }
    tables
};
#[cfg(any(test, feature = "observe"))]
thread_local! {
    static CRC32_BYTES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
/// The bytes CRC-32 summed on this thread since the last call.
#[cfg(any(test, feature = "observe"))]
pub fn take_crc32_bytes() -> u64 {
    CRC32_BYTES.take()
}
/// CRC-32 of `parts` in order: on a native target by the processor's instructions where
/// it has them for this polynomial, else eight bytes a step; elsewhere a byte a step.
#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
pub fn crc32(parts: &[&[u8]]) -> u32 {
    #[cfg(any(test, feature = "observe"))]
    CRC32_BYTES.with(|c| c.set(c.get() + parts.iter().map(|p| p.len() as u64).sum::<u64>()));
    let instructions = super::format::crc32_instructions();
    let mut sum = !0;
    for part in parts {
        sum = match &instructions {
            Some(i) => i.update_crc32(sum, part),
            None => crc32_eight(sum, part),
        };
    }
    !sum
}
#[cfg(not(all(unix, any(target_arch = "aarch64", target_arch = "x86_64"))))]
pub fn crc32(parts: &[&[u8]]) -> u32 {
    !parts
        .iter()
        .flat_map(|p| p.iter())
        .fold(!0, |c, &b| CRC32[usize::from(c as u8 ^ b)] ^ (c >> 8))
}
/// The running sum `c` over `bytes`, eight bytes a step.
#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
fn crc32_eight(mut c: u32, bytes: &[u8]) -> u32 {
    let t = &CRC32_EIGHT;
    let mut words = bytes.chunks_exact(8);
    for word in &mut words {
        let x = u64::from_le_bytes(word.try_into().unwrap()) ^ u64::from(c);
        let at = |k: u32| usize::from((x >> (8 * k)) as u8);
        c = t[7][at(0)] ^ t[6][at(1)] ^ t[5][at(2)] ^ t[4][at(3)];
        c ^= t[3][at(4)] ^ t[2][at(5)] ^ t[1][at(6)] ^ t[0][at(7)];
    }
    for &b in words.remainder() {
        c = t[0][usize::from(c as u8 ^ b)] ^ (c >> 8);
    }
    c
}
fn finish(mut b: Vec<u8>, size: usize) -> Vec<u8> {
    b.resize(size - 4, 0);
    b.extend(crc32(&[&b]).to_le_bytes());
    b
}

fn valid(b: &[u8], kind: u8, size: usize, used: usize) -> bool {
    b.len() == size
        && version_kind(b, version_of(kind)) == Ok(kind)
        && b.get(used..size - 4)
            .is_some_and(|t| t.iter().all(|&x| x == 0))
        && u32_at(b, size - 4) == Some(crc32(&[&b[..size - 4]]))
}

/// The partition selector: the partition, the store identity that names its incarnation
/// directory, and the backend (LLP 1172.026.004.002.001 §2). It holds no epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selector {
    pub partition: u128,
    pub store: u128,
}

pub fn selector_bytes(s: Selector) -> Vec<u8> {
    let mut b = header(4);
    b.extend(s.partition.to_le_bytes());
    b.extend(s.store.to_le_bytes());
    // Backend 2 selects the native files.
    b.extend(2u32.to_le_bytes());
    finish(b, 64)
}
pub fn read_selector(b: &[u8]) -> Result<Selector, Refusal> {
    if !valid(b, 4, 64, 52) || u32_at(b, 48) != Some(2) {
        return Err(damage("invalid partition selector"));
    }
    Ok(Selector {
        partition: u128::from_le_bytes(word(b, 16).unwrap()),
        store: u128::from_le_bytes(word(b, 32).unwrap()),
    })
}

/// A root, or with `root` set a head written under the root of that generation. A root
/// names two segments, frozen and live (LLP 1172.026.004.002.003 §4): each by the engine's
/// log number, the log file holding it and that file's identity, the offset of its segment
/// frame, its first commit and the epoch it was begun under; and a frozen segment in a file
/// other than the live one by the end of its chain.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Slot {
    pub store: u128,
    pub generation: u64,
    pub epoch: u64,
    /// The next file number: above every file any root of this store has named, so no
    /// number repeats after a cut (LLP 1172.026.004.002.003 §4).
    pub next: u32,
    pub flags: u32,
    /// The engine's log numbers, frozen then live; 0 for none.
    pub logs: [u32; 2],
    /// The log file holding each segment, and that file's identity.
    pub files: [u32; 2],
    pub ids: [u64; 2],
    /// The offset of each segment's frame in its file.
    pub frames: [u64; 2],
    pub firsts: [u64; 2],
    pub epochs: [u64; 2],
    /// The end of a frozen segment's chain where it lies in a file other than the live one.
    pub end: u64,
    pub commit: u64,
    pub root: u64,
    /// A head's synced end of the file holding each segment.
    pub ends: [u64; 2],
    /// The durable generation known before this write. Zero precedes the first head.
    pub durable: u64,
    /// The writer intends to sync this head (LLP 1172.026.004.002.003 §3).
    pub synced: bool,
}
/// The root's flag that its store's selector is durable (LLP 1172.026.004.002.001 §5).
pub const SELECTED: u32 = 1;
/// Three root slots and four head slots.
pub const SLOTS: usize = 7;
/// The first head slot.
pub const HEADS: usize = 3;
const ROOT: usize = 152;
const HEAD: usize = 184;
/// The head's flag that a slots barrier follows it.
const SYNCED: u32 = 2;

impl Slot {
    /// A log file's name within its incarnation: its file number.
    pub fn log_name(&self, i: usize) -> String {
        format!("l{}", self.files[i])
    }
}

pub fn slot_bytes(s: Slot, head: bool) -> Vec<u8> {
    layout_slot_bytes(s, head, &runs::Layout::default())
}

/// A root's 152 bytes, then the part layout (LLP 1172.026.004.002.000 §2.6): six table
/// roots of 16 bytes (file, offset, checksum; file 0 for none), the count of run files,
/// and each run file's number, identity, published end and referenced bytes, 28 bytes. A
/// root's fields after its flags are its two segments of 40 bytes (log number, file,
/// identity, frame offset, first commit, epoch), the frozen segment's end and the last
/// commit. A head puts the root's generation, the synced ends and the durable generation, 32 bytes,
/// before the same layout.
pub fn layout_slot_bytes(s: Slot, head: bool, layout: &runs::Layout) -> Vec<u8> {
    let mut b = header(if head { 6 } else { 5 });
    b.extend(s.store.to_le_bytes());
    b.extend(s.generation.to_le_bytes());
    b.extend(s.epoch.to_le_bytes());
    b.extend(s.next.to_le_bytes());
    let flags = s.flags | if head && s.synced { SYNCED } else { 0 };
    b.extend(flags.to_le_bytes());
    for i in 0..2 {
        b.extend(s.logs[i].to_le_bytes());
        b.extend(s.files[i].to_le_bytes());
        for n in [s.ids[i], s.frames[i], s.firsts[i], s.epochs[i]] {
            b.extend(n.to_le_bytes());
        }
    }
    b.extend(s.end.to_le_bytes());
    b.extend(s.commit.to_le_bytes());
    if head {
        for n in [s.root, s.ends[0], s.ends[1], s.durable] {
            b.extend(n.to_le_bytes());
        }
    }
    for at in 0..6 {
        let root = layout.tables.get(at).copied();
        b.extend(root.map_or(0, |r| r.file).to_le_bytes());
        b.extend(root.map_or(0, |r| r.offset).to_le_bytes());
        b.extend(root.map_or(0, |r| r.checksum).to_le_bytes());
    }
    let hydrated = !layout.list.levels.is_empty();
    let inline: Vec<&runs::RunFile> = layout
        .files
        .iter()
        .filter(|f| !layout.list.holds(f.number))
        .collect();
    assert!(
        if layout.list.root.is_some() && !hydrated {
            layout.list.count > 0 && inline.len() <= LISTED_FILES
        } else {
            fits(layout)
        },
        "the slot holds the layout's inline files"
    );
    b.extend((inline.len() as u32).to_le_bytes());
    for f in inline {
        b.extend(f.number.to_le_bytes());
        b.extend(f.id.to_le_bytes());
        b.extend(f.stated_end().to_le_bytes());
        b.extend(f.referenced.to_le_bytes());
    }
    if let Some(root) = layout.list.root {
        b.extend(root.file.to_le_bytes());
        b.extend(root.offset.to_le_bytes());
        b.extend(root.checksum.to_le_bytes());
        b.extend(layout.list.count.to_le_bytes());
    }
    finish(b, UNIT)
}

/// Whether a slot holds the files `layout` lists inline: at most 136, or 135 beside the
/// reference to the list's overflow.
pub fn fits(layout: &runs::Layout) -> bool {
    let overflow = layout.list.count as usize;
    let inline = layout.files.len().checked_sub(overflow);
    let most = if layout.list.root.is_some() {
        LISTED_FILES
    } else {
        SLOT_FILES
    };
    inline.is_some_and(|n| n <= most) && layout.list.root.is_some() == (overflow > 0)
}

/// A run file's entry in the layout.
const RUN_ENTRY: usize = 28;
/// The most run files a slot names: what fits a head between its list and the checksum,
/// 136. A head's fields take 184 bytes, so 0 bytes are left after the 136th entry.
pub const SLOT_FILES: usize = (UNIT - 4 - HEAD - 100) / RUN_ENTRY;
/// The reference to the list's overflow: its root's file, offset and checksum, and the
/// count of entries beneath it.
const LIST_REF: usize = 20;
/// The most a slot names beside that reference, 135.
pub const LISTED_FILES: usize = (UNIT - 4 - HEAD - 100 - LIST_REF) / RUN_ENTRY;

/// Where a slot's layout ends: its inline entries, and the overflow's reference where the
/// bytes after them name one (all zero where none). `None` where they do not fit.
fn layout_end(b: &[u8], base: usize) -> Option<(usize, Option<(parts::table::Ref, u32)>)> {
    let count = u32_at(b, base + 96)? as usize;
    let at = base + 100 + RUN_ENTRY * count.min(SLOT_FILES);
    if count > SLOT_FILES {
        return None;
    }
    let zero = b
        .get(at..(at + LIST_REF).min(UNIT - 4))?
        .iter()
        .all(|&x| x == 0);
    if zero {
        return Some((at, None));
    }
    let root = parts::table::Ref {
        file: u32_at(b, at)?,
        offset: u64_at(b, at + 4)?,
        checksum: u32_at(b, at + 12)?,
    };
    let listed = u32_at(b, at + 16)?;
    let named = count <= LISTED_FILES && root.file != 0 && listed > 0;
    named.then_some((at + LIST_REF, Some((root, listed))))
}

fn layout_at(b: &[u8], base: usize) -> Option<runs::Layout> {
    let count = u32_at(b, base + 96)? as usize;
    let (_, list) = layout_end(b, base)?;
    let mut layout = runs::Layout {
        store: u128::from_le_bytes(word(b, 16)?),
        commit: u64_at(b, 144)?,
        ..runs::Layout::default()
    };
    for at in (base..base + 96).step_by(16) {
        let file = u32_at(b, at)?;
        let root = parts::table::Ref {
            file,
            offset: u64_at(b, at + 4)?,
            checksum: u32_at(b, at + 12)?,
        };
        match (file, layout.tables.len() * 16 + base == at) {
            (0, _) if root.offset == 0 && root.checksum == 0 => {}
            (0, _) | (_, false) => return None,
            _ => layout.tables.push(root),
        }
    }
    for i in 0..count {
        let at = base + 100 + RUN_ENTRY * i;
        layout.files.push(runs::RunFile::stated(
            u32_at(b, at)?,
            u64_at(b, at + 4)?,
            u64_at(b, at + 12)?,
            u64_at(b, at + 20)?,
        ));
    }
    if let Some((root, count)) = list {
        layout.list = runs::list::Tree {
            root: Some(root),
            count,
            levels: Vec::new(),
        };
    }
    Some(layout)
}

/// The layout a root names, where its count of run files fits the slot: the files it lists
/// inline, and the reference to the overflow, whose pages `runs::list::read` reads.
pub fn read_layout(b: &[u8]) -> Option<runs::Layout> {
    layout_at(b, ROOT)
}

pub fn read_slot(b: &[u8], head: bool) -> Option<Slot> {
    let base = if head { HEAD } else { ROOT };
    if b.len() != UNIT {
        return None;
    }
    let (used, _) = layout_end(b, base)?;
    if !valid(b, if head { 6 } else { 5 }, UNIT, used) {
        return None;
    }
    layout_at(b, base)?;
    let at = |i: usize, k: usize| 56 + 40 * i + k;
    let wire_flags = u32_at(b, 52)?;
    let allowed_flags = SELECTED | if head { SYNCED } else { 0 };
    let s = Slot {
        store: u128::from_le_bytes(word(b, 16)?),
        generation: u64_at(b, 32)?,
        epoch: u64_at(b, 40)?,
        next: u32_at(b, 48)?,
        flags: wire_flags & SELECTED,
        logs: [u32_at(b, at(0, 0))?, u32_at(b, at(1, 0))?],
        files: [u32_at(b, at(0, 4))?, u32_at(b, at(1, 4))?],
        ids: [u64_at(b, at(0, 8))?, u64_at(b, at(1, 8))?],
        frames: [u64_at(b, at(0, 16))?, u64_at(b, at(1, 16))?],
        firsts: [u64_at(b, at(0, 24))?, u64_at(b, at(1, 24))?],
        epochs: [u64_at(b, at(0, 32))?, u64_at(b, at(1, 32))?],
        end: u64_at(b, 136)?,
        commit: u64_at(b, 144)?,
        root: if head { u64_at(b, 152)? } else { 0 },
        ends: if head {
            [u64_at(b, 160)?, u64_at(b, 168)?]
        } else {
            [0; 2]
        },
        durable: if head { u64_at(b, 176)? } else { 0 },
        synced: wire_flags & SYNCED != 0,
    };
    let named = |i: usize| {
        if s.logs[i] == 0 {
            return (s.files[i], s.ids[i], s.frames[i], s.firsts[i], s.epochs[i])
                == (0, 0, 0, 0, 0);
        }
        s.files[i] != 0
            && s.ids[i] != 0
            && s.firsts[i] != 0
            && (UNIT as u64..=12 << 20).contains(&s.frames[i])
            && s.frames[i].is_multiple_of(UNIT as u64)
    };
    let frozen = s.logs[0] != 0;
    let apart = frozen && s.files[0] != s.files[1];
    let end = if apart {
        s.end > s.frames[0] && s.end <= 12 << 20 && s.end.is_multiple_of(UNIT as u64)
    } else {
        s.end == 0 && (!frozen || (s.ids[0] == s.ids[1] && s.frames[0] < s.frames[1]))
    };
    let head_shape = !head
        || (s.root != 0
            && s.durable < s.generation
            && (!frozen || apart || s.ends[0] == s.ends[1]));
    let most = s.logs[0].max(s.logs[1]).max(s.files[0]).max(s.files[1]);
    (s.generation > 0
        && s.next > most
        && s.logs[1] != 0
        && named(0)
        && named(1)
        && end
        && (s.logs[0] == 0 || s.logs[0] < s.logs[1])
        && head_shape
        && wire_flags & !allowed_flags == 0)
        .then_some(s)
}

/// A valid root. The reader states the same test again.
pub fn read_root(b: &[u8]) -> Option<Slot> {
    read_slot(b, false)
}

/// A head this store's writer and readers take: of this store, below the largest
/// generation (LLP 1172.026.004.002.001 §6). Any other head is ignored.
pub fn read_head(b: &[u8], store: u128) -> Option<Slot> {
    read_slot(b, true).filter(|h| h.store == store && h.generation != u64::MAX && h.root > 0)
}

/// What the slots file holds: the selected root and its layout, the newer valid head and
/// its slot, and the anchor's slot (§1, §6). Refusals are the ones both decoders give.
pub struct Slots {
    pub root: Slot,
    pub layout: runs::Layout,
    pub roots: [Option<Slot>; 3],
    pub heads: [Option<Slot>; SLOTS - HEADS],
    pub view: HeadView,
    pub anchor: usize,
}

/// The durable slot and, while an open has work to do, the newest and oldest class slots.
pub struct HeadView {
    pub durable: Option<usize>,
    pub class: Option<(usize, usize)>,
}

fn head_view(heads: &[Option<Slot>; SLOTS - HEADS]) -> Result<HeadView, Refusal> {
    let entries = || {
        heads
            .iter()
            .enumerate()
            .filter_map(|(i, h)| Some((i, (*h)?)))
    };
    let mut view = HeadView {
        durable: None,
        class: None,
    };
    let Some((newest, head)) = entries().max_by_key(|(_, h)| h.generation) else {
        return Ok(view);
    };
    view.durable = entries()
        .find(|(_, h)| h.generation == head.durable)
        .map(|(i, _)| i);
    if !head.synced {
        if head.durable != 0 && view.durable.is_none() {
            return Err(damage("a native head names a missing durable head"));
        }
    } else if view.durable.is_none() {
        view.durable = Some(newest);
    } else {
        let mut oldest = newest;
        for (i, member) in entries().filter(|(_, h)| h.synced && h.durable == head.durable) {
            if (member.root, member.ends) != (head.root, head.ends) {
                return Err(damage("a native head class has unequal ends"));
            }
            if member.generation < heads[oldest].unwrap().generation {
                oldest = i;
            }
        }
        view.class = Some((newest, oldest));
    }
    Ok(view)
}

/// The old three-head layout has the same header version.
pub fn slots_length(length: u64) -> Result<(), Refusal> {
    if length == ((SLOTS - 1) * UNIT) as u64 {
        return Err(Refusal::UnsupportedFormat {
            version: VERSION.into(),
        });
    }
    if length != (SLOTS * UNIT) as u64 {
        return Err(damage("invalid slots file length"));
    }
    Ok(())
}

/// The layout carried by a head used to restate its ends.
pub fn head_layout(b: &[u8]) -> Option<runs::Layout> {
    layout_at(b, HEAD)
}

/// What a reading of the slots takes from its heads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heads {
    Sound,
    /// Takes the newer of two heads of one generation instead of refusing them.
    #[cfg(any(test, feature = "observe"))]
    Twins,
    /// Reads the first head slot alone.
    #[cfg(any(test, feature = "observe"))]
    FirstSlot,
    /// Takes the newest valid root under a head that names a root above it.
    #[cfg(any(test, feature = "observe"))]
    Above,
}

/// A slots file whose units' headers hold only under `VERSION`: one of another version is
/// refused as a format this build does not read, with no conversion and no reader of
/// version 2 (LLP 1172.026.004.002.003 §15). An open asks this before it writes anything.
pub fn slots_version(b: &[u8]) -> Result<(), Refusal> {
    let other = b.chunks(UNIT).filter_map(header_version);
    match other.into_iter().find(|&v| v != u16::from(VERSION)) {
        Some(v) => Err(Refusal::UnsupportedFormat { version: v.into() }),
        None => Ok(()),
    }
}

fn counter_advances(stuck: bool, counter: &str) -> Result<(), Refusal> {
    if stuck {
        return Err(damage(&format!("the {counter} cannot advance")));
    }
    Ok(())
}

/// An epoch recorded in a native root must have a successor (LLP 1172.026.004.002.001 §6).
pub fn validate_epoch(epoch: u64) -> Result<(), Refusal> {
    counter_advances(epoch == u64::MAX, "epoch")
}

pub fn read_slots(b: &[u8], store: u128) -> Result<Slots, Refusal> {
    read_slots_by(b, store, Heads::Sound)
}

pub fn read_slots_by(b: &[u8], store: u128, rule: Heads) -> Result<Slots, Refusal> {
    slots_length(b.len() as u64)?;
    let unit = |i: usize| &b[i * UNIT..(i + 1) * UNIT];
    let roots: [Option<Slot>; 3] = std::array::from_fn(|i| read_root(unit(i)));
    #[cfg(any(test, feature = "observe"))]
    let (twins, first, above) = (
        rule == Heads::Twins,
        rule == Heads::FirstSlot,
        rule == Heads::Above,
    );
    #[cfg(not(any(test, feature = "observe")))]
    let (twins, first, above) = (false, false, rule != Heads::Sound);
    let heads: [Option<Slot>; SLOTS - HEADS] =
        std::array::from_fn(|i| read_head(unit(HEADS + i), store).filter(|_| !(first && i != 0)));
    let newest = (0..3)
        .filter_map(|i| Some((roots[i]?, i)))
        .max_by_key(|r| r.0.generation)
        .ok_or_else(|| damage("no valid native root slot"))?;
    let alike = |a: &[Option<Slot>]| {
        a.iter().flatten().enumerate().any(|(i, x)| {
            a.iter()
                .flatten()
                .skip(i + 1)
                .any(|y| y.generation == x.generation)
        })
    };
    if roots.iter().flatten().any(|r| r.store != store) || alike(&roots) {
        return Err(damage("root does not identify the selected store"));
    }
    if alike(&heads) && !twins {
        return Err(damage("two native heads have one generation"));
    }
    let head = heads.iter().flatten().max_by_key(|h| h.generation);
    if head.is_some_and(|h| h.root > newest.0.generation) && !above {
        return Err(damage(
            "a head names a root above every valid root slot: the root slot was damaged",
        ));
    }
    // A counter that cannot advance is damage (§6, Counters).
    let root = newest.0;
    counter_advances(root.generation == u64::MAX, "root generation")?;
    validate_epoch(root.epoch)?;
    counter_advances(root.commit == u64::MAX, "last commit")?;
    counter_advances(root.next == u32::MAX, "next file number")?;
    let anchor = (0..3)
        .filter(|&i| {
            roots[i].is_some_and(|r| heads.iter().flatten().any(|h| h.root == r.generation))
        })
        .max_by_key(|&i| roots[i].map(|r| r.generation))
        .unwrap_or(newest.1);
    Ok(Slots {
        root: newest.0,
        layout: read_layout(unit(newest.1)).ok_or_else(|| damage("invalid layout"))?,
        roots,
        view: head_view(&heads)?,
        heads,
        anchor,
    })
}

/// A run file's header, in its first unit: format 2's header of a run, its kind at byte 16
/// (1 for a value file, 0 for parts), the store identity at bytes 36 to 52 and the file's
/// own at 52 to 60, where a log's first unit holds them, and a CRC-32 of the 60 bytes
/// before it (LLP 1172.026.004.002.001 §5, LLP 1172.026.004.002.002 §2.3). Appends begin
/// at the second unit.
pub const RUN_HEADER: usize = 64;

/// A run file's header, written and synced before the file is named.
pub fn run_header(store: u128, id: u64, values: bool) -> Vec<u8> {
    let mut two = header(3);
    two[11] = 12;
    let sum = checksum(&[&two[..12]]);
    two[12..16].copy_from_slice(&sum.to_le_bytes());
    two.push(u8::from(values));
    two.resize(36, 0);
    two.extend(store.to_le_bytes());
    two.extend(id.to_le_bytes());
    let sum = crc32(&[&two]);
    two.extend(sum.to_le_bytes());
    two
}

/// Checks a run file's header against what names it: its sum, its kind, and the store's
/// and the file's identities compared directly, so a run file of another store, another
/// file of this store at the same number, or a file of the other kind is never read as
/// this one's.
pub fn run_file(b: &[u8], store: u128, id: u64, values: bool) -> Result<(), Refusal> {
    let h = b
        .get(..RUN_HEADER)
        .ok_or_else(|| damage("run file header is cut short"))?;
    if version_kind(h, 2) != Ok(3)
        || h[16] > 1
        || h[17..36].iter().any(|&x| x != 0)
        || u32_at(h, 60) != Some(crc32(&[&h[..60]]))
    {
        return Err(damage("invalid native run file header"));
    }
    if h[36..52] != store.to_le_bytes() || h[52..60] != id.to_le_bytes() {
        return Err(damage("run file is not the one the root names"));
    }
    if h[16] != u8::from(values) {
        return Err(damage(
            "run file's header and root entry differ on its kind",
        ));
    }
    Ok(())
}

/// The engine's manifest slot, in format 1's bytes, naming `logs` and `first` in place of
/// its own: the root names the logs a publication of runs left (LLP 1172.026.004.002.000
/// §2.6). `None` where the slot lists a run of format 1. The host keeps the engine's slots
/// in memory and writes no manifest file (LLP 1172.026.004.002.003 §4).
pub fn manifest_logs(b: &[u8], logs: [u32; 2], first: u64) -> Option<Vec<u8>> {
    manifest_with(b, logs, first, u64_at(b, 24)?, u32_at(b, 32)?)
}

/// As `manifest_logs`, stating also the epoch and the next file number.
pub fn manifest_with(
    b: &[u8],
    logs: [u32; 2],
    first: u64,
    epoch: u64,
    next: u32,
) -> Option<Vec<u8>> {
    use super::manifest::MAX_BYTES;
    if b.len() != MAX_BYTES || u32_at(b, 36) != Some(0) {
        return None;
    }
    let mut out = b[..40].to_vec();
    out[24..32].copy_from_slice(&epoch.to_le_bytes());
    out[32..36].copy_from_slice(&next.to_le_bytes());
    let named: Vec<u32> = logs.into_iter().filter(|&n| n != 0).collect();
    out.extend((named.len() as u32).to_le_bytes());
    for n in named {
        out.extend(n.to_le_bytes());
    }
    out.extend(first.to_le_bytes());
    out.extend(checksum(&[&out]).to_le_bytes());
    out.resize(MAX_BYTES, 0);
    Some(out)
}

/// What an open shows the engine from the root: a slot of the root's generation, the
/// open's epoch, the root's next file number and logs, no run and first commit 1.
pub fn manifest_shown(generation: u64, epoch: u64, next: u32, logs: [u32; 2]) -> Option<Vec<u8>> {
    let mut b = header(1);
    change_header(&mut b, 2, 1).ok()?;
    b.resize(super::manifest::MAX_BYTES, 0);
    b[16..24].copy_from_slice(&generation.to_le_bytes());
    manifest_with(&b, logs, 1, epoch, next)
}

/// The engine's manifest slot, in format 1's field order and limits: its generation, the
/// runs of format 1 it lists, its logs (frozen, live), its first commit and its next file
/// number.
pub fn manifest_files(b: &[u8]) -> Result<(u64, Vec<u32>, [u32; 2], u64, u32), Refusal> {
    use super::manifest::{MAX_BYTES, MAX_RUNS};
    let bad = || damage("invalid manifest slot");
    if b.len() != MAX_BYTES || version_kind(b, 1)? != 1 {
        return Err(bad());
    }
    let count = u32_at(b, 36).ok_or_else(bad)? as usize;
    if count > MAX_RUNS {
        return Err(bad());
    }
    let at = 40 + count * 16;
    let n = u32_at(b, at).ok_or_else(bad)? as usize;
    if n > 2 {
        return Err(bad());
    }
    let end = at + 4 + n * 4 + 8;
    if u32_at(b, end) != Some(checksum(&[&b[..end]])) || b[end + 4..].iter().any(|&x| x != 0) {
        return Err(bad());
    }
    let runs = (0..count)
        .map(|i| u32_at(b, 40 + i * 16).unwrap())
        .collect();
    let mut logs = [0; 2];
    for i in 0..n {
        logs[2 - n + i] = u32_at(b, at + 4 + i * 4).unwrap();
    }
    Ok((
        u64_at(b, 16).unwrap(),
        runs,
        logs,
        u64_at(b, end - 8).unwrap(),
        u32_at(b, 32).unwrap(),
    ))
}

pub fn validate_options<H: super::Host>(options: &super::Options) -> Result<(), Refusal> {
    super::WebDirectory::<H>::admit(
        options,
        #[cfg(test)]
        super::checks::Defect::None,
    )
}

#[cfg(all(test, unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
mod crc_tests;
#[cfg(test)]
mod heads_tests;

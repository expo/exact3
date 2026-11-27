//! Native partition records (LLP 1172.026.004.002 §2).
use super::format::{checksum, damage, u32_at, u64_at, word};
use exact_store_api::Refusal;

mod group;
pub mod parts;
pub mod runs;
pub use group::{log_first, log_view, replay, replay_by, Chain, Group, Ids, Replay, FRAME};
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

fn header(kind: u8) -> Vec<u8> {
    let mut b = b"ExBS\r\n\x1a\0".to_vec();
    b.extend([2, 0, kind, 0]);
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
pub fn crc32(parts: &[&[u8]]) -> u32 {
    !parts
        .iter()
        .flat_map(|p| p.iter())
        .fold(!0, |c, &b| CRC32[usize::from(c as u8 ^ b)] ^ (c >> 8))
}

fn finish(mut b: Vec<u8>, size: usize) -> Vec<u8> {
    b.resize(size - 4, 0);
    b.extend(crc32(&[&b]).to_le_bytes());
    b
}

fn valid(b: &[u8], kind: u8, size: usize, used: usize) -> bool {
    b.len() == size
        && version_kind(b, 2) == Ok(kind)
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

/// A root, or with `root` set a head written under the root of that generation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Slot {
    pub store: u128,
    pub generation: u64,
    pub epoch: u64,
    pub manifest: u32,
    pub flags: u32,
    pub manifest_id: u64,
    pub logs: [u32; 2],
    pub ids: [u64; 2],
    pub commit: u64,
    pub root: u64,
    pub ends: [u64; 2],
}
/// The root's flag that its store's selector is durable (LLP 1172.026.004.002.001 §5).
pub const SELECTED: u32 = 1;
pub const SLOTS: usize = 5;
const ROOT: usize = 96;
const HEAD: usize = 120;

impl Slot {
    /// A log's name within its incarnation: its file number.
    pub fn log_name(&self, i: usize) -> String {
        format!("l{}", self.logs[i])
    }
}

pub fn slot_bytes(s: Slot, head: bool) -> Vec<u8> {
    layout_slot_bytes(s, head, &runs::Layout::default())
}

/// A root's 96 bytes, then the part layout (LLP 1172.026.004.002.000 §2.6): six table
/// roots of 16 bytes (file, offset, checksum; file 0 for none), the count of run files,
/// and each run file's number, identity, published end and referenced bytes, 28 bytes. A
/// head puts the root's generation and the logs' synced ends before the same layout.
pub fn layout_slot_bytes(s: Slot, head: bool, layout: &runs::Layout) -> Vec<u8> {
    let mut b = header(if head { 6 } else { 5 });
    b.extend(s.store.to_le_bytes());
    b.extend(s.generation.to_le_bytes());
    b.extend(s.epoch.to_le_bytes());
    b.extend(s.manifest.to_le_bytes());
    b.extend(s.flags.to_le_bytes());
    b.extend(s.manifest_id.to_le_bytes());
    b.extend(s.logs[0].to_le_bytes());
    b.extend(s.logs[1].to_le_bytes());
    for n in s.ids.into_iter().chain([s.commit]) {
        b.extend(n.to_le_bytes());
    }
    if head {
        for n in [s.root, s.ends[0], s.ends[1]] {
            b.extend(n.to_le_bytes());
        }
    }
    for at in 0..6 {
        let root = layout.tables.get(at).copied();
        b.extend(root.map_or(0, |r| r.file).to_le_bytes());
        b.extend(root.map_or(0, |r| r.offset).to_le_bytes());
        b.extend(root.map_or(0, |r| r.checksum).to_le_bytes());
    }
    b.extend((layout.files.len() as u32).to_le_bytes());
    for f in &layout.files {
        b.extend(f.number.to_le_bytes());
        b.extend(f.id.to_le_bytes());
        b.extend(f.end.to_le_bytes());
        b.extend(f.referenced.to_le_bytes());
    }
    finish(b, UNIT)
}

/// A run file's entry in the layout.
const RUN_ENTRY: usize = 28;
/// The most run files a slot names: what fits a head between its list and the checksum,
/// 138.
pub const SLOT_FILES: usize = (UNIT - 4 - HEAD - 100) / RUN_ENTRY;

fn layout_at(b: &[u8], base: usize) -> Option<runs::Layout> {
    let count = u32_at(b, base + 96)? as usize;
    if count > SLOT_FILES {
        return None;
    }
    let mut layout = runs::Layout {
        store: u128::from_le_bytes(word(b, 16)?),
        commit: u64_at(b, 88)?,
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
        layout.files.push(runs::RunFile {
            number: u32_at(b, at)?,
            id: u64_at(b, at + 4)?,
            end: u64_at(b, at + 12)?,
            referenced: u64_at(b, at + 20)?,
        });
    }
    Some(layout)
}

/// The layout a root names, where its count of run files fits the slot.
pub fn read_layout(b: &[u8]) -> Option<runs::Layout> {
    layout_at(b, ROOT)
}

pub fn read_slot(b: &[u8], head: bool) -> Option<Slot> {
    let base = if head { HEAD } else { ROOT };
    let count = u32_at(b, base + 96)? as usize;
    let used = base + 100 + RUN_ENTRY * count.min(SLOT_FILES);
    if b.len() != UNIT || !valid(b, if head { 6 } else { 5 }, UNIT, used) {
        return None;
    }
    layout_at(b, base)?;
    let s = Slot {
        store: u128::from_le_bytes(word(b, 16)?),
        generation: u64_at(b, 32)?,
        epoch: u64_at(b, 40)?,
        manifest: u32_at(b, 48)?,
        flags: u32_at(b, 52)?,
        manifest_id: u64_at(b, 56)?,
        logs: [u32_at(b, 64)?, u32_at(b, 68)?],
        ids: [u64_at(b, 72)?, u64_at(b, 80)?],
        commit: u64_at(b, 88)?,
        root: if head { u64_at(b, 96)? } else { 0 },
        ends: if head {
            [u64_at(b, 104)?, u64_at(b, 112)?]
        } else {
            [0; 2]
        },
    };
    let named = |i: usize| (s.logs[i] == 0) == (s.ids[i] == 0);
    let flags = s.flags & !SELECTED == 0;
    (s.generation > 0
        && s.manifest > 0
        && s.manifest_id != 0
        && s.logs[1] != 0
        && named(0)
        && named(1)
        && flags)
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
    pub heads: [Option<Slot>; 2],
    pub anchor: usize,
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

pub fn read_slots(b: &[u8], store: u128) -> Result<Slots, Refusal> {
    read_slots_by(b, store, Heads::Sound)
}

pub fn read_slots_by(b: &[u8], store: u128, rule: Heads) -> Result<Slots, Refusal> {
    if b.len() != SLOTS * UNIT {
        return Err(damage("invalid slots file length"));
    }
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
    let heads: [Option<Slot>; 2] =
        std::array::from_fn(|i| read_head(unit(3 + i), store).filter(|_| !(first && i == 1)));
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
    if newest.0.generation == u64::MAX {
        return Err(damage("the root generation cannot advance"));
    }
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
        heads,
        anchor,
    })
}

/// A manifest file: the engine's slot, the store identity, the file's own and a CRC-32
/// of all of it (LLP 1172.026.004.002.001 §5).
pub const MANIFEST_FILE: usize = super::manifest::MAX_BYTES + 28;

pub fn manifest_file(slot: &[u8], store: u128, id: u64) -> Vec<u8> {
    let mut b = slot.to_vec();
    b.extend(store.to_le_bytes());
    b.extend(id.to_le_bytes());
    let sum = crc32(&[&b]);
    b.extend(sum.to_le_bytes());
    b
}

/// The engine's slot in a manifest file of this store whose own identity is `id`.
pub fn manifest_slot(b: &[u8], store: u128, id: u64) -> Result<Vec<u8>, Refusal> {
    let slot = super::manifest::MAX_BYTES;
    if b.len() != MANIFEST_FILE
        || u32_at(b, MANIFEST_FILE - 4) != Some(crc32(&[&b[..MANIFEST_FILE - 4]]))
        || b[slot..slot + 16] != store.to_le_bytes()
        || b[slot + 16..slot + 24] != id.to_le_bytes()
    {
        return Err(damage("invalid native manifest file"));
    }
    Ok(b[..slot].to_vec())
}

/// A run file's header, in its first unit: format 2's header of a run, the store identity
/// at bytes 36 to 52 and the file's own at 52 to 60, where a log's first unit holds them,
/// and a CRC-32 of the 60 bytes before it (LLP 1172.026.004.002.001 §5). Appends begin at
/// the second unit.
pub const RUN_HEADER: usize = 64;

/// A run file's header, written and synced before the file is named.
pub fn run_header(store: u128, id: u64) -> Vec<u8> {
    let mut two = header(3);
    two[11] = 12;
    let sum = checksum(&[&two[..12]]);
    two[12..16].copy_from_slice(&sum.to_le_bytes());
    two.resize(36, 0);
    two.extend(store.to_le_bytes());
    two.extend(id.to_le_bytes());
    let sum = crc32(&[&two]);
    two.extend(sum.to_le_bytes());
    two
}

/// Checks a run file's header against what names it: its sum, and the store's and the
/// file's identities compared directly, so a run file of another store, or another file of
/// this store at the same number, is never read as this one's.
pub fn run_file(b: &[u8], store: u128, id: u64) -> Result<(), Refusal> {
    let h = b
        .get(..RUN_HEADER)
        .ok_or_else(|| damage("run file header is cut short"))?;
    if version_kind(h, 2) != Ok(3)
        || h[16..36].iter().any(|&x| x != 0)
        || u32_at(h, 60) != Some(crc32(&[&h[..60]]))
    {
        return Err(damage("invalid native run file header"));
    }
    if h[36..52] != store.to_le_bytes() || h[52..60] != id.to_le_bytes() {
        return Err(damage("run file is not the one the root names"));
    }
    Ok(())
}

/// A format 2 manifest's bytes naming `logs` and `first` in place of its own: the root
/// that names the manifest names the logs a publication of runs left (LLP
/// 1172.026.004.002.000 §2.6). `None` where the manifest lists a run of format 1.
pub fn manifest_logs(b: &[u8], logs: [u32; 2], first: u64) -> Option<Vec<u8>> {
    manifest_with(b, logs, first, u64_at(b, 24)?, u32_at(b, 32)?)
}

/// As `manifest_logs`, stating also the epoch and the next file number: what an open shows
/// the engine, and what a recovery's manifest records (LLP 1172.026.004.002.001 §3).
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
    change_header(&mut out, 2, 1).ok()?;
    let named: Vec<u32> = logs.into_iter().filter(|&n| n != 0).collect();
    out.extend((named.len() as u32).to_le_bytes());
    for n in named {
        out.extend(n.to_le_bytes());
    }
    out.extend(first.to_le_bytes());
    out.extend(checksum(&[&out]).to_le_bytes());
    out.resize(MAX_BYTES, 0);
    change_header(&mut out, 1, 2).ok()?;
    Some(out)
}

/// The manifest payload keeps the format 1 field order and limits.
pub fn manifest_files(b: &[u8]) -> Result<(u64, Vec<u32>, [u32; 2], u64), Refusal> {
    use super::manifest::{MAX_BYTES, MAX_RUNS};
    let bad = || damage("invalid native manifest");
    if b.len() != MAX_BYTES || version_kind(b, 2)? != 1 {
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
    ))
}

pub fn validate_options<H: super::Host>(options: &super::Options) -> Result<(), Refusal> {
    super::WebDirectory::<H>::admit(
        options,
        #[cfg(test)]
        super::checks::Defect::None,
    )
}

#[cfg(test)]
mod heads_tests;

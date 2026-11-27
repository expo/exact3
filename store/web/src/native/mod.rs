//! Native partition records (LLP 1172.026.004.002 §2).
use super::format::{checksum, damage, u32_at, u64_at, word};
use exact_store_api::Refusal;

mod group;
pub mod parts;
pub mod runs;
pub use group::{identity, replay, Group, Identity, Replay, IDENTITY};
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
    (b.get(..8) == Some(b"ExBS\r\n\x1a\0") && u32_at(b, 12) == Some(checksum(&[&b[..12]])))
        .then(|| u16::from_le_bytes([b[8], b[9]]))
}

fn header(kind: u8) -> Vec<u8> {
    let mut b = b"ExBS\r\n\x1a\0".to_vec();
    b.extend([2, 0, kind, 0]);
    b.extend(checksum(&[&b]).to_le_bytes());
    b
}

fn finish(mut b: Vec<u8>, size: usize) -> Vec<u8> {
    b.resize(size - 4, 0);
    b.extend(checksum(&[&b]).to_le_bytes());
    b
}

fn valid(b: &[u8], kind: u8, size: usize, used: usize) -> bool {
    b.len() == size
        && version_kind(b, 2) == Ok(kind)
        && b[used..size - 4].iter().all(|&x| x == 0)
        && u32_at(b, size - 4) == Some(checksum(&[&b[..size - 4]]))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selector {
    pub partition: u128,
    pub incarnation: u128,
    pub epoch: u64,
}

pub fn selector_bytes(s: Selector) -> Vec<u8> {
    let mut b = header(4);
    b.extend(s.partition.to_le_bytes());
    b.extend(s.incarnation.to_le_bytes());
    b.extend(s.epoch.to_le_bytes());
    // Backend 2 selects the native files. The incarnation's 32 hex digits name the directory.
    b.extend(2u32.to_le_bytes());
    finish(b, 64)
}
pub fn read_selector(b: &[u8]) -> Result<Selector, Refusal> {
    if !valid(b, 4, 64, 60) || u32_at(b, 56) != Some(2) {
        return Err(damage("invalid partition selector"));
    }
    Ok(Selector {
        partition: u128::from_le_bytes(word(b, 16).unwrap()),
        incarnation: u128::from_le_bytes(word(b, 32).unwrap()),
        epoch: u64_at(b, 48).unwrap(),
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Slot {
    pub incarnation: u128,
    pub generation: u64,
    pub manifest: u64,
    pub logs: [u32; 2],
    pub versions: [u64; 2],
    pub ends: [u64; 2],
    pub commit: u64,
}

pub fn slot_bytes(s: Slot, head: bool) -> Vec<u8> {
    layout_slot_bytes(s, head, &runs::Layout::default())
}

/// A slot that also names the part layout (LLP 1172.026.004.002.000 §2.6): from byte 96,
/// six table roots of 16 bytes (file, offset, checksum; file 0 for none), at 192 the count
/// of run files, and from 196 each run file's number, published end and referenced bytes.
pub fn layout_slot_bytes(s: Slot, head: bool, layout: &runs::Layout) -> Vec<u8> {
    let mut b = header(if head { 6 } else { 5 });
    b.extend(s.incarnation.to_le_bytes());
    b.extend(s.generation.to_le_bytes());
    b.extend(s.manifest.to_le_bytes());
    for n in s.logs {
        b.extend(n.to_le_bytes());
    }
    for n in s.versions.into_iter().chain(s.ends).chain([s.commit]) {
        b.extend(n.to_le_bytes());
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
        b.extend(f.end.to_le_bytes());
        b.extend(f.referenced.to_le_bytes());
    }
    finish(b, UNIT)
}

/// The most run files a slot names: what fits between byte 196 and the checksum.
pub const SLOT_FILES: usize = (UNIT - 4 - 196) / 20;

/// The layout a slot names, where its count of run files fits the slot.
pub fn read_layout(b: &[u8]) -> Option<runs::Layout> {
    let count = u32_at(b, 192)? as usize;
    if count > SLOT_FILES {
        return None;
    }
    let mut layout = runs::Layout {
        commit: u64_at(b, 88)?,
        ..runs::Layout::default()
    };
    for at in (96..192).step_by(16) {
        let file = u32_at(b, at)?;
        let root = parts::table::Ref {
            file,
            offset: u64_at(b, at + 4)?,
            checksum: u32_at(b, at + 12)?,
        };
        match (file, layout.tables.len() * 16 + 96 == at) {
            (0, _) if root.offset == 0 && root.checksum == 0 => {}
            (0, _) | (_, false) => return None,
            _ => layout.tables.push(root),
        }
    }
    for i in 0..count {
        let at = 196 + 20 * i;
        layout.files.push(runs::RunFile {
            number: u32_at(b, at)?,
            end: u64_at(b, at + 4)?,
            referenced: u64_at(b, at + 12)?,
        });
    }
    Some(layout)
}

fn slot_used(b: &[u8]) -> usize {
    u32_at(b, 192).map_or(UNIT, |n| 196 + 20 * (n as usize).min(SLOT_FILES))
}
pub fn read_slot(b: &[u8], head: bool) -> Option<Slot> {
    if b.len() != UNIT || !valid(b, if head { 6 } else { 5 }, UNIT, slot_used(b)) {
        return None;
    }
    read_layout(b)?;
    let s = Slot {
        incarnation: u128::from_le_bytes(word(b, 16)?),
        generation: u64_at(b, 32)?,
        manifest: u64_at(b, 40)?,
        logs: [u32_at(b, 48)?, u32_at(b, 52)?],
        versions: [u64_at(b, 56)?, u64_at(b, 64)?],
        ends: [u64_at(b, 72)?, u64_at(b, 80)?],
        commit: u64_at(b, 88)?,
    };
    (s.generation > 0 && s.manifest > 0).then_some(s)
}

/// A root in slot `i`: its generation's parity names the slot, it names a manifest and a
/// live log, and a version exactly where it names a log. The reader states this again.
pub fn read_root(b: &[u8], i: u64) -> Option<Slot> {
    read_slot(b, false).filter(|s| {
        (s.generation - 1) % 2 == i
            && s.logs[1] != 0
            && (0..2).all(|j| (s.logs[j] == 0) == (s.versions[j] == 0))
    })
}

/// A run file's first unit: format 2's header of a run, written and synced before the file
/// is named, and format 1's, which a read of its first bytes answers.
pub fn run_headers() -> (Vec<u8>, [u8; 16]) {
    let mut one = [0; 16];
    one.copy_from_slice(&super::format::header(3));
    let mut two = header(3);
    two[11] = 12;
    let sum = checksum(&[&two[..12]]);
    two[12..16].copy_from_slice(&sum.to_le_bytes());
    (two, one)
}

/// A format 2 manifest's bytes naming `logs` and `first` in place of its own: the root
/// that names the manifest names the logs a publication of runs left (LLP
/// 1172.026.004.002.000 §2.6). `None` where the manifest lists a run of format 1.
pub fn manifest_logs(b: &[u8], logs: [u32; 2], first: u64) -> Option<Vec<u8>> {
    use super::manifest::MAX_BYTES;
    if b.len() != MAX_BYTES || u32_at(b, 36) != Some(0) {
        return None;
    }
    let mut out = b[..40].to_vec();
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

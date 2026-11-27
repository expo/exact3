use exact_store_api::{validate_key, Refusal};

pub(crate) use exact_store_api::ENTRY_HEADER_BYTES as ENTRY_HEADER;
use exact_store_files::Refusal as FileRefusal;

pub(crate) const UNIT: u64 = 4096;
const MAGIC: &[u8] = b"ExBS\r\n\x1a\0";

pub(crate) fn damage(reason: &str) -> Refusal {
    Refusal::CannotRecover(reason.into())
}

pub(crate) fn file_error(error: FileRefusal) -> Refusal {
    match error {
        FileRefusal::NotFound | FileRefusal::ShortRead => damage("required file bytes are missing"),
        FileRefusal::NoSpace => Refusal::Full,
        FileRefusal::Host(reason) => Refusal::HostFailure(reason),
    }
}

pub(crate) fn word<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..)?.get(..N)?.try_into().ok()
}

pub(crate) fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    word(bytes, at).map(u32::from_le_bytes)
}

pub(crate) fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    word(bytes, at).map(u64::from_le_bytes)
}

const fn crc_table() -> [u32; 256] {
    let mut table = [0; 256];
    let mut index = 0;
    while index < table.len() {
        let mut crc = index as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = (crc >> 1) ^ (0x82f63b78 & 0u32.wrapping_sub(crc & 1));
            bit += 1;
        }
        table[index] = crc;
        index += 1;
    }
    table
}

const TABLE: [u32; 256] = crc_table();

fn crc_byte(crc: u32, byte: u8) -> u32 {
    (crc >> 8) ^ TABLE[(crc as u8 ^ byte) as usize]
}

/// Sixteen tables that take a checksum sixteen bytes a step. A replay builds them from
/// the one table at its first record and a job when it begins, so they cost a store that
/// ships no byte, and an open whose log holds no record no time.
pub(crate) enum Wide {
    Tables(Box<[[u32; 256]; 16]>),
    #[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
    Instructions(native::Instructions),
}

#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
mod native;

pub(crate) const WIDE_BYTES: usize = std::mem::size_of::<[[u32; 256]; 16]>();

impl Wide {
    pub(crate) fn new() -> Self {
        let mut tables = Box::new([TABLE; 16]);
        for table in 1..16 {
            for index in 0..256 {
                let prior = tables[table - 1][index];
                tables[table][index] = (prior >> 8) ^ TABLE[prior as u8 as usize];
            }
        }
        Self::Tables(tables)
    }

    pub(crate) fn for_reads() -> Self {
        #[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
        return native::for_reads();
        #[cfg(not(all(unix, any(target_arch = "aarch64", target_arch = "x86_64"))))]
        Self::new()
    }

    #[cfg(test)]
    pub(crate) fn corrupt(&mut self, table: usize, index: usize) {
        match self {
            Self::Tables(tables) => tables[table][index] ^= 1,
            #[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
            Self::Instructions(_) => unreachable!("no table in the processor"),
        }
    }

    pub(crate) fn update(&self, sum: &mut Checksum, bytes: &[u8]) {
        let tables = match self {
            Self::Tables(tables) => tables,
            #[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
            Self::Instructions(instructions) => {
                #[cfg(feature = "observe")]
                let _span = crate::observe::write::span(
                    crate::observe::write::Cause::Checksum,
                    work(2, bytes.len()),
                );
                sum.0 = instructions.update(sum.0, bytes);
                return;
            }
        };
        #[cfg(feature = "observe")]
        let span = crate::observe::write::span(
            crate::observe::write::Cause::Checksum,
            work(1, bytes.len() / 16 * 16),
        );
        let mut words = bytes.chunks_exact(16);
        for word in &mut words {
            let (low, high) = word.split_at(8);
            let low = u64::from_le_bytes(low.try_into().unwrap()) ^ sum.0 as u64;
            let high = u64::from_le_bytes(high.try_into().unwrap());
            let step = |crc, byte: usize| {
                crc ^ tables[15 - byte][(low >> (8 * byte)) as u8 as usize]
                    ^ tables[7 - byte][(high >> (8 * byte)) as u8 as usize]
            };
            sum.0 = (0..8).fold(0, step);
        }
        #[cfg(feature = "observe")]
        drop(span);
        sum.update(words.remainder());
    }
}

pub(crate) struct Checksum(u32);

impl Default for Checksum {
    fn default() -> Self {
        Self(u32::MAX)
    }
}

impl Checksum {
    pub(crate) fn update(&mut self, bytes: &[u8]) {
        #[cfg(feature = "observe")]
        let _span = scalar_span(bytes.len());
        for &byte in bytes {
            self.0 = crc_byte(self.0, byte);
        }
    }

    pub(crate) fn extend(&mut self, out: &mut Vec<u8>, bytes: &[u8]) {
        #[cfg(feature = "observe")]
        let _span =
            crate::observe::write::span(crate::observe::write::Cause::Checksum, bytes.len() as u64);
        out.extend(bytes.iter().map(|&byte| {
            self.0 = crc_byte(self.0, byte);
            byte
        }));
    }

    pub(crate) fn finish(&self) -> u32 {
        !self.0
    }
}

/// The checksum of a block or of a key for its filter: sixteen bytes a step where a job
/// has built the tables, and a byte a step otherwise.
#[cfg(not(all(unix, any(target_arch = "aarch64", target_arch = "x86_64"))))]
pub(crate) fn checksum_by(wide: Option<&Wide>, bytes: &[u8]) -> u32 {
    #[cfg(test)]
    crate::checks::summed(wide.is_some(), bytes.len());
    let mut sum = Checksum::default();
    match wide {
        Some(wide) => wide.update(&mut sum, bytes),
        None => sum.update(bytes),
    }
    sum.finish()
}
#[cfg(not(all(unix, any(target_arch = "aarch64", target_arch = "x86_64"))))]
pub(crate) fn checksum(parts: &[&[u8]]) -> u32 {
    let mut checksum = Checksum::default();
    for part in parts {
        checksum.update(part);
    }
    checksum.finish()
}

pub(crate) fn header(kind: u8) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    bytes.extend([1, 0, kind, if kind == 2 { 12 } else { 0 }]);
    bytes.extend(checksum(&[&bytes]).to_le_bytes());
    bytes
}

pub(crate) fn kind(bytes: &[u8]) -> Result<u8, Refusal> {
    if !MAGIC.starts_with(&bytes[..bytes.len().min(MAGIC.len())]) {
        return Err(Refusal::NotAByteStore);
    }
    let head = bytes
        .first_chunk::<12>()
        .ok_or_else(|| damage("incomplete file header"))?;
    if u32_at(bytes, 12) != Some(checksum(&[head])) {
        return Err(damage("file header checksum failed"));
    }
    // Under a checksum that holds, a kind or a byte 11 this build does not write is a
    // later build's, never a crash's: refused as format 1, and not read as damage.
    let version = u16::from_le_bytes([head[8], head[9]]) as u32;
    let unit = if head[10] == 2 { 12 } else { 0 };
    if version != 1 || !matches!(head[10], 1..=3) || head[11] != unit {
        return Err(Refusal::UnsupportedFormat { version });
    }
    Ok(head[10])
}

pub(crate) fn boundary(offset: u64) -> Result<u64, Refusal> {
    offset.checked_next_multiple_of(UNIT).ok_or(Refusal::Full)
}

pub(crate) fn decode_entry<'a>(bytes: &mut &'a [u8]) -> Option<(&'a [u8], Option<&'a [u8]>)> {
    let key_size = u16::from_le_bytes(word(bytes, 0)?) as usize;
    let value_size = u32_at(bytes, 2)?;
    let (key, rest) = bytes.get(ENTRY_HEADER..)?.split_at_checked(key_size)?;
    validate_key(key).ok()?;
    let (value, rest) = if value_size == u32::MAX {
        (None, rest)
    } else {
        let (value, rest) = rest.split_at_checked(value_size as usize)?;
        (Some(value), rest)
    };
    *bytes = rest;
    Some((key, value))
}

pub(crate) fn entry_header(key: &[u8], value: Option<&[u8]>) -> [u8; ENTRY_HEADER] {
    let mut header = [0; ENTRY_HEADER];
    header[..2].copy_from_slice(&(key.len() as u16).to_le_bytes());
    let length = value.map_or(u32::MAX, |value| value.len() as u32);
    header[2..].copy_from_slice(&length.to_le_bytes());
    header
}

pub(crate) fn encode_entry(out: &mut Vec<u8>, key: &[u8], value: Option<&[u8]>) {
    out.extend(entry_header(key, value));
    out.extend(key);
    out.extend(value.unwrap_or_default());
}

macro_rules! write_span {
    ($cause:ident, $size:expr, $work:expr) => {{
        #[cfg(feature = "observe")]
        let _span =
            $crate::observe::write::span($crate::observe::write::Cause::$cause, $size as u64);
        $work
    }};
}

pub(crate) use write_span;

#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
pub(crate) use native::{checksum, checksum_by, crc32_instructions};

#[cfg(all(unix, feature = "observe"))]
thread_local! {
    pub(crate) static READ_BYTES: std::cell::Cell<[usize; 3]> = const { std::cell::Cell::new([0; 3]) };
}

#[cfg(feature = "observe")]
fn work(form: usize, bytes: usize) -> u64 {
    #[cfg(unix)]
    READ_BYTES.with(|count| {
        let mut work = count.get();
        work[form] += bytes;
        count.set(work);
    });
    #[cfg(not(unix))]
    let _ = form;
    bytes as u64
}

#[cfg(feature = "observe")]
fn scalar_span(bytes: usize) -> crate::observe::write::Span {
    crate::observe::write::span(crate::observe::write::Cause::Checksum, work(0, bytes))
}

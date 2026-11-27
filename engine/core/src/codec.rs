//! Little-endian descriptor records. Offsets are relative to the payload.
//! The 12-byte header and each 12-byte directory entry keep word fields aligned.
use crate::CoreFault::{self, MalformedRecord};
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableDesc {
    pub tag: u16,
    pub key_size: u16,
    pub row_size: u16,
    pub row_align: u16,
}

#[derive(Clone, Debug)]
struct Entry {
    key: Vec<u8>,
    value: usize,
}

/// A bounded-depth hash directory grows one collision bucket at a time.
#[derive(Clone)]
pub struct KeyedIndex {
    seed: u64,
    #[cfg(test)]
    forced_hash: Option<u64>,
    #[cfg(debug_assertions)]
    work: core::cell::Cell<u64>,
    buckets: crate::directory::Directory<Vec<Entry>>,
}
impl KeyedIndex {
    pub fn new(session_seed: u64) -> Self {
        Self {
            seed: session_seed,
            #[cfg(test)]
            forced_hash: None,
            #[cfg(debug_assertions)]
            work: Default::default(),
            buckets: Default::default(),
        }
    }
    /// Hashed bytes, directory requests and collision probes.
    pub fn operations(&self) -> u64 {
        #[cfg(debug_assertions)]
        {
            self.work.get()
        }
        #[cfg(not(debug_assertions))]
        {
            0
        }
    }
    fn hash(&self, key: &[u8]) -> u64 {
        #[cfg(test)]
        if let Some(hash) = self.forced_hash {
            return hash;
        }
        #[cfg(debug_assertions)]
        self.work.set(self.work.get() + 1 + key.len() as u64);
        fn mix(mut x: u64) -> u64 {
            x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
            x ^ (x >> 31)
        }
        let mut hash = mix(self.seed ^ key.len() as u64);
        for chunk in key.chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            hash = mix(hash ^ u64::from_le_bytes(word));
        }
        hash
    }
    pub fn lookup(&self, key: &[u8]) -> Option<usize> {
        self.buckets
            .get(self.hash(key))?
            .iter()
            .find(|e| {
                #[cfg(debug_assertions)]
                self.work.set(self.work.get() + 1);
                e.key == key
            })
            .map(|e| e.value)
    }
    pub fn insert(&mut self, key: &[u8], value: usize) -> Result<(), CoreFault> {
        self.insert_hashed(self.hash(key), key, value)
    }
    fn insert_hashed(&mut self, hash: u64, key: &[u8], value: usize) -> Result<(), CoreFault> {
        let mut owned = Vec::new();
        owned.try_reserve_exact(key.len())?;
        owned.extend_from_slice(key);
        if let Some(bucket) = self.buckets.get_mut(hash) {
            if bucket.iter().any(|e| {
                #[cfg(debug_assertions)]
                self.work.set(self.work.get() + 1);
                e.key == key
            }) {
                return Err(MalformedRecord);
            }
            bucket.try_reserve(1)?;
            bucket.push(Entry { key: owned, value });
        } else {
            self.buckets
                .put(hash, alloc::vec![Entry { key: owned, value }]);
        }
        Ok(())
    }
    pub fn erase(&mut self, key: &[u8]) -> Option<usize> {
        let hash = self.hash(key);
        let bucket = self.buckets.get_mut(hash)?;
        let i = bucket.iter().position(|e| {
            #[cfg(debug_assertions)]
            self.work.set(self.work.get() + 1);
            e.key == key
        })?;
        let entry = bucket.swap_remove(i);
        if bucket.is_empty() {
            self.buckets.remove(hash)
        }
        Some(entry.value)
    }
    pub(crate) fn value_mut(&mut self, key: &[u8]) -> Option<&mut usize> {
        self.buckets
            .get_mut(self.hash(key))?
            .iter_mut()
            .find(|e| {
                #[cfg(debug_assertions)]
                self.work.set(self.work.get() + 1);
                e.key == key
            })
            .map(|e| &mut e.value)
    }
}

struct Row {
    bytes: Vec<u8>,
    offset: usize,
}
pub struct ByteTable {
    desc: TableDesc,
    index: KeyedIndex,
    rows: Vec<Option<Row>>,
    free: Vec<usize>,
}
impl ByteTable {
    pub fn new(desc: TableDesc, session_seed: u64) -> Result<Self, CoreFault> {
        if desc.key_size == 0 || desc.row_size == 0 || !desc.row_align.is_power_of_two() {
            return Err(MalformedRecord);
        }
        Ok(Self {
            desc,
            index: KeyedIndex::new(session_seed),
            rows: Vec::new(),
            free: Vec::new(),
        })
    }
    pub fn lookup(&self, key: &[u8]) -> Option<&[u8]> {
        let row = self.rows[self.index.lookup(key)?].as_ref()?;
        Some(&row.bytes[row.offset..row.offset + usize::from(self.desc.row_size)])
    }
    pub fn insert(&mut self, key: &[u8], bytes: &[u8]) -> Result<(), CoreFault> {
        if key.len() != usize::from(self.desc.key_size)
            || bytes.len() != usize::from(self.desc.row_size)
        {
            return Err(MalformedRecord);
        }
        let align = usize::from(self.desc.row_align);
        let size = bytes.len() + align - 1;
        let mut storage = Vec::new();
        storage.try_reserve_exact(size)?;
        storage.resize(size, 0);
        let offset = storage.as_ptr().align_offset(align);
        storage[offset..offset + bytes.len()].copy_from_slice(bytes);
        let row = Some(Row {
            bytes: storage,
            offset,
        });
        if let Some(&i) = self.free.last() {
            self.index.insert(key, i)?;
            self.free.pop();
            self.rows[i] = row;
        } else {
            self.rows.try_reserve(1)?;
            self.index.insert(key, self.rows.len())?;
            self.rows.push(row);
        }
        Ok(())
    }
    pub fn update(&mut self, key: &[u8], bytes: &[u8]) -> Result<(), CoreFault> {
        if bytes.len() != usize::from(self.desc.row_size) {
            return Err(MalformedRecord);
        }
        let i = self.index.lookup(key).ok_or(MalformedRecord)?;
        let row = self.rows[i].as_mut().ok_or(MalformedRecord)?;
        row.bytes[row.offset..row.offset + bytes.len()].copy_from_slice(bytes);
        Ok(())
    }
    pub fn erase(&mut self, key: &[u8]) -> Result<(), CoreFault> {
        self.free.try_reserve(1)?;
        let i = self.index.erase(key).ok_or(MalformedRecord)?;
        self.rows[i] = None;
        self.free.push(i);
        Ok(())
    }
    pub fn copy(&self, key: &[u8], dest: &mut [u8]) -> Result<(), CoreFault> {
        let row = self.lookup(key).ok_or(MalformedRecord)?;
        if dest.len() != row.len() {
            return Err(MalformedRecord);
        }
        dest.copy_from_slice(row);
        Ok(())
    }
    /// One upsert or erase against the receiver's table of the same tag.
    pub fn encode_delta(&self, key: &[u8], out: &mut Vec<u8>) -> Result<(), CoreFault> {
        if key.len() != usize::from(self.desc.key_size) {
            return Err(MalformedRecord);
        }
        let row = self.lookup(key);
        out.try_reserve(3 + key.len() + row.map_or(0, |r| r.len()))?;
        out.extend_from_slice(&self.desc.tag.to_le_bytes());
        out.push(u8::from(row.is_some()));
        out.extend_from_slice(key);
        if let Some(row) = row {
            out.extend_from_slice(row);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WireKind {
    Bool = 1,
    U32,
    I64,
    Bytes,
    Utf8,
    Null,
}
#[derive(Clone, Copy, Debug)]
pub struct FieldDesc {
    pub id: u16,
    pub wire_kind: WireKind,
    pub offset: u16,
    pub max_len: u32,
}
#[derive(Clone, Copy, Debug)]
pub struct TypeDesc {
    pub tag: u16,
    pub version: u16,
    pub fields: &'static [FieldDesc],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldValue<'a> {
    Null,
    Bool(bool),
    U32(u32),
    I64(i64),
    Bytes(&'a [u8]),
    Utf8(&'a str),
}
impl FieldValue<'_> {
    fn width(self) -> (WireKind, usize) {
        match self {
            Self::Null => (WireKind::Null, 0),
            Self::Bool(_) => (WireKind::Bool, 1),
            Self::U32(_) => (WireKind::U32, 4),
            Self::I64(_) => (WireKind::I64, 8),
            Self::Bytes(b) => (WireKind::Bytes, b.len()),
            Self::Utf8(s) => (WireKind::Utf8, s.len()),
        }
    }
    fn write(self, b: &mut [u8]) {
        match self {
            Self::Null => (),
            Self::Bool(v) => b[0] = v.into(),
            Self::U32(v) => b.copy_from_slice(&v.to_le_bytes()),
            Self::I64(v) => b.copy_from_slice(&v.to_le_bytes()),
            Self::Bytes(v) => b.copy_from_slice(v),
            Self::Utf8(v) => b.copy_from_slice(v.as_bytes()),
        }
    }
}
fn span(
    f: &FieldDesc,
    kind: WireKind,
    len: usize,
    prev_end: usize,
) -> Result<core::ops::Range<usize>, CoreFault> {
    let offset = usize::from(f.offset);
    let fixed = match kind {
        WireKind::Bool => 1,
        WireKind::U32 => 4,
        WireKind::I64 => 8,
        _ => 0,
    };
    if (kind == WireKind::Null && len != 0)
        || kind != f.wire_kind
        || len > f.max_len as usize
        || offset < prev_end
        || (fixed != 0 && (len != fixed || !offset.is_multiple_of(fixed)))
    {
        return Err(MalformedRecord);
    }
    Ok(offset..offset.checked_add(len).ok_or(MalformedRecord)?)
}
fn prefix(desc: &TypeDesc) -> Result<usize, CoreFault> {
    if desc.fields.len() > u16::MAX as usize || desc.fields.windows(2).any(|f| f[0].id >= f[1].id) {
        return Err(MalformedRecord);
    }
    // Align the start of the payload even when it contains 64-bit fields.
    Ok((12 + desc.fields.len() * 12).next_multiple_of(8))
}
#[derive(Default)]
pub struct BinaryCodec {
    #[cfg(debug_assertions)]
    fields_decoded: u64,
}
impl BinaryCodec {
    pub fn fields_decoded(&self) -> u64 {
        #[cfg(debug_assertions)]
        {
            self.fields_decoded
        }
        #[cfg(not(debug_assertions))]
        {
            0
        }
    }
    pub fn encode(&self, desc: &TypeDesc, values: &[FieldValue<'_>]) -> Result<Vec<u8>, CoreFault> {
        let start = prefix(desc)?;
        if values.len() != desc.fields.len() {
            return Err(MalformedRecord);
        }
        let mut end = 0;
        for (f, v) in desc.fields.iter().zip(values) {
            let (kind, len) = v.width();
            end = span(f, kind, len, end)?.end;
        }
        let length = u32::try_from(end).map_err(|_| MalformedRecord)?;
        let total = start.checked_add(end).ok_or(MalformedRecord)?;
        let mut out = Vec::new();
        out.try_reserve_exact(total)?;
        out.resize(total, 0);
        out[..2].copy_from_slice(&desc.tag.to_le_bytes());
        out[2..4].copy_from_slice(&desc.version.to_le_bytes());
        out[4..6].copy_from_slice(&(values.len() as u16).to_le_bytes());
        out[8..12].copy_from_slice(&length.to_le_bytes());
        for (i, (f, v)) in desc.fields.iter().zip(values).enumerate() {
            let entry = 12 + 12 * i;
            let (kind, len) = v.width();
            out[entry..entry + 2].copy_from_slice(&f.id.to_le_bytes());
            out[entry + 2] = kind as u8;
            out[entry + 4..entry + 8].copy_from_slice(&u32::from(f.offset).to_le_bytes());
            out[entry + 8..entry + 12].copy_from_slice(&(len as u32).to_le_bytes());
            let pos = start + usize::from(f.offset);
            v.write(&mut out[pos..pos + len]);
        }
        Ok(out)
    }
    pub fn validate<'a>(desc: &TypeDesc, bytes: &'a [u8]) -> Result<RecordView<'a>, CoreFault> {
        let start = prefix(desc)?;
        let (header, body) = bytes.split_at_checked(start).ok_or(MalformedRecord)?;
        if header[..2] != desc.tag.to_le_bytes()
            || header[2..4] != desc.version.to_le_bytes()
            || header[4..6] != (desc.fields.len() as u16).to_le_bytes()
            || header[6..8] != [0, 0]
            || header[8..12]
                != u32::try_from(body.len())
                    .map_err(|_| MalformedRecord)?
                    .to_le_bytes()
            || header[12 + 12 * desc.fields.len()..]
                .iter()
                .any(|&b| b != 0)
        {
            return Err(MalformedRecord);
        }
        let mut end = 0;
        let entries = header[12..].chunks_exact(12).zip(desc.fields);
        for (e, f) in entries.clone() {
            if e[..2] != f.id.to_le_bytes()
                || e[2] != f.wire_kind as u8
                || e[3] != 0
                || e[4..8] != u32::from(f.offset).to_le_bytes()
            {
                return Err(MalformedRecord);
            }
            let range = span(f, f.wire_kind, word(&e[8..])? as usize, end)?;
            let data = body.get(range.clone()).ok_or(MalformedRecord)?;
            if body[end..range.start].iter().any(|&b| b != 0) {
                return Err(MalformedRecord);
            }
            match f.wire_kind {
                WireKind::Bool if !matches!(data, [0] | [1]) => return Err(MalformedRecord),
                WireKind::Utf8 => {
                    core::str::from_utf8(data).map_err(|_| MalformedRecord)?;
                }
                _ => {}
            }
            end = range.end;
        }
        if end != body.len() {
            return Err(MalformedRecord);
        }
        Ok(RecordView {
            directory: &header[12..12 + 12 * desc.fields.len()],
            body,
            fields: desc.fields,
        })
    }
    pub fn decode<'a>(
        &mut self,
        desc: &TypeDesc,
        bytes: &'a [u8],
    ) -> Result<Vec<FieldValue<'a>>, CoreFault> {
        let view = Self::validate(desc, bytes)?;
        let mut result = Vec::new();
        result.try_reserve_exact(desc.fields.len())?;
        for field in view.fields() {
            result.push(field);
        }
        #[cfg(debug_assertions)]
        {
            self.fields_decoded = self.fields_decoded.saturating_add(result.len() as u64);
        }
        Ok(result)
    }
}
/// A borrowed record is constructed only after every field has passed validation.
pub struct RecordView<'a> {
    directory: &'a [u8],
    body: &'a [u8],
    fields: &'static [FieldDesc],
}
impl<'a> RecordView<'a> {
    pub fn fields(&self) -> impl Iterator<Item = FieldValue<'a>> + '_ {
        self.directory
            .chunks_exact(12)
            .zip(self.fields)
            .map(|(e, f)| {
                let pos = usize::from(f.offset);
                let len = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize;
                value(f.wire_kind, &self.body[pos..pos + len]).expect("validated immutable record")
            })
    }
}
fn word(bytes: &[u8]) -> Result<u32, CoreFault> {
    Ok(u32::from_le_bytes(
        bytes.try_into().map_err(|_| MalformedRecord)?,
    ))
}
fn value(kind: WireKind, data: &[u8]) -> Result<FieldValue<'_>, CoreFault> {
    Ok(match kind {
        WireKind::Null => FieldValue::Null,
        WireKind::Bool => match data {
            [0] => FieldValue::Bool(false),
            [1] => FieldValue::Bool(true),
            _ => return Err(MalformedRecord),
        },
        WireKind::U32 => FieldValue::U32(word(data)?),
        WireKind::I64 => FieldValue::I64(i64::from_le_bytes(
            data.try_into().map_err(|_| MalformedRecord)?,
        )),
        WireKind::Utf8 => {
            FieldValue::Utf8(core::str::from_utf8(data).map_err(|_| MalformedRecord)?)
        }
        WireKind::Bytes => FieldValue::Bytes(data),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn distinguishes_collisions(lookup: impl Fn(&KeyedIndex, &[u8]) -> Option<usize>) -> bool {
        let a = b"abca";
        let b = b"abcb";
        let mut index = KeyedIndex::new(89);
        let hash = index.hash(a);
        assert_ne!(hash, KeyedIndex::new(90).hash(a));
        index.forced_hash = Some(hash);
        for (first, second) in [((a, 19), (b, 21)), ((b, 21), (a, 19))] {
            index.insert(a, 19).unwrap();
            index.insert(b, 21).unwrap();
            if lookup(&index, first.0) != Some(first.1)
                || lookup(&index, second.0) != Some(second.1)
                || lookup(&index, b"abcc").is_some()
                || index.erase(first.0) != Some(first.1)
                || lookup(&index, first.0).is_some()
                || lookup(&index, second.0) != Some(second.1)
                || index.erase(second.0) != Some(second.1)
                || lookup(&index, second.0).is_some()
            {
                return false;
            }
        }
        true
    }

    #[test]
    fn equal_hash_still_compares_every_key_byte() {
        assert!(distinguishes_collisions(KeyedIndex::lookup));
        assert!(!distinguishes_collisions(|index, key| {
            index
                .buckets
                .get(index.hash(key))?
                .first()
                .map(|entry| entry.value)
        }));
    }
}

//! The writer, the reader and the hasher of the canonical encoding.
//!
//! Every integer is little-endian and fixed-width, a float is its bit pattern, and a
//! length is a `u32`. Nothing here depends on the host's byte order or layout.

use std::fmt;
use std::rc::Rc;

/// Why bytes did not decode. Each case names where, so a refused save can be found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// The bytes ended at this offset, before the value did.
    End { at: usize },
    /// The bytes at this offset are not a value of the kind named.
    Invalid { at: usize, what: &'static str },
    /// A saved record holds a field the current type does not declare. Removing a
    /// field needs a migration; it is never skipped.
    UnknownField { ty: u64, tag: u32 },
    /// A saved record lacks a field the current type declares without
    /// `#[data(default)]`.
    MissingField { ty: u64, tag: u32 },
    /// A saved enum holds a variant the current type does not declare.
    UnknownVariant { ty: u64, tag: u32 },
    /// A sequence is longer than the fixed capacity it decodes into.
    TooLong { capacity: usize, len: usize },
    /// A value was saved in a shape its type no longer has: a field of another type,
    /// or a variant whose fields changed.
    Reshaped { ty: u64 },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::End { at } => write!(f, "the bytes end at offset {at}, inside a value"),
            Self::Invalid { at, what } => write!(f, "offset {at} does not hold {what}"),
            Self::UnknownField { ty, tag } => write!(
                f,
                "type {ty:#018x} was saved with field tag {tag}, which it no longer declares; \
                 keep the field or register a migration"
            ),
            Self::MissingField { ty, tag } => write!(
                f,
                "type {ty:#018x} was saved without field tag {tag}; mark the field \
                 `#[data(default)]` or register a migration"
            ),
            Self::UnknownVariant { ty, tag } => {
                write!(
                    f,
                    "enum {ty:#018x} was saved with variant tag {tag}, which it does not declare"
                )
            }
            Self::TooLong { capacity, len } => {
                write!(f, "{len} items do not fit a fixed capacity of {capacity}")
            }
            Self::Reshaped { ty } => write!(
                f,
                "type {ty:#018x} was saved in a shape it no longer has; register a migration"
            ),
        }
    }
}

impl std::error::Error for DecodeError {}

/// Appends canonical bytes.
#[derive(Clone, Debug, Default)]
pub struct Writer {
    bytes: Vec<u8>,
}

macro_rules! put {
    ($($name:ident: $ty:ty),*) => {$(
        #[inline]
        pub fn $name(&mut self, v: $ty) {
            self.bytes.extend_from_slice(&v.to_le_bytes());
        }
    )*};
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }

    put!(u8: u8, u16: u16, u32: u32, u64: u64, i8: i8, i16: i16, i32: i32, i64: i64);

    #[inline]
    pub fn bool(&mut self, v: bool) {
        self.bytes.push(v as u8);
    }

    /// A float by bit pattern. Every NaN is written as one quiet NaN, so two values
    /// that compare unequal only by payload hash alike; negative zero is kept.
    #[inline]
    pub fn f32(&mut self, v: f32) {
        self.u32(if v.is_nan() { 0x7fc0_0000 } else { v.to_bits() });
    }

    #[inline]
    pub fn f64(&mut self, v: f64) {
        self.u64(if v.is_nan() {
            0x7ff8_0000_0000_0000
        } else {
            v.to_bits()
        });
    }

    /// A length. Panics past `u32::MAX`, which no value of this engine reaches.
    #[inline]
    pub fn len(&mut self, n: usize) {
        self.u32(u32::try_from(n).expect("a length fits in 32 bits"));
    }

    /// Raw bytes, with no length.
    #[inline]
    pub fn raw(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    /// A length, then the bytes.
    pub fn bytes(&mut self, bytes: &[u8]) {
        self.len(bytes.len());
        self.raw(bytes);
    }

    pub fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }

    /// Writes what `body` writes, behind its length, so a reader can take it whole.
    pub fn section(&mut self, body: impl FnOnce(&mut Writer)) {
        let at = self.open_section();
        body(self);
        self.close_section(at);
    }

    /// A section's length, written as zero until its body is: one body for every
    /// section's writer.
    #[inline(never)]
    fn open_section(&mut self) -> usize {
        let at = self.bytes.len();
        self.u32(0);
        at
    }

    #[inline(never)]
    fn close_section(&mut self, at: usize) {
        let len = u32::try_from(self.bytes.len() - at - 4).expect("a section fits in 32 bits");
        self.bytes[at..at + 4].copy_from_slice(&len.to_le_bytes());
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    pub fn clear(&mut self) {
        self.bytes.clear();
    }
}

/// One saved field in an evolved record's wire plan: its tag, and the saved shape
/// to skip over when the current declaration retired the tag (LLP 1183.017 S1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireField {
    pub tag: u32,
    pub skip: Option<crate::shape::Shape>,
}

/// The fields a saved record holds, in the order they were written, for each type
/// whose saved fields differ from the ones it declares now.
#[derive(Clone, Debug, Default)]
pub struct Wire {
    records: Vec<(u64, Rc<[WireField]>)>,
}

impl Wire {
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Records that `ty` was saved with exactly these active field tags, in this order.
    pub fn record(&mut self, ty: u64, tags: &[u32]) {
        let fields: Vec<WireField> = tags
            .iter()
            .map(|&tag| WireField { tag, skip: None })
            .collect();
        let _ = self.record_fields(ty, &fields);
    }

    /// Records the full wire plan for `ty`, including any retired fields to skip.
    /// Refuses a conflicting repeated plan for the same type id (LLP 1183.017 S1).
    pub fn record_fields(&mut self, ty: u64, fields: &[WireField]) -> Result<(), DecodeError> {
        if let Some((_, existing)) = self.records.iter().find(|(id, _)| *id == ty) {
            if existing.as_ref() != fields {
                return Err(DecodeError::Reshaped { ty });
            }
            return Ok(());
        }
        self.records.push((ty, fields.into()));
        Ok(())
    }
}

/// A seeded fault in the record driver: each is a wrong shell or planner the
/// codec's checks must refuse. Development builds only; a release reader keeps none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CodecFault {
    #[default]
    None,
    /// The planner steps over a field by decoding it.
    DecodeToSkip,
    /// The shell does not leave the reader after the record.
    NoFinish,
    /// The shell reads a planned record's fields where they lie, in saved order.
    SavedOrder,
    /// The shell decodes a field the plan did not find from wherever the reader is.
    IgnoreMissing,
    /// A synthesized field bypasses its codec and returns its raw default.
    RawDefault,
    /// A conversion walks each item a count claims, the count unchecked.
    CountUnbounded,
    /// A conversion compares a count with the bytes that remain.
    CountInBytes,
}

/// Reads canonical bytes.
#[derive(Clone, Debug)]
pub struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    wire: Option<&'a Wire>,
    #[cfg(debug_assertions)]
    fault: CodecFault,
    #[cfg(debug_assertions)]
    pub(crate) steps: u64,
}

macro_rules! get {
    ($($name:ident: $ty:ty),*) => {$(
        #[inline(never)]
        pub fn $name(&mut self) -> Result<$ty, DecodeError> {
            let raw = self.take(std::mem::size_of::<$ty>())?;
            Ok(<$ty>::from_le_bytes(raw.try_into().expect("the length was taken")))
        }
    )*};
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            at: 0,
            wire: None,
            #[cfg(debug_assertions)]
            fault: CodecFault::None,
            #[cfg(debug_assertions)]
            steps: 0,
        }
    }

    /// A reader of bytes written under an older schema: a record named in `wire`
    /// decodes the fields it was saved with.
    pub fn evolving(bytes: &'a [u8], wire: &'a Wire) -> Self {
        Self {
            bytes,
            at: 0,
            wire: (!wire.is_empty()).then_some(wire),
            #[cfg(debug_assertions)]
            fault: CodecFault::None,
            #[cfg(debug_assertions)]
            steps: 0,
        }
    }

    /// Seeds a fault in the record driver (development builds; a release reader
    /// ignores it).
    pub fn set_fault(&mut self, fault: CodecFault) {
        #[cfg(debug_assertions)]
        {
            self.fault = fault;
        }
        let _ = fault;
    }

    #[inline(always)]
    pub(crate) fn fault(&self) -> CodecFault {
        #[cfg(debug_assertions)]
        {
            self.fault
        }
        #[cfg(not(debug_assertions))]
        {
            CodecFault::None
        }
    }

    get!(u8: u8, u16: u16, u32: u32, u64: u64, i8: i8, i16: i16, i32: i32, i64: i64);

    /// The next `n` bytes.
    #[inline(never)]
    pub fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let end = self
            .at
            .checked_add(n)
            .filter(|end| *end <= self.bytes.len());
        let end = end.ok_or(DecodeError::End {
            at: self.bytes.len(),
        })?;
        let out = &self.bytes[self.at..end];
        self.at = end;
        Ok(out)
    }

    /// Steps over a fixed-size value of `n` bytes; a `bool` is read, so its byte is checked.
    #[inline(never)]
    pub(crate) fn pass(&mut self, n: usize, bool: bool) -> Result<(), DecodeError> {
        match bool {
            true => self.bool().map(drop),
            false => self.take(n).map(drop),
        }
    }

    pub fn bool(&mut self) -> Result<bool, DecodeError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(DecodeError::Invalid {
                at: self.at - 1,
                what: "a bool",
            }),
        }
    }

    #[inline]
    pub fn f32(&mut self) -> Result<f32, DecodeError> {
        self.u32().map(f32::from_bits)
    }

    #[inline]
    pub fn f64(&mut self) -> Result<f64, DecodeError> {
        self.u64().map(f64::from_bits)
    }

    /// A length, refused when fewer bytes than that remain, so a corrupt length
    /// cannot ask for an allocation the bytes do not justify.
    pub fn len(&mut self) -> Result<usize, DecodeError> {
        let at = self.at;
        let n = self.u32()? as usize;
        if n > self.bytes.len() - self.at {
            return Err(DecodeError::Invalid {
                at,
                what: "a length within the bytes",
            });
        }
        Ok(n)
    }

    /// A count of items, each at least one byte, with the same bound as [`Reader::len`].
    pub fn count(&mut self) -> Result<usize, DecodeError> {
        let at = self.at;
        let n = self.u32()? as usize;
        if n > self.bytes.len() - self.at {
            return Err(DecodeError::Invalid {
                at,
                what: "a count within the bytes",
            });
        }
        Ok(n)
    }

    pub fn bytes(&mut self) -> Result<&'a [u8], DecodeError> {
        let n = self.len()?;
        self.take(n)
    }

    pub fn str(&mut self) -> Result<&'a str, DecodeError> {
        let at = self.at;
        std::str::from_utf8(self.bytes()?).map_err(|_| DecodeError::Invalid { at, what: "UTF-8" })
    }

    /// A reader over the next length-prefixed section, under the same schema.
    pub fn section(&mut self) -> Result<Reader<'a>, DecodeError> {
        Ok(Reader {
            bytes: self.bytes()?,
            at: 0,
            wire: self.wire,
            #[cfg(debug_assertions)]
            fault: self.fault,
            #[cfg(debug_assertions)]
            steps: 0,
        })
    }

    /// The values a conversion has visited with this reader.
    #[cfg(debug_assertions)]
    pub fn steps(&self) -> u64 {
        self.steps
    }

    pub fn position(&self) -> usize {
        self.at
    }

    /// Whether any record was saved with other fields than it declares now.
    #[inline]
    pub(crate) fn evolves(&self) -> bool {
        self.wire.is_some()
    }

    /// Moves to an offset a plan found earlier in these bytes.
    pub(crate) fn seek(&mut self, at: usize) {
        self.at = at;
    }

    pub fn is_empty(&self) -> bool {
        self.at == self.bytes.len()
    }

    /// The bytes not yet read.
    pub fn rest(&self) -> &'a [u8] {
        &self.bytes[self.at..]
    }

    /// Refuses bytes left over after a value.
    pub fn finish(&self) -> Result<(), DecodeError> {
        if self.is_empty() {
            Ok(())
        } else {
            Err(DecodeError::Invalid {
                at: self.at,
                what: "the end of the value",
            })
        }
    }

    /// The field plan `ty` was saved with, when it differs from its declaration.
    #[inline]
    pub fn saved_fields(&self, ty: u64) -> Option<Rc<[WireField]>> {
        let wire = self.wire?;
        wire.records
            .iter()
            .find(|(id, _)| *id == ty)
            .map(|(_, fields)| fields.clone())
    }
}

/// FNV-1a over bytes: the stable 64-bit id of a declared name.
pub const fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut i = 0;
    while i < bytes.len() {
        hash = (hash ^ bytes[i] as u64).wrapping_mul(0x0000_0100_0000_01b3);
        i += 1;
    }
    hash
}

/// SipHash-`C`-`D` of the bytes written, under a key: `C` rounds for each word of
/// the message and `D` to finish, as the function's paper specifies it. Every
/// word passes through the whole 256-bit state before the next is taken, so a
/// difference in one word is not cancelled by a difference in the next.
///
/// A word, a length and a string are written as the bytes they stand for, so the
/// hash is of one byte string, the same on every architecture and however the
/// writes divide it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sip<const C: usize, const D: usize> {
    v: [u64; 4],
    /// The bytes written since the last whole word, low byte first.
    tail: u64,
    /// How many bytes were written.
    len: u64,
}

/// The engine's hash of canonical bytes: SipHash-1-3 under a fixed key
/// ([`Hasher::new`]).
///
/// It detects change between honest runs; the key is public, so it resists no
/// adversary. One round a word is what a row's hash costs for every row of a
/// written page, and with the three that finish it every bit written reaches
/// every bit of the hash.
pub type Hasher = Sip<1, 3>;

impl Default for Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Hasher {
    /// A hash under the engine's key: the sixteen bytes `exact.game.hash1`.
    pub const fn new() -> Self {
        Self::keyed(
            u64::from_le_bytes(*b"exact.ga"),
            u64::from_le_bytes(*b"me.hash1"),
        )
    }
}

/// One round of SipHash.
#[inline(always)]
const fn round(v: &mut [u64; 4]) {
    v[0] = v[0].wrapping_add(v[1]);
    v[1] = v[1].rotate_left(13) ^ v[0];
    v[0] = v[0].rotate_left(32);
    v[2] = v[2].wrapping_add(v[3]);
    v[3] = v[3].rotate_left(16) ^ v[2];
    v[0] = v[0].wrapping_add(v[3]);
    v[3] = v[3].rotate_left(21) ^ v[0];
    v[2] = v[2].wrapping_add(v[1]);
    v[1] = v[1].rotate_left(17) ^ v[2];
    v[2] = v[2].rotate_left(32);
}

impl<const C: usize, const D: usize> Sip<C, D> {
    /// A hash under the key whose sixteen bytes are `k0` then `k1`, each
    /// little-endian.
    pub const fn keyed(k0: u64, k1: u64) -> Self {
        Sip {
            v: [
                k0 ^ 0x736f_6d65_7073_6575,
                k1 ^ 0x646f_7261_6e64_6f6d,
                k0 ^ 0x6c79_6765_6e65_7261,
                k1 ^ 0x7465_6462_7974_6573,
            ],
            tail: 0,
            len: 0,
        }
    }

    /// Takes one word of the message into a state.
    #[inline(always)]
    const fn compress(v: &mut [u64; 4], word: u64) {
        v[3] ^= word;
        let mut i = 0;
        while i < C {
            round(v);
            i += 1;
        }
        v[0] ^= word;
    }

    /// A word, as its eight little-endian bytes.
    #[inline]
    pub const fn u64(&mut self, v: u64) {
        let held = (self.len % 8) as u32 * 8;
        if held == 0 {
            Self::compress(&mut self.v, v);
        } else {
            Self::compress(&mut self.v, self.tail | v << held);
            self.tail = v >> (64 - held);
        }
        self.len += 8;
    }

    /// Bytes, with no length.
    #[inline]
    pub fn raw(&mut self, mut bytes: &[u8]) {
        let held = (self.len % 8) as usize;
        self.len += bytes.len() as u64;
        let word = |bytes: &[u8], from: usize| {
            let bits = bytes.iter().enumerate();
            bits.fold(0, |word, (i, byte)| {
                word | (*byte as u64) << (8 * (from + i))
            })
        };
        if held != 0 {
            let fill = bytes.len().min(8 - held);
            self.tail |= word(&bytes[..fill], held);
            bytes = &bytes[fill..];
            if held + fill < 8 {
                return;
            }
            Self::compress(&mut self.v, std::mem::take(&mut self.tail));
        }
        let (words, tail) = bytes.as_chunks::<8>();
        for &whole in words {
            Self::compress(&mut self.v, u64::from_le_bytes(whole));
        }
        self.tail = word(tail, 0);
    }

    /// Bytes behind their length, so two sequences of byte strings that differ
    /// are two different streams.
    pub fn bytes(&mut self, bytes: &[u8]) {
        self.u64(bytes.len() as u64);
        self.raw(bytes);
    }

    pub fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }

    /// The hash of everything written so far. More may be written after it.
    #[inline]
    pub const fn finish(&self) -> u64 {
        let mut v = self.v;
        Self::compress(&mut v, self.tail | self.len << 56);
        v[2] ^= 0xff;
        let mut i = 0;
        while i < D {
            round(&mut v);
            i += 1;
        }
        v[0] ^ v[1] ^ v[2] ^ v[3]
    }
}

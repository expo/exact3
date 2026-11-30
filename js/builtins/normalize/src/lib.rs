#![forbid(unsafe_code)]
//! Unicode normalization data selected by the Normalize unit (LLP 1189 E7).
//!
//! The tables are a two-level trie from a code point to a leaf, the rows a
//! leaf can name, the UTF-16 pool of full decompositions and the composition
//! pairs. The trie indexes the code points below `LOW` and, after them, the
//! range `HIGH`; every other code point has the empty leaf. A leaf below
//! `ROW` indexes `WORDS`; any other names a row of two words: where the
//! code point's decompositions start in the pool, then the lengths of the
//! canonical and the compatibility decomposition in code units (three and
//! five bits), `FOLLOWS`, and the index of the code point's word. A word is
//! the combining class with the quick-check answers above it. A pair is the
//! starter, the trailing code point and their composite, 21 bits each, in
//! ascending order.
use exact_js_vm::{BuiltinResult, NormalizeForm, NormalizeMeter, NormalizeProvider};

mod algorithm;

include!(concat!(env!("OUT_DIR"), "/normalization.rs"));

/// The bytes the tables hold.
pub const TABLE_BYTES: usize = STAGE1.len() * std::mem::size_of_val(&STAGE1[0])
    + 2 * (STAGE2.len() + WORDS.len() + ROWS.len() + POOL.len())
    + 8 * COMPOSITION.len();

/// The code point has a canonical decomposition: not in NFD.
const CANONICAL: u16 = 1 << 8;
/// The code point has a decomposition: not in NFKD.
const COMPATIBILITY: u16 = 1 << 9;
/// The quick check for NFC does not answer yes.
const NFC_UNSURE: u16 = 1 << 10;
/// The quick check for NFKC does not answer yes.
const NFKC_UNSURE: u16 = 1 << 11;
/// The code point is the second of a composition pair.
const TRAILING: u16 = 1 << 12;
const ROW: u16 = 1 << 15;
/// Set in a row whose compatibility decomposition follows its canonical one
/// in the pool; in any other row both start at the row's offset.
const FOLLOWS: u16 = 1 << 8;

pub struct Unicode18;

impl NormalizeProvider for Unicode18 {
    fn normalize(
        &self,
        input: &[u16],
        form: NormalizeForm,
        meter: &mut NormalizeMeter<'_>,
    ) -> BuiltinResult<Option<Vec<u16>>> {
        algorithm::normalize(input, form, meter)
    }
}

/// What pays for the work and holds the memory of one normalization.
trait Meter {
    fn pay(&mut self, units: usize) -> BuiltinResult<()>;
    fn reserve(&mut self, held: &mut usize, bytes: usize) -> BuiltinResult<()>;
    fn schedule(&self) -> u32;
}

impl Meter for NormalizeMeter<'_> {
    fn pay(&mut self, units: usize) -> BuiltinResult<()> {
        NormalizeMeter::pay(self, units)
    }

    fn reserve(&mut self, held: &mut usize, bytes: usize) -> BuiltinResult<()> {
        NormalizeMeter::reserve(self, held, bytes)
    }

    fn schedule(&self) -> u32 {
        NormalizeMeter::schedule(self)
    }
}

fn leaf(scalar: u32) -> u16 {
    let index = if scalar < LOW {
        scalar
    } else if HIGH.contains(&scalar) {
        scalar - HIGH.start + LOW
    } else {
        return 0;
    };
    let block = usize::from(STAGE1[(index >> SHIFT) as usize]);
    STAGE2[(block << SHIFT) | (index as usize & ((1 << SHIFT) - 1))]
}

/// The combining class of `scalar` with its quick-check answers above it.
fn word(scalar: u32) -> u16 {
    let leaf = leaf(scalar);
    let index = if leaf & ROW == 0 {
        leaf
    } else {
        ROWS[2 * usize::from(leaf & !ROW) + 1] >> 9
    };
    WORDS[usize::from(index)]
}

/// The full decomposition of `scalar` in UTF-16; empty when it has none.
fn decomposition(scalar: u32, compatibility: bool) -> &'static [u16] {
    let leaf = leaf(scalar);
    if leaf & ROW == 0 {
        return &[];
    }
    let row = &ROWS[2 * usize::from(leaf & !ROW)..][..2];
    let canonical = usize::from(row[1] & 7);
    let (at, length) = if !compatibility {
        (0, canonical)
    } else if row[1] & FOLLOWS != 0 {
        (canonical, usize::from(row[1] >> 3 & 31))
    } else {
        (0, usize::from(row[1] >> 3 & 31))
    };
    &POOL[usize::from(row[0]) + at..][..length]
}

fn composition(starter: u32, trailing: u32) -> Option<u32> {
    let pair = (u64::from(starter) << 21) | u64::from(trailing);
    COMPOSITION
        .binary_search_by_key(&pair, |row| row >> 21)
        .ok()
        .map(|i| (COMPOSITION[i] & 0x1f_ffff) as u32)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod pin {
    include!("../data/pin.rs");

    #[test]
    fn seeded_a_changed_combining_class_is_refused() {
        let table = include_str!("../data/normalization.txt");
        assert_eq!(verify_normalization(table.as_bytes()), Ok(()));
        let line = table
            .lines()
            .find(|line| line.split(';').nth(1).is_some_and(|class| class == "230"))
            .unwrap();
        let changed = table.replacen(line, &line.replacen(";230;", ";232;", 1), 1);
        assert_ne!(changed, table);
        let refusal = verify_normalization(changed.as_bytes()).unwrap_err();
        assert!(refusal.contains("extract.py"), "{refusal}");
    }
}

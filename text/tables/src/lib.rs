//! Compact Unicode property tables (LLP 1186 E6, E7).
//!
//! Regenerate from the pinned UCD with `python3 text/tables/gen_tables.py [ucd-directory]`.

#![no_std]
#![forbid(unsafe_code)]

use core::mem::size_of_val;

macro_rules! property_enum {
    ($name:ident, $values:ident, $len:literal, $($variant:ident,)+) => {
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
        #[repr(u8)]
        pub enum $name {
            $($variant,)+
        }

        pub(super) static $values: [$name; $len] = [$($name::$variant,)+];
    };
}

mod gen_bidi;
mod gen_grapheme;
mod gen_lb;
mod gen_script;

pub use gen_bidi::BidiClass;
pub use gen_grapheme::{GraphemeBreakClass, IndicConjunctBreak};
pub use gen_lb::{EastAsianWidth, LineBreakClass, UNICODE_VERSION};
pub use gen_script::Script;

/// The direction of a bidirectional paired bracket.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum BidiBracketType {
    Open = 1,
    Close = 2,
}

struct Packed {
    bits: usize,
    data: &'static [u8],
}

impl Packed {
    #[inline]
    const fn get(&self, index: usize) -> usize {
        let bit = index * self.bits;
        let byte = bit >> 3;
        let offset = bit & 7;
        let mut value = self.data[byte] as u32;
        if offset + self.bits > 8 {
            value |= (self.data[byte + 1] as u32) << 8;
        }
        if offset + self.bits > 16 {
            value |= (self.data[byte + 2] as u32) << 16;
        }
        ((value >> offset) & ((1 << self.bits) - 1)) as usize
    }
}

struct Trie {
    leaf_shift: usize,
    page_shift: usize,
    top: Packed,
    middle: Packed,
    leaves: Packed,
    // For run-encoded leaves, the low 16 bits mark transitions between
    // positions and the high 16 bits index the first value in the leaf.
    changes: &'static [u32],
}

impl Trie {
    #[inline]
    const fn get_u32(&self, cp: usize) -> usize {
        let block = cp >> self.leaf_shift;
        let page = self.top.get(block >> self.page_shift);
        let page_mask = (1 << self.page_shift) - 1;
        let leaf = self
            .middle
            .get((page << self.page_shift) | (block & page_mask));
        let position = cp & ((1 << self.leaf_shift) - 1);
        let index = if self.changes.is_empty() {
            (leaf << self.leaf_shift) | position
        } else {
            let runs = self.changes[leaf];
            let preceding = runs & ((1 << position) - 1);
            ((runs >> 16) + preceding.count_ones()) as usize
        };
        self.leaves.get(index)
    }

    #[inline]
    fn get(&self, ch: char) -> usize {
        self.get_u32(ch as usize)
    }

    fn bytes(&self) -> usize {
        size_of_val(self.top.data)
            + size_of_val(self.middle.data)
            + size_of_val(self.leaves.data)
            + size_of_val(self.changes)
    }
}

const fn ascii_u8(trie: &Trie) -> [u8; 128] {
    let mut out = [0u8; 128];
    let mut i = 0;
    while i < 128 {
        out[i] = trie.get_u32(i) as u8;
        i += 1;
    }
    out
}

const fn ascii_u16(trie: &Trie) -> [u16; 128] {
    let mut out = [0u16; 128];
    let mut i = 0;
    while i < 128 {
        out[i] = trie.get_u32(i) as u16;
        i += 1;
    }
    out
}

static ASCII_LINE_BREAK: [u8; 128] = ascii_u8(&gen_lb::LINE_BREAK);
static ASCII_WIDTH: [u8; 128] = ascii_u8(&gen_lb::WIDTH);
static ASCII_GRAPHEME: [u8; 128] = ascii_u8(&gen_grapheme::GRAPHEME);
static ASCII_PICTOGRAPHIC: [u8; 128] = ascii_u8(&gen_grapheme::PICTOGRAPHIC);
static ASCII_BIDI: [u8; 128] = ascii_u8(&gen_bidi::BIDI);
static ASCII_BIDI_GLYPH: [u16; 128] = ascii_u16(&gen_bidi::BIDI_GLYPH);
static ASCII_SCRIPT: [u8; 128] = ascii_u8(&gen_script::SCRIPT);
static ASCII_SCRIPT_EXT: [u16; 128] = ascii_u16(&gen_script::SCRIPT_EXTENSIONS);

#[inline]
fn grapheme_raw(ch: char) -> usize {
    let cp = ch as usize;
    if cp < 128 {
        ASCII_GRAPHEME[cp] as usize
    } else {
        gen_grapheme::GRAPHEME.get(ch)
    }
}

/// The UAX #14 line break class before rule LB1 resolution.
#[inline]
pub fn line_break_class(ch: char) -> LineBreakClass {
    let cp = ch as usize;
    let idx = if cp < 128 {
        ASCII_LINE_BREAK[cp] as usize
    } else {
        gen_lb::LINE_BREAK.get(ch)
    };
    gen_lb::LINE_BREAK_VALUES[idx]
}

/// The UCD East Asian Width value.
#[inline]
pub fn east_asian_width(ch: char) -> EastAsianWidth {
    let cp = ch as usize;
    let idx = if cp < 128 {
        ASCII_WIDTH[cp] as usize
    } else {
        gen_lb::WIDTH.get(ch)
    };
    gen_lb::WIDTH_VALUES[idx]
}

/// Whether the UCD marks this code point as Extended_Pictographic.
#[inline]
pub fn is_extended_pictographic(ch: char) -> bool {
    let cp = ch as usize;
    if cp < 128 {
        ASCII_PICTOGRAPHIC[cp] != 0
    } else {
        gen_grapheme::PICTOGRAPHIC.get(ch) != 0
    }
}

/// Whether the general category is unassigned (Cn).
#[inline]
pub fn is_unassigned_cn(ch: char) -> bool {
    grapheme_raw(ch) >> 6 == 1
}

/// Whether the general category is initial or final punctuation (Pi or Pf).
#[inline]
pub fn is_pi_or_pf(ch: char) -> bool {
    grapheme_raw(ch) >> 6 == 2
}

/// Whether the general category is a nonspacing or spacing mark (Mn or Mc).
#[inline]
pub fn is_mn_or_mc(ch: char) -> bool {
    grapheme_raw(ch) >> 6 == 3
}

/// The UCD Indic Conjunct Break value.
#[inline]
pub fn indic_conjunct_break(ch: char) -> IndicConjunctBreak {
    gen_grapheme::INCB_VALUES[(grapheme_raw(ch) >> 4) & 0b11]
}

/// The UCD bidirectional class.
#[inline]
pub fn bidi_class(ch: char) -> BidiClass {
    let cp = ch as usize;
    let idx = if cp < 128 {
        ASCII_BIDI[cp] as usize
    } else {
        gen_bidi::BIDI.get(ch)
    };
    gen_bidi::BIDI_VALUES[idx]
}

#[inline]
fn bidi_mapping(ch: char) -> Option<i32> {
    let cp = ch as usize;
    let raw = if cp < 128 {
        ASCII_BIDI_GLYPH[cp] as usize
    } else {
        gen_bidi::BIDI_GLYPH.get(ch)
    };
    let index = raw.checked_sub(1)?;
    Some(gen_bidi::GLYPH_DELTAS[index])
}

#[inline]
fn mapped_glyph(ch: char, entry: i32) -> char {
    char::from_u32((ch as i32 + (entry >> 2)) as u32).expect("UCD mirroring glyph is a scalar")
}

/// The partner and type of a UAX #9 paired bracket.
#[inline]
pub fn bidi_bracket(ch: char) -> Option<(char, BidiBracketType)> {
    let entry = bidi_mapping(ch)?;
    let kind = match entry & 0b11 {
        1 => BidiBracketType::Open,
        2 => BidiBracketType::Close,
        _ => return None,
    };
    Some((mapped_glyph(ch, entry), kind))
}

/// The character used as this code point's bidirectional mirroring glyph.
#[inline]
pub fn bidi_mirroring_glyph(ch: char) -> Option<char> {
    Some(mapped_glyph(ch, bidi_mapping(ch)?))
}

/// The UCD Grapheme Cluster Break value.
#[inline]
pub fn grapheme_break_class(ch: char) -> GraphemeBreakClass {
    gen_grapheme::GRAPHEME_VALUES[grapheme_raw(ch) & 0b1111]
}

/// The UCD Script value.
#[inline]
pub fn script(ch: char) -> Script {
    let cp = ch as usize;
    let idx = if cp < 128 {
        ASCII_SCRIPT[cp] as usize
    } else {
        gen_script::SCRIPT.get(ch)
    };
    gen_script::SCRIPT_VALUES[idx]
}

/// Script_Extensions, including the implicit singleton for a Script value.
#[inline]
pub fn script_extensions(ch: char) -> &'static [Script] {
    let cp = ch as usize;
    let index = if cp < 128 {
        ASCII_SCRIPT_EXT[cp] as usize
    } else {
        gen_script::SCRIPT_EXTENSIONS.get(ch)
    };
    if index == 0 {
        let script = if cp < 128 {
            ASCII_SCRIPT[cp] as usize
        } else {
            gen_script::SCRIPT.get(ch)
        };
        return &gen_script::SCRIPT_VALUES[script..=script];
    }
    let start = usize::from(gen_script::SCRIPT_EXT_OFFSETS[index - 1]);
    let end = usize::from(gen_script::SCRIPT_EXT_OFFSETS[index]);
    &gen_script::SCRIPT_EXT_SCRIPTS[start..end]
}

/// The byte length of every generated static data array.
pub fn total_table_bytes() -> usize {
    gen_lb::table_bytes()
        + gen_bidi::table_bytes()
        + gen_grapheme::table_bytes()
        + gen_script::table_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_break_and_width() {
        assert_eq!(line_break_class('A'), LineBreakClass::AL);
        assert_eq!(line_break_class(' '), LineBreakClass::SP);
        assert_eq!(line_break_class('\u{2010}'), LineBreakClass::HH);
        assert_eq!(line_break_class('\u{20CF}'), LineBreakClass::PR);
        assert_eq!(line_break_class('\u{1F80C}'), LineBreakClass::XX);
        assert_eq!(line_break_class('\u{3FFFD}'), LineBreakClass::ID);
        assert_eq!(line_break_class('\u{3FFFE}'), LineBreakClass::XX);
        assert_eq!(east_asian_width('A'), EastAsianWidth::Na);
        assert_eq!(east_asian_width('é'), EastAsianWidth::A);
        assert_eq!(east_asian_width('界'), EastAsianWidth::W);
        assert_eq!(east_asian_width('\u{3FFFD}'), EastAsianWidth::W);
        assert_eq!(east_asian_width('\u{3FFFE}'), EastAsianWidth::N);
        assert_eq!(line_break_class('ก'), LineBreakClass::SA);
    }

    #[test]
    fn bidi_defaults_and_mappings() {
        assert_eq!(bidi_class('A'), BidiClass::L);
        assert_eq!(bidi_class('ا'), BidiClass::AL);
        assert_eq!(bidi_class('א'), BidiClass::R);
        assert_eq!(bidi_class('\u{0590}'), BidiClass::R);
        assert_eq!(bidi_class('\u{07BF}'), BidiClass::AL);
        assert_eq!(bidi_class('\u{20CF}'), BidiClass::ET);
        assert_eq!(bidi_bracket('('), Some((')', BidiBracketType::Open)));
        assert_eq!(bidi_bracket(')'), Some(('(', BidiBracketType::Close)));
        assert_eq!(
            bidi_bracket('\u{298D}'),
            Some(('\u{2990}', BidiBracketType::Open))
        );
        assert_eq!(bidi_mirroring_glyph('<'), Some('>'));
        assert_eq!(bidi_bracket('<'), None);
        assert_eq!(bidi_mirroring_glyph('A'), None);
    }

    #[test]
    fn grapheme_and_category_values() {
        assert_eq!(grapheme_break_class('é'), GraphemeBreakClass::Other);
        assert_eq!(grapheme_break_class('\u{301}'), GraphemeBreakClass::Extend);
        assert_eq!(grapheme_break_class('\u{200D}'), GraphemeBreakClass::ZWJ);
        assert!(is_extended_pictographic('👩'));
        assert!(is_extended_pictographic('💻'));
        assert!(!is_extended_pictographic('\u{200D}'));
        assert_eq!(
            grapheme_break_class('🇦'),
            GraphemeBreakClass::RegionalIndicator
        );
        assert_eq!(line_break_class('🇦'), LineBreakClass::RI);
        assert!(!is_extended_pictographic('🇦'));
        assert_eq!(indic_conjunct_break('क'), IndicConjunctBreak::Consonant);
        assert_eq!(indic_conjunct_break('\u{094D}'), IndicConjunctBreak::Linker);
        assert_eq!(indic_conjunct_break('\u{200D}'), IndicConjunctBreak::Extend);
        assert_eq!(indic_conjunct_break('A'), IndicConjunctBreak::None);
        assert!(is_unassigned_cn('\u{0378}'));
        assert!(is_unassigned_cn('\u{3FFFD}'));
        assert!(!is_unassigned_cn('\u{E000}'));
        assert!(is_pi_or_pf('“'));
        assert!(is_pi_or_pf('”'));
        assert!(!is_pi_or_pf('"'));
        assert!(is_mn_or_mc('\u{0301}'));
        assert!(is_mn_or_mc('\u{093E}'));
        assert!(!is_mn_or_mc('A'));
    }

    #[test]
    fn script_and_extensions() {
        assert_eq!(script('a'), Script::Latin);
        assert_eq!(script('é'), Script::Latin);
        assert_eq!(script('ا'), Script::Arabic);
        assert_eq!(script('א'), Script::Hebrew);
        assert_eq!(script('क'), Script::Devanagari);
        assert_eq!(script('ก'), Script::Thai);
        assert_eq!(script('界'), Script::Han);
        assert_eq!(script('ー'), Script::Common);
        assert_eq!(
            script_extensions('ー'),
            [Script::Hiragana, Script::Katakana]
        );
        assert_eq!(script_extensions('a'), [Script::Latin]);
        assert_eq!(script_extensions('\u{0378}'), [Script::Unknown]);
    }

    #[test]
    fn ascii_tables_match_tries_for_every_code_point() {
        for cp in 0u8..128 {
            let ch = cp as char;
            assert_eq!(
                ASCII_LINE_BREAK[cp as usize] as usize,
                gen_lb::LINE_BREAK.get(ch)
            );
            assert_eq!(ASCII_WIDTH[cp as usize] as usize, gen_lb::WIDTH.get(ch));
            assert_eq!(
                ASCII_GRAPHEME[cp as usize] as usize,
                gen_grapheme::GRAPHEME.get(ch)
            );
            assert_eq!(
                ASCII_PICTOGRAPHIC[cp as usize] as usize,
                gen_grapheme::PICTOGRAPHIC.get(ch)
            );
            assert_eq!(ASCII_BIDI[cp as usize] as usize, gen_bidi::BIDI.get(ch));
            assert_eq!(
                ASCII_BIDI_GLYPH[cp as usize] as usize,
                gen_bidi::BIDI_GLYPH.get(ch)
            );
            assert_eq!(
                ASCII_SCRIPT[cp as usize] as usize,
                gen_script::SCRIPT.get(ch)
            );
            assert_eq!(
                ASCII_SCRIPT_EXT[cp as usize] as usize,
                gen_script::SCRIPT_EXTENSIONS.get(ch)
            );
        }
    }

    #[test]
    fn version_and_table_budget() {
        assert_eq!(UNICODE_VERSION, "18.0.0");
        assert!((1..=60_000).contains(&total_table_bytes()));
    }
}

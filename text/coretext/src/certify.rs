//! Fail-closed OpenType table certification for Core Text safe break and
//! concatenation boundaries (LLP 1186.003 D3).
//!
//! Pure safe Rust over raw font table bytes fetched via `CTFontCopyTable`.
//! Any opaque AAT table (`morx`, `mort`, `kerx`), unknown lookup type, class-0
//! active rule, or truncated table fails closed to `FaceSafety::Unsafe`.
use crate::ffi::{CGGlyph, CtFont};
mod tables;
use tables::{parse_kern, parse_layout_table, u16_be, u32_be};

/// Compact glyph-ID bitset recording every glyph referenced by any multi-glyph
/// shaping lookup in `kern`, `GPOS`, or `GSUB`.
#[derive(Clone, Debug, Default)]
pub(crate) struct GlyphSet {
    words: Vec<u64>,
}

impl GlyphSet {
    fn insert(&mut self, gid: u16) {
        let idx = (gid as usize) >> 6;
        let bit = 1u64 << ((gid as usize) & 63);
        if idx >= self.words.len() {
            self.words.resize(idx + 1, 0);
        }
        self.words[idx] |= bit;
    }

    fn insert_range(&mut self, start: u16, end: u16) {
        if start > end {
            return;
        }
        let s_word = (start as usize) >> 6;
        let e_word = (end as usize) >> 6;
        if e_word >= self.words.len() {
            self.words.resize(e_word + 1, 0);
        }
        let s_bit = (start as usize) & 63;
        let e_bit = (end as usize) & 63;
        let low_mask = !0u64 << s_bit;
        let high_mask = if e_bit == 63 {
            !0u64
        } else {
            (1u64 << (e_bit + 1)) - 1
        };
        if s_word == e_word {
            self.words[s_word] |= low_mask & high_mask;
        } else {
            self.words[s_word] |= low_mask;
            for w in &mut self.words[s_word + 1..e_word] {
                *w = !0u64;
            }
            self.words[e_word] |= high_mask;
        }
    }

    fn union_from(&mut self, other: &Self) {
        if other.words.len() > self.words.len() {
            self.words.resize(other.words.len(), 0);
        }
        for (dst, &src) in self.words.iter_mut().zip(&other.words) {
            *dst |= src;
        }
    }

    #[inline]
    pub(crate) fn contains(&self, gid: u16) -> bool {
        let idx = (gid as usize) >> 6;
        self.words
            .get(idx)
            .is_some_and(|w| (*w & (1u64 << ((gid as usize) & 63))) != 0)
    }
}

/// Certification result for one font face, computed once per face and cached.
#[derive(Clone, Debug)]
pub(crate) enum FaceSafety {
    /// Face uses opaque AAT shaping tables (`morx`/`mort`/`kerx`), malformed
    /// tables, or universal class-0 rules: never certify interior boundaries.
    Unsafe,
    /// Face uses only inspectable OpenType tables (`kern`/`GPOS`/`GSUB`).
    ///
    /// - `touched` contains every glyph referenced by any non-space multi-glyph
    ///   lookup (`PairPos`, `CursivePos`, `Mark*`, `Context*`, `ChainContext*`,
    ///   `LigatureSubst`, `ReverseChain*`, `kern`).
    /// - When `space_gid` is known and absent from `touched` (i.e. absent from
    ///   every non-explicit lookup), `space_left_pairs` and `space_right_pairs`
    ///   record the exact glyphs paired with `space_gid` in `kern` format 0 or
    ///   `GPOS PairPos` format 1 (e.g. just 3 rare glyphs on SF Pro).
    OpenType {
        touched: GlyphSet,
        space_gid: Option<CGGlyph>,
        space_left_pairs: Vec<CGGlyph>,
        space_right_pairs: Vec<CGGlyph>,
        hyphen_gid: Option<CGGlyph>,
        /// Every glyph with a non-zero `kern` or `GPOS PairPos` adjustment after
        /// `hyphen_gid`; `None` when `hyphen_gid` participates in any non-`PairPos`
        /// multi-glyph lookup (`GSUB`, `Mark*`, `Cursive`, `Context*`, `ChainContext*`).
        hyphen_right_unsafe: Option<GlyphSet>,
        /// Every glyph that cannot serve as a clean line-start barrier (every glyph
        /// in `kern`/`PairPos`/`Cursive`/`MarkCoverage`/`Ligature`/`Context`/`Lookahead`/
        /// `Input` or non-outermost `ChainContext` backtrack); `None` if any multi-glyph
        /// lookup sets `IGNORE_BASE_GLYPHS`.
        barrier_unsafe: Option<GlyphSet>,
    },
}

/// Per-face certification and glyph left-sidebearing overhang cache.
pub(crate) struct FaceCert {
    pub(crate) safety: FaceSafety,
    /// Per-glyph overhang state indexed by `CGGlyph`:
    /// `0` = unqueried, `1` = zero left overhang (`origin.x >= -1e-3`),
    /// `2` = negative left overhang (`origin.x < -1e-3`).
    left_overhang: Vec<u8>,
}

impl FaceCert {
    pub(crate) fn analyze(font: &CtFont) -> Self {
        let safety = analyze_face_tables(font);
        Self {
            safety,
            left_overhang: Vec::new(),
        }
    }

    /// Returns `true` when `gid` never participates in any multi-glyph lookup
    /// (excluding explicit pairs with `space_gid` tracked separately).
    #[inline]
    pub(crate) fn is_glyph_untouched(&self, gid: CGGlyph) -> bool {
        match &self.safety {
            FaceSafety::Unsafe => false,
            FaceSafety::OpenType { touched, .. } => !touched.contains(gid),
        }
    }

    /// Returns `true` when a space boundary `(prev_gid, cur_gid)` where one side
    /// is `space_gid` has no explicit pair adjustment in `kern` fmt 0 / `PairPos` fmt 1.
    #[inline]
    pub(crate) fn is_space_pair_safe(
        &self,
        prev: CGGlyph,
        cur: CGGlyph,
        space_is_cur: bool,
    ) -> bool {
        match &self.safety {
            FaceSafety::Unsafe => false,
            FaceSafety::OpenType {
                touched,
                space_gid,
                space_left_pairs,
                space_right_pairs,
                ..
            } => {
                let s = if space_is_cur { cur } else { prev };
                if touched.contains(s) {
                    return false;
                }
                if *space_gid != Some(s) {
                    return false;
                }
                if space_is_cur {
                    !space_left_pairs.contains(&prev)
                } else {
                    !space_right_pairs.contains(&cur)
                }
            }
        }
    }

    /// Returns the face's `U+0020` glyph ID if the face is `FaceSafety::OpenType`
    /// and `space_gid` is untouched by all non-explicit-pair multi-glyph lookups.
    #[inline]
    pub(crate) fn opentype_safe_space_gid(&self) -> Option<CGGlyph> {
        match &self.safety {
            FaceSafety::OpenType {
                touched,
                space_gid: Some(sp),
                ..
            } if !touched.contains(*sp) => Some(*sp),
            _ => None,
        }
    }

    /// Returns `true` when breaking after `hyphen_gid` (`prev`) before `cur`
    /// has zero `GSUB`, contextual, or `kern`/`GPOS PairPos` interaction.
    #[inline]
    pub(crate) fn is_hyphen_right_safe(&self, prev: CGGlyph, cur: CGGlyph) -> bool {
        match &self.safety {
            FaceSafety::OpenType {
                hyphen_gid: Some(hy),
                hyphen_right_unsafe: Some(unsafe_right),
                ..
            } if *hy == prev => !unsafe_right.contains(cur),
            _ => false,
        }
    }

    /// Returns `true` when `cur` is a clean line-start barrier: no multi-glyph
    /// `kern`/`GPOS`/`GSUB` lookup can bridge a cut immediately before `cur`.
    #[inline]
    pub(crate) fn is_clean_base_barrier(&self, cur: CGGlyph) -> bool {
        match &self.safety {
            FaceSafety::OpenType {
                barrier_unsafe: Some(unsafe_set),
                ..
            } => !unsafe_set.contains(cur),
            _ => false,
        }
    }

    /// Returns `true` when `gid` is already cached with zero left overhang,
    /// `false` when cached with negative left overhang, or `None` if unqueried.
    #[inline]
    pub(crate) fn cached_zero_left_overhang(&self, gid: CGGlyph) -> Option<bool> {
        match self.left_overhang.get(gid as usize).copied().unwrap_or(0) {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        }
    }

    /// Queries left-sidebearing overhang for all uncached `gids` in one batched
    /// `CTFontGetBoundingRectsForGlyphs` call.
    pub(crate) fn ensure_left_overhangs(&mut self, font: &CtFont, missing: &[CGGlyph]) {
        if missing.is_empty() {
            return;
        }
        let max_gid = missing.iter().copied().max().unwrap_or(0) as usize;
        if max_gid >= self.left_overhang.len() {
            self.left_overhang.resize(max_gid + 1, 0);
        }
        let rects = font.bounding_rects(missing);
        for (&gid, rect) in missing.iter().zip(&rects) {
            self.left_overhang[gid as usize] = if rect.origin.x < -1e-3 { 2 } else { 1 };
        }
    }

    /// Returns `true` when `gid` has no negative left-sidebearing overhang.
    pub(crate) fn has_zero_left_overhang(&mut self, font: &CtFont, gid: CGGlyph) -> bool {
        if let Some(zero) = self.cached_zero_left_overhang(gid) {
            return zero;
        }
        self.ensure_left_overhangs(font, &[gid]);
        self.cached_zero_left_overhang(gid).unwrap_or(false)
    }
}

/// Inspects a font's tables and returns `FaceSafety::OpenType` only when every
/// shaping/positioning table on the face is fully parsed without opaque rules.
pub(crate) fn analyze_face_tables(font: &CtFont) -> FaceSafety {
    // Reject any face carrying Apple Advanced Typography shaping tables.
    if font.has_table(*b"morx") || font.has_table(*b"mort") || font.has_table(*b"kerx") {
        return FaceSafety::Unsafe;
    }
    let cmap_data = font.table(*b"cmap");
    let space_gid = cmap_data.as_ref().and_then(|d| cmap_gid(d.bytes(), 0x20));
    let hyphen_gid = cmap_data.as_ref().and_then(|d| cmap_gid(d.bytes(), 0x2D));
    let kern_data = font.table(*b"kern");
    let gpos_data = font.table(*b"GPOS");
    let gsub_data = font.table(*b"GSUB");
    analyze_raw_tables_with_hyphen(
        space_gid,
        hyphen_gid,
        kern_data.as_ref().map(|d| d.bytes()),
        gpos_data.as_ref().map(|d| d.bytes()),
        gsub_data.as_ref().map(|d| d.bytes()),
    )
}

struct TableAcc {
    touched: GlyphSet,
    non_pair_touched: GlyphSet,
    barrier_unsafe: GlyphSet,
    barrier_valid: bool,
    space_gid: Option<CGGlyph>,
    space_left: Vec<CGGlyph>,
    space_right: Vec<CGGlyph>,
    hyphen_gid: Option<CGGlyph>,
    hyphen_right_unsafe: GlyphSet,
    hyphen_pair_opaque: bool,
}

impl TableAcc {
    fn new(space_gid: Option<CGGlyph>, hyphen_gid: Option<CGGlyph>) -> Self {
        Self {
            touched: GlyphSet::default(),
            non_pair_touched: GlyphSet::default(),
            barrier_unsafe: GlyphSet::default(),
            barrier_valid: true,
            space_gid,
            space_left: Vec::new(),
            space_right: Vec::new(),
            hyphen_gid,
            hyphen_right_unsafe: GlyphSet::default(),
            hyphen_pair_opaque: false,
        }
    }

    #[inline]
    fn record_pair(&mut self, left: CGGlyph, right: CGGlyph) {
        self.barrier_unsafe.insert(left);
        self.barrier_unsafe.insert(right);
        if self.hyphen_gid == Some(left) {
            self.hyphen_right_unsafe.insert(right);
        }
        if let Some(sp) = self.space_gid {
            if left == sp {
                if !self.space_right.contains(&right) {
                    self.space_right.push(right);
                }
                return;
            }
            if right == sp {
                if !self.space_left.contains(&left) {
                    self.space_left.push(left);
                }
                return;
            }
        }
        self.touched.insert(left);
        self.touched.insert(right);
    }
}

/// Pure byte-slice table analyzer (exposed to unit & seeded mutant tests).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn analyze_raw_tables(
    space_gid: Option<CGGlyph>,
    kern: Option<&[u8]>,
    gpos: Option<&[u8]>,
    gsub: Option<&[u8]>,
) -> FaceSafety {
    analyze_raw_tables_with_hyphen(space_gid, None, kern, gpos, gsub)
}

pub(crate) fn analyze_raw_tables_with_hyphen(
    space_gid: Option<CGGlyph>,
    hyphen_gid: Option<CGGlyph>,
    kern: Option<&[u8]>,
    gpos: Option<&[u8]>,
    gsub: Option<&[u8]>,
) -> FaceSafety {
    let mut acc = TableAcc::new(space_gid, hyphen_gid);
    if let Some(bytes) = kern {
        if !parse_kern(bytes, &mut acc) {
            return FaceSafety::Unsafe;
        }
    }
    if let Some(bytes) = gpos {
        if !parse_layout_table(bytes, true, &mut acc) {
            return FaceSafety::Unsafe;
        }
    }
    if let Some(bytes) = gsub {
        if !parse_layout_table(bytes, false, &mut acc) {
            return FaceSafety::Unsafe;
        }
    }
    let hyphen_right_unsafe = hyphen_gid
        .filter(|&hy| !acc.hyphen_pair_opaque && !acc.non_pair_touched.contains(hy))
        .map(|_| acc.hyphen_right_unsafe);
    let barrier_unsafe = acc.barrier_valid.then_some(acc.barrier_unsafe);
    FaceSafety::OpenType {
        touched: acc.touched,
        space_gid,
        space_left_pairs: acc.space_left,
        space_right_pairs: acc.space_right,
        hyphen_gid,
        hyphen_right_unsafe,
        barrier_unsafe,
    }
}

/// Looks up the glyph ID of Unicode scalar `cp` from a font's `cmap` table
/// (Unicode BMP format 4 or full-repertoire format 12).
pub(crate) fn cmap_gid(data: &[u8], cp: u32) -> Option<CGGlyph> {
    let num_tables = u16_be(data, 2)? as usize;
    for i in 0..num_tables {
        let rec = 4 + i * 8;
        let platform = u16_be(data, rec)?;
        let encoding = u16_be(data, rec + 2)?;
        // Unicode (0) or Windows Unicode BMP/full (3, 1 or 3, 10).
        let is_unicode = platform == 0 || (platform == 3 && (encoding == 1 || encoding == 10));
        if !is_unicode {
            continue;
        }
        let off = u32_be(data, rec + 4)? as usize;
        let fmt = u16_be(data, off)?;
        if fmt == 4 && cp <= 0xFFFF {
            let target = cp as u16;
            let seg_count = (u16_be(data, off + 6)? / 2) as usize;
            let end_codes = off + 14;
            let start_codes = end_codes + seg_count * 2 + 2;
            let id_deltas = start_codes + seg_count * 2;
            let id_range_offsets = id_deltas + seg_count * 2;
            for s in 0..seg_count {
                let end = u16_be(data, end_codes + s * 2)?;
                if end < target {
                    continue;
                }
                let start = u16_be(data, start_codes + s * 2)?;
                if start > target {
                    break;
                }
                let range_off = u16_be(data, id_range_offsets + s * 2)? as usize;
                let gid = if range_off == 0 {
                    let delta = u16_be(data, id_deltas + s * 2)?;
                    target.wrapping_add(delta)
                } else {
                    let addr = id_range_offsets + s * 2 + range_off + (target - start) as usize * 2;
                    let g = u16_be(data, addr)?;
                    if g == 0 {
                        0
                    } else {
                        g.wrapping_add(u16_be(data, id_deltas + s * 2)?)
                    }
                };
                if gid != 0 {
                    return Some(gid);
                }
            }
        } else if fmt == 12 {
            let num_groups = u32_be(data, off + 12)? as usize;
            for g in 0..num_groups {
                let base = off + 16 + g * 12;
                let start = u32_be(data, base)?;
                let end = u32_be(data, base + 4)?;
                if cp >= start && cp <= end {
                    let start_gid = u32_be(data, base + 8)?;
                    let gid = start_gid + (cp - start);
                    return CGGlyph::try_from(gid).ok().filter(|&v| v != 0);
                }
            }
        }
    }
    None
}

/// Builds a 128-bit coverage mask of printable ASCII bytes (`0x20..=0x7E`)
/// mapped to a non-zero glyph ID in a Unicode `cmap` format 4 or format 12 table.
pub(crate) fn cmap_ascii_mask(data: &[u8]) -> Option<[u64; 2]> {
    let num_tables = u16_be(data, 2)? as usize;
    for i in 0..num_tables {
        let rec = 4 + i * 8;
        let platform = u16_be(data, rec)?;
        let encoding = u16_be(data, rec + 2)?;
        let is_unicode = platform == 0 || (platform == 3 && (encoding == 1 || encoding == 10));
        if !is_unicode {
            continue;
        }
        let off = u32_be(data, rec + 4)? as usize;
        let fmt = u16_be(data, off)?;
        let mut mask = [0u64; 2];
        if fmt == 4 {
            let seg_count = (u16_be(data, off + 6)? / 2) as usize;
            let end_codes = off + 14;
            let start_codes = end_codes + seg_count * 2 + 2;
            let id_deltas = start_codes + seg_count * 2;
            let id_range_offsets = id_deltas + seg_count * 2;
            for s in 0..seg_count {
                let end = u16_be(data, end_codes + s * 2)?;
                if end < 0x20 {
                    continue;
                }
                let start = u16_be(data, start_codes + s * 2)?;
                if start > 0x7E {
                    break;
                }
                let range_off = u16_be(data, id_range_offsets + s * 2)? as usize;
                let delta = u16_be(data, id_deltas + s * 2)?;
                let lo = start.max(0x20);
                let hi = end.min(0x7E);
                for code in lo..=hi {
                    let gid = if range_off == 0 {
                        code.wrapping_add(delta)
                    } else {
                        let addr =
                            id_range_offsets + s * 2 + range_off + (code - start) as usize * 2;
                        let g = u16_be(data, addr)?;
                        if g == 0 {
                            0
                        } else {
                            g.wrapping_add(delta)
                        }
                    };
                    if gid != 0 {
                        mask[(code as usize) >> 6] |= 1u64 << ((code as usize) & 63);
                    }
                }
            }
            return Some(mask);
        } else if fmt == 12 {
            let num_groups = u32_be(data, off + 12)? as usize;
            for g in 0..num_groups {
                let base = off + 16 + g * 12;
                let start = u32_be(data, base)?;
                let end = u32_be(data, base + 4)?;
                if end < 0x20 {
                    continue;
                }
                if start > 0x7E {
                    break;
                }
                let start_gid = u32_be(data, base + 8)?;
                let lo = start.max(0x20);
                let hi = end.min(0x7E);
                for code in lo..=hi {
                    let gid = start_gid + (code - start);
                    if CGGlyph::try_from(gid).is_ok_and(|v| v != 0) {
                        mask[(code as usize) >> 6] |= 1u64 << ((code as usize) & 63);
                    }
                }
            }
            return Some(mask);
        }
    }
    None
}

/// Whether `ch` is a non-punctuation CJK/kana base scalar safe for slicing an
/// already-shaped LTR OpenType `CTRun` when `FaceCert` proves both glyphs are
/// untouched by `kern`/`GPOS`/`GSUB` and the right glyph has zero left overhang.
#[inline]
pub(crate) fn is_safe_cjk_or_kana_slice(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3041..=0x3096
            | 0x30A1..=0x30FA
            | 0x30FC
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7A3
    )
}

/// Whether `ch` is a non-decomposing Thai base consonant or spacing vowel
/// (excluding U+0E33 SARA AM, combining marks, and punctuation).
#[inline]
pub(crate) fn is_safe_thai_base(ch: char) -> bool {
    matches!(ch as u32, 0x0E01..=0x0E2E | 0x0E30 | 0x0E32 | 0x0E40..=0x0E45)
}

/// Whether `ch` can safely sit adjacent to an ASCII space boundary without
/// triggering Core Text line-end punctuation compression, combining mark
/// attachment, joining-script shaping, or invisible control re-emission.
/// Strict fail-closed whitelist of non-joining letters, digits, and ASCII.
#[inline]
pub(crate) fn is_safe_space_neighbor(ch: char) -> bool {
    let u = ch as u32;
    matches!(
        u,
        // Printable ASCII (letters, digits, ASCII punctuation, space).
        0x0020..=0x007E
            // Latin-1 / Latin Extended letters (no soft hyphen 0xAD or NBSP 0xA0).
            | 0x00C0..=0x00D6
            | 0x00D8..=0x00F6
            | 0x00F8..=0x024F
            // Greek & Cyrillic base letters (no combining marks).
            | 0x0370..=0x03FF
            | 0x0400..=0x0482
            | 0x048A..=0x04FF
            // Common Western dashes, quotes, ellipsis.
            | 0x2010..=0x2027
            // Han ideographs & Hangul syllables (no CJK punctuation or kana).
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7A3
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Seeded W1 check: a synthetic `kern` format-0 table kerning glyph 3 (space)
    /// marks glyph 3 as touched so space boundaries are refused, whereas a table
    /// kerning only glyphs (40, 41) leaves glyph 3 untouched.
    #[test]
    fn seeded_kern_touching_space_is_refused() {
        let make_kern = |left: u16, right: u16, val: i16| -> Vec<u8> {
            let mut buf = Vec::new();
            buf.extend_from_slice(&0u16.to_be_bytes()); // version 0
            buf.extend_from_slice(&1u16.to_be_bytes()); // 1 subtable
            buf.extend_from_slice(&0u16.to_be_bytes()); // subtable version
            buf.extend_from_slice(&20u16.to_be_bytes()); // subtable length (6 + 8 + 6)
            buf.extend_from_slice(&0x0001u16.to_be_bytes()); // format 0, horizontal
            buf.extend_from_slice(&1u16.to_be_bytes()); // nPairs = 1
            buf.extend_from_slice(&0u16.to_be_bytes()); // searchRange
            buf.extend_from_slice(&0u16.to_be_bytes()); // entrySelector
            buf.extend_from_slice(&0u16.to_be_bytes()); // rangeShift
            buf.extend_from_slice(&left.to_be_bytes());
            buf.extend_from_slice(&right.to_be_bytes());
            buf.extend_from_slice(&val.to_be_bytes());
            buf
        };

        let clean = make_kern(40, 41, -30);
        match analyze_raw_tables(Some(3), Some(&clean), None, None) {
            FaceSafety::OpenType {
                touched,
                space_left_pairs,
                space_right_pairs,
                ..
            } => {
                assert!(touched.contains(40));
                assert!(touched.contains(41));
                assert!(!touched.contains(3));
                assert!(space_left_pairs.is_empty());
                assert!(space_right_pairs.is_empty());
            }
            FaceSafety::Unsafe => panic!("expected clean OpenType kern table"),
        }

        let kerned_space = make_kern(40, 3, -25);
        match analyze_raw_tables(Some(3), Some(&kerned_space), None, None) {
            FaceSafety::OpenType {
                space_left_pairs, ..
            } => {
                assert!(
                    space_left_pairs.contains(&40),
                    "kerned space pair (40, 3) must be recorded and refused"
                );
            }
            FaceSafety::Unsafe => panic!("expected parsed OpenType kern table"),
        }

        // Truncated table fails closed.
        assert!(matches!(
            analyze_raw_tables(Some(3), Some(&kerned_space[..10]), None, None),
            FaceSafety::Unsafe
        ));
    }
}

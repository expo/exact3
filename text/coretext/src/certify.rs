//! Fail-closed OpenType table certification for Core Text safe break and
//! concatenation boundaries (LLP 1186.003 D3).
//!
//! Pure safe Rust over raw font table bytes fetched via `CTFontCopyTable`.
//! Any opaque AAT table (`morx`, `mort`, `kerx`), unknown lookup type, class-0
//! active rule, or truncated table fails closed to `FaceSafety::Unsafe`.
use crate::ffi::{CGGlyph, CtFont};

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
    let space_gid = font.table(*b"cmap").and_then(|d| cmap_space_gid(d.bytes()));
    let kern_data = font.table(*b"kern");
    let gpos_data = font.table(*b"GPOS");
    let gsub_data = font.table(*b"GSUB");
    analyze_raw_tables(
        space_gid,
        kern_data.as_ref().map(|d| d.bytes()),
        gpos_data.as_ref().map(|d| d.bytes()),
        gsub_data.as_ref().map(|d| d.bytes()),
    )
}

struct PairFilter {
    space_gid: Option<CGGlyph>,
    space_left: Vec<CGGlyph>,
    space_right: Vec<CGGlyph>,
}

impl PairFilter {
    #[inline]
    fn record(&mut self, left: CGGlyph, right: CGGlyph, touched: &mut GlyphSet) {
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
        touched.insert(left);
        touched.insert(right);
    }
}

/// Pure byte-slice table analyzer (exposed to unit & seeded mutant tests).
pub(crate) fn analyze_raw_tables(
    space_gid: Option<CGGlyph>,
    kern: Option<&[u8]>,
    gpos: Option<&[u8]>,
    gsub: Option<&[u8]>,
) -> FaceSafety {
    let mut touched = GlyphSet::default();
    let mut pairs = PairFilter {
        space_gid,
        space_left: Vec::new(),
        space_right: Vec::new(),
    };
    if let Some(bytes) = kern {
        if !parse_kern(bytes, &mut touched, &mut pairs) {
            return FaceSafety::Unsafe;
        }
    }
    if let Some(bytes) = gpos {
        if !parse_layout_table(bytes, true, &mut touched, &mut pairs) {
            return FaceSafety::Unsafe;
        }
    }
    if let Some(bytes) = gsub {
        if !parse_layout_table(bytes, false, &mut touched, &mut pairs) {
            return FaceSafety::Unsafe;
        }
    }
    FaceSafety::OpenType {
        touched,
        space_gid,
        space_left_pairs: pairs.space_left,
        space_right_pairs: pairs.space_right,
    }
}

/// Looks up the glyph ID of ASCII space (`U+0020`) from a font's `cmap` table
/// (Unicode BMP format 4 or full-repertoire format 12).
fn cmap_space_gid(data: &[u8]) -> Option<CGGlyph> {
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
                if start > 0x20 {
                    break;
                }
                let range_off = u16_be(data, id_range_offsets + s * 2)? as usize;
                let gid = if range_off == 0 {
                    let delta = u16_be(data, id_deltas + s * 2)?;
                    0x20u16.wrapping_add(delta)
                } else {
                    let addr = id_range_offsets + s * 2 + range_off + (0x20 - start as usize) * 2;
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
                if 0x20 >= start && 0x20 <= end {
                    let start_gid = u32_be(data, base + 8)?;
                    let gid = start_gid + (0x20 - start);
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

/// Whether `ch` is a Han ideograph or Hangul syllable (excluding all kana,
/// punctuation, symbols, marks, and controls).
#[inline]
pub(crate) fn is_safe_ideograph_or_hangul(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7A3
    )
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

#[inline]
fn u16_be(data: &[u8], off: usize) -> Option<u16> {
    let slice = data.get(off..off + 2)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

#[inline]
fn i16_be(data: &[u8], off: usize) -> Option<i16> {
    u16_be(data, off).map(|v| v as i16)
}

#[inline]
fn u32_be(data: &[u8], off: usize) -> Option<u32> {
    let slice = data.get(off..off + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn parse_kern(data: &[u8], touched: &mut GlyphSet, pairs: &mut PairFilter) -> bool {
    let Some(version) = u16_be(data, 0) else {
        return false;
    };
    let (mut off, n_tables, apple_header) = if version == 0 {
        let Some(n) = u16_be(data, 2) else {
            return false;
        };
        (4usize, n as usize, false)
    } else if version == 1 && u16_be(data, 2) == Some(0) {
        let Some(n) = u32_be(data, 4) else {
            return false;
        };
        (8usize, n as usize, true)
    } else {
        return false;
    };

    for _ in 0..n_tables {
        let (sub_len, format, body_off) = if apple_header {
            let Some(len) = u32_be(data, off) else {
                return false;
            };
            let Some(cov) = u16_be(data, off + 4) else {
                return false;
            };
            let fmt = (cov & 0x00FF) as u8;
            // Reject vertical or cross-stream subtables only if format != 0.
            (len as usize, fmt, off + 8)
        } else {
            let Some(len) = u16_be(data, off + 2) else {
                return false;
            };
            let Some(cov) = u16_be(data, off + 4) else {
                return false;
            };
            let fmt = (cov >> 8) as u8;
            (len as usize, fmt, off + 6)
        };
        if sub_len < (body_off - off) || off + sub_len > data.len() {
            return false;
        }
        if format != 0 {
            // Format 2/3 class or state-table kerning: fail closed.
            return false;
        }
        let Some(n_pairs) = u16_be(data, body_off) else {
            return false;
        };
        let pairs_start = body_off + 8;
        let needed = pairs_start.checked_add(n_pairs as usize * 6);
        if needed.is_none_or(|end| end > off + sub_len) {
            return false;
        }
        for i in 0..n_pairs as usize {
            let p = pairs_start + i * 6;
            let (Some(left), Some(right), Some(val)) =
                (u16_be(data, p), u16_be(data, p + 2), i16_be(data, p + 4))
            else {
                return false;
            };
            if val != 0 {
                pairs.record(left, right, touched);
            }
        }
        off += sub_len;
    }
    true
}

fn parse_layout_table(
    data: &[u8],
    is_gpos: bool,
    touched: &mut GlyphSet,
    pairs: &mut PairFilter,
) -> bool {
    let Some(major) = u16_be(data, 0) else {
        return false;
    };
    if major != 1 {
        return false;
    }
    let Some(lookup_list_off) = u16_be(data, 8).map(usize::from) else {
        return false;
    };
    if lookup_list_off == 0 {
        return true;
    }
    let Some(lookup_count) = u16_be(data, lookup_list_off) else {
        return false;
    };
    for i in 0..lookup_count as usize {
        let Some(rel) = u16_be(data, lookup_list_off + 2 + i * 2) else {
            return false;
        };
        let lookup_off = lookup_list_off + usize::from(rel);
        let Some(lookup_type) = u16_be(data, lookup_off) else {
            return false;
        };
        let Some(sub_count) = u16_be(data, lookup_off + 4) else {
            return false;
        };
        for s in 0..sub_count as usize {
            let Some(sub_rel) = u16_be(data, lookup_off + 6 + s * 2) else {
                return false;
            };
            let mut sub_off = lookup_off + usize::from(sub_rel);
            let mut real_type = lookup_type;
            let ext_type = if is_gpos { 9 } else { 7 };
            if real_type == ext_type {
                let Some(fmt) = u16_be(data, sub_off) else {
                    return false;
                };
                if fmt != 1 {
                    return false;
                }
                let Some(ext_lt) = u16_be(data, sub_off + 2) else {
                    return false;
                };
                let Some(ext_rel) = u32_be(data, sub_off + 4) else {
                    return false;
                };
                real_type = ext_lt;
                let Some(resolved) = sub_off.checked_add(ext_rel as usize) else {
                    return false;
                };
                sub_off = resolved;
            }
            let ok = if is_gpos {
                parse_gpos_subtable(data, real_type, sub_off, touched, pairs)
            } else {
                parse_gsub_subtable(data, real_type, sub_off, touched)
            };
            if !ok {
                return false;
            }
        }
    }
    true
}

fn parse_coverage(data: &[u8], off: usize, touched: &mut GlyphSet) -> bool {
    let Some(fmt) = u16_be(data, off) else {
        return false;
    };
    match fmt {
        1 => {
            let Some(count) = u16_be(data, off + 2) else {
                return false;
            };
            for i in 0..count as usize {
                let Some(gid) = u16_be(data, off + 4 + i * 2) else {
                    return false;
                };
                touched.insert(gid);
            }
            true
        }
        2 => {
            let Some(count) = u16_be(data, off + 2) else {
                return false;
            };
            for i in 0..count as usize {
                let base = off + 4 + i * 6;
                let (Some(start), Some(end)) = (u16_be(data, base), u16_be(data, base + 2)) else {
                    return false;
                };
                touched.insert_range(start, end);
            }
            true
        }
        _ => false,
    }
}

/// Marks every glyph explicitly assigned a non-zero class in `ClassDef`.
fn parse_class_def(data: &[u8], off: usize, touched: &mut GlyphSet) -> bool {
    let Some(fmt) = u16_be(data, off) else {
        return false;
    };
    match fmt {
        1 => {
            let (Some(start), Some(count)) = (u16_be(data, off + 2), u16_be(data, off + 4)) else {
                return false;
            };
            for i in 0..count as usize {
                let Some(cls) = u16_be(data, off + 6 + i * 2) else {
                    return false;
                };
                if cls != 0 {
                    let Some(gid) = start.checked_add(i as u16) else {
                        return false;
                    };
                    touched.insert(gid);
                }
            }
            true
        }
        2 => {
            let Some(count) = u16_be(data, off + 2) else {
                return false;
            };
            for i in 0..count as usize {
                let base = off + 4 + i * 6;
                let (Some(start), Some(end), Some(cls)) = (
                    u16_be(data, base),
                    u16_be(data, base + 2),
                    u16_be(data, base + 4),
                ) else {
                    return false;
                };
                if cls != 0 {
                    touched.insert_range(start, end);
                }
            }
            true
        }
        _ => false,
    }
}

#[inline]
fn value_record_bytes(format: u16) -> usize {
    (format.count_ones() as usize) * 2
}

#[inline]
fn value_record_nonzero(data: &[u8], off: usize, bytes: usize) -> Option<bool> {
    let slice = data.get(off..off + bytes)?;
    Some(slice.iter().any(|&b| b != 0))
}

fn collect_coverage_gids(data: &[u8], off: usize, out: &mut Vec<u16>) -> bool {
    let Some(fmt) = u16_be(data, off) else {
        return false;
    };
    match fmt {
        1 => {
            let Some(count) = u16_be(data, off + 2) else {
                return false;
            };
            out.reserve(count as usize);
            for i in 0..count as usize {
                let Some(gid) = u16_be(data, off + 4 + i * 2) else {
                    return false;
                };
                out.push(gid);
            }
            true
        }
        2 => {
            let Some(count) = u16_be(data, off + 2) else {
                return false;
            };
            for i in 0..count as usize {
                let base = off + 4 + i * 6;
                let (Some(start), Some(end)) = (u16_be(data, base), u16_be(data, base + 2)) else {
                    return false;
                };
                if start > end {
                    return false;
                }
                for gid in start..=end {
                    out.push(gid);
                }
            }
            true
        }
        _ => false,
    }
}

fn parse_gpos_subtable(
    data: &[u8],
    lookup_type: u16,
    off: usize,
    touched: &mut GlyphSet,
    pairs: &mut PairFilter,
) -> bool {
    match lookup_type {
        // Type 1: SinglePos is 1-glyph independent of neighbors.
        1 => true,
        // Type 2: PairPos (kerning & pair positioning).
        2 => {
            let Some(fmt) = u16_be(data, off) else {
                return false;
            };
            let Some(cov_rel) = u16_be(data, off + 2) else {
                return false;
            };
            let (Some(vf1), Some(vf2)) = (u16_be(data, off + 4), u16_be(data, off + 6)) else {
                return false;
            };
            let sz1 = value_record_bytes(vf1);
            let sz2 = value_record_bytes(vf2);
            match fmt {
                1 => {
                    let mut first_gids = Vec::new();
                    if !collect_coverage_gids(data, off + usize::from(cov_rel), &mut first_gids) {
                        return false;
                    }
                    let Some(set_count) = u16_be(data, off + 8) else {
                        return false;
                    };
                    if usize::from(set_count) > first_gids.len() {
                        return false;
                    }
                    let rec_size = 2 + sz1 + sz2;
                    let sp = pairs.space_gid;
                    for i in 0..set_count as usize {
                        let first = first_gids[i];
                        let Some(set_rel) = u16_be(data, off + 10 + i * 2) else {
                            return false;
                        };
                        let set_off = off + usize::from(set_rel);
                        let Some(pair_count) = u16_be(data, set_off) else {
                            return false;
                        };
                        let pair_count = pair_count as usize;
                        let table_start = set_off + 2;
                        let Some(table_end) = table_start.checked_add(pair_count * rec_size) else {
                            return false;
                        };
                        if table_end > data.len() {
                            return false;
                        }
                        if pair_count == 0 {
                            continue;
                        }
                        let first_is_space = sp == Some(first);
                        if !first_is_space {
                            touched.insert(first);
                        }
                        let mut rec = table_start;
                        for _ in 0..pair_count {
                            let second = u16::from_be_bytes([data[rec], data[rec + 1]]);
                            if first_is_space || sp == Some(second) {
                                if data[rec + 2..rec + rec_size].iter().any(|&b| b != 0) {
                                    pairs.record(first, second, touched);
                                }
                            } else {
                                touched.insert(second);
                            }
                            rec += rec_size;
                        }
                    }
                    true
                }
                2 => {
                    if !parse_coverage(data, off + usize::from(cov_rel), touched) {
                        return false;
                    }
                    let (Some(cd1_rel), Some(cd2_rel), Some(c1_cnt), Some(c2_cnt)) = (
                        u16_be(data, off + 8),
                        u16_be(data, off + 10),
                        u16_be(data, off + 12),
                        u16_be(data, off + 14),
                    ) else {
                        return false;
                    };
                    if !parse_class_def(data, off + usize::from(cd1_rel), touched)
                        || !parse_class_def(data, off + usize::from(cd2_rel), touched)
                    {
                        return false;
                    }
                    // Verify class 0 in ClassDef2 has no non-zero adjustments;
                    // class 0 matches all unenumerated glyphs (including space).
                    let rec_size = sz1 + sz2;
                    let row_size = usize::from(c2_cnt) * rec_size;
                    let records_off = off + 16;
                    if c2_cnt > 0 {
                        for c1 in 0..usize::from(c1_cnt) {
                            let cell0 = records_off + c1 * row_size;
                            if value_record_nonzero(data, cell0, rec_size).unwrap_or(true) {
                                return false;
                            }
                        }
                    }
                    true
                }
                _ => false,
            }
        }
        // Type 3: CursivePos.
        3 => {
            let Some(cov_rel) = u16_be(data, off + 2) else {
                return false;
            };
            parse_coverage(data, off + usize::from(cov_rel), touched)
        }
        // Types 4, 5, 6: MarkBase, MarkLig, MarkMark (two coverages at +2 and +4).
        4..=6 => {
            let (Some(c1), Some(c2)) = (u16_be(data, off + 2), u16_be(data, off + 4)) else {
                return false;
            };
            parse_coverage(data, off + usize::from(c1), touched)
                && parse_coverage(data, off + usize::from(c2), touched)
        }
        // Type 7: ContextPos.
        7 => parse_context_subtable(data, off, touched),
        // Type 8: ChainContextPos.
        8 => parse_chain_context_subtable(data, off, touched),
        _ => false,
    }
}

fn parse_gsub_subtable(data: &[u8], lookup_type: u16, off: usize, touched: &mut GlyphSet) -> bool {
    match lookup_type {
        // Types 1, 2, 3: SingleSubst, MultipleSubst, AlternateSubst (1-glyph input).
        1..=3 => true,
        // Type 4: LigatureSubst.
        4 => {
            let (Some(fmt), Some(cov_rel), Some(set_count)) = (
                u16_be(data, off),
                u16_be(data, off + 2),
                u16_be(data, off + 4),
            ) else {
                return false;
            };
            if fmt != 1 || !parse_coverage(data, off + usize::from(cov_rel), touched) {
                return false;
            }
            for i in 0..set_count as usize {
                let Some(set_rel) = u16_be(data, off + 6 + i * 2) else {
                    return false;
                };
                let set_off = off + usize::from(set_rel);
                let Some(lig_count) = u16_be(data, set_off) else {
                    return false;
                };
                for j in 0..lig_count as usize {
                    let Some(lig_rel) = u16_be(data, set_off + 2 + j * 2) else {
                        return false;
                    };
                    let lig_off = set_off + usize::from(lig_rel);
                    let Some(comp_count) = u16_be(data, lig_off + 2) else {
                        return false;
                    };
                    for k in 0..comp_count.saturating_sub(1) as usize {
                        let Some(gid) = u16_be(data, lig_off + 4 + k * 2) else {
                            return false;
                        };
                        touched.insert(gid);
                    }
                }
            }
            true
        }
        // Type 5: ContextSubst.
        5 => parse_context_subtable(data, off, touched),
        // Type 6: ChainContextSubst.
        6 => parse_chain_context_subtable(data, off, touched),
        // Type 8: ReverseChainSingleSubst.
        8 => {
            let (Some(fmt), Some(cov_rel)) = (u16_be(data, off), u16_be(data, off + 2)) else {
                return false;
            };
            if fmt != 1 || !parse_coverage(data, off + usize::from(cov_rel), touched) {
                return false;
            }
            let Some(back_cnt) = u16_be(data, off + 4) else {
                return false;
            };
            let mut cur = off + 6;
            for _ in 0..back_cnt as usize {
                let Some(rel) = u16_be(data, cur) else {
                    return false;
                };
                if !parse_coverage(data, off + usize::from(rel), touched) {
                    return false;
                }
                cur += 2;
            }
            let Some(look_cnt) = u16_be(data, cur) else {
                return false;
            };
            cur += 2;
            for _ in 0..look_cnt as usize {
                let Some(rel) = u16_be(data, cur) else {
                    return false;
                };
                if !parse_coverage(data, off + usize::from(rel), touched) {
                    return false;
                }
                cur += 2;
            }
            true
        }
        _ => false,
    }
}

fn parse_context_subtable(data: &[u8], off: usize, touched: &mut GlyphSet) -> bool {
    let Some(fmt) = u16_be(data, off) else {
        return false;
    };
    match fmt {
        1 => {
            let (Some(cov_rel), Some(set_cnt)) = (u16_be(data, off + 2), u16_be(data, off + 4))
            else {
                return false;
            };
            if !parse_coverage(data, off + usize::from(cov_rel), touched) {
                return false;
            }
            for i in 0..set_cnt as usize {
                let Some(set_rel) = u16_be(data, off + 6 + i * 2) else {
                    return false;
                };
                if set_rel == 0 {
                    continue;
                }
                let set_off = off + usize::from(set_rel);
                let Some(rule_cnt) = u16_be(data, set_off) else {
                    return false;
                };
                for j in 0..rule_cnt as usize {
                    let Some(rule_rel) = u16_be(data, set_off + 2 + j * 2) else {
                        return false;
                    };
                    let rule_off = set_off + usize::from(rule_rel);
                    let Some(glyph_cnt) = u16_be(data, rule_off) else {
                        return false;
                    };
                    for k in 0..glyph_cnt.saturating_sub(1) as usize {
                        let Some(gid) = u16_be(data, rule_off + 4 + k * 2) else {
                            return false;
                        };
                        touched.insert(gid);
                    }
                }
            }
            true
        }
        2 => {
            let (Some(cov_rel), Some(cd_rel), Some(set_cnt)) = (
                u16_be(data, off + 2),
                u16_be(data, off + 4),
                u16_be(data, off + 6),
            ) else {
                return false;
            };
            if !parse_coverage(data, off + usize::from(cov_rel), touched)
                || !parse_class_def(data, off + usize::from(cd_rel), touched)
            {
                return false;
            }
            // Fail closed if any class rule references class 0.
            for i in 0..set_cnt as usize {
                let Some(set_rel) = u16_be(data, off + 8 + i * 2) else {
                    return false;
                };
                if set_rel == 0 {
                    continue;
                }
                if i == 0 {
                    return false;
                }
                let set_off = off + usize::from(set_rel);
                let Some(rule_cnt) = u16_be(data, set_off) else {
                    return false;
                };
                for j in 0..rule_cnt as usize {
                    let Some(rule_rel) = u16_be(data, set_off + 2 + j * 2) else {
                        return false;
                    };
                    let rule_off = set_off + usize::from(rule_rel);
                    let Some(glyph_cnt) = u16_be(data, rule_off) else {
                        return false;
                    };
                    for k in 0..glyph_cnt.saturating_sub(1) as usize {
                        if u16_be(data, rule_off + 4 + k * 2) == Some(0) {
                            return false;
                        }
                    }
                }
            }
            true
        }
        3 => {
            let Some(glyph_cnt) = u16_be(data, off + 2) else {
                return false;
            };
            for i in 0..glyph_cnt as usize {
                let Some(rel) = u16_be(data, off + 6 + i * 2) else {
                    return false;
                };
                if !parse_coverage(data, off + usize::from(rel), touched) {
                    return false;
                }
            }
            true
        }
        _ => false,
    }
}

fn parse_chain_context_subtable(data: &[u8], off: usize, touched: &mut GlyphSet) -> bool {
    let Some(fmt) = u16_be(data, off) else {
        return false;
    };
    match fmt {
        1 => {
            let (Some(cov_rel), Some(set_cnt)) = (u16_be(data, off + 2), u16_be(data, off + 4))
            else {
                return false;
            };
            if !parse_coverage(data, off + usize::from(cov_rel), touched) {
                return false;
            }
            for i in 0..set_cnt as usize {
                let Some(set_rel) = u16_be(data, off + 6 + i * 2) else {
                    return false;
                };
                if set_rel == 0 {
                    continue;
                }
                let set_off = off + usize::from(set_rel);
                let Some(rule_cnt) = u16_be(data, set_off) else {
                    return false;
                };
                for j in 0..rule_cnt as usize {
                    let Some(rule_rel) = u16_be(data, set_off + 2 + j * 2) else {
                        return false;
                    };
                    let mut cur = set_off + usize::from(rule_rel);
                    let Some(back_cnt) = u16_be(data, cur) else {
                        return false;
                    };
                    cur += 2;
                    for _ in 0..back_cnt as usize {
                        let Some(gid) = u16_be(data, cur) else {
                            return false;
                        };
                        touched.insert(gid);
                        cur += 2;
                    }
                    let Some(in_cnt) = u16_be(data, cur) else {
                        return false;
                    };
                    cur += 2;
                    for _ in 0..in_cnt.saturating_sub(1) as usize {
                        let Some(gid) = u16_be(data, cur) else {
                            return false;
                        };
                        touched.insert(gid);
                        cur += 2;
                    }
                    let Some(look_cnt) = u16_be(data, cur) else {
                        return false;
                    };
                    cur += 2;
                    for _ in 0..look_cnt as usize {
                        let Some(gid) = u16_be(data, cur) else {
                            return false;
                        };
                        touched.insert(gid);
                        cur += 2;
                    }
                }
            }
            true
        }
        2 => {
            let (Some(cov_rel), Some(back_cd), Some(in_cd), Some(look_cd), Some(set_cnt)) = (
                u16_be(data, off + 2),
                u16_be(data, off + 4),
                u16_be(data, off + 6),
                u16_be(data, off + 8),
                u16_be(data, off + 10),
            ) else {
                return false;
            };
            if !parse_coverage(data, off + usize::from(cov_rel), touched)
                || !parse_class_def(data, off + usize::from(back_cd), touched)
                || !parse_class_def(data, off + usize::from(in_cd), touched)
                || !parse_class_def(data, off + usize::from(look_cd), touched)
            {
                return false;
            }
            for i in 0..set_cnt as usize {
                let Some(set_rel) = u16_be(data, off + 12 + i * 2) else {
                    return false;
                };
                if set_rel == 0 {
                    continue;
                }
                if i == 0 {
                    return false;
                }
                let set_off = off + usize::from(set_rel);
                let Some(rule_cnt) = u16_be(data, set_off) else {
                    return false;
                };
                for j in 0..rule_cnt as usize {
                    let Some(rule_rel) = u16_be(data, set_off + 2 + j * 2) else {
                        return false;
                    };
                    let mut cur = set_off + usize::from(rule_rel);
                    for seq in 0..3 {
                        let Some(cnt) = u16_be(data, cur) else {
                            return false;
                        };
                        cur += 2;
                        let n = if seq == 1 { cnt.saturating_sub(1) } else { cnt };
                        for _ in 0..n as usize {
                            if u16_be(data, cur) == Some(0) {
                                return false;
                            }
                            cur += 2;
                        }
                    }
                }
            }
            true
        }
        3 => {
            let mut cur = off + 2;
            for _ in 0..3 {
                let Some(cnt) = u16_be(data, cur) else {
                    return false;
                };
                cur += 2;
                for _ in 0..cnt as usize {
                    let Some(rel) = u16_be(data, cur) else {
                        return false;
                    };
                    if !parse_coverage(data, off + usize::from(rel), touched) {
                        return false;
                    }
                    cur += 2;
                }
            }
            true
        }
        _ => false,
    }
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

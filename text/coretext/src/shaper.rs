//! Core Text behind the engine's shaping boundary (LLP 1186 §5.4). The
//! request's context is the typesetter's whole string, the embedding level
//! is forced, and the target's glyphs are the line Core Text makes of it.
use crate::{
    certify::{is_safe_cjk_or_kana_slice, is_safe_space_neighbor, is_safe_thai_base, FaceSafety},
    ffi::*,
    Fonts,
};
use exact_layout::{
    BidiLevel, FeatureSetId, FontId, FontMetrics, FontStyle, Glyph, Lang, Segmentation,
    ShapeRequest, ShapedRun, Shaper, ShaperCapabilities,
};
use std::{
    collections::{HashMap, VecDeque},
    ops::Range,
};

/// Maximum number of recent `fallback()` windows retained for immediate `shape()` reuse.
const MAX_FALLBACK_WINDOWS: usize = 4;
/// Maximum UTF-8 byte length of a single `fallback()` window retained in cache.
const MAX_FALLBACK_WINDOW_BYTES: usize = 4096;

#[derive(Default)]
struct ShapeScratch {
    utf16: Utf16,
    glyphs: Vec<CGGlyph>,
    positions: Vec<CGPoint>,
    advances: Vec<CGSize>,
    indices: Vec<CFIndex>,
    overhang_batch: Vec<CGGlyph>,
}

struct CachedFallbackRun {
    /// Byte range inside `FallbackWindow::text`.
    bytes: Range<usize>,
    font: FontId,
    rtl: bool,
    /// `true` when `!rtl` and `(width - sum_advances).abs() <= 1e-3`.
    single_clean: bool,
    /// Glyphs with cluster offsets relative to `bytes.start` (`None` once moved out
    /// by an exact 1-to-1 `try_reuse_fallback` hit).
    glyphs: Option<Vec<Glyph>>,
    /// Cursor inside `0..bytes.len()` for sequential certified sub-slicing.
    sub_cursor: usize,
}

struct FallbackWindow {
    text: String,
    lang: Lang,
    features: FeatureSetId,
    runs: Vec<CachedFallbackRun>,
    cursor: usize,
}

#[derive(Default)]
pub struct CoreTextShaper {
    pub fonts: Fonts,
    /// Session-local cache for isolated single-space shaping runs, avoiding
    /// repeated `CTTypesetter` builds when mixed-script fallback splits spaces.
    space_cache: HashMap<(FontId, Lang, BidiLevel, FeatureSetId), ShapedRun>,
    /// Cached Core Text typesetter option dictionaries: `[None, Some(0), Some(1)]`.
    typesetter_opts: [Option<CfDictionary>; 3],
    /// Cached options for rare forced embedding levels `>= 2`.
    extra_opts: HashMap<u8, CfDictionary>,
    /// Cached empty `CFString` used to release paragraph text from reused tokenizers.
    empty_cf: Option<CfString>,
    /// Reused per-language `CFStringTokenizer` handles avoiding dictionary reloads.
    tokenizers: HashMap<Lang, Option<CfTokenizer>>,
    /// Reusable extraction buffers avoiding per-call heap allocations.
    scratch: ShapeScratch,
    /// Bounded transient buffer of recent `fallback()` `CTLine` runs reused by
    /// the immediately following isolated `shape()` pass in `Prepared::new`.
    fallback_windows: VecDeque<FallbackWindow>,
    /// Session-local `(requested_font, lang)` -> exact `char -> FontId` cascade map
    /// learned directly from Core Text `fallback()` runs for space-separated scripts.
    cascade_chars: HashMap<(FontId, Lang), HashMap<char, FontId>>,
}

/// `text` in one font and language, as an attributed string.
pub(crate) fn attributed(
    utf16: &[u16],
    font: &CtFont,
    lang: Option<&CfString>,
) -> CfAttributedString {
    let mut out = CfMutableAttributedString::new(utf16);
    let all = out.all();
    out.set_font(all, font);
    if let Some(lang) = lang {
        out.set_language(all, lang);
    }
    out.freeze()
}

/// Snaps sub-nanopixel floating-point cancellation noise (`|x| < 1e-9`) from
/// `CTRun` baseline subtraction to exact `0.0`.
#[inline]
fn snap_x_offset(x_off: f64) -> f32 {
    if x_off.abs() < 1e-9 {
        0.0
    } else {
        x_off as f32
    }
}

/// Non-ASCII scalars in space-separated scripts where Core Text splits words
/// around ASCII spaces when the authored face covers ASCII.
#[inline]
fn is_coalescable_script_char(ch: char) -> bool {
    matches!(
        ch as u32,
        // Hebrew letters & marks.
        0x0591..=0x05F4
            // Arabic letters & marks (excluding U+061C ALM bidi control).
            | 0x0600..=0x061B
            | 0x061D..=0x06FF
            // Devanagari letters, matras, and dandas.
            | 0x0900..=0x097F
            // Hangul Syllables.
            | 0xAC00..=0xD7A3
    )
}

/// Whether `ch` can undergo Core Text line-edge or adjacent-punctuation
/// compression (CJK fullwidth punctuation and quotes) even across `CTFont`
/// boundaries.
#[inline]
fn is_cjk_compressible_edge(ch: char) -> bool {
    matches!(
        ch as u32,
        0x2018..=0x201F | 0x3000..=0x303F | 0xFF00..=0xFF65
    )
}

/// Whether `ch` standing immediately outside a `CTRun` (in a different `CTFont`)
/// during `fallback()` cannot alter the run's shaping (joining, mark attachment,
/// or variation/emoji sequences).
#[inline]
fn is_safe_fallback_neighbor(ch: char, run_rtl: bool) -> bool {
    let u = ch as u32;
    if matches!(u, 0x0020..=0x007E | 0x200B | 0x2010..=0x2027) {
        return true;
    }
    if run_rtl {
        return false;
    }
    matches!(
        u,
        // Devanagari danda, Myanmar/Khmer punctuation
        0x0964..=0x0965
            | 0x104A..=0x104B
            | 0x17D4..=0x17DA
            // CJK punctuation, Hiragana/Katakana, Han, Hangul, fullwidth punctuation
            | 0x3000..=0x303F
            | 0x3041..=0x3096
            | 0x30A1..=0x30FA
            | 0x30FC
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7A3
            | 0xFF01..=0xFF65
    )
}

impl CoreTextShaper {
    fn options_for(&mut self, level: Option<u8>) -> &CfDictionary {
        match level {
            None => self.typesetter_opts[0].get_or_insert_with(|| CtTypesetter::options(None)),
            Some(0) => {
                self.typesetter_opts[1].get_or_insert_with(|| CtTypesetter::options(Some(0)))
            }
            Some(1) => {
                self.typesetter_opts[2].get_or_insert_with(|| CtTypesetter::options(Some(1)))
            }
            Some(lvl) => self
                .extra_opts
                .entry(lvl)
                .or_insert_with(|| CtTypesetter::options(Some(lvl))),
        }
    }

    /// Attempts to resolve and shape space-separated single-script prose (e.g.
    /// Korean, Arabic, Hebrew, Devanagari) in ONE Core Text `CTLine` call using
    /// the learned OpenType fallback face, replacing intervening ASCII runs with
    /// `' '` so Core Text does not split the paragraph into ~40 alternating runs.
    ///
    /// Strictly fail-closed: requires every character to be proven by `cmap` or
    /// previously observed Core Text cascade, requires `FaceSafety::OpenType`
    /// with untouched `space_gid` on the fallback face, verifies zero pair
    /// interaction at every word/space edge, and falls back to raw Core Text on
    /// any unexpected run split or lead discrepancy.
    fn try_coalesced_fallback(
        &mut self,
        text: &str,
        requested: FontId,
        lang: Lang,
        features: FeatureSetId,
    ) -> Option<Vec<(Range<usize>, FontId)>> {
        if text.len() > MAX_FALLBACK_WINDOW_BYTES {
            return None;
        }
        let req_mask = self.fonts.ascii_cmap_mask(requested)?;
        let learned = self.cascade_chars.get(&(requested, lang))?;

        let mut out: Vec<(Range<usize>, FontId)> = Vec::new();
        let mut fb_font: Option<FontId> = None;
        let mut fb_runs = 0usize;
        for (byte, ch) in text.char_indices() {
            let end = byte + ch.len_utf8();
            let font = if ch.is_ascii() {
                let b = ch as u8;
                if !(0x20..=0x7E).contains(&b)
                    || (req_mask[(b as usize) >> 6] & (1u64 << ((b as usize) & 63))) == 0
                {
                    return None;
                }
                requested
            } else {
                if !is_coalescable_script_char(ch) {
                    return None;
                }
                let &f = learned.get(&ch)?;
                if f == requested || fb_font.is_some_and(|prev| prev != f) {
                    return None;
                }
                fb_font = Some(f);
                f
            };
            match out.last_mut() {
                Some(last) if last.1 == font => last.0.end = end,
                _ => {
                    if font != requested {
                        fb_runs += 1;
                    }
                    out.push((byte..end, font));
                }
            }
        }
        if fb_runs < 2 {
            return None;
        }
        let fb_font = fb_font?;

        // Prove the fallback face is inspectable OpenType with an untouched space glyph.
        let sp_gid = {
            let (cert, _) = self.fonts.face_cert(fb_font);
            cert.opentype_safe_space_gid()?
        };

        let span_start = out.iter().find(|r| r.1 == fb_font)?.0.start;
        let span_end = out.iter().rfind(|r| r.1 == fb_font)?.0.end;

        // Build a synthetic UTF-16 buffer spanning `span_start..span_end` where
        // every intervening ASCII unit is replaced with `0x0020` (`' '`). Since
        // ASCII and `' '` are both 1 UTF-16 unit, every byte offset is preserved.
        self.scratch.utf16.fill(&text[span_start..span_end]);
        for u in &mut self.scratch.utf16.units {
            if *u < 0x80 {
                *u = 0x20;
            }
        }
        let cf_str = CfString::new(&self.scratch.utf16.units);
        let string = {
            let attrs = self.fonts.attributes(fb_font, lang);
            CfAttributedString::new(&cf_str, attrs)
        };
        let line = CtLine::from_attributed(&string);
        let glyph_runs = line.glyph_runs();
        if glyph_runs.len() != 1 {
            return None;
        }
        let run = &glyph_runs[0];
        let ct_font = run.font()?;
        if self.fonts.intern(&ct_font) != fb_font {
            return None;
        }
        let rtl = run.rtl();
        let width = run.width();
        run.copy_into(
            &mut self.scratch.glyphs,
            &mut self.scratch.positions,
            &mut self.scratch.advances,
            &mut self.scratch.indices,
        );
        let advances_sum: f64 = self.scratch.advances.iter().map(|a| a.width).sum();
        if (width - advances_sum).abs() > 1e-3 {
            return None;
        }
        let first_nz = self
            .scratch
            .advances
            .iter()
            .position(|a| a.width != 0.0)
            .unwrap_or(0);
        let mut pen = self
            .scratch
            .positions
            .get(first_nz)
            .map_or(0.0, |pos| pos.x);
        let n = self.scratch.glyphs.len();
        let mut all_glyphs = Vec::with_capacity(n);
        for i in 0..n {
            let advance = self.scratch.advances[i].width;
            let byte = span_start + self.scratch.utf16.byte(self.scratch.indices[i]);
            all_glyphs.push(Glyph {
                id: self.scratch.glyphs[i].into(),
                advance: advance as f32,
                x_offset: snap_x_offset(self.scratch.positions[i].x - pen),
                y_offset: self.scratch.positions[i].y as f32,
                cluster: byte as u32,
            });
            pen += advance;
        }

        // Partition the single CTRun into one `CachedFallbackRun` per `fb_font` word,
        // verifying every separator glyph is `sp_gid` with zero pair interaction.
        let (cert, _) = self.fonts.face_cert(fb_font);
        let mut cached_runs = Vec::with_capacity(fb_runs);
        let mut g_idx = 0usize;
        let step_range =
            |g_idx: &mut usize, os: usize, oe: usize| -> Option<Option<CachedFallbackRun>> {
                while *g_idx < all_glyphs.len() {
                    let c = all_glyphs[*g_idx].cluster as usize;
                    if c >= os && c < oe {
                        break;
                    }
                    if all_glyphs[*g_idx].id != u32::from(sp_gid) {
                        return None;
                    }
                    *g_idx += 1;
                }
                let word_g0 = *g_idx;
                while *g_idx < all_glyphs.len() {
                    let c = all_glyphs[*g_idx].cluster as usize;
                    if c < os || c >= oe {
                        break;
                    }
                    *g_idx += 1;
                }
                let word_g1 = *g_idx;
                if word_g0 == word_g1 {
                    return None;
                }
                if word_g0 > 0 && all_glyphs[word_g0 - 1].id != u32::from(sp_gid) {
                    return None;
                }
                if word_g1 < all_glyphs.len() && all_glyphs[word_g1].id != u32::from(sp_gid) {
                    return None;
                }
                // Fail closed on words with negative-advance glyphs (e.g. Arabic
                // overhanging cursive endings), shifted/mark edge glyphs (whose
                // overhang is absorbed into `lead` when shaped in isolation), or
                // explicit space-pair adjustments, letting `shape()` compute exact
                // per-run `lead` for those words.
                let rtl_ends_with_mark = rtl
                    && text[os..oe].chars().next_back().is_some_and(|c| {
                        matches!(
                            c as u32,
                            0x0591..=0x05C7 | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06ED
                        )
                    });
                if rtl_ends_with_mark || all_glyphs[word_g0].advance < 0.0 {
                    return Some(None);
                }
                if word_g0 > 0 {
                    let first_gid = CGGlyph::try_from(all_glyphs[word_g0].id).ok()?;
                    if !cert.is_space_pair_safe(sp_gid, first_gid, false)
                        || !cert.is_space_pair_safe(first_gid, sp_gid, true)
                    {
                        return Some(None);
                    }
                }
                if word_g1 < all_glyphs.len() {
                    let last_gid = CGGlyph::try_from(all_glyphs[word_g1 - 1].id).ok()?;
                    if !cert.is_space_pair_safe(last_gid, sp_gid, true)
                        || !cert.is_space_pair_safe(sp_gid, last_gid, false)
                    {
                        return Some(None);
                    }
                }
                let mut gs = Vec::with_capacity(word_g1 - word_g0);
                for g in &all_glyphs[word_g0..word_g1] {
                    let mut copy = *g;
                    copy.cluster -= os as u32;
                    gs.push(copy);
                }
                monotone(&mut gs, rtl, |g| &mut g.cluster);
                Some(Some(CachedFallbackRun {
                    bytes: os..oe,
                    font: fb_font,
                    rtl,
                    single_clean: !rtl,
                    glyphs: Some(gs),
                    sub_cursor: 0,
                }))
            };

        if rtl {
            for (r, f) in out.iter().rev() {
                if *f == fb_font {
                    if let Some(cached) = step_range(&mut g_idx, r.start, r.end)? {
                        cached_runs.push(cached);
                    }
                }
            }
            cached_runs.reverse();
        } else {
            for (r, f) in &out {
                if *f == fb_font {
                    if let Some(cached) = step_range(&mut g_idx, r.start, r.end)? {
                        cached_runs.push(cached);
                    }
                }
            }
        }
        if g_idx != all_glyphs.len() {
            return None;
        }
        if self.fallback_windows.len() >= MAX_FALLBACK_WINDOWS {
            self.fallback_windows.pop_front();
        }
        self.fallback_windows.push_back(FallbackWindow {
            text: text.to_owned(),
            lang,
            features,
            runs: cached_runs,
            cursor: 0,
        });
        Some(out)
    }

    /// Attempts to serve an isolated `shape()` request (`target == context`)
    /// directly from a `CTRun` already shaped during the preceding `fallback()`.
    fn try_reuse_fallback(&mut self, req: &ShapeRequest<'_>, rtl: bool) -> Option<ShapedRun> {
        let slice = &req.paragraph[req.target.clone()];
        let target_start = req.target.start as u32;

        // First search for an exact single-CTRun match (newest window first).
        for w_idx in (0..self.fallback_windows.len()).rev() {
            let win = &mut self.fallback_windows[w_idx];
            if win.lang != req.lang || win.features != req.features || win.runs.is_empty() {
                continue;
            }
            let n = win.runs.len();
            let start_i = win.cursor % n;
            for step in 0..n {
                let r_idx = (start_i + step) % n;
                let run = &mut win.runs[r_idx];
                if run.font == req.font
                    && run.rtl == rtl
                    && run.bytes.len() == slice.len()
                    && run.glyphs.is_some()
                    && &win.text[run.bytes.clone()] == slice
                {
                    let single_clean = run.single_clean;
                    let mut glyphs = run.glyphs.take().unwrap();
                    for g in &mut glyphs {
                        g.cluster += target_start;
                    }
                    win.cursor = (r_idx + 1) % n;
                    let safety_bits = if single_clean && glyphs.len() > 1 {
                        self.certify_ltr_boundaries(req.font, req.paragraph, &req.target, &glyphs)
                    } else {
                        None
                    };
                    return Some(ShapedRun {
                        glyphs: glyphs.into(),
                        font: req.font,
                        unsafe_to_break: safety_bits.clone(),
                        unsafe_to_concat: safety_bits,
                    });
                }
            }
        }

        // Second, for LTR requests, attempt a fail-closed certified sub-slice
        // from an OpenType single-clean LTR CTRun (e.g. Japanese Han/Kana split).
        if rtl {
            return None;
        }
        let mut found: Option<(usize, usize, usize, usize, usize, usize)> = None;
        'outer: for w_idx in (0..self.fallback_windows.len()).rev() {
            let win = &self.fallback_windows[w_idx];
            if win.lang != req.lang || win.features != req.features {
                continue;
            }
            for (r_idx, run) in win.runs.iter().enumerate() {
                let Some(run_glyphs) = run.glyphs.as_deref() else {
                    continue;
                };
                if !run.single_clean || run.font != req.font || slice.len() >= run.bytes.len() {
                    continue;
                }
                let run_text = &win.text[run.bytes.clone()];
                let local_start = if run.sub_cursor + slice.len() <= run_text.len()
                    && run_text[run.sub_cursor..].starts_with(slice)
                {
                    Some(run.sub_cursor)
                } else if run.sub_cursor < run_text.len() {
                    run_text[run.sub_cursor..]
                        .find(slice)
                        .map(|off| run.sub_cursor + off)
                } else {
                    None
                };
                let Some(local_start) = local_start else {
                    continue;
                };
                let local_end = local_start + slice.len();
                let g_start = run_glyphs.partition_point(|g| (g.cluster as usize) < local_start);
                let g_end = run_glyphs.partition_point(|g| (g.cluster as usize) < local_end);
                if g_start < g_end {
                    found = Some((w_idx, r_idx, local_start, local_end, g_start, g_end));
                    break 'outer;
                }
            }
        }

        let (w_idx, r_idx, local_start, local_end, g_start, g_end) = found?;
        let certified = self.certify_fallback_subslice(
            w_idx,
            r_idx,
            req.font,
            local_start,
            local_end,
            g_start,
            g_end,
        );
        self.fallback_windows[w_idx].runs[r_idx].sub_cursor = local_end;
        if !certified {
            return None;
        }
        let run = &self.fallback_windows[w_idx].runs[r_idx];
        let run_glyphs = run.glyphs.as_deref()?;
        let mut glyphs = Vec::with_capacity(g_end - g_start);
        for g in &run_glyphs[g_start..g_end] {
            let mut copy = *g;
            copy.cluster = copy.cluster - local_start as u32 + target_start;
            glyphs.push(copy);
        }
        let safety_bits = if glyphs.len() > 1 {
            self.certify_ltr_boundaries(req.font, req.paragraph, &req.target, &glyphs)
        } else {
            None
        };
        Some(ShapedRun {
            glyphs: glyphs.into(),
            font: req.font,
            unsafe_to_break: safety_bits.clone(),
            unsafe_to_concat: safety_bits,
        })
    }

    /// Fail-closed check proving both interior cut edges of `local_start..local_end`
    /// inside a cached LTR single-clean `CTRun` have zero table interaction and zero
    /// left overhang on the right-hand glyph.
    #[allow(clippy::too_many_arguments)]
    fn certify_fallback_subslice(
        &mut self,
        w_idx: usize,
        r_idx: usize,
        font_id: FontId,
        local_start: usize,
        local_end: usize,
        g_start: usize,
        g_end: usize,
    ) -> bool {
        let win = &self.fallback_windows[w_idx];
        let run = &win.runs[r_idx];
        let run_text = &win.text[run.bytes.clone()];
        let Some(glyphs) = run.glyphs.as_deref() else {
            return false;
        };

        // Collect the up to 2 interior cuts `(prev_ch, prev_gid, cur_ch, cur_gid)`.
        let mut cuts = [(char::default(), 0u16, char::default(), 0u16); 2];
        let mut n_cuts = 0usize;

        let check_cut = |cut_byte: usize, g_idx: usize| -> Option<(char, u16, char, u16)> {
            if g_idx == 0 || g_idx >= glyphs.len() {
                return None;
            }
            let prev_g = glyphs[g_idx - 1];
            let cur_g = glyphs[g_idx];
            if cur_g.cluster as usize != cut_byte {
                return None;
            }
            // Require single-glyph clusters on both sides of the cut.
            if g_idx >= 2 && glyphs[g_idx - 2].cluster == prev_g.cluster {
                return None;
            }
            if g_idx + 1 < glyphs.len() && glyphs[g_idx + 1].cluster == cur_g.cluster {
                return None;
            }
            let prev_ch = run_text[..cut_byte].chars().next_back()?;
            let cur_ch = run_text[cut_byte..].chars().next()?;
            if prev_g.cluster as usize != cut_byte - prev_ch.len_utf8() {
                return None;
            }
            let prev_gid = CGGlyph::try_from(prev_g.id).ok()?;
            let cur_gid = CGGlyph::try_from(cur_g.id).ok()?;
            Some((prev_ch, prev_gid, cur_ch, cur_gid))
        };

        if local_start > 0 {
            let Some(cut) = check_cut(local_start, g_start) else {
                return false;
            };
            cuts[n_cuts] = cut;
            n_cuts += 1;
        }
        if local_end < run_text.len() {
            let Some(cut) = check_cut(local_end, g_end) else {
                return false;
            };
            cuts[n_cuts] = cut;
            n_cuts += 1;
        }

        let (cert, ct_font) = self.fonts.face_cert(font_id);
        if matches!(cert.safety, FaceSafety::Unsafe) {
            return false;
        }
        for &(prev_ch, prev_gid, cur_ch, cur_gid) in &cuts[..n_cuts] {
            let table_safe = if cur_ch == ' ' {
                cert.is_space_pair_safe(prev_gid, cur_gid, true) && is_safe_space_neighbor(prev_ch)
            } else if prev_ch == ' ' {
                cert.is_space_pair_safe(prev_gid, cur_gid, false) && is_safe_space_neighbor(cur_ch)
            } else if is_safe_cjk_or_kana_slice(prev_ch) && is_safe_cjk_or_kana_slice(cur_ch) {
                cert.is_glyph_untouched(prev_gid) && cert.is_glyph_untouched(cur_gid)
            } else {
                false
            };
            if !table_safe || !cert.has_zero_left_overhang(ct_font, cur_gid) {
                return false;
            }
        }
        true
    }
}

impl Shaper for CoreTextShaper {
    fn shape(&mut self, req: &ShapeRequest<'_>) -> ShapedRun {
        let empty = |font| ShapedRun {
            glyphs: Box::default(),
            font,
            unsafe_to_break: None,
            unsafe_to_concat: None,
        };
        if req.target.is_empty() || !req.is_valid() {
            return empty(req.font);
        }
        let is_isolated = req.target == req.context;
        let is_single_space = is_isolated && req.paragraph.get(req.target.clone()) == Some(" ");
        if is_single_space {
            let key = (req.font, req.lang, req.level, req.features);
            if let Some(cached) = self.space_cache.get(&key) {
                let mut out = cached.clone();
                for g in out.glyphs.iter_mut() {
                    g.cluster = req.target.start as u32;
                }
                return out;
            }
        }
        let rtl = req.level.0 & 1 == 1;
        if is_isolated && !is_single_space {
            if let Some(reused) = self.try_reuse_fallback(req, rtl) {
                return reused;
            }
        }

        let context = &req.paragraph[req.context.clone()];
        self.scratch.utf16.fill(context);
        let cf_str = CfString::new(&self.scratch.utf16.units);
        let start = self
            .scratch
            .utf16
            .unit(req.target.start - req.context.start);
        let range = CFRange {
            location: start,
            length: self.scratch.utf16.unit(req.target.end - req.context.start) - start,
        };
        let string = {
            let attrs = self.fonts.attributes(req.font, req.lang);
            CfAttributedString::new(&cf_str, attrs)
        };
        let line = {
            let opts = self.options_for(Some(req.level.0));
            CtTypesetter::with_options(&string, opts)
                .line(range, 0.)
                .expect("a line")
        };

        let glyph_runs = line.glyph_runs();
        let mut glyphs;
        let mut font = None;
        let single_clean_run;

        if glyph_runs.len() == 1 {
            let run = &glyph_runs[0];
            if let Some(ct_font) = run.font() {
                font = Some(self.fonts.intern(&ct_font));
                let width = run.width();
                run.copy_into(
                    &mut self.scratch.glyphs,
                    &mut self.scratch.positions,
                    &mut self.scratch.advances,
                    &mut self.scratch.indices,
                );
                let advances_sum: f64 = self.scratch.advances.iter().map(|a| a.width).sum();
                let diff = width - advances_sum;
                let lead = if diff.abs() > 1e-3 { diff } else { 0.0 };
                single_clean_run = !rtl && diff.abs() <= 1e-3;
                let first_nz = self
                    .scratch
                    .advances
                    .iter()
                    .position(|a| a.width != 0.0)
                    .unwrap_or(0);
                let mut pen = self
                    .scratch
                    .positions
                    .get(first_nz)
                    .map_or(0.0, |pos| pos.x - lead);
                let n = self.scratch.glyphs.len();
                glyphs = Vec::with_capacity(n);
                for i in 0..n {
                    let advance = self.scratch.advances[i].width + if i == 0 { lead } else { 0.0 };
                    glyphs.push(Glyph {
                        id: self.scratch.glyphs[i].into(),
                        advance: advance as f32,
                        x_offset: snap_x_offset(self.scratch.positions[i].x - pen),
                        y_offset: self.scratch.positions[i].y as f32,
                        cluster: (req.context.start
                            + self.scratch.utf16.byte(self.scratch.indices[i]))
                            as u32,
                    });
                    pen += advance;
                }
            } else {
                glyphs = vec![];
                single_clean_run = false;
            }
        } else {
            let runs = line.runs();
            single_clean_run = !rtl && runs.len() == 1 && {
                let advances: f64 = runs[0].advances.iter().map(|a| a.width).sum();
                (runs[0].width - advances).abs() <= 1e-3
            };
            glyphs = Vec::new();
            for (run, pens) in runs.iter().zip(pens(&runs)) {
                // The first run's face is the reply's; a second face means the
                // engine's fallback ranges and Core Text's disagree, and the
                // engine asks again in the face reported.
                font.get_or_insert_with(|| self.fonts.intern(&run.font));
                for (i, (pen, advance)) in pens.into_iter().enumerate() {
                    glyphs.push(Glyph {
                        id: run.glyphs[i].into(),
                        advance: advance as f32,
                        x_offset: snap_x_offset(run.positions[i].x - pen),
                        y_offset: run.positions[i].y as f32,
                        cluster: (req.context.start + self.scratch.utf16.byte(run.indices[i]))
                            as u32,
                    });
                }
            }
        }

        monotone(&mut glyphs, rtl, |glyph| &mut glyph.cluster);
        let resolved_font = font.unwrap_or(req.font);
        let safety_bits = if single_clean_run && resolved_font == req.font && glyphs.len() > 1 {
            self.certify_ltr_boundaries(resolved_font, req.paragraph, &req.target, &glyphs)
        } else {
            None
        };
        let shaped = ShapedRun {
            glyphs: glyphs.into(),
            font: resolved_font,
            unsafe_to_break: safety_bits.clone(),
            unsafe_to_concat: safety_bits,
        };
        if is_single_space {
            let mut template = shaped.clone();
            for g in template.glyphs.iter_mut() {
                g.cluster = 0;
            }
            self.space_cache
                .insert((req.font, req.lang, req.level, req.features), template);
        }
        shaped
    }
    fn metrics(&mut self, font: FontId) -> FontMetrics {
        self.fonts.metrics(font)
    }
    fn fallback(
        &mut self,
        text: &str,
        style: &FontStyle,
        lang: Lang,
    ) -> Vec<(Range<usize>, FontId)> {
        if text.is_empty() {
            return vec![];
        }
        let requested = style.font.at_size(style.size);
        if text.is_ascii() && self.fonts.covers_printable_ascii(requested, text) {
            return vec![(0..text.len(), requested)];
        }
        if let Some(coalesced) = self.try_coalesced_fallback(text, requested, lang, style.features)
        {
            return coalesced;
        }
        self.scratch.utf16.fill(text);
        let cf_str = CfString::new(&self.scratch.utf16.units);
        let string = {
            let attrs = self.fonts.attributes(requested, lang);
            CfAttributedString::new(&cf_str, attrs)
        };
        let line = CtLine::from_attributed(&string);
        let glyph_runs = line.glyph_runs();
        let mut found: Vec<(Range<usize>, FontId, usize)> = Vec::with_capacity(glyph_runs.len());
        for (idx, run) in glyph_runs.iter().enumerate() {
            let range = run.range();
            let Some(ct_font) = run.font() else {
                continue;
            };
            let start = self.scratch.utf16.byte(range.location);
            let end = self.scratch.utf16.byte(range.location + range.length);
            found.push((start..end, self.fonts.intern(&ct_font), idx));
        }
        found.sort_by_key(|f| (f.0.start, f.0.end));
        // A scalar with no glyph (a control, a line separator) stays with the
        // face before it, so the ranges cover the text.
        let mut out: Vec<(Range<usize>, FontId)> = Vec::with_capacity(found.len());
        for (i, (range, font, _)) in found.iter().enumerate() {
            let start = if i == 0 { 0 } else { range.start };
            let end = found.get(i + 1).map_or(text.len(), |next| next.0.start);
            match out.last_mut() {
                Some(last) if last.1 == *font => last.0.end = end,
                _ if start < end => out.push((start..end, *font)),
                _ => (),
            }
        }
        if out.is_empty() {
            out.push((0..text.len(), requested));
            return out;
        }

        // Capture eligible contiguous CTRun groups from this CTLine so the
        // immediately following isolated `shape()` calls skip a redundant Core Text pass.
        if text.len() <= MAX_FALLBACK_WINDOW_BYTES {
            let mut cached_runs = Vec::new();
            let mut f_pos = 0usize;
            for (out_range, out_font) in &out {
                let (os, oe) = (out_range.start, out_range.end);
                while f_pos < found.len() && found[f_pos].0.end <= os {
                    f_pos += 1;
                }
                let g_start = f_pos;
                while f_pos < found.len() && found[f_pos].0.start < oe {
                    f_pos += 1;
                }
                let g_end = f_pos;
                if os >= oe || g_start >= g_end {
                    continue;
                }
                // Skip isolated spaces (already served in O(1) by `space_cache`).
                if oe - os == 1 && text.as_bytes()[os] == b' ' {
                    continue;
                }
                // Require every raw CTRun in this group to stay inside `os..oe`,
                // share `out_font`, and form a contiguous visual slice in `glyph_runs`.
                let mut min_r = usize::MAX;
                let mut max_r = 0usize;
                let mut group_ok = true;
                for item in &found[g_start..g_end] {
                    if item.1 != *out_font || item.0.start < os || item.0.end > oe {
                        group_ok = false;
                        break;
                    }
                    min_r = min_r.min(item.2);
                    max_r = max_r.max(item.2);
                }
                if !group_ok || max_r - min_r + 1 != g_end - g_start {
                    continue;
                }
                // For a single CTRun, require its range to match `os..oe` exactly
                // so unmapped/absorbed controls at the edges fail closed.
                let group_len = g_end - g_start;
                if group_len == 1 && (found[g_start].0.start != os || found[g_start].0.end != oe) {
                    continue;
                }
                let first_rtl = glyph_runs[min_r].rtl();
                if (min_r + 1..=max_r).any(|idx| glyph_runs[idx].rtl() != first_rtl) {
                    continue;
                }
                // Fail closed on RTL runs containing ASCII punctuation/digits
                // where auto bidi (`None`) and forced embedding (`Some(lvl)`) can differ.
                if first_rtl && !text[os..oe].bytes().all(|b| b == b' ' || !b.is_ascii()) {
                    continue;
                }
                // Fail closed if adjacent characters outside this run could affect
                // joining, mark attachment, or line-edge CJK punctuation compression.
                if os > 0
                    && (!text[..os]
                        .chars()
                        .next_back()
                        .is_some_and(|ch| is_safe_fallback_neighbor(ch, first_rtl))
                        || text[os..oe]
                            .chars()
                            .next()
                            .is_some_and(is_cjk_compressible_edge))
                {
                    continue;
                }
                if oe < text.len()
                    && (!text[oe..]
                        .chars()
                        .next()
                        .is_some_and(|ch| is_safe_fallback_neighbor(ch, first_rtl))
                        || text[os..oe]
                            .chars()
                            .next_back()
                            .is_some_and(is_cjk_compressible_edge))
                {
                    continue;
                }
                let mut gs = Vec::new();
                let mut group_start_pen: Option<f64> = None;
                let mut single_clean = false;
                for r_idx in min_r..=max_r {
                    let run = &glyph_runs[r_idx];
                    let width = run.width();
                    run.copy_into(
                        &mut self.scratch.glyphs,
                        &mut self.scratch.positions,
                        &mut self.scratch.advances,
                        &mut self.scratch.indices,
                    );
                    let advances_sum: f64 = self.scratch.advances.iter().map(|a| a.width).sum();
                    let diff = width - advances_sum;
                    let lead = if diff.abs() > 1e-3 { diff } else { 0.0 };
                    if group_len == 1 {
                        single_clean = !first_rtl && diff.abs() <= 1e-3;
                    }
                    let start_x = match group_start_pen {
                        Some(s) => s,
                        None => {
                            let first_nz = self
                                .scratch
                                .advances
                                .iter()
                                .position(|a| a.width != 0.0)
                                .unwrap_or(0);
                            self.scratch
                                .positions
                                .get(first_nz)
                                .map_or(0.0, |pos| pos.x - lead)
                        }
                    };
                    let mut pen = start_x;
                    let n = self.scratch.glyphs.len();
                    gs.reserve(n);
                    for g_i in 0..n {
                        let advance =
                            self.scratch.advances[g_i].width + if g_i == 0 { lead } else { 0.0 };
                        let byte = self.scratch.utf16.byte(self.scratch.indices[g_i]);
                        gs.push(Glyph {
                            id: self.scratch.glyphs[g_i].into(),
                            advance: advance as f32,
                            x_offset: snap_x_offset(self.scratch.positions[g_i].x - pen),
                            y_offset: self.scratch.positions[g_i].y as f32,
                            cluster: byte.saturating_sub(os) as u32,
                        });
                        pen += advance;
                    }
                    group_start_pen = Some(start_x + width);
                }
                monotone(&mut gs, first_rtl, |g| &mut g.cluster);
                cached_runs.push(CachedFallbackRun {
                    bytes: os..oe,
                    font: *out_font,
                    rtl: first_rtl,
                    single_clean,
                    glyphs: Some(gs),
                    sub_cursor: 0,
                });
            }
            if !cached_runs.is_empty() {
                if self.fallback_windows.len() >= MAX_FALLBACK_WINDOWS {
                    self.fallback_windows.pop_front();
                }
                self.fallback_windows.push_back(FallbackWindow {
                    text: text.to_owned(),
                    lang,
                    features: style.features,
                    runs: cached_runs,
                    cursor: 0,
                });
            }
        }
        // Learn exact `(requested, lang) -> char -> FontId` cascade mappings for
        // clean space-separated scripts (skipping paragraphs with join/VS controls).
        if out.iter().any(|(_, f)| *f != requested)
            && !text
                .chars()
                .any(|c| matches!(c as u32, 0x200C..=0x200D | 0xFE00..=0xFE0F | 0xE0100..=0xE01EF))
        {
            let map = self.cascade_chars.entry((requested, lang)).or_default();
            for (range, font) in &out {
                if *font == requested {
                    continue;
                }
                for ch in text[range.clone()].chars() {
                    if is_coalescable_script_char(ch) {
                        map.entry(ch).or_insert(*font);
                    }
                }
            }
        }
        out
    }
    fn word_boundaries(&mut self, text: &str, lang: Lang) -> Option<Segmentation> {
        self.scratch.utf16.fill(text);
        let cf_str = CfString::new(&self.scratch.utf16.units);
        let empty = self.empty_cf.get_or_insert_with(|| CfString::new(&[]));
        let tokenizer = self.tokenizers.entry(lang).or_insert_with(|| {
            let locale = self.fonts.lang_tag(lang).and_then(CfLocale::new);
            CfTokenizer::new(empty, locale.as_ref())
        });
        let tokenizer = tokenizer.as_mut()?;
        let tokens = tokenizer.words(&cf_str, empty);
        let mut boundaries = Vec::with_capacity(tokens.len() * 2);
        for token in tokens {
            boundaries.push(self.scratch.utf16.byte(token.location));
            boundaries.push(self.scratch.utf16.byte(token.location + token.length));
        }
        boundaries.sort_unstable();
        boundaries.dedup();
        Some(Segmentation {
            boundaries,
            provider: "CFStringTokenizer".into(),
            version: core_foundation_version().to_string(),
        })
    }
    fn capabilities(&self) -> ShaperCapabilities {
        // Core Text shapes a line's range in context and emits fail-closed
        // per-face safe break and concatenation bits certified from the
        // face's OpenType tables and glyph bounding boxes (LLP 1186.003 D3).
        ShaperCapabilities {
            range_in_context: true,
            unsafe_to_break: true,
            unsafe_to_concat: true,
        }
    }
}

impl CoreTextShaper {
    /// Emits fail-closed logical cluster safety flags (`false` = safe to break
    /// and concatenate, `true` = unsafe) for an LTR single-face run.
    fn certify_ltr_boundaries(
        &mut self,
        font_id: FontId,
        paragraph: &str,
        target: &Range<usize>,
        glyphs: &[Glyph],
    ) -> Option<Vec<bool>> {
        let (cert, ct_font) = self.fonts.face_cert(font_id);
        if matches!(cert.safety, FaceSafety::Unsafe) {
            return None;
        }
        // Build distinct logical cluster ranges `(byte, glyph_start, glyph_end)`
        // matching `CachedRun::build` 1-to-1 for LTR monotone clusters.
        let mut clusters: Vec<(usize, usize, usize)> = Vec::with_capacity(glyphs.len());
        for (gi, g) in glyphs.iter().enumerate() {
            let byte = g.cluster as usize;
            if let Some(last) = clusters.last_mut().filter(|c| c.0 == byte) {
                last.2 = gi + 1;
            } else {
                clusters.push((byte, gi, gi + 1));
            }
        }
        if clusters.len() < 2 {
            return None;
        }
        // Pass 1: filter table-safe candidate boundaries and batch all uncached
        // glyph IDs for one `CTFontGetBoundingRectsForGlyphs` call.
        let mut candidates: Vec<(usize, CGGlyph)> = Vec::new();
        self.scratch.overhang_batch.clear();
        for i in 1..clusters.len() {
            let (prev_byte, prev_g0, prev_g1) = clusters[i - 1];
            let (cur_byte, cur_g0, cur_g1) = clusters[i];
            let next_byte = clusters.get(i + 1).map_or(target.end, |c| c.0);
            // Require a single-glyph, single-scalar cluster on the right of the cut.
            if cur_g1 - cur_g0 != 1 {
                continue;
            }
            if prev_byte < target.start || cur_byte <= prev_byte || next_byte > target.end {
                continue;
            }
            let Some(prev_slice) = paragraph.get(prev_byte..cur_byte) else {
                continue;
            };
            let Some(cur_slice) = paragraph.get(cur_byte..next_byte) else {
                continue;
            };
            let mut cur_chars = cur_slice.chars();
            let (Some(cur_ch), None) = (cur_chars.next(), cur_chars.next()) else {
                continue;
            };
            let Ok(cur_gid) = CGGlyph::try_from(glyphs[cur_g0].id) else {
                continue;
            };
            let table_safe = if is_safe_thai_base(cur_ch) {
                // Clean OpenType base-barrier proof: no multi-glyph lookup can
                // cross a cut immediately before `cur_gid`, even when `prev`
                // carries Thai combining marks. Exclude leading Thai vowels
                // (`0x0E40..=0x0E44`) and negative-advance glyphs on `prev`.
                let prev_ok = prev_slice.chars().all(|c| {
                    matches!(
                        c as u32,
                        0x0E01..=0x0E3A | 0x0E45..=0x0E4E
                    )
                }) && glyphs[prev_g0..prev_g1].iter().all(|g| g.advance >= 0.0);
                prev_ok && cert.is_clean_base_barrier(cur_gid)
            } else if prev_g1 - prev_g0 == 1 {
                let mut prev_chars = prev_slice.chars();
                match (prev_chars.next(), prev_chars.next()) {
                    (Some(prev_ch), None) => match CGGlyph::try_from(glyphs[prev_g0].id) {
                        Ok(prev_gid) => {
                            if cur_ch == ' ' {
                                cert.is_space_pair_safe(prev_gid, cur_gid, true)
                                    && is_safe_space_neighbor(prev_ch)
                            } else if prev_ch == ' ' {
                                cert.is_space_pair_safe(prev_gid, cur_gid, false)
                                    && is_safe_space_neighbor(cur_ch)
                            } else if prev_ch == '-'
                                && cur_ch != '-'
                                && is_safe_space_neighbor(cur_ch)
                            {
                                cert.is_hyphen_right_safe(prev_gid, cur_gid)
                            } else if is_safe_cjk_or_kana_slice(prev_ch)
                                && is_safe_cjk_or_kana_slice(cur_ch)
                            {
                                cert.is_glyph_untouched(prev_gid)
                                    && cert.is_glyph_untouched(cur_gid)
                            } else {
                                false
                            }
                        }
                        Err(_) => false,
                    },
                    _ => false,
                }
            } else {
                false
            };
            if !table_safe {
                continue;
            }
            candidates.push((i, cur_gid));
            if cert.cached_zero_left_overhang(cur_gid).is_none() {
                self.scratch.overhang_batch.push(cur_gid);
            }
        }
        if candidates.is_empty() {
            return None;
        }
        if !self.scratch.overhang_batch.is_empty() {
            self.scratch.overhang_batch.sort_unstable();
            self.scratch.overhang_batch.dedup();
            cert.ensure_left_overhangs(ct_font, &self.scratch.overhang_batch);
        }
        // Fail closed: every cluster defaults to unsafe (`true`).
        let mut unsafe_bits = vec![true; clusters.len()];
        let mut any_safe = false;
        for (i, cur_gid) in candidates {
            if cert.cached_zero_left_overhang(cur_gid) == Some(true) {
                unsafe_bits[i] = false;
                any_safe = true;
            }
        }
        any_safe.then_some(unsafe_bits)
    }
}

/// Each glyph's pen and advance, run by run, over a line's runs in visual
/// order. The pen enters the first run where its first glyph that moves the
/// pen stands (Core Text sets the white space that ends a right-to-left line
/// before the line's start), and leaves each run its width on. What a run's
/// width holds beyond its glyphs' advances is what the face displaces its
/// first glyphs by; the first glyph carries it, so that the advances sum to
/// the width.
pub(crate) fn pens(runs: &[Run<'_>]) -> Vec<Vec<(f64, f64)>> {
    let lead = |run: &Run<'_>| {
        let advances: f64 = run.advances.iter().map(|a| a.width).sum();
        Some(run.width - advances)
            .filter(|lead| lead.abs() > 1e-3)
            .unwrap_or(0.)
    };
    let enters = |run: &Run<'_>| {
        let first = run.advances.iter().position(|a| a.width != 0.);
        let at = run.positions.get(first.unwrap_or(0));
        at.map_or(0., |position| position.x - lead(run))
    };
    let mut start = runs.first().map_or(0., enters);
    let mut out = Vec::with_capacity(runs.len());
    for run in runs {
        let mut pen = start;
        let mut glyphs = Vec::with_capacity(run.advances.len());
        for (i, advance) in run.advances.iter().enumerate() {
            let advance = advance.width + if i == 0 { lead(run) } else { 0. };
            glyphs.push((pen, advance));
            pen += advance;
        }
        out.push(glyphs);
        start += run.width;
    }
    out
}

/// Core Text reports a reordered cluster's glyphs with their own string
/// indices. The boundary's clusters run one way, so each glyph takes the
/// least index of the glyphs it cannot be separated from.
pub(crate) fn monotone<T>(glyphs: &mut [T], rtl: bool, cluster: impl Fn(&mut T) -> &mut u32) {
    if rtl {
        for i in 1..glyphs.len() {
            let least = (*cluster(&mut glyphs[i])).min(*cluster(&mut glyphs[i - 1]));
            *cluster(&mut glyphs[i]) = least;
        }
    } else {
        for i in (1..glyphs.len()).rev() {
            let least = (*cluster(&mut glyphs[i - 1])).min(*cluster(&mut glyphs[i]));
            *cluster(&mut glyphs[i - 1]) = least;
        }
    }
}

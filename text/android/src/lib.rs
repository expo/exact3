//! Android Tier-2 `Shaper` backend over `TextRunShaper` and ICU `BreakIterator`
//! (`LLP 1186` §5.4, `LLP 1186.003`).
//!
//! All mutable state hangs off one session-owned [`AndroidShaper`] instance (`P12`).
//! The core shaping adapter, UTF-16 ↔ UTF-8 mapping, font catalogue, monotone
//! cluster pass, packed wire decoder, and session caches are pure safe Rust and
//! run on every host for deterministic testing; the raw JNI bridge lives in
//! [`jni`] under `#[cfg(target_os = "android")]`.
#![deny(unsafe_code)]

#[cfg(target_os = "android")]
#[allow(unsafe_code)]
pub mod jni;

use exact_layout::{
    BidiLevel, FeatureSetId, FontId, FontMetrics, FontStyle, Glyph, Lang, Segmentation,
    ShapeRequest, ShapedRun, Shaper, ShaperCapabilities,
};
use std::{
    collections::{HashMap, VecDeque},
    ops::Range,
};

/// Default regular system face key on Android (`Typeface.SANS_SERIF`).
pub const SYSTEM_REGULAR_FACE: &str = "sans-serif";
/// Default emphasized bold system face key on Android (`Typeface.SANS_SERIF`, bold).
pub const SYSTEM_BOLD_FACE: &str = "sans-serif:bold";

const MAX_FALLBACK_WINDOWS: usize = 4;
const MAX_FALLBACK_WINDOW_BYTES: usize = 4096;
const MAX_SINGLE_CHAR_CACHE: usize = 2048;
const MAX_ISOLATED_WORD_CACHE: usize = 4096;
const MAX_CACHED_WORD_BYTES: usize = 64;

/// A single shaped glyph returned by the Android host (`PositionedGlyphs`).
#[derive(Clone, Debug, PartialEq)]
pub struct HostGlyph {
    pub id: u32,
    /// Stable font identity key (e.g. font file path + TTC index, or `"sans-serif"`).
    pub face_key: String,
    pub advance: f32,
    pub x_offset: f32,
    pub y_offset: f32,
    /// UTF-16 code-unit offset inside the request's context string.
    pub utf16_index: u32,
}

/// Result of one host `TextRunShaper.shapeTextRun` call.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostShapedRun {
    pub glyphs: Vec<HostGlyph>,
    pub total_advance: f32,
}

/// Request passed across the Android shaping boundary.
#[derive(Clone, Copy, Debug)]
pub struct HostShapeRequest<'a> {
    pub context: &'a str,
    pub target_utf16_start: usize,
    pub target_utf16_len: usize,
    pub face_key: &'a str,
    pub size: f32,
    pub weight: u16,
    pub rtl: bool,
    pub lang_tag: &'a str,
}

/// Platform boundary implemented by JNI (`Tier2Shaper.kt`) on Android and by
/// deterministic test bridges on non-Android hosts (`W3`).
pub trait AndroidShaperBridge {
    fn shape_run(&mut self, req: &HostShapeRequest<'_>) -> HostShapedRun;
    fn font_metrics(&mut self, face_key: &str, size: f32, weight: u16) -> FontMetrics;
    fn word_boundaries(&mut self, text: &str, lang_tag: &str) -> Option<Vec<usize>>;
    fn provider_version(&self) -> String;
}

/// Exact UTF-16 ↔ UTF-8 byte-offset map for one paragraph/context slice.
#[derive(Default)]
pub struct Utf16Map {
    /// UTF-8 byte offset for each UTF-16 code unit, plus `text.len()` sentinel.
    /// Trailing surrogate slots carry their scalar's starting UTF-8 byte offset.
    unit_to_byte: Vec<usize>,
    /// UTF-16 code-unit count at each UTF-8 byte offset (`len == text.len() + 1`).
    byte_to_unit: Vec<usize>,
}

impl Utf16Map {
    pub fn fill(&mut self, text: &str) {
        self.unit_to_byte.clear();
        self.byte_to_unit.clear();
        self.byte_to_unit.resize(text.len() + 1, 0);
        let mut units = 0usize;
        for (byte, ch) in text.char_indices() {
            let ulen = ch.len_utf16();
            let blen = ch.len_utf8();
            for b in byte..byte + blen {
                self.byte_to_unit[b] = units;
            }
            for _ in 0..ulen {
                self.unit_to_byte.push(byte);
            }
            units += ulen;
        }
        self.byte_to_unit[text.len()] = units;
        self.unit_to_byte.push(text.len());
    }

    #[inline]
    pub fn unit(&self, byte: usize) -> usize {
        self.byte_to_unit
            .get(byte)
            .copied()
            .unwrap_or_else(|| self.unit_to_byte.len().saturating_sub(1))
    }

    #[inline]
    pub fn byte(&self, unit: usize) -> usize {
        self.unit_to_byte
            .get(unit)
            .copied()
            .unwrap_or_else(|| self.unit_to_byte.last().copied().unwrap_or(0))
    }

    #[inline]
    pub fn unit_len(&self) -> usize {
        self.unit_to_byte.len().saturating_sub(1)
    }
}

/// Session-local Android font face catalogue mapping host font keys to `FontId`.
pub struct AndroidFonts {
    faces: Vec<(String, u16)>,
    face_index: HashMap<String, u32>,
    bold_face: Option<u32>,
    /// Plan-declared custom font stacks (`stack >= 8`) mapped to ordered host keys
    /// (e.g. `["family:DisplayHeavy", "sans-serif"]`).
    custom_stacks: HashMap<u16, Vec<String>>,
    metrics_cache: HashMap<FontId, FontMetrics>,
    langs: Vec<String>,
}

impl Default for AndroidFonts {
    fn default() -> Self {
        Self::new()
    }
}

impl AndroidFonts {
    pub fn new() -> Self {
        let mut face_index = HashMap::new();
        face_index.insert(SYSTEM_REGULAR_FACE.to_owned(), 0);
        Self {
            faces: vec![(SYSTEM_REGULAR_FACE.to_owned(), 400)],
            face_index,
            bold_face: None,
            custom_stacks: HashMap::new(),
            metrics_cache: HashMap::new(),
            langs: Vec::new(),
        }
    }

    /// Register a plan-declared custom font stack (`stack >= 8`) with its ordered host keys.
    pub fn register_custom_stack(&mut self, stack: u16, members: Vec<String>) {
        self.custom_stacks.insert(stack, members);
    }

    pub fn intern(&mut self, face_key: &str, default_weight: u16) -> u32 {
        if let Some(&idx) = self.face_index.get(face_key) {
            return idx;
        }
        let idx = self.faces.len() as u32;
        self.faces.push((face_key.to_owned(), default_weight));
        self.face_index.insert(face_key.to_owned(), idx);
        idx
    }

    pub fn resolve_font(&mut self, base: FontId, size: f32, weight: u16) -> FontId {
        let bold = weight >= 600;
        if let Some((stack, italic)) = base.custom_stack_spec() {
            if let Some(members) = self.custom_stacks.get(&stack) {
                if !members.is_empty() {
                    let joined = members
                        .iter()
                        .map(|m| m.strip_prefix("family:").unwrap_or(m.as_str()))
                        .collect::<Vec<_>>()
                        .join("|");
                    let key = if members.len() == 1 && !members[0].starts_with("family:") {
                        match (bold, italic) {
                            (false, false) => joined,
                            (true, false) => format!("{joined}:bold"),
                            (false, true) => format!("{joined}:italic"),
                            (true, true) => format!("{joined}:bold:italic"),
                        }
                    } else {
                        match (weight != 400, italic) {
                            (false, false) => format!("stack:{joined}"),
                            (true, false) => format!("stack:{joined}:w{weight}"),
                            (false, true) => format!("stack:{joined}:italic"),
                            (true, true) => format!("stack:{joined}:w{weight}:italic"),
                        }
                    };
                    let idx = self.intern(&key, weight.clamp(100, 900));
                    return FontId(idx).at_size(size);
                }
            }
            return self.resolve_font(FontId::generic(0, italic), size, weight);
        }
        if let Some((family, italic)) = base.generic_spec() {
            let base_name = match family {
                1 => "serif",
                2 => "monospace",
                _ => "sans-serif",
            };
            let key = match (bold, italic) {
                (false, false) => base_name.to_owned(),
                (true, false) => format!("{base_name}:bold"),
                (false, true) => format!("{base_name}:italic"),
                (true, true) => format!("{base_name}:bold:italic"),
            };
            let idx = self.intern(&key, if bold { 700 } else { 400 });
            return FontId(idx).at_size(size);
        }
        if base.0 == 0 && bold {
            let idx = if let Some(b) = self.bold_face {
                b
            } else {
                let id = self.intern(SYSTEM_BOLD_FACE, 700);
                self.bold_face = Some(id);
                id
            };
            return FontId(idx).at_size(size);
        }
        base.at_size(size)
    }

    pub fn face_key(&self, id: FontId) -> (&str, u16) {
        self.faces
            .get(id.0 as usize)
            .map(|(k, w)| (k.as_str(), *w))
            .unwrap_or((SYSTEM_REGULAR_FACE, 400))
    }

    pub fn faces(&self) -> &[(String, u16)] {
        &self.faces
    }

    pub fn lang(&mut self, tag: &str) -> Lang {
        if tag.is_empty() {
            return Lang(0);
        }
        if let Some(i) = self.langs.iter().position(|t| t == tag) {
            return Lang(i as u32 + 1);
        }
        self.langs.push(tag.to_owned());
        Lang(self.langs.len() as u32)
    }

    pub fn lang_tag(&self, lang: Lang) -> &str {
        self.langs
            .get((lang.0 as usize).wrapping_sub(1))
            .map(String::as_str)
            .unwrap_or("")
    }

    pub fn clear_environment_caches(&mut self) {
        self.metrics_cache.clear();
    }
}

struct CachedFallbackWindow {
    text: String,
    lang: Lang,
    features: FeatureSetId,
    font: FontId,
    rtl: bool,
    glyphs: Option<Vec<Glyph>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct WordKey {
    font: FontId,
    lang: Lang,
    level: BidiLevel,
    features: FeatureSetId,
}

/// Session-local Android Tier-2 shaper (`P12`: zero process-wide state).
pub struct AndroidShaper<B: AndroidShaperBridge> {
    pub bridge: B,
    pub fonts: AndroidFonts,
    utf16: Utf16Map,
    single_char_cache: HashMap<(FontId, Lang, BidiLevel, FeatureSetId, char), ShapedRun>,
    isolated_word_cache: HashMap<WordKey, HashMap<Box<str>, ShapedRun>>,
    isolated_word_count: usize,
    fallback_windows: VecDeque<CachedFallbackWindow>,
}

impl<B: AndroidShaperBridge> AndroidShaper<B> {
    pub fn new(bridge: B) -> Self {
        Self {
            bridge,
            fonts: AndroidFonts::new(),
            utf16: Utf16Map::default(),
            single_char_cache: HashMap::new(),
            isolated_word_cache: HashMap::new(),
            isolated_word_count: 0,
            fallback_windows: VecDeque::new(),
        }
    }

    /// Clears all session-local caches on Android font-scale / locale / typeface changes.
    pub fn reset_session_caches(&mut self) {
        self.single_char_cache.clear();
        self.isolated_word_cache.clear();
        self.isolated_word_count = 0;
        self.fallback_windows.clear();
        self.fonts.clear_environment_caches();
    }

    fn try_reuse_fallback(&mut self, req: &ShapeRequest<'_>, rtl: bool) -> Option<ShapedRun> {
        let slice = &req.paragraph[req.target.clone()];
        let target_start = req.target.start as u32;
        for w_idx in (0..self.fallback_windows.len()).rev() {
            let win = &mut self.fallback_windows[w_idx];
            if win.lang == req.lang
                && win.features == req.features
                && win.font == req.font
                && win.rtl == rtl
                && win.glyphs.is_some()
                && win.text == slice
            {
                let mut glyphs = win.glyphs.take().unwrap();
                for g in &mut glyphs {
                    g.cluster += target_start;
                }
                return Some(ShapedRun {
                    glyphs: glyphs.into(),
                    font: req.font,
                    unsafe_to_break: None,
                    unsafe_to_concat: None,
                });
            }
        }
        None
    }
}

/// Compute UAX #29 extended grapheme cluster boundaries in `text` (sorted, including `0`
/// and `text.len()`). Used to snap host fallback font transitions onto grapheme boundaries
/// so multi-scalar clusters (Devanagari conjuncts, combining marks, ZWJ emoji) are never
/// split across font runs (`LLP 1186` §5.4).
fn grapheme_boundaries(text: &str) -> Vec<usize> {
    use exact_text_tables::{
        grapheme_break_class, indic_conjunct_break, is_extended_pictographic,
        GraphemeBreakClass as G, IndicConjunctBreak as I,
    };
    let mut bounds = Vec::with_capacity(text.len() / 2 + 2);
    let mut prev: Option<G> = None;
    let mut ri_odd = false;
    let mut linker = false;
    let mut pictographic = false;
    let mut pictographic_zwj = false;
    for (byte, ch) in text.char_indices() {
        let split = if matches!(ch, ' '..='~') {
            let s = prev != Some(G::Prepend);
            ri_odd = false;
            linker = false;
            pictographic_zwj = false;
            pictographic = false;
            prev = Some(G::Other);
            s
        } else {
            let current = grapheme_break_class(ch);
            let indic = indic_conjunct_break(ch);
            let pict = is_extended_pictographic(ch);
            let s = match (prev, current) {
                (None, _) => true,
                (Some(G::CR), G::LF) => false,
                (Some(G::Control | G::CR | G::LF), _) | (_, G::Control | G::CR | G::LF) => true,
                (Some(G::L), G::L | G::V | G::LV | G::LVT)
                | (Some(G::LV | G::V), G::V | G::T)
                | (Some(G::LVT | G::T), G::T) => false,
                (_, G::Extend | G::ZWJ | G::SpacingMark) | (Some(G::Prepend), _) => false,
                _ if linker && indic == I::Consonant => false,
                _ if pictographic_zwj && pict => false,
                (Some(G::RegionalIndicator), G::RegionalIndicator) => !ri_odd,
                _ => true,
            };
            ri_odd = current == G::RegionalIndicator && !ri_odd;
            linker = indic == I::Linker || (indic == I::Extend && linker);
            pictographic_zwj = pictographic && current == G::ZWJ;
            pictographic = pict || (current == G::Extend && pictographic);
            prev = Some(current);
            s
        };
        if split {
            bounds.push(byte);
        }
    }
    bounds.push(text.len());
    bounds
}

/// Snap `byte` down to the start of the enclosing extended grapheme cluster in `bounds`.
#[inline]
fn snap_to_grapheme_start(bounds: &[usize], byte: usize) -> usize {
    match bounds.binary_search(&byte) {
        Ok(i) => bounds[i],
        Err(i) => bounds[i.saturating_sub(1)],
    }
}

/// Enforces monotone logical cluster indices across reordered clusters, matching
/// Core Text's cluster contract (LTR backward min, RTL forward min).
pub fn monotone_clusters(glyphs: &mut [Glyph], rtl: bool) {
    if rtl {
        for i in 1..glyphs.len() {
            let least = glyphs[i].cluster.min(glyphs[i - 1].cluster);
            glyphs[i].cluster = least;
        }
    } else {
        for i in (1..glyphs.len()).rev() {
            let least = glyphs[i - 1].cluster.min(glyphs[i].cluster);
            glyphs[i - 1].cluster = least;
        }
    }
}

impl<B: AndroidShaperBridge> Shaper for AndroidShaper<B> {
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
        let slice = &req.paragraph[req.target.clone()];
        let single_char = if is_isolated && slice.len() <= 4 {
            let mut chars = slice.chars();
            match (chars.next(), chars.next()) {
                (Some(ch), None) => Some(ch),
                _ => None,
            }
        } else {
            None
        };
        if let Some(ch) = single_char {
            let key = (req.font, req.lang, req.level, req.features, ch);
            if let Some(cached) = self.single_char_cache.get(&key) {
                let mut out = cached.clone();
                for g in out.glyphs.iter_mut() {
                    g.cluster = req.target.start as u32;
                }
                return out;
            }
        }
        let rtl = req.level.0 & 1 == 1;
        if is_isolated && single_char != Some(' ') {
            if let Some(reused) = self.try_reuse_fallback(req, rtl) {
                return reused;
            }
        }
        if is_isolated
            && single_char.is_none()
            && slice.len() <= MAX_CACHED_WORD_BYTES
            && !slice.as_bytes().contains(&b' ')
        {
            let key = WordKey {
                font: req.font,
                lang: req.lang,
                level: req.level,
                features: req.features,
            };
            if let Some(cached) = self
                .isolated_word_cache
                .get(&key)
                .and_then(|b| b.get(slice))
            {
                let mut out = cached.clone();
                let start = req.target.start as u32;
                for g in out.glyphs.iter_mut() {
                    g.cluster += start;
                }
                return out;
            }
        }

        let context = &req.paragraph[req.context.clone()];
        self.utf16.fill(context);
        let u_start = self.utf16.unit(req.target.start - req.context.start);
        let u_end = self.utf16.unit(req.target.end - req.context.start);
        let req_font =
            if req.font.generic_spec().is_some() || req.font.custom_stack_spec().is_some() {
                self.fonts.resolve_font(req.font, req.font.size(), 400)
            } else {
                req.font
            };
        let (face_key, weight) = self.fonts.face_key(req_font);
        let face_key = face_key.to_owned();
        let lang_tag = self.fonts.lang_tag(req.lang).to_owned();
        let host_req = HostShapeRequest {
            context,
            target_utf16_start: u_start,
            target_utf16_len: u_end.saturating_sub(u_start),
            face_key: &face_key,
            size: req.font.size(),
            weight,
            rtl,
            lang_tag: &lang_tag,
        };
        let host_out = self.bridge.shape_run(&host_req);
        let mut resolved_font = req.font;
        if let Some(first) = host_out.glyphs.first() {
            if !first.face_key.is_empty() {
                let idx = self.fonts.intern(&first.face_key, weight);
                resolved_font = FontId(idx).at_size(req.font.size());
            }
        }
        let mut glyphs = Vec::with_capacity(host_out.glyphs.len());
        for g in &host_out.glyphs {
            let byte = req.context.start + self.utf16.byte(g.utf16_index as usize);
            glyphs.push(Glyph {
                id: g.id,
                advance: g.advance,
                x_offset: g.x_offset,
                y_offset: g.y_offset,
                cluster: byte as u32,
            });
        }
        monotone_clusters(&mut glyphs, rtl);
        let shaped = ShapedRun {
            glyphs: glyphs.into(),
            font: resolved_font,
            unsafe_to_break: None,
            unsafe_to_concat: None,
        };
        if let Some(ch) = single_char {
            if self.single_char_cache.len() >= MAX_SINGLE_CHAR_CACHE {
                self.single_char_cache.clear();
            }
            let mut template = shaped.clone();
            for g in template.glyphs.iter_mut() {
                g.cluster = 0;
            }
            self.single_char_cache
                .insert((req.font, req.lang, req.level, req.features, ch), template);
        } else if is_isolated
            && resolved_font == req.font
            && slice.len() <= MAX_CACHED_WORD_BYTES
            && !slice.as_bytes().contains(&b' ')
        {
            if self.isolated_word_count >= MAX_ISOLATED_WORD_CACHE {
                self.isolated_word_cache.clear();
                self.isolated_word_count = 0;
            }
            let mut template = shaped.clone();
            let start = req.target.start as u32;
            for g in template.glyphs.iter_mut() {
                g.cluster = g.cluster.saturating_sub(start);
            }
            let key = WordKey {
                font: req.font,
                lang: req.lang,
                level: req.level,
                features: req.features,
            };
            let bucket = self.isolated_word_cache.entry(key).or_default();
            if bucket.insert(Box::from(slice), template).is_none() {
                self.isolated_word_count += 1;
            }
        }
        shaped
    }

    fn metrics(&mut self, font: FontId) -> FontMetrics {
        let font = if font.generic_spec().is_some() || font.custom_stack_spec().is_some() {
            self.fonts.resolve_font(font, font.size(), 400)
        } else {
            font
        };
        if let Some(&cached) = self.fonts.metrics_cache.get(&font) {
            return cached;
        }
        let (face_key, weight) = self.fonts.face_key(font);
        let face_key = face_key.to_owned();
        let metrics = self.bridge.font_metrics(&face_key, font.size(), weight);
        self.fonts.metrics_cache.insert(font, metrics);
        metrics
    }

    fn fallback(
        &mut self,
        text: &str,
        style: &FontStyle,
        lang: Lang,
    ) -> Vec<(Range<usize>, FontId)> {
        if text.is_empty() {
            return Vec::new();
        }
        let requested = self
            .fonts
            .resolve_font(style.font, style.size, style.weight);
        self.utf16.fill(text);
        let (face_key, weight) = self.fonts.face_key(requested);
        let face_key = face_key.to_owned();
        let lang_tag = self.fonts.lang_tag(lang).to_owned();
        let host_out = self.bridge.shape_run(&HostShapeRequest {
            context: text,
            target_utf16_start: 0,
            target_utf16_len: self.utf16.unit_len(),
            face_key: &face_key,
            size: style.size,
            weight: style.weight.max(weight),
            rtl: false,
            lang_tag: &lang_tag,
        });
        if host_out.glyphs.is_empty() {
            return vec![(0..text.len(), requested)];
        }

        // Group glyphs into contiguous byte ranges by resolved FontId.
        // Snap every glyph's byte offset down to its enclosing UAX #29 grapheme cluster
        // start so approximate host cluster offsets (e.g. Android PositionedGlyphs) or
        // font changes on combining marks/matras can never split a grapheme cluster.
        let g_bounds = grapheme_boundaries(text);
        let mut pairs: Vec<(usize, FontId)> = Vec::with_capacity(host_out.glyphs.len());
        for g in &host_out.glyphs {
            let raw_byte = self.utf16.byte(g.utf16_index as usize);
            let byte = snap_to_grapheme_start(&g_bounds, raw_byte.min(text.len()));
            let fid = if g.face_key.is_empty() {
                requested
            } else {
                let idx = self.fonts.intern(&g.face_key, style.weight.max(weight));
                FontId(idx).at_size(style.size)
            };
            pairs.push((byte, fid));
        }
        pairs.sort_by_key(|p| p.0);
        let mut out: Vec<(Range<usize>, FontId)> = Vec::new();
        for (i, &(byte, font)) in pairs.iter().enumerate() {
            let start = if i == 0 { 0 } else { byte };
            let end = pairs
                .get(i + 1)
                .map_or(text.len(), |next| next.0.max(start));
            if start >= end {
                continue;
            }
            match out.last_mut() {
                Some(last) if last.1 == font => last.0.end = end,
                _ => out.push((start..end, font)),
            }
        }
        if out.is_empty() {
            out.push((0..text.len(), requested));
        } else {
            // Guarantee exact `[0, text.len())` contiguous coverage with no gaps.
            out[0].0.start = 0;
            if let Some(last) = out.last_mut() {
                last.0.end = text.len();
            }
        }
        // If the entire paragraph shaped cleanly in one LTR font face, retain
        // its glyphs for immediate reuse by the following `shape()` call.
        if out.len() == 1 && text.len() <= MAX_FALLBACK_WINDOW_BYTES {
            let single_font = out[0].1;
            let mut glyphs = Vec::with_capacity(host_out.glyphs.len());
            for g in &host_out.glyphs {
                glyphs.push(Glyph {
                    id: g.id,
                    advance: g.advance,
                    x_offset: g.x_offset,
                    y_offset: g.y_offset,
                    cluster: self.utf16.byte(g.utf16_index as usize) as u32,
                });
            }
            monotone_clusters(&mut glyphs, false);
            if self.fallback_windows.len() >= MAX_FALLBACK_WINDOWS {
                self.fallback_windows.pop_front();
            }
            self.fallback_windows.push_back(CachedFallbackWindow {
                text: text.to_owned(),
                lang,
                features: style.features,
                font: single_font,
                rtl: false,
                glyphs: Some(glyphs),
            });
        }
        out
    }

    fn word_boundaries(&mut self, text: &str, lang: Lang) -> Option<Segmentation> {
        let lang_tag = self.fonts.lang_tag(lang).to_owned();
        let mut boundaries = self.bridge.word_boundaries(text, &lang_tag)?;
        boundaries.retain(|&b| b <= text.len() && text.is_char_boundary(b));
        boundaries.sort_unstable();
        boundaries.dedup();
        Some(Segmentation {
            boundaries,
            provider: "AndroidICUBreakIterator".into(),
            version: self.bridge.provider_version(),
        })
    }

    fn capabilities(&self) -> ShaperCapabilities {
        ShaperCapabilities {
            range_in_context: true,
            unsafe_to_break: false,
            unsafe_to_concat: false,
        }
    }
}

/// Decodes a little-endian packed glyph run emitted by `Tier2Shaper.kt`:
/// - `total_advance: f32`
/// - `face_count: u32`, followed by `face_count` entries of `(len: u16, utf8 bytes)`
/// - `glyph_count: u32`, followed by `glyph_count` entries of:
///   `(glyph_id: u32, face_idx: u16, advance: f32, x_offset: f32, y_offset: f32, utf16_index: u32)` (`22 B`).
pub fn decode_packed_run(bytes: &[u8]) -> Option<HostShapedRun> {
    let mut at = 0usize;
    let read_u16 = |at: &mut usize| -> Option<u16> {
        let s = bytes.get(*at..*at + 2)?;
        *at += 2;
        Some(u16::from_le_bytes([s[0], s[1]]))
    };
    let read_u32 = |at: &mut usize| -> Option<u32> {
        let s = bytes.get(*at..*at + 4)?;
        *at += 4;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    };
    let read_f32 = |at: &mut usize| -> Option<f32> { read_u32(at).map(f32::from_bits) };

    let total_advance = read_f32(&mut at)?;
    let face_count = read_u32(&mut at)? as usize;
    let mut faces = Vec::with_capacity(face_count);
    for _ in 0..face_count {
        let len = read_u16(&mut at)? as usize;
        let slice = bytes.get(at..at + len)?;
        at += len;
        faces.push(std::str::from_utf8(slice).ok()?.to_owned());
    }
    let glyph_count = read_u32(&mut at)? as usize;
    let mut glyphs = Vec::with_capacity(glyph_count);
    for _ in 0..glyph_count {
        let id = read_u32(&mut at)?;
        let face_idx = read_u16(&mut at)? as usize;
        let advance = read_f32(&mut at)?;
        let x_offset = read_f32(&mut at)?;
        let y_offset = read_f32(&mut at)?;
        let utf16_index = read_u32(&mut at)?;
        let face_key = faces.get(face_idx)?.clone();
        glyphs.push(HostGlyph {
            id,
            face_key,
            advance,
            x_offset,
            y_offset,
            utf16_index,
        });
    }
    Some(HostShapedRun {
        glyphs,
        total_advance,
    })
}

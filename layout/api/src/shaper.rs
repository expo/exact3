//! Host shaping boundary. All ranges and cluster offsets address paragraph UTF-8 bytes.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::{Epoch, FontStyle, NodeKey};
use core::ops::Range;
crate::types::id_types! {
    FeatureSetId: u32, Script: u32, Lang: u32, BidiLevel: u8,
}

/// A face in the catalogue and its CSS pixel size. The face index alone is
/// serialized in glyph records; size participates in every measurement key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FontInstance(pub u32, u32);

pub type FontId = FontInstance;

/// Construct a catalogue face at the initial CSS size.
#[allow(non_snake_case)]
pub const fn FontId(index: u32) -> FontId {
    FontInstance(index, 16_f32.to_bits())
}
impl Default for FontInstance {
    fn default() -> Self {
        FontId(0)
    }
}
impl FontInstance {
    /// Sentinel face-index base for custom font stacks declared in `Plan.stacks`
    /// (`index = 0..=0xFFFF`, bit `0x1_0000` = italic). Strictly disjoint from
    /// [`Self::GENERIC_BASE`] (`0xFFFF_FF00`) and from real catalogue indices.
    pub const CUSTOM_STACK_BASE: u32 = 0xFFFC_0000;
    /// Exclusive upper bound of the custom font-stack sentinel range.
    const CUSTOM_STACK_END: u32 = 0xFFFE_0000;

    /// Sentinel face-index base for portable generic CSS font requests resolved
    /// lazily by `Shaper::fallback` (`family`: `0` = sans/system-ui, `1` = serif,
    /// `2` = monospace, `3` = rounded; bit `0x08` = italic).
    pub const GENERIC_BASE: u32 = 0xFFFF_FF00;

    /// Construct a portable generic CSS font request at the initial CSS size.
    pub const fn generic(family: u8, italic: bool) -> Self {
        let bits = ((family as u32) & 0x07) | if italic { 0x08 } else { 0 };
        FontId(Self::GENERIC_BASE | bits)
    }

    /// Construct a plan font-stack request (`stack: u16`, `italic: bool`) at the initial CSS size.
    pub const fn custom_stack(stack: u16, italic: bool) -> Self {
        let bits = (stack as u32) | if italic { 0x1_0000 } else { 0 };
        FontId(Self::CUSTOM_STACK_BASE | bits)
    }

    /// Extract `(family, italic)` if this `FontId` is a portable generic request.
    pub const fn generic_spec(self) -> Option<(u8, bool)> {
        if self.0 >= Self::GENERIC_BASE {
            let bits = self.0 - Self::GENERIC_BASE;
            Some(((bits & 0x07) as u8, (bits & 0x08) != 0))
        } else {
            None
        }
    }

    /// Extract `(stack_index, italic)` if this `FontId` is a custom plan font-stack request.
    pub const fn custom_stack_spec(self) -> Option<(u16, bool)> {
        if self.0 >= Self::CUSTOM_STACK_BASE && self.0 < Self::CUSTOM_STACK_END {
            let bits = self.0 - Self::CUSTOM_STACK_BASE;
            let idx = (bits & 0xFFFF) as u16;
            let italic = (bits & 0x1_0000) != 0;
            Some((idx, italic))
        } else {
            None
        }
    }

    pub fn at_size(self, px: f32) -> Self {
        Self(self.0, px.to_bits())
    }
    pub fn size(self) -> f32 {
        f32::from_bits(self.1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub id: u32,
    pub advance: f32,
    pub x_offset: f32,
    pub y_offset: f32,
    pub cluster: u32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontMetrics {
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
    pub x_height: f32,
    pub alphabetic_baseline: f32,
    pub ideographic_baseline: f32,
    pub hanging_baseline: f32,
}
/// Shared UTF-8 text and its lookup hash, accumulated as the paragraph is written.
#[derive(Clone)]
pub struct ShapeParagraph(alloc::rc::Rc<ParagraphBytes>);
#[derive(Clone)]
struct ParagraphBytes {
    text: String,
    hash: u64,
}
impl ShapeParagraph {
    pub fn with_capacity(capacity: usize) -> Self {
        Self(alloc::rc::Rc::new(ParagraphBytes {
            text: String::with_capacity(capacity),
            hash: 0,
        }))
    }
    pub fn push(&mut self, ch: char) {
        let bytes = alloc::rc::Rc::make_mut(&mut self.0);
        bytes.text.push(ch);
        bytes.hash = bytes.hash.wrapping_mul(0x100000001b3) ^ u64::from(ch);
    }
    /// Whether the two are one allocation: equal without a comparison.
    pub fn ptr_eq(&self, other: &Self) -> bool {
        alloc::rc::Rc::ptr_eq(&self.0, &other.0)
    }
    /// The lookup hash, which equal texts share.
    pub fn hash(&self) -> u64 {
        self.0.hash
    }
    pub fn as_str(&self) -> &str {
        &self.0.text
    }
}
impl Default for ShapeParagraph {
    fn default() -> Self {
        Self::with_capacity(0)
    }
}
impl From<&str> for ShapeParagraph {
    fn from(text: &str) -> Self {
        let mut paragraph = Self::with_capacity(text.len());
        for ch in text.chars() {
            paragraph.push(ch);
        }
        paragraph
    }
}
impl From<String> for ShapeParagraph {
    fn from(text: String) -> Self {
        let hash = text
            .chars()
            .fold(0u64, |h, ch| h.wrapping_mul(0x100000001b3) ^ u64::from(ch));
        Self(alloc::rc::Rc::new(ParagraphBytes { text, hash }))
    }
}
impl core::fmt::Debug for ShapeParagraph {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.as_str().fmt(f)
    }
}
impl AsRef<str> for ShapeParagraph {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}
impl core::ops::Deref for ShapeParagraph {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}
impl PartialEq for ShapeParagraph {
    fn eq(&self, other: &Self) -> bool {
        alloc::rc::Rc::ptr_eq(&self.0, &other.0)
            || self.0.hash == other.0.hash && self.as_str() == other.as_str()
    }
}
impl PartialEq<&str> for ShapeParagraph {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}
impl Eq for ShapeParagraph {}
impl core::hash::Hash for ShapeParagraph {
    fn hash<H: core::hash::Hasher>(&self, h: &mut H) {
        h.write_u64(self.0.hash)
    }
}

#[derive(Clone, Debug)]
pub struct ShapeRequest<'a> {
    pub paragraph: &'a str,
    pub shared: Option<&'a ShapeParagraph>,
    pub target: Range<usize>,
    pub context: Range<usize>,
    pub font: FontId,
    pub features: FeatureSetId,
    pub level: BidiLevel,
    pub script: Script,
    pub lang: Lang,
}
pub type BitSet = Vec<bool>;
#[derive(Clone, Debug, PartialEq)]
pub struct ShapedRun {
    pub glyphs: Box<[Glyph]>,
    pub font: FontId,
    pub unsafe_to_break: Option<BitSet>,
    pub unsafe_to_concat: Option<BitSet>,
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct ShaperCapabilities {
    pub range_in_context: bool,
    pub unsafe_to_break: bool,
    pub unsafe_to_concat: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segmentation {
    pub boundaries: Vec<usize>,
    pub provider: String,
    pub version: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ShapeTicket {
    pub session: u64,
    pub generation: u64,
    pub job_id: u64,
    pub node: NodeKey,
    pub epoch: Epoch,
    pub run_index: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ShapeInput {
    pub paragraph: ShapeParagraph,
    pub target: Range<usize>,
    pub context: Range<usize>,
    pub font: FontId,
    pub features: FeatureSetId,
    pub level: BidiLevel,
    pub script: Script,
    pub lang: Lang,
    /// Covers the font catalogue and metric-affecting style values.
    pub metric_revision: u64,
}
impl Ord for ShapeInput {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        let key = |r: &ShapeInput| {
            (
                r.target.start,
                r.target.end,
                r.context.start,
                r.context.end,
                r.font,
                r.features,
                r.level,
                r.script,
                r.lang,
                r.metric_revision,
            )
        };
        key(self).cmp(&key(other)).then_with(|| {
            let (a, b) = (&self.paragraph.0, &other.paragraph.0);
            if alloc::rc::Rc::ptr_eq(a, b) {
                return core::cmp::Ordering::Equal;
            }
            a.hash.cmp(&b.hash).then_with(|| a.text.cmp(&b.text))
        })
    }
}
impl PartialOrd for ShapeInput {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl ShapeInput {
    pub fn request(&self) -> ShapeRequest<'_> {
        ShapeRequest {
            paragraph: &self.paragraph,
            shared: Some(&self.paragraph),
            target: self.target.clone(),
            context: self.context.clone(),
            font: self.font,
            features: self.features,
            level: self.level,
            script: self.script,
            lang: self.lang,
        }
    }
}
impl ShapeRequest<'_> {
    pub fn is_valid(&self) -> bool {
        self.font.size().is_finite()
            && self.font.size() >= 0.
            && self.target.end <= u32::MAX as usize
            && self.context.start <= self.target.start
            && self.target.end <= self.context.end
            && self.paragraph.get(self.context.clone()).is_some()
            && self.paragraph.get(self.target.clone()).is_some()
    }

    pub fn accepts(&self, run: &ShapedRun) -> bool {
        let mut previous = None;
        self.accepts_font(run)
            && run.glyphs.iter().all(|glyph| {
                let accepted = self.accepts_glyph(glyph, previous);
                previous = Some(glyph.cluster);
                accepted
            })
    }

    pub(crate) fn accepts_font(&self, run: &ShapedRun) -> bool {
        // A substituted face is shaped at the requested size.
        self.is_valid() && run.font.size().to_bits() == self.font.size().to_bits()
    }

    pub fn accepts_glyph(&self, glyph: &Glyph, previous: Option<u32>) -> bool {
        let cluster = glyph.cluster;
        let byte = cluster as usize;
        previous.is_none_or(|previous| {
            if self.level.0 & 1 == 1 {
                cluster <= previous
            } else {
                cluster >= previous
            }
        }) && self.target.contains(&byte)
            && self.paragraph.is_char_boundary(byte)
            && glyph.advance.is_finite()
            && glyph.x_offset.is_finite()
            && glyph.y_offset.is_finite()
    }
}
#[derive(Clone, Debug, Default)]
pub struct ShapeBatch {
    pub requests: Vec<(ShapeTicket, ShapeInput)>,
}
/// One host post for a paragraph's independently itemized runs.
pub trait CollectShapes {
    fn reserve(&mut self, runs: usize);
    fn collect(&mut self, request: &ShapeRequest<'_>);
    fn poll_batch(&mut self) -> core::task::Poll<()>;
}
pub const FALLBACK_BYTES_PER_POLL: usize = 4096;

pub trait Shaper {
    fn collector(&mut self) -> Option<&mut dyn CollectShapes> {
        None
    }
    fn shape(&mut self, req: &ShapeRequest<'_>) -> ShapedRun;
    /// A paragraph retaining its preparation can wait for the requested run.
    fn poll_shape(&mut self, req: &ShapeRequest<'_>) -> core::task::Poll<ShapedRun> {
        core::task::Poll::Ready(self.shape(req))
    }
    /// A paragraph shows its text before it asks for a run of it. A shaper that holds
    /// runs of an equal text under another allocation answers with that one, which the
    /// paragraph then asks by; it may compare the two a part a poll.
    fn poll_text(&mut self, _text: &ShapeParagraph) -> core::task::Poll<Option<ShapeParagraph>> {
        core::task::Poll::Ready(None)
    }
    fn metrics(&mut self, font: FontId) -> FontMetrics;
    fn fallback(
        &mut self,
        text: &str,
        style: &FontStyle,
        lang: Lang,
    ) -> Vec<(Range<usize>, FontId)>;
    /// Host limit on target bytes in one request. The itemizer also caps the request.
    fn fallback_window_limit(&self) -> usize {
        usize::MAX
    }
    /// Certify that unchanged text keeps its fallback faces when an edit changes
    /// the paragraph or repartitions the targets.
    fn fallback_is_edit_local(&self) -> bool {
        false
    }
    /// Resolve an absolute target in its paragraph. Returned ranges are target-relative.
    /// Hosts that depend on paragraph offsets or surrounding text implement this method.
    /// The default is for fallback determined by the target slice alone.
    fn fallback_window(
        &mut self,
        text: &str,
        target: Range<usize>,
        style: &FontStyle,
        lang: Lang,
    ) -> Vec<(Range<usize>, FontId)> {
        self.fallback(&text[target], style, lang)
    }
    fn word_boundaries(&mut self, text: &str, lang: Lang) -> Option<Segmentation>;
    fn capabilities(&self) -> ShaperCapabilities;
}
#[derive(Clone, Debug)]
pub struct DeterministicShaper {
    pub em: f32,
}
impl Default for DeterministicShaper {
    fn default() -> Self {
        Self { em: 16. }
    }
}
impl Shaper for DeterministicShaper {
    fn fallback_is_edit_local(&self) -> bool {
        true
    }

    fn shape(&mut self, req: &ShapeRequest<'_>) -> ShapedRun {
        assert!(
            req.context.start <= req.target.start
                && req.target.end <= req.context.end
                && req.context.end <= req.paragraph.len()
        );
        let mut glyphs: Vec<_> = req.paragraph[req.target.clone()]
            .char_indices()
            .map(|(offset, ch)| Glyph {
                id: ch.into(),
                advance: self.em,
                x_offset: 0.,
                y_offset: 0.,
                cluster: (req.target.start + offset)
                    .try_into()
                    .expect("paragraph exceeds cluster range"),
            })
            .collect();
        if req.level.0 % 2 == 1 {
            glyphs.reverse()
        }
        let safe = Some(vec![false; glyphs.len()]);
        ShapedRun {
            font: req.font,
            glyphs: glyphs.into(),
            unsafe_to_break: safe.clone(),
            unsafe_to_concat: safe,
        }
    }
    fn metrics(&mut self, _: FontId) -> FontMetrics {
        FontMetrics {
            ascent: 0.8 * self.em,
            descent: 0.2 * self.em,
            line_gap: 0.,
            x_height: 0.8 * self.em,
            alphabetic_baseline: 0.,
            ideographic_baseline: -0.2 * self.em,
            hanging_baseline: 0.8 * self.em,
        }
    }
    fn fallback(&mut self, text: &str, style: &FontStyle, _: Lang) -> Vec<(Range<usize>, FontId)> {
        if text.is_empty() {
            vec![]
        } else {
            vec![(0..text.len(), style.font.at_size(style.size))]
        }
    }
    fn word_boundaries(&mut self, _: &str, _: Lang) -> Option<Segmentation> {
        None
    }
    fn capabilities(&self) -> ShaperCapabilities {
        ShaperCapabilities {
            range_in_context: true,
            unsafe_to_break: true,
            unsafe_to_concat: true,
        }
    }
}

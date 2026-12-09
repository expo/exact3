use crate::itemize::Run;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use core::{num::NonZeroU32, ops::Range, task::Poll};
use exact_layout::{
    BidiLevel, FeatureSetId, FontId, Glyph, Lang, Script, ShapeFailure, ShapeParagraph,
    ShapeRequest, ShapedRun, Shaper, ShaperCapabilities, TextStyle,
};
/// The horizontal block ellipsis is shaped in the clamping block's font.
pub fn block_ellipsis(style: &TextStyle, revision: u64) -> exact_layout::ShapeInput {
    let text = "…";
    exact_layout::ShapeInput {
        paragraph: text.into(),
        target: 0..text.len(),
        context: 0..text.len(),
        font: style.font.font.at_size(style.font.size),
        features: style.font.features,
        level: BidiLevel(0),
        script: Script(exact_text_tables::Script::Common as u32),
        lang: style.lang,
        metric_revision: revision,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Joining {
    VirtualJoiner,
    #[default]
    WholeRun,
}
pub fn runs_glyph_equal(a: &ShapedRun, b: &ShapedRun) -> bool {
    a.font == b.font
        && a.glyphs.len() == b.glyphs.len()
        && a.glyphs.iter().zip(&b.glyphs).all(|(a, b)| {
            a.id == b.id
                && a.cluster == b.cluster
                && a.advance.to_bits() == b.advance.to_bits()
                && a.x_offset.to_bits() == b.x_offset.to_bits()
                && a.y_offset.to_bits() == b.y_offset.to_bits()
        })
}
pub fn joining_run(run: &Run) -> bool {
    use exact_text_tables::Script::*;
    matches!(
        run.script,
        Arabic
            | Syriac
            | Mongolian
            | Nko
            | Mandaic
            | PhagsPa
            | Manichaean
            | PsalterPahlavi
            | Adlam
            | HanifiRohingya
            | Sogdian
            | OldUyghur
    )
}
/// A format character that has no glyph of its own on a line.
pub fn hidden(c: char) -> bool {
    matches!(c,'\u{ad}'|'\u{200b}'|'\u{2060}'|'\u{feff}'|'\u{61c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Edges {
    pub join_start: bool,
    pub join_end: bool,
    pub hyphen: bool,
}
/// Shape with isolated context. Virtual edge characters and invisible controls have no
/// source glyph; every retained cluster is translated back to its paragraph byte.
pub fn isolated(
    shaper: &mut dyn Shaper,
    text: &str,
    run: &Run,
    style: &TextStyle,
    range: Range<usize>,
    edges: Edges,
) -> Result<ShapedRun, ShapeFailure> {
    IsolatedShape::new(run, style, range.clone(), range, edges).finish(shaper, text)
}

pub(crate) async fn isolated_steps(
    shaper: &mut dyn Shaper,
    text: &ShapeParagraph,
    run: &Run,
    style: &TextStyle,
    range: Range<usize>,
    edges: Edges,
    work: &mut crate::work::Work,
) -> Result<ShapedRun, ShapeFailure> {
    // Fast synchronous path avoiding per-character/per-glyph state-machine
    // transitions when there are no virtual joiners or hidden format controls.
    if !work.can_wait_for_shaping && !edges.join_start && !edges.join_end {
        if let Some(slice) = text.as_str().get(range.clone()) {
            let has_hidden = !slice.is_ascii() && slice.chars().any(hidden);
            if !has_hidden {
                let mut font = run.font;
                for attempt in 0..2 {
                    let request = ShapeRequest {
                        paragraph: text.as_str(),
                        shared: Some(text),
                        context: range.clone(),
                        target: range.clone(),
                        font,
                        features: style.font.features,
                        level: run.level,
                        script: Script(run.script as u32),
                        lang: style.lang,
                    };
                    if !request.is_valid() {
                        return Err(ShapeFailure::InvalidReply);
                    }
                    let reply = shaper.shape(&request);
                    let mut previous = None;
                    for glyph in &reply.glyphs {
                        if !request.accepts_glyph(glyph, previous) {
                            return Err(ShapeFailure::InvalidReply);
                        }
                        previous = Some(glyph.cluster);
                    }
                    if attempt == 0 && reply.font != font {
                        font = reply.font;
                        continue;
                    }
                    return Ok(reply);
                }
            }
        }
    }
    let mut shape = IsolatedShape::new(run, style, range.clone(), range, edges);
    loop {
        charge!(work);
        let mut waiting = false;
        let next = shape.advance(text, Some(text), |request| {
            let reply = if work.can_wait_for_shaping {
                shaper.poll_shape(request)
            } else {
                Poll::Ready(shaper.shape(request))
            };
            waiting = reply.is_pending();
            reply
        });
        if let Poll::Ready(run) = next {
            return run;
        }
        if waiting {
            crate::work::checkpoint().await;
        }
    }
}

/// Visit the same isolated request that will consume the delivered run.
pub(crate) async fn collect_request(
    collector: &mut dyn exact_layout::CollectShapes,
    text: &ShapeParagraph,
    run: &Run,
    style: &TextStyle,
    range: Range<usize>,
    edges: Edges,
    work: &mut crate::work::Work,
) {
    let mut shape = IsolatedShape::new(run, style, range.clone(), range, edges);
    loop {
        charge!(work);
        let mut collected = false;
        let step = shape.advance(text, Some(text), |request| {
            collector.collect(request);
            collected = true;
            Poll::Pending
        });
        if collected || step.is_ready() {
            return;
        }
    }
}

enum ShapeStage {
    Start,
    Scan,
    Build,
    Request,
    Validate,
    Project,
}

#[derive(Default)]
struct ShapeBuffer {
    text: ShapeParagraph,
    sources: Vec<Option<NonZeroU32>>,
}

impl ShapeBuffer {
    fn push(&mut self, ch: char, source: Option<u32>) {
        self.text.push(ch);
        self.sources
            .push(source.and_then(|byte| NonZeroU32::new(byte + 1)));
        self.sources
            .extend(core::iter::repeat_n(None, ch.len_utf8() - 1));
    }
}

pub(crate) struct IsolatedShape {
    target: Range<usize>,
    selected: Range<usize>,
    edges: Edges,
    font: FontId,
    level: BidiLevel,
    script: Script,
    lang: Lang,
    features: FeatureSetId,
    stage: ShapeStage,
    cursor: usize,
    buffer: Option<ShapeBuffer>,
    substituted: bool,
    reply: Option<ShapedRun>,
    projected: Vec<Glyph>,
}

impl IsolatedShape {
    fn new(
        run: &Run,
        style: &TextStyle,
        target: Range<usize>,
        selected: Range<usize>,
        edges: Edges,
    ) -> Self {
        Self {
            cursor: target.start,
            target,
            selected,
            edges,
            font: run.font,
            level: run.level,
            script: Script(run.script as u32),
            lang: style.lang,
            features: style.font.features,
            stage: ShapeStage::Start,
            buffer: None,
            substituted: false,
            reply: None,
            projected: Vec::new(),
        }
    }

    fn request<'a>(&'a self, text: &'a str) -> ShapeRequest<'a> {
        let (paragraph, target) = self.buffer.as_ref().map_or_else(
            || (text, self.target.clone()),
            |buffer| (buffer.text.as_str(), 0..buffer.text.len()),
        );
        ShapeRequest {
            paragraph,
            shared: self.buffer.as_ref().map(|b| &b.text),
            context: target.clone(),
            target,
            font: self.font,
            features: self.features,
            level: self.level,
            script: self.script,
            lang: self.lang,
        }
    }

    fn build(&mut self) {
        let mut buffer = ShapeBuffer {
            text: ShapeParagraph::with_capacity(self.target.len().saturating_add(6)),
            sources: Vec::with_capacity(self.target.len().saturating_add(6)),
        };
        if self.edges.join_start {
            buffer.push('\u{200d}', None);
        }
        self.cursor = self.target.start;
        self.buffer = Some(buffer);
        self.stage = ShapeStage::Build;
    }

    pub(crate) fn step(
        &mut self,
        shaper: &mut dyn Shaper,
        text: &ShapeParagraph,
        synchronous: bool,
    ) -> (Poll<Result<ShapedRun, ShapeFailure>>, bool) {
        let mut waiting = false;
        let progress = self.advance(text, Some(text), |request| {
            let reply = if synchronous {
                Poll::Ready(shaper.shape(request))
            } else {
                shaper.poll_shape(request)
            };
            waiting = reply.is_pending();
            reply
        });
        (progress, waiting)
    }

    fn advance(
        &mut self,
        text: &str,
        shared: Option<&ShapeParagraph>,
        request_run: impl FnOnce(&ShapeRequest<'_>) -> Poll<ShapedRun>,
    ) -> Poll<Result<ShapedRun, ShapeFailure>> {
        match self.stage {
            ShapeStage::Start => {
                if !self.request(text).is_valid() {
                    return Poll::Ready(Err(ShapeFailure::InvalidReply));
                }
                if self.edges.join_start || self.edges.join_end {
                    self.build();
                } else {
                    self.stage = ShapeStage::Scan;
                }
            }
            ShapeStage::Scan => match text[self.cursor..self.target.end].chars().next() {
                Some(ch) if hidden(ch) => self.build(),
                Some(ch) => self.cursor += ch.len_utf8(),
                None => self.stage = ShapeStage::Request,
            },
            ShapeStage::Build => {
                let buffer = self.buffer.as_mut().unwrap();
                if let Some(ch) = text[self.cursor..self.target.end].chars().next() {
                    let source = self.cursor;
                    self.cursor += ch.len_utf8();
                    let hyphen =
                        self.edges.hyphen && ch == '\u{ad}' && self.cursor == self.target.end;
                    if hyphen || !hidden(ch) {
                        buffer.push(if hyphen { '‐' } else { ch }, Some(source as u32));
                    }
                } else {
                    if self.edges.join_end {
                        buffer.push('\u{200d}', None);
                    }
                    self.stage = ShapeStage::Request;
                }
            }
            ShapeStage::Request => {
                let mut request = self.request(text);
                request.shared = request.shared.or(shared);
                if !request.is_valid() {
                    return Poll::Ready(Err(ShapeFailure::InvalidReply));
                }
                let Poll::Ready(reply) = request_run(&request) else {
                    return Poll::Pending;
                };
                self.reply = Some(reply);
                self.cursor = 0;
                self.stage = ShapeStage::Validate;
            }
            ShapeStage::Validate => {
                let reply = self.reply.as_ref().unwrap();
                if let Some(glyph) = reply.glyphs.get(self.cursor) {
                    let previous = self.cursor.checked_sub(1).map(|i| reply.glyphs[i].cluster);
                    if !self.request(text).accepts_glyph(glyph, previous) {
                        return Poll::Ready(Err(ShapeFailure::InvalidReply));
                    }
                    self.cursor += 1;
                } else if !self.substituted && reply.font != self.font {
                    self.substituted = true;
                    self.font = reply.font;
                    self.stage = ShapeStage::Request;
                } else if self.buffer.is_none() && self.target == self.selected {
                    return Poll::Ready(Ok(self.reply.take().unwrap()));
                } else {
                    self.cursor = 0;
                    self.stage = ShapeStage::Project;
                }
            }
            ShapeStage::Project => {
                let reply = self.reply.as_ref().unwrap();
                if let Some(glyph) = reply.glyphs.get(self.cursor) {
                    self.cursor += 1;
                    let byte = glyph.cluster;
                    let source = self.buffer.as_ref().map_or(Some(byte), |buffer| {
                        buffer.sources[byte as usize].map(|byte| byte.get() - 1)
                    });
                    if let Some(source) =
                        source.filter(|&source| self.selected.contains(&(source as usize)))
                    {
                        let mut glyph = glyph.clone();
                        glyph.cluster = source;
                        self.projected.push(glyph);
                    }
                } else {
                    let mut reply = self.reply.take().unwrap();
                    reply.glyphs = core::mem::take(&mut self.projected).into_boxed_slice();
                    reply.unsafe_to_break = None;
                    reply.unsafe_to_concat = None;
                    return Poll::Ready(Ok(reply));
                }
            }
        }
        Poll::Pending
    }

    fn finish(mut self, shaper: &mut dyn Shaper, text: &str) -> Result<ShapedRun, ShapeFailure> {
        loop {
            if let Poll::Ready(result) = self.advance(text, None, |r| Poll::Ready(shaper.shape(r)))
            {
                return result;
            }
        }
    }
}
pub(crate) fn empty_run(font: FontId) -> ShapedRun {
    ShapedRun {
        font,
        glyphs: Box::default(),
        unsafe_to_break: None,
        unsafe_to_concat: None,
    }
}
/// Compact bit-packed break+concat safety flags for a `CachedRun`.
/// Bit `i` is `1` iff BOTH `unsafe_to_break[i] == false` AND
/// `unsafe_to_concat[i] == false`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SafeBits {
    AllUnsafe,
    AllSafe,
    Inline(u64),
    Heap(Box<[u64]>),
}

impl SafeBits {
    fn from_run(utb: Option<&[bool]>, utc: Option<&[bool]>, cluster_count: usize) -> Self {
        let (Some(b), Some(c)) = (utb, utc) else {
            return Self::AllUnsafe;
        };
        let n = cluster_count.min(b.len()).min(c.len());
        if n == 0 {
            return Self::AllUnsafe;
        }
        let mut all_safe = n == cluster_count;
        let mut any_safe = false;
        for i in 0..n {
            let safe = !b[i] && !c[i];
            all_safe &= safe;
            any_safe |= safe;
        }
        if !any_safe {
            return Self::AllUnsafe;
        }
        if all_safe {
            return Self::AllSafe;
        }
        if n <= 64 {
            let mut word = 0u64;
            for i in 0..n {
                if !b[i] && !c[i] {
                    word |= 1u64 << i;
                }
            }
            Self::Inline(word)
        } else {
            let mut words = vec![0u64; n.div_ceil(64)];
            for i in 0..n {
                if !b[i] && !c[i] {
                    words[i >> 6] |= 1u64 << (i & 63);
                }
            }
            Self::Heap(words.into_boxed_slice())
        }
    }

    #[inline]
    pub fn is_safe(&self, idx: usize) -> bool {
        match self {
            Self::AllUnsafe => false,
            Self::AllSafe => true,
            Self::Inline(w) => idx < 64 && ((*w & (1u64 << idx)) != 0),
            Self::Heap(words) => words
                .get(idx >> 6)
                .is_some_and(|w| (*w & (1u64 << (idx & 63))) != 0),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CachedRun {
    pub run: Run,
    pub glyphs: Box<[Glyph]>,
    pub font: FontId,
    pub safe: SafeBits,
    /// Distinct logical cluster byte offsets plus `run.bytes.end`.
    /// `None` when `!rtl` and `glyphs` already has strictly ascending 1-to-1
    /// cluster offsets (zero extra heap bytes for plain LTR runs).
    pub clusters: Option<Box<[u32]>>,
}
impl CachedRun {
    pub fn new(run: Run, shaped: ShapedRun) -> Self {
        let mut cached = crate::work::finish(Self::build(run, shaped, &mut Default::default()));
        if let Some(boxed) = cached.clusters.take() {
            let mut clusters = boxed.into_vec();
            clusters.pop();
            if !clusters.is_sorted() {
                clusters.sort_unstable();
                clusters.dedup();
            }
            clusters.push(cached.run.bytes.end as u32);
            cached.clusters = Some(clusters.into_boxed_slice());
        }
        cached
    }
    pub(crate) async fn build(run: Run, shaped: ShapedRun, work: &mut crate::work::Work) -> Self {
        // Shaping replies are monotone in run direction. For LTR runs whose
        // glyphs have strictly ascending cluster offsets, omit the duplicate
        // cluster table completely and binary-search `glyphs` directly.
        let n = shaped.glyphs.len();
        let rtl = run.level.0 & 1 != 0;
        let clusters = if !rtl && {
            let mut strictly_ascending = true;
            for i in 1..n {
                charge!(work);
                if shaped.glyphs[i].cluster <= shaped.glyphs[i - 1].cluster {
                    strictly_ascending = false;
                    break;
                }
            }
            strictly_ascending
        } {
            None
        } else {
            let mut v = Vec::with_capacity(n + 1);
            for i in 0..n {
                charge!(work);
                let at = if rtl { n - 1 - i } else { i };
                let byte = shaped.glyphs[at].cluster;
                if v.last() != Some(&byte) {
                    v.push(byte);
                }
            }
            v.push(run.bytes.end as u32);
            Some(v.into_boxed_slice())
        };
        let cluster_count = match &clusters {
            None => n,
            Some(c) => c.len().saturating_sub(1),
        };
        let safe = SafeBits::from_run(
            shaped.unsafe_to_break.as_deref(),
            shaped.unsafe_to_concat.as_deref(),
            cluster_count,
        );
        Self {
            run,
            glyphs: shaped.glyphs,
            font: shaped.font,
            safe,
            clusters,
        }
    }
    pub fn clear_safety(&mut self) {
        self.safe = SafeBits::AllUnsafe;
    }
    pub fn cluster_start(&self, byte: usize) -> usize {
        let key = byte as u32;
        match &self.clusters {
            None => {
                if byte >= self.run.bytes.end {
                    return self.run.bytes.end;
                }
                let pos = self.glyphs.partition_point(|g| g.cluster <= key);
                pos.checked_sub(1)
                    .map_or(self.run.bytes.start, |i| self.glyphs[i].cluster as usize)
            }
            Some(clusters) => clusters
                .partition_point(|&c| c <= key)
                .checked_sub(1)
                .map_or(self.run.bytes.start, |i| clusters[i] as usize),
        }
    }
    pub fn safe_at(&self, byte: usize) -> bool {
        if byte == self.run.bytes.start || byte == self.run.bytes.end {
            return true;
        }
        let key = byte as u32;
        let idx = match &self.clusters {
            None => self.glyphs.binary_search_by_key(&key, |g| g.cluster).ok(),
            Some(clusters) => clusters.binary_search(&key).ok(),
        };
        idx.is_some_and(|i| self.safe.is_safe(i))
    }
    fn glyph_range(&self, range: Range<usize>) -> Range<usize> {
        let gs = &self.glyphs;
        if self.run.level.0 & 1 == 0 {
            gs.partition_point(|g| (g.cluster as usize) < range.start)
                ..gs.partition_point(|g| (g.cluster as usize) < range.end)
        } else {
            gs.partition_point(|g| g.cluster as usize >= range.end)
                ..gs.partition_point(|g| g.cluster as usize >= range.start)
        }
    }
    pub fn on_line(
        &self,
        shaper: &mut dyn Shaper,
        text: &str,
        style: &TextStyle,
        range: Range<usize>,
        joining: Joining,
        edges: Edges,
    ) -> Result<ShapedRun, ShapeFailure> {
        match self.line_source(style, range, joining, edges, shaper.capabilities()) {
            LineSource::Cached(indices) => Ok(ShapedRun {
                font: self.font,
                glyphs: self.glyphs[indices].into(),
                unsafe_to_break: None,
                unsafe_to_concat: None,
            }),
            LineSource::Shape(shape) => shape.finish(shaper, text),
        }
    }

    pub(crate) fn line_source(
        &self,
        style: &TextStyle,
        range: Range<usize>,
        joining: Joining,
        edges: Edges,
        caps: ShaperCapabilities,
    ) -> LineSource {
        let whole = joining == Joining::WholeRun && (edges.join_start || edges.join_end);
        let left_safe = range.start == self.run.bytes.start
            || caps.unsafe_to_break && caps.unsafe_to_concat && self.safe_at(range.start);
        let right_safe = range.end == self.run.bytes.end
            || caps.unsafe_to_break && caps.unsafe_to_concat && self.safe_at(range.end);
        if !edges.hyphen
            && (left_safe || whole && edges.join_start)
            && (right_safe || whole && edges.join_end)
            && (whole || !edges.join_start && !edges.join_end)
        {
            return LineSource::Cached(self.glyph_range(range));
        }
        if whole {
            // Keep the ordinary edge isolated even when the opposite edge joins.
            let start = if edges.join_start {
                self.run.bytes.start
            } else {
                range.start
            };
            let end = if edges.join_end {
                self.run.bytes.end
            } else {
                range.end
            };
            return LineSource::Shape(IsolatedShape::new(
                &self.run,
                style,
                start..end,
                range,
                Edges {
                    hyphen: edges.hyphen,
                    ..Default::default()
                },
            ));
        }
        LineSource::Shape(IsolatedShape::new(
            &self.run,
            style,
            range.clone(),
            range,
            edges,
        ))
    }
}
pub(crate) enum LineSource {
    Cached(Range<usize>),
    Shape(IsolatedShape),
}

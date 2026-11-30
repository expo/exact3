//! Core Text behind the engine's shaping boundary (LLP 1186 §5.4). The
//! request's context is the typesetter's whole string, the embedding level
//! is forced, and the target's glyphs are the line Core Text makes of it.
use crate::{ffi::*, Fonts};
use exact_layout::{
    FontId, FontMetrics, FontStyle, Glyph, Lang, Segmentation, ShapeRequest, ShapedRun, Shaper,
    ShaperCapabilities,
};
use std::ops::Range;

#[derive(Default)]
pub struct CoreTextShaper {
    pub fonts: Fonts,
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
        let context = &req.paragraph[req.context.clone()];
        let utf16 = Utf16::new(context);
        let (font, lang) = self.fonts.font_and_lang(req.font, req.lang);
        let string = attributed(&utf16.units, font, lang);
        let start = utf16.unit(req.target.start - req.context.start);
        let range = CFRange {
            location: start,
            length: utf16.unit(req.target.end - req.context.start) - start,
        };
        let line = CtTypesetter::new(&string, Some(req.level.0))
            .line(range, 0.)
            .expect("a line");
        let rtl = req.level.0 & 1 == 1;
        let mut glyphs = vec![];
        let mut font = None;
        let runs = line.runs();
        for (run, pens) in runs.iter().zip(pens(&runs)) {
            // The first run's face is the reply's; a second face means the
            // engine's fallback ranges and Core Text's disagree, and the
            // engine asks again in the face reported.
            font.get_or_insert_with(|| self.fonts.intern(&run.font));
            for (i, (pen, advance)) in pens.into_iter().enumerate() {
                glyphs.push(Glyph {
                    id: run.glyphs[i].into(),
                    advance: advance as f32,
                    x_offset: (run.positions[i].x - pen) as f32,
                    y_offset: run.positions[i].y as f32,
                    cluster: (req.context.start + utf16.byte(run.indices[i])) as u32,
                });
            }
        }
        monotone(&mut glyphs, rtl, |glyph| &mut glyph.cluster);
        ShapedRun {
            glyphs: glyphs.into(),
            font: font.unwrap_or(req.font),
            unsafe_to_break: None,
            unsafe_to_concat: None,
        }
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
        let utf16 = Utf16::new(text);
        let (font, tag) = self.fonts.font_and_lang(requested, lang);
        let string = attributed(&utf16.units, font, tag);
        let all = CFRange {
            location: 0,
            length: utf16.units.len() as CFIndex,
        };
        let line = CtTypesetter::new(&string, None)
            .line(all, 0.)
            .expect("a line");
        let mut found: Vec<_> = line
            .runs()
            .iter()
            .map(|run| {
                let start = utf16.byte(run.range.location);
                let end = utf16.byte(run.range.location + run.range.length);
                (start..end, self.fonts.intern(&run.font))
            })
            .collect();
        found.sort_by_key(|f| f.0.start);
        // A scalar with no glyph (a control, a line separator) stays with the
        // face before it, so the ranges cover the text.
        let mut out: Vec<(Range<usize>, FontId)> = vec![];
        for (i, (range, font)) in found.iter().enumerate() {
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
        }
        out
    }
    fn word_boundaries(&mut self, text: &str, lang: Lang) -> Option<Segmentation> {
        let utf16 = Utf16::new(text);
        let locale = self.fonts.lang_tag(lang).and_then(CfLocale::new);
        let mut boundaries = vec![];
        for token in words(&CfString::new(&utf16.units), locale.as_ref())? {
            boundaries.push(utf16.byte(token.location));
            boundaries.push(utf16.byte(token.location + token.length));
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
        // Core Text shapes a line's range in the context of its typesetter's
        // string and reports no break or concatenation safety (step 5).
        ShaperCapabilities {
            range_in_context: true,
            unsafe_to_break: false,
            unsafe_to_concat: false,
        }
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

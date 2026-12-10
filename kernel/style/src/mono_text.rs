//! Deterministic monospace text measurement and [`StyleProps`]-to-[`TextStyle`]/[`Paragraph`]
//! projection (`exact-kernel`-free, LLP 1053 G5).

use crate::generated::{OverflowWrap, StyleId, StyleMask, StyleProps, TextBoxTrim, WhiteSpace};
pub use exact_schema::text::{
    FontEdges, InlineBox, InlineEdges, Markup, MarkupAtoms, Paragraph, SymbolRequest, TextEdges,
    TextMetrics, TextRun, TextStyle,
};
pub use exact_schema::AxisOffer;

/// Extract [`TextStyle`] and [`Paragraph`] values from [`StyleProps`] rows.
pub trait FromStyleRows: Sized {
    /// Extract from a single resolved [`StyleProps`].
    fn from_style(s: &StyleProps) -> Self;

    /// Extract row-by-row from `own` and ancestor rows supplied by `inherit`.
    fn from_rows(
        own: &StyleProps,
        inherit: impl FnOnce(StyleMask, &mut dyn FnMut(&StyleProps, StyleMask)),
    ) -> Self;
}

#[derive(Clone, Copy)]
struct TextRows {
    font_size: f32,
    font_weight: u16,
    font_style: crate::FontStyle,
    font_stretch: f32,
    font_variations: crate::style::FontVariations,
    font_optical_sizing: crate::FontOpticalSizing,
    font_family: u16,
    line_height: crate::LineHeight,
    letter_spacing: f32,
    font_variant_numeric: u8,
    font_variant_ligatures: u8,
    font_features: crate::style::FontFeatures,
}

impl TextRows {
    fn of(s: &StyleProps) -> Self {
        Self {
            font_size: s.font_size,
            font_weight: s.font_weight,
            font_style: s.font_style,
            font_stretch: s.font_stretch,
            font_variations: s.font_variation_settings,
            font_optical_sizing: s.font_optical_sizing,
            font_family: s.font_family,
            line_height: s.line_height,
            letter_spacing: s.letter_spacing,
            font_variant_numeric: s.font_variant_numeric,
            font_variant_ligatures: s.font_variant_ligatures,
            font_features: s.font_feature_settings,
        }
    }

    fn take(&mut self, s: &StyleProps, mask: StyleMask) {
        if mask.has(StyleId::FontSize) {
            self.font_size = s.font_size;
        }
        if mask.has(StyleId::FontWeight) {
            self.font_weight = s.font_weight;
        }
        if mask.has(StyleId::FontStyle) {
            self.font_style = s.font_style;
        }
        if mask.has(StyleId::FontStretch) {
            self.font_stretch = s.font_stretch;
        }
        if mask.has(StyleId::FontVariationSettings) {
            self.font_variations = s.font_variation_settings;
        }
        if mask.has(StyleId::FontOpticalSizing) {
            self.font_optical_sizing = s.font_optical_sizing;
        }
        if mask.has(StyleId::FontFamily) {
            self.font_family = s.font_family;
        }
        if mask.has(StyleId::LineHeight) {
            self.line_height = s.line_height;
        }
        if mask.has(StyleId::LetterSpacing) {
            self.letter_spacing = s.letter_spacing;
        }
        if mask.has(StyleId::FontVariantNumeric) {
            self.font_variant_numeric = s.font_variant_numeric;
        }
        if mask.has(StyleId::FontVariantLigatures) {
            self.font_variant_ligatures = s.font_variant_ligatures;
        }
        if mask.has(StyleId::FontFeatureSettings) {
            self.font_features = s.font_feature_settings;
        }
    }

    fn style(&self) -> TextStyle {
        TextStyle {
            font_size: self.font_size,
            font_weight: self.font_weight,
            font_style: self.font_style,
            font_stretch: self.font_stretch,
            font_variations: self.font_variations,
            font_optical_sizing: self.font_optical_sizing,
            font_family: self.font_family,
            line_height: self.line_height.resolve(self.font_size),
            letter_spacing: self.letter_spacing,
            font_variant_numeric: self.font_variant_numeric,
            font_variant_ligatures: self.font_variant_ligatures,
            font_features: self.font_features,
            bold_text: false,
        }
    }
}

const PARAGRAPH_ROWS: [StyleId; 11] = [
    StyleId::Direction,
    StyleId::TextAlign,
    StyleId::LineClamp,
    StyleId::TextOverflow,
    StyleId::OverflowWrap,
    StyleId::WhiteSpace,
    StyleId::TextWrapStyle,
    StyleId::TextIndent,
    StyleId::Hyphens,
    StyleId::TextBoxTrim,
    StyleId::TextBoxEdge,
];

struct ParagraphRows {
    direction: crate::Direction,
    text_align: crate::TextAlign,
    line_clamp: u32,
    text_overflow: crate::TextOverflow,
    overflow_wrap: OverflowWrap,
    white_space: WhiteSpace,
    text_wrap_style: crate::TextWrapStyle,
    text_indent: f32,
    hyphens: crate::Hyphens,
    text_box_trim: TextBoxTrim,
    text_box_edge: crate::TextBoxEdge,
}

impl ParagraphRows {
    fn of(s: &StyleProps) -> Self {
        Self {
            direction: s.direction,
            text_align: s.text_align,
            line_clamp: s.line_clamp,
            text_overflow: s.text_overflow,
            overflow_wrap: s.overflow_wrap,
            white_space: s.white_space,
            text_wrap_style: s.text_wrap_style,
            text_indent: s.text_indent,
            hyphens: s.hyphens,
            text_box_trim: s.text_box_trim,
            text_box_edge: s.text_box_edge,
        }
    }

    fn take(&mut self, s: &StyleProps, mask: StyleMask) {
        if mask.has(StyleId::Direction) {
            self.direction = s.direction;
        }
        if mask.has(StyleId::TextAlign) {
            self.text_align = s.text_align;
        }
        if mask.has(StyleId::LineClamp) {
            self.line_clamp = s.line_clamp;
        }
        if mask.has(StyleId::TextOverflow) {
            self.text_overflow = s.text_overflow;
        }
        if mask.has(StyleId::OverflowWrap) {
            self.overflow_wrap = s.overflow_wrap;
        }
        if mask.has(StyleId::WhiteSpace) {
            self.white_space = s.white_space;
        }
        if mask.has(StyleId::TextWrapStyle) {
            self.text_wrap_style = s.text_wrap_style;
        }
        if mask.has(StyleId::TextIndent) {
            self.text_indent = s.text_indent;
        }
        if mask.has(StyleId::Hyphens) {
            self.hyphens = s.hyphens;
        }
        if mask.has(StyleId::TextBoxTrim) {
            self.text_box_trim = s.text_box_trim;
        }
        if mask.has(StyleId::TextBoxEdge) {
            self.text_box_edge = s.text_box_edge;
        }
    }
}

impl FromStyleRows for TextStyle {
    fn from_rows(
        own: &StyleProps,
        inherit: impl FnOnce(StyleMask, &mut dyn FnMut(&StyleProps, StyleMask)),
    ) -> Self {
        let mut rows = StyleMask::EMPTY;
        for id in Self::ROWS {
            rows.set(id);
        }
        let mut s = TextRows::of(own);
        inherit(rows, &mut |from, mask| s.take(from, mask));
        s.style()
    }

    fn from_style(s: &StyleProps) -> Self {
        TextRows::of(s).style()
    }
}

impl FromStyleRows for Paragraph {
    fn from_rows(
        own: &StyleProps,
        inherit: impl FnOnce(StyleMask, &mut dyn FnMut(&StyleProps, StyleMask)),
    ) -> Self {
        let mut rows = StyleMask::EMPTY;
        for id in TextStyle::ROWS.into_iter().chain(PARAGRAPH_ROWS) {
            rows.set(id);
        }
        let mut t = TextRows::of(own);
        let mut p = ParagraphRows::of(own);
        inherit(rows, &mut |from, mask| {
            t.take(from, mask);
            p.take(from, mask);
        });
        Paragraph {
            markup: Markup::None,
            strut: t.style(),
            direction: p.direction,
            text_align: p.text_align.physical(p.direction),
            line_clamp: p.line_clamp,
            text_overflow: p.text_overflow,
            overflow_wrap: p.overflow_wrap,
            white_space: p.white_space,
            text_wrap_style: p.text_wrap_style,
            text_indent: p.text_indent,
            hyphens: p.hyphens,
            text_box_trim: p.text_box_trim,
            text_box_edge: p.text_box_edge,
        }
    }

    fn from_style(s: &StyleProps) -> Self {
        Paragraph {
            markup: Markup::None,
            strut: TextStyle::from_style(s),
            direction: s.direction,
            text_align: s.text_align.physical(s.direction),
            line_clamp: s.line_clamp,
            text_overflow: s.text_overflow,
            overflow_wrap: s.overflow_wrap,
            white_space: s.white_space,
            text_wrap_style: s.text_wrap_style,
            text_indent: s.text_indent,
            hyphens: s.hyphens,
            text_box_trim: s.text_box_trim,
            text_box_edge: s.text_box_edge,
        }
    }
}

/// Deterministic monospace reference text measurer (0.6 em advance, 1.2 em line height, 0.8 baseline).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Monospace {
    /// Glyph advance as a fraction of font size.
    pub advance_em: f32,
    /// Natural line height as a fraction of font size.
    pub line_height_em: f32,
    /// Baseline position as a fraction of line height.
    pub baseline_frac: f32,
}

impl Default for Monospace {
    fn default() -> Self {
        Self {
            advance_em: 0.6,
            line_height_em: 1.2,
            baseline_frac: 0.8,
        }
    }
}

#[derive(Debug, Clone)]
enum Token {
    Word { glyphs: Vec<f32> },
    Space { width: f32 },
    Break,
    Box { width: f32, above: f32, below: f32 },
}

#[derive(Debug, Clone, Copy)]
struct MonoLine {
    width: f32,
    above: f32,
    below: f32,
}

fn collapse_runs(runs: &[TextRun<'_>], white_space: WhiteSpace) -> Option<Vec<String>> {
    if matches!(white_space, WhiteSpace::Pre | WhiteSpace::PreWrap) {
        return None;
    }
    let keep_breaks = matches!(white_space, WhiteSpace::PreLine);
    let mut out: Vec<String> = runs.iter().map(|r| String::with_capacity(r.text.len())).collect();
    let mut pending: Vec<(usize, char)> = Vec::new();
    let mut previous: Option<char> = None;
    for (index, run) in runs.iter().enumerate() {
        for ch in run.text.chars() {
            if matches!(ch, ' ' | '\t' | '\n' | '\r') {
                pending.push((index, ch));
                continue;
            }
            if !pending.is_empty() {
                let breaks = pending.iter().any(|&(_, c)| c == '\n');
                let beside_zwsp = breaks && (previous == Some('\u{200b}') || ch == '\u{200b}');
                if keep_breaks && breaks {
                    for &(r_idx, c) in &pending {
                        if c == '\n' {
                            out[r_idx].push('\n');
                        }
                    }
                } else if previous.is_some() && !beside_zwsp {
                    out[pending[0].0].push(' ');
                }
                pending.clear();
            }
            out[index].push(ch);
            previous = Some(ch);
        }
    }
    if keep_breaks {
        for &(r_idx, c) in &pending {
            if c == '\n' {
                out[r_idx].push('\n');
            }
        }
    }
    Some(out)
}

impl Monospace {
    fn line_height(&self, style: &TextStyle) -> f32 {
        style.line_height.unwrap_or(style.font_size * self.line_height_em)
    }

    fn advance(&self, style: &TextStyle) -> f32 {
        style.font_size * self.advance_em + style.letter_spacing
    }

    fn edges(&self, style: &TextStyle) -> FontEdges {
        let line = self.line_height(style);
        FontEdges {
            ascent: line * self.baseline_frac,
            descent: line * (1.0 - self.baseline_frac),
            x_height: style.font_size * 0.5,
        }
    }

    /// Measure a paragraph of styled text runs under a width offer.
    pub fn measure(&self, runs: &[TextRun<'_>], paragraph: &Paragraph, width: AxisOffer) -> TextMetrics {
        let metrics = self.measure_lines(runs, paragraph, width);
        self.trim(runs, paragraph, metrics)
    }

    fn trim(&self, runs: &[TextRun<'_>], p: &Paragraph, metrics: TextMetrics) -> TextMetrics {
        let Some(baseline) = metrics.first_baseline else {
            return metrics;
        };
        if p.text_box_trim == TextBoxTrim::None {
            return metrics;
        }
        let mut line = self.line_height(&p.strut);
        let size = p.strut.font_size;
        for run in runs {
            line = line.max(self.line_height(&run.style));
        }
        let last = metrics.height - line + line * self.baseline_frac;
        let edges = TextEdges {
            text_over: 0.0,
            cap_over: baseline - 0.7 * size,
            ex_over: baseline - 0.5 * size,
            alphabetic_under: last,
            text_under: metrics.height,
        };
        p.trimmed(metrics, edges).1
    }

    fn measure_lines(&self, runs: &[TextRun<'_>], paragraph: &Paragraph, width: AxisOffer) -> TextMetrics {
        let collapsed = collapse_runs(runs, paragraph.white_space);
        let mut tokens: Vec<Token> = Vec::new();
        let mut line_height = self.line_height(&paragraph.strut);
        let mut pending_word: Vec<f32> = Vec::new();
        let mut any_text = false;
        for (index, run) in runs.iter().enumerate() {
            if let Some(b) = run.inline {
                any_text = true;
                if !pending_word.is_empty() {
                    tokens.push(Token::Word {
                        glyphs: std::mem::take(&mut pending_word),
                    });
                }
                let above = b.ascent(self.edges(&run.style));
                tokens.push(Token::Box {
                    width: b.width,
                    above,
                    below: b.height - above,
                });
                continue;
            }
            line_height = line_height.max(self.line_height(&run.style));
            let text = collapsed.as_ref().map_or(&*run.text, |c| c[index].as_str());
            let count = text.chars().count();
            for (i, ch) in text.chars().enumerate() {
                any_text = true;
                let advance = self.advance(&run.style)
                    + if i == 0 { run.edges.start } else { 0.0 }
                    + if i + 1 == count { run.edges.end } else { 0.0 };
                if ch == '\n' {
                    if !pending_word.is_empty() {
                        tokens.push(Token::Word {
                            glyphs: std::mem::take(&mut pending_word),
                        });
                    }
                    tokens.push(Token::Break);
                } else if ch.is_whitespace() {
                    if !pending_word.is_empty() {
                        tokens.push(Token::Word {
                            glyphs: std::mem::take(&mut pending_word),
                        });
                    }
                    tokens.push(Token::Space { width: advance });
                } else {
                    pending_word.push(advance);
                }
            }
        }
        if !pending_word.is_empty() {
            tokens.push(Token::Word { glyphs: pending_word });
        }
        if !any_text {
            return TextMetrics::default();
        }
        let wraps = !matches!(paragraph.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre);
        let limit = match width {
            _ if !wraps => None,
            AxisOffer::Definite(w) => Some(w.max(0.0)),
            AxisOffer::MaxContent => None,
            AxisOffer::MinContent => Some(0.0),
        };
        let breaks_words = paragraph.overflow_wrap != OverflowWrap::Normal
            && (!matches!(width, AxisOffer::MinContent)
                || paragraph.overflow_wrap == OverflowWrap::Anywhere);
        let empty = MonoLine {
            width: 0.0,
            above: line_height * self.baseline_frac,
            below: line_height * (1.0 - self.baseline_frac),
        };
        let mut lines: Vec<MonoLine> = vec![empty];
        let mut trailing_space = 0f32;
        for token in tokens {
            match token {
                Token::Break => {
                    lines.push(empty);
                    trailing_space = 0.0;
                }
                Token::Space { width } => {
                    if let Some(current) = lines.last_mut() {
                        if current.width > 0.0 {
                            current.width += width;
                            trailing_space += width;
                        }
                    }
                }
                Token::Box { width, above, below } => {
                    let current = lines.last_mut().expect("one line exists");
                    if limit.is_some_and(|max| current.width > 0.0 && current.width + width > max) {
                        current.width -= trailing_space;
                        lines.push(empty);
                    }
                    trailing_space = 0.0;
                    let current = lines.last_mut().expect("one line exists");
                    current.width += width;
                    current.above = current.above.max(above);
                    current.below = current.below.max(below);
                }
                Token::Word { glyphs } => {
                    let word_w: f32 = glyphs.iter().sum();
                    let current = lines.last_mut().expect("one line exists");
                    if limit.is_some_and(|max| current.width > 0.0 && current.width + word_w > max)
                    {
                        current.width -= trailing_space;
                        lines.push(empty);
                    }
                    trailing_space = 0.0;
                    if breaks_words && limit.is_some_and(|max| word_w > max) {
                        for advance in glyphs {
                            let current = lines.last_mut().expect("one line exists");
                            if limit.is_some_and(|max| {
                                current.width > 0.0 && current.width + advance > max
                            }) {
                                lines.push(MonoLine { width: advance, ..empty });
                            } else {
                                current.width += advance;
                            }
                        }
                    } else {
                        lines.last_mut().expect("one line exists").width += word_w;
                    }
                }
            }
        }
        if let Some(last) = lines.last_mut() {
            last.width -= trailing_space;
        }
        let max_lines = paragraph.line_clamp;
        if max_lines > 0 && lines.len() > max_lines as usize {
            lines.truncate(max_lines as usize);
        }
        let mut grown = 0.0;
        let mut height = 0.0;
        for (i, l) in lines.iter().enumerate() {
            grown += (l.above - empty.above) + (l.below - empty.below);
            height = line_height * (i + 1) as f32 + grown;
        }
        TextMetrics {
            width: lines.iter().map(|l| l.width).fold(0f32, f32::max),
            height,
            pending: false,
            first_baseline: lines.first().map(|l| l.above),
        }
    }
}

//! Resolved measurement facts, shared by the scene, kernel, and engine interface.
use std::borrow::Cow;

pub use exact_scene_schema::dom::AxisOffer;
pub use exact_style_api::css::{
    Direction, FontFeatures, FontOpticalSizing, FontStyle, FontVariations, Hyphens, LineHeight,
    OverflowWrap, StyleId, StyleMask, StyleProps, TextAlign, TextBoxEdge, TextBoxTrim,
    TextOverflow, TextStyle, TextStyle as ResolvedStyle, TextWrapStyle, VerticalAlign, WhiteSpace,
};
pub use exact_style_api::schema::{OverEdge, UnderEdge};

/// An exclusion in paragraph coordinates; zero-area or invalid geometry is empty.
#[derive(Clone, Debug, PartialEq)]
pub enum FlowShape {
    /// A circle.
    Circle { cx: f32, cy: f32, r: f32 },
    /// An axis-aligned ellipse.
    Ellipse { cx: f32, cy: f32, rx: f32, ry: f32 },
    /// An axis-aligned rectangle with one circular corner radius.
    RoundRect { x: f32, y: f32, width: f32, height: f32, radius: f32 },
    /// Closed polygon filled by the CSS nonzero rule.
    Polygon(std::sync::Arc<[(f32, f32)]>),
    /// Closed polygon filled by the CSS evenodd rule.
    EvenOddPolygon(std::sync::Arc<[(f32, f32)]>),
    /// A precomputed silhouette; row i covers `[y+i*h, y+(i+1)*h)`.
    Spans { x: f32, y: f32, row_height: f32, rows: std::sync::Arc<[(f32, f32)]> },
}

/// An image in a paragraph's text (LLP 1011.002): inline replaced box descriptors.
pub mod inline_box {
    use exact_style_api::css::VerticalAlign;

    /// The text an inline box's run carries: OBJECT REPLACEMENT CHARACTER.
    pub const INLINE_BOX_TEXT: &str = "\u{fffc}";

    /// What a measurer reserves for an image in its paragraph: the image's
    /// margin box, and where it sits against the line's baseline.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct InlineBox {
        /// The margin box's width.
        pub width: f32,
        /// The margin box's height.
        pub height: f32,
        /// `vertical-align`'s keyword.
        pub align: VerticalAlign,
        /// `vertical-align`'s length: how far the box is raised from where
        /// `align` puts it.
        pub shift: f32,
    }

    /// The parent font's metrics an alignment reads (CSS Inline 3 §4.2), in
    /// points: its ascent and descent, both positive, and its x-height.
    #[derive(Debug, Clone, Copy, PartialEq, Default)]
    pub struct FontEdges {
        /// From the baseline up to the text-over edge.
        pub ascent: f32,
        /// From the baseline down to the text-under edge.
        pub descent: f32,
        /// The x-height above the baseline.
        pub x_height: f32,
    }

    impl InlineBox {
        /// How far the box's top stands above the baseline, among text in `font`.
        pub fn ascent(&self, font: FontEdges) -> f32 {
            let top = match self.align {
                VerticalAlign::Baseline => self.height,
                VerticalAlign::Middle => (self.height + font.x_height) / 2.0,
                VerticalAlign::TextTop => font.ascent,
                VerticalAlign::TextBottom => self.height - font.descent,
            };
            top + self.shift
        }
    }
}

/// What the node's string is: plain text, or a markup the host styles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Markup {
    /// The text as written.
    #[default]
    None,
    /// Markdown source.
    Markdown,
}

impl Markup {
    /// The `markup` prop's value, as written in Contract.
    pub fn from_prop(value: Option<&str>) -> Self {
        match value {
            Some("markdown") => Markup::Markdown,
            _ => Markup::None,
        }
    }
}

/// Paragraph-level style: what applies to the whole measured block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paragraph {
    /// What the runs' text is; `Markdown` means one run of source.
    pub markup: Markup,
    /// The paragraph strut: minimum line box even when all inline runs are smaller.
    pub strut: TextStyle,
    /// Base direction.
    pub direction: Direction,
    /// Horizontal alignment, physical: `start` and `end` are resolved against `direction`.
    pub text_align: TextAlign,
    /// Maximum lines; 0 means unlimited.
    pub line_clamp: u32,
    /// How an over-long last line is truncated.
    pub text_overflow: TextOverflow,
    /// Whether otherwise unbreakable text may wrap.
    pub overflow_wrap: OverflowWrap,
    /// CSS whitespace preservation/collapsing.
    pub white_space: WhiteSpace,
    /// CSS `text-wrap-style`.
    pub text_wrap_style: TextWrapStyle,
    /// CSS `text-indent` in points.
    pub text_indent: f32,
    /// CSS `hyphens`.
    pub hyphens: Hyphens,
    /// CSS `text-box-trim`.
    pub text_box_trim: TextBoxTrim,
    /// The edges `text_box_trim` cuts to.
    pub text_box_edge: TextBoxEdge,
}

impl Paragraph {
    /// [`Paragraph::from_style`] of a style read row by row.
    pub fn from_rows(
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

    /// The paragraph style carried by a node's style rows.
    pub fn from_style(s: &StyleProps) -> Self {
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

    /// `text-box-trim` applied to a measurement.
    pub fn trimmed(&self, metrics: TextMetrics, edges: TextEdges) -> (f32, TextMetrics) {
        let trim = self.text_box_trim;
        let top = if trim.start() {
            match self.text_box_edge.over() {
                OverEdge::Cap => edges.cap_over,
                OverEdge::Ex => edges.ex_over,
                OverEdge::Text => edges.text_over,
            }
        } else {
            0.0
        };
        let under = match self.text_box_edge.under() {
            UnderEdge::Alphabetic => edges.alphabetic_under,
            UnderEdge::Text => edges.text_under,
        };
        let bottom = if trim.end() { metrics.height - under } else { 0.0 };
        if !(top.is_finite() && bottom.is_finite()) {
            return (0.0, metrics);
        }
        let height = (metrics.height - top - bottom).max(0.0);
        let first_baseline = metrics.first_baseline.map(|b| (b - top).max(0.0));
        (top, TextMetrics { height, first_baseline, ..metrics })
    }
}

/// One styled run of text.
#[derive(Debug, Clone, PartialEq)]
pub struct TextRun<'a> {
    /// The text as measured and painted.
    pub text: Cow<'a, str>,
    /// Its style.
    pub style: TextStyle,
    /// An image in the paragraph (LLP 1011.002).
    pub inline: Option<inline_box::InlineBox>,
    /// The room its inline boxes' padding, border and margin take along the line.
    pub edges: InlineEdges,
}

/// What a run's inline boxes take along the line beside its text, in points.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct InlineEdges {
    /// Before the run's first glyph.
    pub start: f32,
    /// After its last.
    pub end: f32,
}

impl InlineEdges {
    /// Whether it takes no room.
    pub fn is_empty(self) -> bool {
        self.start == 0.0 && self.end == 0.0
    }

    /// At `scale` of its size: a fitted paragraph's (LLP 1116.001 D1.4).
    pub fn scaled(self, scale: f32) -> Self {
        Self { start: self.start * scale, end: self.end * scale }
    }
}

impl<'a> TextRun<'a> {
    /// A run of text in `style`.
    pub fn new(text: impl Into<Cow<'a, str>>, style: TextStyle) -> Self {
        TextRun { text: text.into(), style, edges: Default::default(), inline: None }
    }
}

impl AsRef<str> for TextRun<'_> {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

/// A Markdown node's `atoms` and `atomFaces` JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MarkupAtoms<'a> {
    /// The compiled kinds (`atoms`).
    pub kinds: &'a str,
    /// The app's faces (`atomFaces`).
    pub faces: &'a str,
}

/// What layout asks a measurer to size.
#[derive(Debug, Clone, PartialEq)]
pub struct TextMeasureRequest<'a> {
    /// The runs, in order. Never empty.
    pub runs: &'a [TextRun<'a>],
    /// Paragraph style.
    pub paragraph: Paragraph,
    /// Horizontal offer.
    pub width: AxisOffer,
    /// Vertical offer.
    pub height: AxisOffer,
    /// Resolved exclusions in content coordinates; empty during box layout.
    pub exclusions: &'a [FlowShape],
    /// A Markdown paragraph's inline atoms.
    pub atoms: MarkupAtoms<'a>,
}

/// Alias used by the scene and engine interface.
pub type Measurement<'a> = TextMeasureRequest<'a>;

/// A text measurement result.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TextMetrics {
    /// Measured width.
    pub width: f32,
    /// Measured height.
    pub height: f32,
    /// Distance from the top to the first line's alphabetic baseline, if known.
    pub first_baseline: Option<f32>,
    /// Geometry is estimated until the host accepts a measurement (LLP 1051.000 D5).
    pub pending: bool,
}

impl TextMetrics {
    /// Whether all numeric fields are finite and non-negative.
    pub fn is_valid(self) -> bool {
        self.width.is_finite()
            && self.width >= 0.0
            && self.height.is_finite()
            && self.height >= 0.0
            && self.first_baseline.is_none_or(|baseline| baseline.is_finite() && baseline >= 0.0)
    }
}

/// Where a paragraph's text-box edges stand, in points from its top.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextEdges {
    /// The first line's text-over edge: the top of its fonts' ascent.
    pub text_over: f32,
    /// The first line's cap height above its baseline.
    pub cap_over: f32,
    /// The first line's x-height above its baseline.
    pub ex_over: f32,
    /// The last line's alphabetic baseline.
    pub alphabetic_under: f32,
    /// The last line's text-under edge: the bottom of its fonts' descent.
    pub text_under: f32,
}

/// A platform that measures ordered, resolved runs and paragraph.
pub trait StyledPlatform {
    fn measure(&self, request: &Measurement<'_>) -> crate::Metrics;
}

/// What [`TextStyle::from_style`] reads, gathered row by row.
#[derive(Clone, Copy)]
pub struct TextRows {
    font_size: f32,
    font_weight: u16,
    font_style: FontStyle,
    font_stretch: f32,
    font_variations: FontVariations,
    font_optical_sizing: FontOpticalSizing,
    font_family: u16,
    line_height: LineHeight,
    letter_spacing: f32,
    font_variant_numeric: u8,
    font_variant_ligatures: u8,
    font_features: FontFeatures,
}

impl TextRows {
    pub fn of(s: &StyleProps) -> Self {
        TextRows {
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

    pub fn take(&mut self, s: &StyleProps, mask: StyleMask) {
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

    pub fn style(&self) -> TextStyle {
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

/// The paragraph rows [`Paragraph::from_style`] reads besides its strut.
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
    direction: Direction,
    text_align: TextAlign,
    line_clamp: u32,
    text_overflow: TextOverflow,
    overflow_wrap: OverflowWrap,
    white_space: WhiteSpace,
    text_wrap_style: TextWrapStyle,
    text_indent: f32,
    hyphens: Hyphens,
    text_box_trim: TextBoxTrim,
    text_box_edge: TextBoxEdge,
}

impl ParagraphRows {
    fn of(s: &StyleProps) -> Self {
        ParagraphRows {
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

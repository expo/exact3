//! Pure `#![no_std]` text measurement vocabulary shared by Core, scene, hosts,
//! and the kernel without pulling `exact-kernel` or `taffy`.

use crate::{
    Direction, FontOpticalSizing, FontStyle, Hyphens, OverEdge, OverflowWrap, StyleId, TextAlign,
    TextBoxEdge, TextBoxTrim, TextOverflow, TextWrapStyle, UnderEdge, VerticalAlign, WhiteSpace,
};
pub use crate::{FontFeatures, FontVariations};
use alloc::borrow::Cow;

/// Typed available-space offer for one layout axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AxisOffer {
    /// A definite number of layout points.
    Definite(f32),
    /// An intrinsic max-content constraint.
    MaxContent,
    /// An intrinsic min-content constraint.
    MinContent,
}

/// The available space offered to a root.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Offer {
    /// Horizontal offer.
    pub width: AxisOffer,
    /// Vertical offer.
    pub height: AxisOffer,
}

impl Offer {
    /// A definite viewport.
    pub const fn definite(width: f32, height: f32) -> Offer {
        Offer {
            width: AxisOffer::Definite(width),
            height: AxisOffer::Definite(height),
        }
    }

    /// Both axes max-content: the root sizes to its content.
    pub const MAX_CONTENT: Offer = Offer {
        width: AxisOffer::MaxContent,
        height: AxisOffer::MaxContent,
    };

    /// Whether any definite offer axis is finite.
    pub fn is_finite(self) -> bool {
        let finite = |axis| match axis {
            AxisOffer::Definite(value) => value.is_finite(),
            AxisOffer::MaxContent | AxisOffer::MinContent => true,
        };
        finite(self.width) && finite(self.height)
    }
}

/// A platform font, with the id under which the host registered its family.
/// The existing computed `font-family` row and text runs carry that id; the
/// host resolves it to `family`, including a platform-only font name.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlFont {
    /// Family name resolved by the host (possibly a platform font name).
    pub family: alloc::string::String,
    /// Host font registry/plan stack id, as in `TextStyle::font_family`.
    pub family_id: u16,
    /// Logical pixels, finite and positive.
    pub size: f32,
    /// CSS font weight.
    pub weight: u16,
    /// Normal or italic.
    pub style: FontStyle,
}

/// The platform's starting font for each kind. Secure/search use `field`.
/// Apple supplies these before the first layout; the web inherits the page.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlTextStyles {
    /// Single-line field, including secure and search fields.
    pub field: ControlFont,
    /// Multi-line field.
    pub textarea: ControlFont,
    /// Native button.
    pub button: ControlFont,
}

impl ControlTextStyles {
    /// Every supplied size is finite and strictly positive.
    pub fn is_valid(&self) -> bool {
        [&self.field, &self.textarea, &self.button]
            .into_iter()
            .all(|f| f.size.is_finite() && f.size > 0.0)
    }

    /// Select the size's platform font, retaining the original fallback.
    pub fn button_font<'a>(
        &'a self,
        size: crate::ControlSize,
        fonts: Option<&'a ButtonFonts>,
    ) -> &'a ControlFont {
        fonts.and_then(|f| f.get(size)).unwrap_or(&self.button)
    }
}

/// Optional platform fonts for each native button size. Missing entries use
/// `ControlTextStyles::button`; hosts obtain these from their platform.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ButtonFonts {
    /// Mini control font.
    pub mini: Option<ControlFont>,
    /// Small control font.
    pub small: Option<ControlFont>,
    /// Medium (default) control font.
    pub medium: Option<ControlFont>,
    /// Large control font.
    pub large: Option<ControlFont>,
}

impl ButtonFonts {
    /// Look up the font for `size`, if supplied.
    pub fn get(&self, size: crate::ControlSize) -> Option<&ControlFont> {
        match size {
            crate::ControlSize::Mini => &self.mini,
            crate::ControlSize::Small => &self.small,
            crate::ControlSize::Medium => &self.medium,
            crate::ControlSize::Large => &self.large,
        }
        .as_ref()
    }

    /// Whether every supplied button font size is finite and strictly positive.
    pub fn is_valid(&self) -> bool {
        [&self.mini, &self.small, &self.medium, &self.large]
            .into_iter()
            .flatten()
            .all(|f| f.size.is_finite() && f.size > 0.0)
    }
}

/// The text an inline box's run carries: OBJECT REPLACEMENT CHARACTER, as
/// an `NSTextAttachment` stands in an attributed string.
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
    /// How far the box's top stands above the baseline, among text in
    /// `font`. Its descent below the baseline is `height` less this, and
    /// negative when the box is raised clear of it.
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

/// Run-level style: everything that changes glyph metrics.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    /// Font size in points.
    pub font_size: f32,
    /// CSS weight 100–900.
    pub font_weight: u16,
    /// Normal or italic.
    pub font_style: FontStyle,
    /// CSS `font-stretch`, percent of normal width (100).
    pub font_stretch: f32,
    /// CSS `font-variation-settings`, set after weight, width and size.
    pub font_variations: FontVariations,
    /// CSS `font-optical-sizing`: `auto` sets a face's `opsz` to the size.
    pub font_optical_sizing: FontOpticalSizing,
    /// Index into the host's font registry (0 = system default).
    pub font_family: u16,
    /// Resolved logical length, or natural metrics. Zero remains explicit.
    pub line_height: Option<f32>,
    /// Additional advance per glyph, in points.
    pub letter_spacing: f32,
    /// OpenType numeric-feature bitmask.
    pub font_variant_numeric: u8,
    /// CSS `font-variant-ligatures` as [`crate::FontVariantLigatures`]'
    /// bits: which OpenType ligature features are turned on or off.
    pub font_variant_ligatures: u8,
    /// CSS `font-feature-settings`, applied after `font-variant-numeric` and
    /// `font-variant-ligatures` and winning for the same feature.
    pub font_features: FontFeatures,
    /// Bold Text weights this run's font (LLP 1115.000 D12.3): its weight is
    /// stepped already, and a weight a host gives a piece of it itself (a
    /// Markdown piece's bold) takes the same step.
    pub bold_text: bool,
}

impl TextStyle {
    /// The style rows that contribute to a [`TextStyle`].
    pub const ROWS: [StyleId; 12] = [
        StyleId::FontSize,
        StyleId::FontWeight,
        StyleId::FontStyle,
        StyleId::FontStretch,
        StyleId::FontVariationSettings,
        StyleId::FontOpticalSizing,
        StyleId::FontFamily,
        StyleId::LineHeight,
        StyleId::LetterSpacing,
        StyleId::FontVariantNumeric,
        StyleId::FontVariantLigatures,
        StyleId::FontFeatureSettings,
    ];

    /// Initial run style matching CSS / schema defaults before any authored rows.
    pub const fn initial() -> Self {
        Self {
            font_size: 16.0,
            font_weight: 400,
            font_style: FontStyle::Normal,
            font_stretch: 100.0,
            font_variations: FontVariations::DEFAULT,
            font_optical_sizing: FontOpticalSizing::Auto,
            font_family: 0,
            line_height: None,
            letter_spacing: 0.0,
            font_variant_numeric: 0,
            font_variant_ligatures: 0,
            font_features: FontFeatures::DEFAULT,
            bold_text: false,
        }
    }

    /// This style drawn at `scale` of its size: its font size, a resolved
    /// line height and its letter spacing (LLP 1116.001 D1.4, a fitted text).
    pub fn scaled(mut self, scale: f32) -> Self {
        self.font_size *= scale;
        self.line_height = self.line_height.map(|h| h * scale);
        self.letter_spacing *= scale;
        self
    }
}

/// What the node's string is: plain text, or a markup the host styles.
/// @ref LLP 1045 D3 — the kernel carries the prop and the source as one
/// run; a host that links `exact-markdown` expands it for measure and paint.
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
    /// Horizontal alignment, physical: `start` and `end` are resolved
    /// against `direction` ([`TextAlign::physical`]), so a host never sees them.
    pub text_align: TextAlign,
    /// Maximum lines; 0 means unlimited.
    pub line_clamp: u32,
    /// How an over-long last line is truncated.
    pub text_overflow: TextOverflow,
    /// Whether otherwise unbreakable text may wrap.
    pub overflow_wrap: OverflowWrap,
    /// CSS whitespace preservation/collapsing.
    pub white_space: WhiteSpace,
    /// CSS `text-wrap-style`: `balance` breaks the lines before the first
    /// forced break at the narrowest width that keeps their count, up to six lines.
    pub text_wrap_style: TextWrapStyle,
    /// CSS `text-indent` in points: the first line starts this far in from
    /// the start edge (right under `rtl`) and has that much less room.
    pub text_indent: f32,
    /// CSS `hyphens`. `none` already reached the runs' text
    /// ([`Hyphens::shown`]); a host hyphenates `auto` where it can.
    pub hyphens: Hyphens,
    /// CSS `text-box-trim` and `text-box-edge` (Inline Layout 3 §4): the
    /// measurer cuts the first line's over edge and the last line's under
    /// edge to these font metrics, so its height and first baseline are the
    /// trimmed box's, and the host paints the lines where it measured them.
    pub text_box_trim: TextBoxTrim,
    /// The edges `text_box_trim` cuts to.
    pub text_box_edge: TextBoxEdge,
}

impl Paragraph {
    /// Initial paragraph style with `strut` as its strut.
    pub const fn initial(strut: TextStyle) -> Self {
        Self {
            markup: Markup::None,
            strut,
            direction: Direction::Ltr,
            text_align: TextAlign::Left,
            line_clamp: 0,
            text_overflow: TextOverflow::Clip,
            overflow_wrap: OverflowWrap::Normal,
            white_space: WhiteSpace::Normal,
            text_wrap_style: TextWrapStyle::Auto,
            text_indent: 0.0,
            hyphens: Hyphens::Manual,
            text_box_trim: TextBoxTrim::None,
            text_box_edge: TextBoxEdge::Auto,
        }
    }

    /// `text-box-trim` applied to a measurement: how much comes off the top,
    /// and the trimmed metrics (height, and a first baseline that many points
    /// higher). With no trim, nothing changes. A host paints the lines that
    /// many points up, where the measurement put them.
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
        let bottom = if trim.end() {
            metrics.height - under
        } else {
            0.0
        };
        if !(top.is_finite() && bottom.is_finite()) {
            return (0.0, metrics);
        }
        let height = (metrics.height - top - bottom).max(0.0);
        let first_baseline = metrics.first_baseline.map(|b| (b - top).max(0.0));
        (
            top,
            TextMetrics {
                height,
                first_baseline,
                ..metrics
            },
        )
    }
}

/// What a run's inline boxes (the `text` nodes it is in, within its
/// paragraph) take along the line beside its text, in points: their
/// inline-axis padding, border and margin (CSS 2 §8.3, §10.3.1), a box's
/// start side before its first run and its end side after its last, as a
/// box broken across lines takes them (`box-decoration-break: slice`).
/// `start` and `end` follow the paragraph's direction. A measurer adds
/// `start` before the run's first glyph and `end` after its last.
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
        Self {
            start: self.start * scale,
            end: self.end * scale,
        }
    }
}

/// One styled run of text.
#[derive(Debug, Clone, PartialEq)]
pub struct TextRun<'a> {
    /// The text as measured and painted: `text-transform` already applied
    /// (LLP 1064 D5), borrowed from the node when it changes nothing.
    pub text: Cow<'a, str>,
    /// Its style.
    pub style: TextStyle,
    /// An image in the paragraph (LLP 1011.002): the box a measurer reserves
    /// in place of this run's text, which is [`INLINE_BOX_TEXT`].
    pub inline: Option<InlineBox>,
    /// The room its inline boxes' padding, border and margin take along the
    /// line before and after its text ([`InlineEdges`]).
    pub edges: InlineEdges,
}

impl<'a> TextRun<'a> {
    /// A run of text in `style`.
    pub fn new(text: impl Into<Cow<'a, str>>, style: TextStyle) -> Self {
        TextRun {
            text: text.into(),
            style,
            edges: Default::default(),
            inline: None,
        }
    }
}

impl AsRef<str> for TextRun<'_> {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

/// A Markdown node's `atoms` and `atomFaces` JSON, as the kernel holds them
/// (LLP 1045.000 D3): a host that draws atoms expands the source with them,
/// for measure and paint alike. Empty strings are none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MarkupAtoms<'a> {
    /// The compiled kinds (`atoms`).
    pub kinds: &'a str,
    /// The app's faces (`atomFaces`).
    pub faces: &'a str,
}

/// A measurement.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TextMetrics {
    /// Measured width.
    pub width: f32,
    /// Measured height.
    pub height: f32,
    /// Distance from the top to the first line's alphabetic baseline, if known.
    pub first_baseline: Option<f32>,
    /// Geometry is estimated until the host accepts a measurement (LLP 1051.000 D5).
    /// Pending metrics must not enter a scalar measurement cache.
    pub pending: bool,
}

impl TextMetrics {
    /// Whether the measured extents and optional baseline are finite and nonnegative.
    pub fn is_valid(self) -> bool {
        self.width.is_finite()
            && self.width >= 0.0
            && self.height.is_finite()
            && self.height >= 0.0
            && self
                .first_baseline
                .is_none_or(|baseline| baseline.is_finite() && baseline >= 0.0)
    }
}

/// Where a paragraph's text-box edges stand, in points from its top
/// (Inline Layout 3 §4.2): its first line's over edges and its last line's
/// under edges, read from the fonts that line is set in.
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

/// A system symbol to measure: an image whose source is `symbol:<role>`,
/// drawn at its computed font size and weight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SymbolRequest<'a> {
    /// The role after `symbol:`: `sf/<name>`, or a portable role.
    pub role: &'a str,
    /// The image's computed font size, in points.
    pub font_size: f32,
    /// Its computed font weight, 1–1000.
    pub font_weight: u16,
}

/// A measurement request carrying optional exclusions of type `E` (typically
/// `exact_textflow::FlowShape`, or `()` when exclusions are not linked).
#[derive(Debug, Clone, PartialEq)]
pub struct TextMeasureRequest<'a, Exclusions = ()> {
    /// The runs, in order. Never empty.
    pub runs: &'a [TextRun<'a>],
    /// Paragraph style.
    pub paragraph: Paragraph,
    /// Horizontal offer.
    pub width: AxisOffer,
    /// Vertical offer.
    pub height: AxisOffer,
    /// Resolved exclusions in content coordinates; empty during box layout.
    /// @ref LLP 1043.000 §3 D5 — hosts answer from their flowed layout.
    pub exclusions: &'a [Exclusions],
    /// A Markdown paragraph's inline atoms (LLP 1045.000 D2): its `atoms`
    /// and `atomFaces`, which a label's width depends on; empty otherwise.
    pub atoms: MarkupAtoms<'a>,
}

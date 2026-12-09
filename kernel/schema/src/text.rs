//! Pure styled text measurement IR shared between `exact-schema`, `exact-scene`,
//! `exact-core-engine`, and Apple hosts without linking `exact-kernel`, `exact-textflow`,
//! or `taffy` (`LLP 1234.000` D2).

use alloc::borrow::Cow;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::{
    Direction, FontOpticalSizing, FontStyle, Hyphens, OverflowWrap, TextAlign, TextBoxEdge,
    TextBoxTrim, TextOverflow, TextWrapStyle, VerticalAlign, WhiteSpace,
};

/// Axis sizing offer passed to platform text measurement.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AxisOffer {
    /// Definite space in points.
    Definite(f32),
    /// Minimum content width/height.
    MinContent,
    /// Unconstrained maximum content width/height.
    MaxContent,
}

/// CSS `font-variation-settings` (up to [`Self::MAX`] axes).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FontVariations {
    len: u8,
    axes: [(u32, f32); FontVariations::MAX],
}

impl FontVariations {
    /// Maximum number of distinct variation axes carried by value.
    pub const MAX: usize = 8;

    /// Constructs variations from up to [`Self::MAX`] `(tag, value)` pairs.
    pub fn from_axes(axes: &[(u32, f32)]) -> Self {
        let mut out = Self::default();
        for (slot, axis) in out.axes.iter_mut().zip(axes) {
            *slot = *axis;
            out.len += 1;
        }
        out
    }

    /// Configured `(tag, value)` axes.
    pub fn axes(&self) -> &[(u32, f32)] {
        &self.axes[..self.len as usize]
    }

    /// Whether no axis is set (`normal`).
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Serializes as CSS `font-variation-settings`.
    pub fn css(&self) -> String {
        if self.is_empty() {
            return "normal".into();
        }
        self.axes()
            .iter()
            .map(|(tag, value)| {
                let tag = tag.to_be_bytes().map(char::from).iter().collect::<String>();
                format!("\"{tag}\" {}", exact_num::Shortest(f64::from(*value)))
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// CSS `font-feature-settings` (up to [`Self::MAX`] OpenType features).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FontFeatures {
    len: u8,
    features: [(u32, u32); FontFeatures::MAX],
}

impl FontFeatures {
    /// Maximum number of distinct OpenType features carried by value.
    pub const MAX: usize = 16;

    /// Configured `(tag, value)` features.
    pub fn features(&self) -> &[(u32, u32)] {
        &self.features[..self.len as usize]
    }

    /// Whether no feature is set (`normal`).
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Serializes as CSS `font-feature-settings`.
    pub fn css(&self) -> String {
        if self.is_empty() {
            return "normal".into();
        }
        self.features()
            .iter()
            .map(|(tag, value)| {
                let mut out = String::from('"');
                for c in tag.to_be_bytes().map(char::from) {
                    if matches!(c, '"' | '\\') {
                        out.push('\\');
                    }
                    out.push(c);
                }
                out.push('"');
                if *value != 1 {
                    out.push_str(&format!(" {value}"));
                }
                out
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Run-level text style affecting glyph metrics.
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
    /// CSS `font-variation-settings`.
    pub font_variations: FontVariations,
    /// CSS `font-optical-sizing`.
    pub font_optical_sizing: FontOpticalSizing,
    /// Host font family index (0 = system default).
    pub font_family: u16,
    /// Resolved line height in points, or natural metrics when `None`.
    pub line_height: Option<f32>,
    /// Additional advance per glyph in points.
    pub letter_spacing: f32,
    /// OpenType numeric-feature bitmask.
    pub font_variant_numeric: u8,
    /// OpenType ligatures bitmask.
    pub font_variant_ligatures: u8,
    /// CSS `font-feature-settings`.
    pub font_features: FontFeatures,
    /// Whether system Bold Text accessibility weighting is active.
    pub bold_text: bool,
}

/// Whether paragraph text is plain or Markdown source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Markup {
    /// Plain text as written.
    #[default]
    None,
    /// Markdown source.
    Markdown,
}

/// Paragraph-level measurement style.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paragraph {
    /// Plain or Markdown markup mode.
    pub markup: Markup,
    /// Paragraph strut run style.
    pub strut: TextStyle,
    /// Base writing direction.
    pub direction: Direction,
    /// Physical horizontal alignment (`start`/`end` already resolved).
    pub text_align: TextAlign,
    /// Maximum line count (0 = unlimited).
    pub line_clamp: u32,
    /// Last-line truncation mode.
    pub text_overflow: TextOverflow,
    /// Word wrapping policy.
    pub overflow_wrap: OverflowWrap,
    /// Whitespace collapsing/preservation policy.
    pub white_space: WhiteSpace,
    /// Line balancing mode.
    pub text_wrap_style: TextWrapStyle,
    /// First-line indent in points.
    pub text_indent: f32,
    /// Hyphenation mode.
    pub hyphens: Hyphens,
    /// `text-box-trim` setting.
    pub text_box_trim: TextBoxTrim,
    /// `text-box-edge` setting.
    pub text_box_edge: TextBoxEdge,
}

/// Inline replaced box reservation inside a paragraph.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InlineBox {
    /// Margin box width in points.
    pub width: f32,
    /// Margin box height in points.
    pub height: f32,
    /// `vertical-align` keyword.
    pub align: VerticalAlign,
    /// Baseline shift in points.
    pub shift: f32,
}

/// Inline box padding/border/margin along the line before and after a run.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct InlineEdges {
    /// Room before the run's first glyph.
    pub start: f32,
    /// Room after the run's last glyph.
    pub end: f32,
}

/// One styled run of text.
#[derive(Debug, Clone, PartialEq)]
pub struct TextRun<'a> {
    /// Text as measured and painted.
    pub text: Cow<'a, str>,
    /// Run style.
    pub style: TextStyle,
    /// Optional inline replaced box reservation.
    pub inline: Option<InlineBox>,
    /// Inline box edges along the line.
    pub edges: InlineEdges,
}

impl<'a> TextRun<'a> {
    /// Creates a plain run of text in `style`.
    pub fn new(text: impl Into<Cow<'a, str>>, style: TextStyle) -> Self {
        Self {
            text: text.into(),
            style,
            inline: None,
            edges: InlineEdges::default(),
        }
    }
}

impl AsRef<str> for TextRun<'_> {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

/// Markdown inline atoms JSON carried by a paragraph measurement request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MarkupAtoms<'a> {
    /// Compiled atom kinds JSON.
    pub kinds: &'a str,
    /// App atom faces JSON.
    pub faces: &'a str,
}

/// Platform text measurement request shared between `exact-core-engine` and `exact-scene`.
#[derive(Debug, Clone, PartialEq)]
pub struct TextMeasureRequest<'a> {
    /// Ordered runs in the paragraph.
    pub runs: &'a [TextRun<'a>],
    /// Paragraph style.
    pub paragraph: Paragraph,
    /// Horizontal offer.
    pub width: AxisOffer,
    /// Vertical offer.
    pub height: AxisOffer,
    /// Exclusion shapes placeholder (empty during Core box layout).
    pub exclusions: &'a [()],
    /// Markdown inline atoms metadata.
    pub atoms: MarkupAtoms<'a>,
}

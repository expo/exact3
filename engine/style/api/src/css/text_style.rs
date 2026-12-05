//! Resolved run text style extracted from `kernel/src/text.rs` (LLP 1210.000 D1).

use super::StyleProps;
use crate::{FontOpticalSizing, FontStyle, StyleId, StyleMask};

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
    pub font_variations: super::FontVariations,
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
    /// CSS `font-feature-settings`, applied after `font_variant_numeric` and
    /// `font_variant_ligatures` and winning for the same feature.
    pub font_features: super::FontFeatures,
    /// Bold Text weights this run's font (LLP 1115.000 D12.3): its weight is
    /// stepped already, and a weight a host gives a piece of it itself (a
    /// Markdown piece's bold) takes the same step ([`crate::bolder`]).
    pub bold_text: bool,
}

impl TextStyle {
    /// The rows [`TextStyle::from_style`] reads.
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

    /// [`TextStyle::from_style`] of a computed style read row by row: the
    /// node's `own` style, then `inherit(rows, take)` hands `take` each
    /// ancestor that supplies inherited `rows` the node lacks, nearest first.
    pub fn from_rows(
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

    /// This style drawn at `scale` of its size: its font size, a resolved
    /// line height and its letter spacing (LLP 1116.001 D1.4, a fitted text).
    pub fn scaled(mut self, scale: f32) -> Self {
        self.font_size *= scale;
        self.line_height = self.line_height.map(|h| h * scale);
        self.letter_spacing *= scale;
        self
    }

    /// The run style carried by a node's style rows.
    pub fn from_style(s: &StyleProps) -> Self {
        TextStyle {
            font_size: s.font_size,
            font_weight: s.font_weight,
            font_style: s.font_style,
            font_stretch: s.font_stretch,
            font_variations: s.font_variation_settings,
            font_optical_sizing: s.font_optical_sizing,
            font_family: s.font_family,
            line_height: s.line_height.resolve(s.font_size),
            letter_spacing: s.letter_spacing,
            font_variant_numeric: s.font_variant_numeric,
            font_variant_ligatures: s.font_variant_ligatures,
            font_features: s.font_feature_settings,
            bold_text: false,
        }
    }
}

struct TextRows {
    font_size: f32,
    font_weight: u16,
    font_style: crate::FontStyle,
    font_stretch: f32,
    font_variations: super::FontVariations,
    font_optical_sizing: FontOpticalSizing,
    font_family: u16,
    line_height: crate::LineHeight,
    letter_spacing: f32,
    font_variant_numeric: u8,
    font_variant_ligatures: u8,
    font_features: super::FontFeatures,
}

impl TextRows {
    fn of(s: &StyleProps) -> Self {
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

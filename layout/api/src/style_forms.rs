//! Intrinsic and containing-block-dependent sizes of a box (CSS Sizing 3 and 4).
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SizeKeyword {
    MinContent,
    MaxContent,
    FitContent,
    Stretch,
    /// Use the content contribution for the flex basis, independent of the main size.
    Content,
}
impl SizeKeyword {
    pub const fn name(self) -> &'static str {
        match self {
            Self::MinContent => "min-content",
            Self::MaxContent => "max-content",
            Self::FitContent => "fit-content",
            Self::Stretch => "stretch",
            Self::Content => "content",
        }
    }

    pub const fn is_intrinsic(self) -> bool {
        matches!(self, Self::MinContent | Self::MaxContent | Self::FitContent)
    }

    /// Evaluate an intrinsic size keyword given `(min_content, max_content)` and an optional
    /// definite available offer (all in the same box model: border-box or content-box).
    #[inline]
    pub fn evaluate(
        self,
        sizes: crate::MinMaxSizes,
        available: Option<LayoutUnit>,
    ) -> Option<LayoutUnit> {
        Some(match self {
            Self::MinContent => sizes.min_content,
            Self::MaxContent => sizes.max_content,
            Self::FitContent => match available {
                Some(offer) => offer.min(sizes.max_content).max(sizes.min_content),
                None => sizes.max_content,
            },
            Self::Stretch | Self::Content => return None,
        })
    }
}

use crate::{
    CalcTable, Direction, LayoutRefusal, LayoutUnit, LengthValue, Rounding, TextStyle, Writing,
};
use alloc::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextIndent {
    pub amount: LengthValue,
    pub hanging: bool,
    pub each_line: bool,
}
impl Default for TextIndent {
    fn default() -> Self {
        Self {
            amount: LengthValue::Px(0.),
            hanging: false,
            each_line: false,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TabSize {
    Spaces(f32),
    Length(LayoutUnit),
}
impl Default for TabSize {
    fn default() -> Self {
        Self::Spaces(8.)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextCase {
    #[default]
    None,
    Uppercase,
    Lowercase,
    Capitalize,
    MathAuto,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextTransform {
    pub case: TextCase,
    pub full_width: bool,
    pub full_size_kana: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextProperties {
    pub indent: TextIndent,
    /// An explicit interval overrides the paragraph input's tab stops.
    pub tab_size: Option<TabSize>,
    pub transform: TextTransform,
    /// A computed unitless line height remains a number on inheritance.
    pub line_height_number: Option<f32>,
}
/// Shared computed inputs. Only installing these inputs selects their validator.
#[derive(Clone)]
pub struct SharedTextProperties(Arc<StoredTextProperties>);

#[derive(Clone)]
struct StoredTextProperties {
    values: TextProperties,
    check: fn(&TextProperties, &TextStyle, Option<Writing>, bool) -> Option<&'static str>,
}

impl From<TextProperties> for SharedTextProperties {
    fn from(values: TextProperties) -> Self {
        Self(Arc::new(StoredTextProperties {
            values,
            check: TextProperties::refusal,
        }))
    }
}
impl core::ops::Deref for SharedTextProperties {
    type Target = TextProperties;
    fn deref(&self) -> &TextProperties {
        &self.0.values
    }
}
impl core::fmt::Debug for SharedTextProperties {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.0.values.fmt(f)
    }
}
impl PartialEq for SharedTextProperties {
    fn eq(&self, other: &Self) -> bool {
        self.0.values == other.0.values
    }
}
impl SharedTextProperties {
    pub fn unsupported(
        &self,
        style: &TextStyle,
        paragraph: Option<Writing>,
    ) -> Option<&'static str> {
        (self.0.check)(self, style, paragraph, false)
    }
    /// A computed property the host's paragraph measurement cannot express.
    pub fn unsupported_measurement(
        &self,
        style: &TextStyle,
        writing: Writing,
    ) -> Option<&'static str> {
        (self.0.check)(self, style, Some(writing), true)
    }
}
impl TextProperties {
    fn refusal(
        &self,
        style: &TextStyle,
        paragraph: Option<Writing>,
        measured: bool,
    ) -> Option<&'static str> {
        if self.transform != TextTransform::default() {
            return Some("text-transform");
        }
        if self.indent.hanging
            || self.indent.each_line
            || matches!(
                self.indent.amount,
                LengthValue::Auto | LengthValue::Keyword(_)
            )
            || (self.indent != TextIndent::default()
                && (measured || paragraph.is_some_and(|w| w.direction == Direction::Rtl)))
        {
            return Some("text-indent");
        }
        match self.tab_size {
            Some(_) if measured => return Some("tab-size"),
            Some(TabSize::Spaces(n)) if !n.is_finite() || n < 0. => return Some("tab-size"),
            Some(TabSize::Length(n)) if n < LayoutUnit::ZERO => return Some("tab-size"),
            _ => (),
        }
        if self
            .line_height_number
            .is_some_and(|n| measured || !n.is_finite() || n < 0. || style.line_height.is_some())
        {
            return Some("line-height");
        }
        None
    }
    /// Resolve the paragraph's first-line offset against its content box.
    pub fn resolve_indent(
        &self,
        basis: Option<LayoutUnit>,
        calc: Option<&CalcTable>,
    ) -> Result<LayoutUnit, LayoutRefusal> {
        paragraph_length(self.indent.amount, basis, calc, "text-indent")
    }
}

fn paragraph_length(
    value: LengthValue,
    basis: Option<LayoutUnit>,
    calc: Option<&CalcTable>,
    property: &'static str,
) -> Result<LayoutUnit, LayoutRefusal> {
    let refused = LayoutRefusal::UnlinkedSolver(property);
    if let LengthValue::Calc(id) = value {
        if calc
            .and_then(|table| table.expressions.get(id.0 as usize))
            .is_none()
        {
            return Err(refused);
        }
    }
    crate::resolve_length(value, basis, calc.unwrap_or(&CalcTable::default()))?.ok_or(refused)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineHeightValue {
    Normal,
    Number(f32),
    Length(LengthValue),
}
impl TextStyle {
    pub fn properties_mut(&mut self) -> &mut TextProperties {
        let shared = self
            .properties
            .get_or_insert_with(|| TextProperties::default().into());
        &mut Arc::make_mut(&mut shared.0).values
    }
    /// Lengths and percentages compute against this font before inheritance.
    pub fn set_line_height(
        &mut self,
        value: LineHeightValue,
        calc: &CalcTable,
    ) -> Result<(), LayoutRefusal> {
        let refused = LayoutRefusal::UnlinkedSolver("line-height");
        let (length, number) = match value {
            LineHeightValue::Normal => (None, None),
            LineHeightValue::Number(n) if n.is_finite() && n >= 0. => (None, Some(n)),
            LineHeightValue::Number(_)
            | LineHeightValue::Length(LengthValue::Auto | LengthValue::Keyword(_)) => {
                return Err(refused)
            }
            LineHeightValue::Length(length) => {
                let font =
                    LayoutUnit::saturating_from_f64(f64::from(self.font.size), Rounding::Trunc)?;
                let used = paragraph_length(length, Some(font), Some(calc), "line-height")?;
                if used < LayoutUnit::ZERO {
                    return Err(refused);
                }
                (Some(used), None)
            }
        };
        if number.is_some() || self.properties.is_some() {
            self.properties_mut().line_height_number = number;
        }
        self.line_height = length;
        Ok(())
    }
    pub fn used_line_height(&self) -> Option<LayoutUnit> {
        if let Some(n) = self.properties.as_ref().and_then(|p| p.line_height_number) {
            return LayoutUnit::saturating_from_f64(
                f64::from(n) * f64::from(self.font.size),
                Rounding::Trunc,
            )
            .ok();
        }
        self.line_height
    }
    /// Computed font size (`1em`) converted once to `LayoutUnit` (nearest, ties away from zero).
    #[inline]
    pub fn font_size_unit(&self) -> Result<LayoutUnit, crate::UnitDiagnostic> {
        LayoutUnit::saturating_from_f64(f64::from(self.font.size.max(0.)), Rounding::NearestAway)
    }
}

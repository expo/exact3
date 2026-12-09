//! Resolved measurement facts, shared by the scene and the engine interface.
#[cfg(all(feature = "kernel", not(exact_core_no_std)))]
pub use exact_kernel::{
    AxisOffer, TextMeasureRequest as Measurement, TextStyle as ResolvedStyle, WhiteSpace,
};

#[cfg(all(not(feature = "kernel"), not(exact_core_no_std)))]
pub use exact_schema::text::{
    AxisOffer, TextMeasureRequest as Measurement, TextStyle as ResolvedStyle,
};
#[cfg(all(not(feature = "kernel"), not(exact_core_no_std)))]
pub use exact_schema::WhiteSpace;

#[cfg(exact_core_no_std)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AxisOffer {
    Definite(f32),
    MinContent,
    MaxContent,
}

#[cfg(exact_core_no_std)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ResolvedStyle {
    pub font_size: f32,
}

#[cfg(exact_core_no_std)]
#[derive(Clone, Copy, Debug)]
pub struct TextRun<'a> {
    pub text: &'a str,
    pub style: ResolvedStyle,
}

#[cfg(exact_core_no_std)]
impl<'a> TextRun<'a> {
    pub fn new(text: &'a str, style: ResolvedStyle) -> Self {
        Self { text, style }
    }
}

#[cfg(exact_core_no_std)]
#[derive(Clone, Copy, Debug)]
pub struct Measurement<'a> {
    pub runs: &'a [TextRun<'a>],
    pub width: AxisOffer,
}

/// A platform that measures the kernel's ordered, resolved runs and paragraph.
pub trait StyledPlatform {
    fn measure(&self, request: &Measurement<'_>) -> crate::Metrics;
}

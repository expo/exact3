//! CSS viewport lengths. Native surfaces have no retractable browser chrome.

/// Supplies `(viewport_width, viewport_height)` in logical points for viewport unit resolution.
pub trait ViewportDimensions {
    fn viewport_dimensions(&self) -> (f32, f32);
}

impl ViewportDimensions for (f32, f32) {
    fn viewport_dimensions(&self) -> (f32, f32) {
        *self
    }
}

/// The viewport dimension a CSS length uses (CSS Values 4 §6.1.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ViewportUnit {
    /// Large viewport width (`vw`).
    Vw,
    /// Large viewport height (`vh`).
    Vh,
    /// The smaller large viewport dimension.
    Vmin,
    /// The larger large viewport dimension.
    Vmax,
    /// Small viewport width.
    Svw,
    /// Small viewport height.
    Svh,
    /// Large viewport width.
    Lvw,
    /// Large viewport height.
    Lvh,
    /// Dynamic viewport width.
    Dvw,
    /// Dynamic viewport height.
    Dvh,
}

impl ViewportUnit {
    /// Every supported unit, in wire order (kinds 14–23).
    pub const ALL: [Self; 10] = [
        Self::Vw,
        Self::Vh,
        Self::Vmin,
        Self::Vmax,
        Self::Svw,
        Self::Svh,
        Self::Lvw,
        Self::Lvh,
        Self::Dvw,
        Self::Dvh,
    ];

    /// The CSS suffix.
    pub fn name(self) -> &'static str {
        [
            "vw", "vh", "vmin", "vmax", "svw", "svh", "lvw", "lvh", "dvw", "dvh",
        ][self as usize]
    }

    /// The viewport's length in points. Native windows have no browser chrome.
    pub fn basis(self, env: &impl ViewportDimensions) -> f32 {
        let (w, h) = env.viewport_dimensions();
        match self {
            Self::Vw | Self::Svw | Self::Lvw | Self::Dvw => w,
            Self::Vh | Self::Svh | Self::Lvh | Self::Dvh => h,
            Self::Vmin => w.min(h),
            Self::Vmax => w.max(h),
        }
    }
}

/// Parse a `<number><viewport-unit>` token into `(ViewportUnit, f32)`.
pub fn parse_unit(text: &str) -> Option<(ViewportUnit, f32)> {
    let text = text
        .trim_matches(['\t', '\n', '\u{c}', '\r', ' '])
        .to_ascii_lowercase();
    ViewportUnit::ALL.into_iter().find_map(|unit| {
        text.strip_suffix(unit.name())
            .and_then(|n| super::color_parse::parse_pixel_length(&format!("{n}px")))
            .filter(|n| n.is_finite())
            .map(|n| (unit, n))
    })
}

pub fn parse(text: &str) -> Option<super::Dimension> {
    parse_unit(text).map(|(unit, n)| super::Dimension::Viewport(unit, n))
}

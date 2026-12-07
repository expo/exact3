//! The colours CSS defines as 8-bit sRGB (delegated to `exact-svg-parse`, P11).

use super::Color;

impl Color {
    /// A legacy CSS colour: hex, `rgb()`, `hsl()`, `hwb()`, a named colour
    /// or `transparent`. Modern forms go through `ColorValue::parse_light_dark`.
    pub fn parse(text: &str) -> Option<Color> {
        exact_svg_parse::color::parse_srgb(text).map(Color)
    }

    /// Parse CSS hex notation: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`.
    pub fn parse_hex(text: &str) -> Option<Color> {
        exact_svg_parse::color::parse_hex(text).map(Color)
    }

    /// Extended linear sRGB and alpha, sRGB-encoded and clipped.
    pub(crate) fn from_linear_srgb(c: [f64; 3], a: f64) -> Color {
        let [r, g, b] =
            c.map(|v| (exact_color::linear_to_srgb(v).clamp(0.0, 1.0) * 255.0).round() as u8);
        Color::rgba(r, g, b, (a * 255.0).round() as u8)
    }
}

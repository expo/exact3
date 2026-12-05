//! Pure sRGB color types and parsing (LLP 1210.000 D1; zero Taffy/layout code).

fn round_u8(v: f64) -> u8 {
    (v.clamp(0.0, 255.0) + 0.5) as u8
}

/// A packed RGBA color, `0xRRGGBBAA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Color(pub u32);

impl Color {
    /// Fully transparent black.
    pub const TRANSPARENT: Color = Color(0);
    /// Opaque black.
    pub const BLACK: Color = Color(0x0000_00ff);
    /// Opaque white.
    pub const WHITE: Color = Color(0xffff_ffff);

    /// From channels.
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
        Color(((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | a as u32)
    }

    /// Red channel.
    pub const fn r(self) -> u8 {
        (self.0 >> 24) as u8
    }

    /// Green channel.
    pub const fn g(self) -> u8 {
        (self.0 >> 16) as u8
    }

    /// Blue channel.
    pub const fn b(self) -> u8 {
        (self.0 >> 8) as u8
    }

    /// Alpha channel.
    pub const fn a(self) -> u8 {
        self.0 as u8
    }

    /// A legacy CSS colour: hex, `rgb()`, `hsl()`, `hwb()`, a named colour,
    /// or `transparent`.
    pub fn parse(text: &str) -> Option<Color> {
        let text = text.trim();
        if text.eq_ignore_ascii_case("transparent") {
            return Some(Color::rgba(0, 0, 0, 0));
        }
        Color::parse_hex(text).or_else(|| match exact_color::parse(text)? {
            exact_color::Parsed::Legacy(c, _) => {
                Some(Color::rgba(c.r, c.g, c.b, round_u8(c.a * 255.0)))
            }
            _ => None,
        })
    }

    /// Parse CSS hex notation: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`.
    pub fn parse_hex(text: &str) -> Option<Color> {
        let hex = text.strip_prefix('#')?;
        let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        let bytes = hex.as_bytes();
        let (r, g, b, a) = match bytes.len() {
            3 | 4 => {
                let mut v = [0u8; 4];
                for (i, c) in bytes.iter().enumerate() {
                    let d = digit(*c)?;
                    v[i] = d * 17;
                }
                (v[0], v[1], v[2], if bytes.len() == 4 { v[3] } else { 255 })
            }
            6 | 8 => {
                let mut v = [0u8; 4];
                for (i, pair) in bytes.chunks(2).enumerate() {
                    v[i] = digit(pair[0])? * 16 + digit(pair[1])?;
                }
                (v[0], v[1], v[2], if bytes.len() == 8 { v[3] } else { 255 })
            }
            _ => return None,
        };
        Some(Color::rgba(r, g, b, a))
    }

    /// Extended linear sRGB and alpha, sRGB-encoded and clipped.
    pub fn from_linear_srgb(c: [f64; 3], a: f64) -> Color {
        let [r, g, b] = c.map(|v| round_u8(exact_color::linear_to_srgb(v).clamp(0.0, 1.0) * 255.0));
        Color::rgba(r, g, b, round_u8(a * 255.0))
    }
}

/// The comma between two top-level CSS arguments, not inside nested parentheses.
pub fn top_level_comma(inner: &str) -> Option<usize> {
    let mut depth = 0;
    inner.find(|c| {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => return true,
            _ => {}
        }
        false
    })
}

/// A pure authored sRGB color or `light-dark(a, b)` pair without host/theme state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuthoredColor {
    Fixed(Color),
    LightDark(Color, Color),
}

impl AuthoredColor {
    /// Parse a fixed legacy CSS color or `light-dark(<color>, <color>)`.
    pub fn parse(text: &str) -> Option<Self> {
        let trimmed = text.trim();
        if let Some(inner) = trimmed
            .strip_prefix("light-dark(")
            .and_then(|s| s.strip_suffix(')'))
        {
            let comma = top_level_comma(inner)?;
            let a = Color::parse(&inner[..comma])?;
            let b = Color::parse(&inner[comma + 1..])?;
            return Some(Self::LightDark(a, b));
        }
        Color::parse(trimmed).map(Self::Fixed)
    }
}

const INSET_CURRENT: Color = Color::rgba(0xee, 0xee, 0xee, 0xff);

/// Painted `inset` border shade for one appearance (including the UA base for `currentColor`).
pub fn inset_color(color: Option<Color>, shadowed: bool) -> Color {
    let c = color.unwrap_or(INSET_CURRENT);
    const BASE_DARK: f64 = 0.014_443_844;
    const BASE_LIGHT: f64 = 0.830_77;
    let linear = |v: u8| exact_color::srgb_to_linear(v as f64 / 255.0);
    let lum = 0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b());
    let scaled = |col: Color, mult: f32| {
        let ch = |v: u8| ((v as f32 / 255.0) * mult * 255.999_98).clamp(0.0, 255.0) as u8;
        Color::rgba(ch(col.r()), ch(col.g()), ch(col.b()), col.a())
    };
    let light = |col: Color| {
        let v = col.r().max(col.g()).max(col.b()) as f32 / 255.0;
        if v == 0.0 {
            Color::rgba(0x54, 0x54, 0x54, col.a())
        } else {
            scaled(col, (v + 0.33).min(1.0) / v)
        }
    };
    let dark = |col: Color| {
        let v = col.r().max(col.g()).max(col.b()) as f32 / 255.0;
        let mult = if v == 0.0 {
            0.0
        } else {
            ((v - 0.33) / v).max(0.0)
        };
        scaled(col, mult)
    };
    match shadowed {
        _ if lum <= BASE_DARK => {
            if shadowed {
                light(c)
            } else {
                light(light(c))
            }
        }
        true => dark(c),
        false if lum > BASE_LIGHT => c,
        false => light(c),
    }
}

//! Packed sRGB colour parsing, `light-dark()`, and SVG paint grammar
//! (P11, LLP 1221.000 D2.1).

use crate::ids::COLOR_ROLES;

/// Pack `r, g, b, a` channels into `0xRRGGBBAA`.
#[inline]
pub const fn pack_rgba(r: u8, g: u8, b: u8, a: u8) -> u32 {
    ((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | a as u32
}

/// Parse CSS hex notation: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`.
pub fn parse_hex(text: &str) -> Option<u32> {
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
    Some(pack_rgba(r, g, b, a))
}

/// Parse a legacy 8-bit sRGB CSS colour: hex, `rgb()`, `hsl()`, `hwb()`,
/// named colours, or `transparent`.
pub fn parse_srgb(text: &str) -> Option<u32> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("transparent") {
        return Some(0);
    }
    parse_hex(text).or_else(|| match exact_color::parse(text)? {
        exact_color::Parsed::Legacy(c, _) => {
            Some(pack_rgba(c.r, c.g, c.b, (c.a * 255.0).round() as u8))
        }
        _ => None,
    })
}

/// The comma between two colours, not one inside an `rgb(...)`.
pub fn top_level_comma(inner: &str) -> Option<usize> {
    let mut depth = 0usize;
    inner.find(|c| {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => return true,
            _ => {}
        }
        false
    })
}

/// A parsed SVG colour value for build-time vector lowering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParsedColor {
    /// One fixed sRGB `0xRRGGBBAA` colour.
    Fixed(u32),
    /// `light-dark(light, dark)` pair of sRGB `0xRRGGBBAA` colours.
    LightDark(u32, u32),
    /// A CSS role, platform colour, profiled colour, or wide-gamut space that
    /// static vector records refuse.
    Unsupported(&'static str),
}

/// Parse a colour value including `light-dark()` and explicit classification of
/// roles, platform colours, and wide-gamut forms.
pub fn parse_color_value(text: &str) -> Option<ParsedColor> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('#') {
        return parse_hex(trimmed).map(ParsedColor::Fixed);
    }
    if COLOR_ROLES.iter().any(|role| *role == trimmed) {
        return Some(ParsedColor::Unsupported("role"));
    }
    if trimmed.starts_with("-exact-platform-color(") && trimmed.ends_with(')') {
        return Some(ParsedColor::Unsupported("platform"));
    }
    if trimmed
        .get(..8)
        .is_some_and(|s| s.eq_ignore_ascii_case("color(--"))
        && trimmed.ends_with(')')
    {
        return Some(ParsedColor::Unsupported("profiled"));
    }
    if let Some(inner) = trimmed
        .strip_prefix("light-dark(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let comma = top_level_comma(inner)?;
        let light = &inner[..comma];
        let dark = &inner[comma + 1..];
        if let (Some(a), Some(b)) = (parse_srgb(light), parse_srgb(dark)) {
            return Some(ParsedColor::LightDark(a, b));
        }
        if exact_color::parse(light.trim()).is_some() && exact_color::parse(dark.trim()).is_some() {
            return Some(ParsedColor::Unsupported("wide-gamut"));
        }
        return None;
    }
    if let Some(c) = parse_srgb(trimmed) {
        return Some(ParsedColor::Fixed(c));
    }
    if exact_color::parse(trimmed).is_some() {
        return Some(ParsedColor::Unsupported("wide-gamut"));
    }
    None
}

/// SVG paint syntax (`none`, `currentColor`, `url(#id)`, or a colour).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SvgPaint {
    None,
    CurrentColor,
    Color(ParsedColor),
    Url(String),
}

impl SvgPaint {
    /// Parse CSS/SVG paint grammar matching `exact-kernel`'s subset.
    pub fn parse(css: &str) -> Option<SvgPaint> {
        let t = css.trim();
        if t.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("url(")) {
            let close = t.find(')')?;
            let inner = t[4..close].trim().trim_matches(|c| c == '"' || c == '\'');
            let id = inner.strip_prefix('#').filter(|id| !id.is_empty())?;
            let rest = t[close + 1..].trim();
            if !rest.is_empty()
                && !matches!(
                    SvgPaint::parse(rest),
                    Some(SvgPaint::None | SvgPaint::CurrentColor | SvgPaint::Color(_))
                )
            {
                return None;
            }
            return Some(SvgPaint::Url(id.into()));
        }
        if t.eq_ignore_ascii_case("none") {
            return Some(SvgPaint::None);
        }
        if t.eq_ignore_ascii_case("currentcolor") {
            return Some(SvgPaint::CurrentColor);
        }
        parse_color_value(t).map(SvgPaint::Color)
    }
}

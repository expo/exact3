//! Authored and resolved color values, including roles, wide gamut, and profiled colors (LLP 1210.000 D1).

use crate::Color;
use std::fmt::Write as _;

/// The deferred-value shape `Dimension` already has: the row stores what was
/// written and something else resolves it later. A length resolves in the
/// kernel because layout depends on it; a colour resolves in the **host**,
/// because nothing about layout depends on a colour and because the browser
/// is the one that should resolve `light-dark()` — handed the function it
/// does so per element against the inherited `color-scheme`, with no work of
/// ours. @ref LLP 1034 D1/D2
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorValue {
    /// One colour, whatever the appearance.
    Fixed(Color),
    /// CSS `light-dark(a, b)`: the first under a light scheme, the second
    /// under a dark one.
    LightDark(Color, Color),
    /// A colour role (LLP 1095 D2), by id into `COLOR_ROLES`: the platform's
    /// own colour where a host has it, the role's pair everywhere else.
    Role(u8),
    /// A `-exact-platform-color()` (LLP 1095 D3), by id into the interned table.
    Platform(u16),
    /// A colour in its own space, or a `light-dark()` with one (LLP 1100
    /// D2), by id into `style::wide`.
    Wide(u16),
    /// A paint-motion frame (LLP 1100 D2): extended linear sRGB in
    /// 1/2048ths and 8-bit alpha. Never authored; not interned.
    Moving([i16; 3], u8),
    /// A colour in a profile's space (LLP 1100 D3), by id into
    /// `style::profiled`.
    Profiled(u16),
}

impl Default for ColorValue {
    fn default() -> ColorValue {
        ColorValue::Fixed(Color(0))
    }
}

impl ColorValue {
    /// The colour under an appearance. A host that paints calls this; the web
    /// host does not, because it hands the pair to the browser.
    pub fn resolve(self, dark: bool) -> Color {
        if let Some(c) = super::roles::painted_accent(self, dark) {
            return c;
        }
        // @ref LLP 1095 D4 — a role the theme replaces is what replaces it.
        if let Some(o) = super::roles::painted_override(self) {
            return o.resolve(dark);
        }
        // @ref LLP 1095 D1 — a reference is what the host reported, else
        // its fallback pair.
        if let Some(c) = super::roles::reported(self, dark) {
            return c;
        }
        match self.fallback() {
            ColorValue::LightDark(light, night) => {
                if dark {
                    night
                } else {
                    light
                }
            }
            ColorValue::Fixed(c) => c,
            ColorValue::Role(_)
            | ColorValue::Platform(_)
            | ColorValue::Wide(_)
            | ColorValue::Moving(..)
            | ColorValue::Profiled(_) => Color::TRANSPARENT,
        }
    }

    /// Whether this depends on the appearance: a pair or a reference — what
    /// a host asks before deciding whether an appearance change is anything to it.
    pub fn is_scheme_aware(self) -> bool {
        match self {
            ColorValue::Fixed(_) | ColorValue::Moving(..) | ColorValue::Profiled(_) => false,
            ColorValue::Wide(id) => super::wide::wide(id).is_some_and(|w| w.dark.is_some()),
            _ => true,
        }
    }

    /// A moving frame from extended linear sRGB and alpha, held to ±16.
    pub fn moving(linear: [f64; 3], alpha: f64) -> ColorValue {
        let q = |v: f64| (v.clamp(-16.0, 15.999) * 2048.0).round() as i16;
        ColorValue::Moving(linear.map(q), (alpha.clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    /// A moving frame's extended linear sRGB and alpha.
    pub fn moving_linear(self) -> Option<([f64; 3], f64)> {
        match self {
            ColorValue::Moving(c, a) => {
                Some((c.map(|v| f64::from(v) / 2048.0), f64::from(a) / 255.0))
            }
            _ => None,
        }
    }

    /// A role (LLP 1095 D2), a `-exact-platform-color()` (D3), a colour in a
    /// profile's or its own space (LLP 1100), or `light-dark(<color>,
    /// <color>)`. Anything else falls through to the plain colour parse.
    pub fn parse_light_dark(text: &str) -> Option<ColorValue> {
        let start = text.trim_start();
        // A hex colour cannot name a role, a profile or another colour
        // space. Leave it to the plain parser without scanning those
        // vocabularies (animated terminal runs use hex on every frame).
        if start.starts_with('#') {
            return None;
        }
        // @ref LLP 1095 D4 — a theme name, or a role the theme overrides,
        // reads the colour its entry stands for.
        if let Some(value) = super::theme::resolved(text, |value| {
            ColorValue::parse_light_dark(value)
                .or_else(|| Color::parse(value).map(ColorValue::Fixed))
        }) {
            return value;
        }
        if let Some(role) = super::roles::role(text) {
            return Some(ColorValue::Role(role));
        }
        if start.starts_with("-exact-platform-color(") {
            return super::roles::parse_platform(text);
        }
        if start
            .get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("color(--"))
        {
            return super::profiled::parse_profiled(text);
        }
        ColorValue::parse_pair(text).or_else(|| super::wide::parse_wide(text))
    }

    /// `light-dark()` of two legacy colours; a reference is not valid inside
    /// one (LLP 1095 D1).
    pub fn parse_pair(text: &str) -> Option<ColorValue> {
        let inner = text.trim().strip_prefix("light-dark(")?.strip_suffix(')')?;
        let comma = crate::top_level_comma(inner)?;
        Some(ColorValue::LightDark(
            Color::parse(&inner[..comma])?,
            Color::parse(&inner[comma + 1..])?,
        ))
    }
}

impl From<Color> for ColorValue {
    fn from(c: Color) -> ColorValue {
        ColorValue::Fixed(c)
    }
}

fn hex(out: &mut String, c: Color) {
    let _ = write!(out, "#{:08x}", c.0);
}

/// Where a value's text goes: the browser, or the wire, which keeps a
/// `-exact-platform-color()` as written so the reader interns the same reference
/// (LLP 1095 D1); the browser gets its web colour, else its fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorText {
    /// CSS a browser reads.
    Css,
    /// What `parse` reads back as the same value.
    Wire,
}

/// A colour row's canonical CSS: `#rrggbbaa`, or `light-dark()` of two.
pub fn color_css(out: &mut String, color: ColorValue) {
    color_text(out, color, ColorText::Css);
}

/// A colour as [`color_css`] writes it, or for the wire.
pub fn color_text(out: &mut String, color: ColorValue, mode: ColorText) {
    match color {
        ColorValue::Fixed(c) => hex(out, c),
        ColorValue::LightDark(light, dark) => {
            out.push_str("light-dark(");
            hex(out, light);
            out.push_str(", ");
            hex(out, dark);
            out.push(')');
        }
        ColorValue::Wide(id) => match super::wide::wide(id) {
            Some(w) => out.push_str(&w.text),
            None => out.push_str("transparent"),
        },
        ColorValue::Profiled(id) => match super::profiled::profiled(id) {
            Some(p) => out.push_str(&p.text),
            None => out.push_str("transparent"),
        },
        ColorValue::Moving(..) => {
            let ([r, g, b], a) = color.moving_linear().unwrap_or_default();
            let n = exact_num::js;
            let _ = write!(out, "color(srgb-linear {} {} {}", n(r), n(g), n(b));
            if a < 1.0 {
                let _ = write!(out, " / {}", n(a));
            }
            out.push(')');
        }
        reference => super::roles::reference_css(out, reference, mode),
    }
}

//! A box's border as it paints: the widths that occupy space and the colour
//! of each side, `inset`'s two shades included (LLP 1001 §1, "Border
//! semantics"; LLP 1021 D1 — HTML's `hr` is an inset rule).

use super::{Color, ColorValue};
use crate::css::StyleProps;
use crate::schema::BorderStyle;

impl StyleProps {
    /// CSS effective border widths: none and hidden occupy no border area.
    pub fn border_widths(&self) -> [f32; 4] {
        [
            (self.border_style_top, self.border_width_top),
            (self.border_style_right, self.border_width_right),
            (self.border_style_bottom, self.border_width_bottom),
            (self.border_style_left, self.border_width_left),
        ]
        .map(|(style, width)| match style {
            BorderStyle::Solid | BorderStyle::Inset | BorderStyle::Dotted | BorderStyle::Dashed => {
                width.max(0.0)
            }
            BorderStyle::None | BorderStyle::Hidden => 0.0,
        })
    }

    /// Used widths for layout and paint: whole device pixels on a graphical
    /// host that sets `border_scale`, or one cell on a terminal (LLP 1101.001 P13).
    pub fn border_widths_in(&self, env: &super::Env) -> [f32; 4] {
        let widths = self.border_widths();
        if env.cell_borders {
            super::cells::border(widths)
        } else if let Some(scale) = env.border_scale {
            widths.map(|width| {
                if width > 0.0 {
                    (width * scale + 0.001).floor().max(1.0) / scale
                } else {
                    0.0
                }
            })
        } else {
            widths
        }
    }

    /// Border colours after resolving currentColor against this node's
    /// computed colour. An `inset` side is the shade the browser paints: the
    /// top and left darkened, the bottom and right lightened, from the side's
    /// colour, or from Chrome's `#eeeeee` when the side is `currentcolor` —
    /// unwritten or written — so a bare `hr` is the same grey pair whatever
    /// its `color`. Chrome's `getComputedStyle` still reports such a side as
    /// the resolved `color`; only its paint substitutes the grey (measured:
    /// Chrome 154, `color` red, gray, `#000040`, black and `#eeeeee` all
    /// paint `#9a9a9a` over `#eeeeee`).
    pub fn border_colors(&self, current: ColorValue) -> [ColorValue; 4] {
        [
            (self.border_color_top, self.border_style_top, true),
            (self.border_color_right, self.border_style_right, false),
            (self.border_color_bottom, self.border_style_bottom, false),
            (self.border_color_left, self.border_style_left, true),
        ]
        .map(|(color, style, shadowed)| match style {
            BorderStyle::Inset => {
                let base = color.unwrap_or(ColorValue::Fixed(INSET_CURRENT));
                shade(base, shadowed)
            }
            _ => color.unwrap_or(current),
        })
    }
}

/// What Chrome draws an `inset` or `outset` side in when its colour is
/// `currentcolor` (WebKit's `colorIncludingFallback`, which Blink keeps: the
/// shading below starts from this, not from `color`).
const INSET_CURRENT: Color = Color::rgba(0xee, 0xee, 0xee, 0xff);

/// The painted inset shade of one appearance, including the UA base for currentColor.
pub fn inset_color(color: Option<Color>, shadowed: bool) -> Color {
    inset_shade(color.unwrap_or(INSET_CURRENT), shadowed)
}

/// Each colour of a value shaded, a light/dark pair per appearance.
fn shade(value: ColorValue, shadowed: bool) -> ColorValue {
    let one = |c: Color| inset_shade(c, shadowed);
    if let ColorValue::Wide(id) = value {
        if let Some(w) = super::wide::wide(id) {
            let one = |w: exact_color::Wide| {
                let mut c = w.linear_srgb();
                let lum = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
                let light = |c: [f64; 3]| {
                    let peak = c.into_iter().fold(0.0_f64, f64::max);
                    if peak == 0.0 {
                        [0.33; 3]
                    } else {
                        c.map(|v| v * ((peak + 0.33).min(peak.max(1.0)) / peak))
                    }
                };
                if lum <= 0.014_443_844 {
                    c = light(c);
                    if !shadowed {
                        c = light(c);
                    }
                } else if shadowed {
                    let peak = c.into_iter().fold(0.0_f64, f64::max);
                    c = c.map(|v| v * ((peak - 0.33) / peak).max(0.0));
                } else if lum <= 0.830_77 {
                    c = light(c);
                }
                exact_color::Wide {
                    space: exact_color::Space::SrgbLinear,
                    c,
                    alpha: w.alpha,
                    missing: [false; 4],
                }
                .css()
            };
            let text = match w.dark {
                Some(d) => format!("light-dark({}, {})", one(w.light), one(d)),
                None => one(w.light),
            };
            // At the table cap retain the authored color; never clip it to sRGB.
            return super::wide::parse_wide(&text).unwrap_or(value);
        }
    }
    // Profile transforms belong to the host. Other reference forms retain
    // the legacy inset shading of their declared fallback pair.
    if matches!(value, ColorValue::Profiled(_)) {
        return value;
    }
    match value.fallback() {
        ColorValue::Fixed(c) => ColorValue::Fixed(one(c)),
        ColorValue::LightDark(light, dark) => ColorValue::LightDark(one(light), one(dark)),
        other => other,
    }
}

/// Chrome's inset shading: Blink's `CalculateInsetOutsetColor`
/// (third_party/blink/renderer/core/paint/box_border_painter.cc, the
/// `TableDefaultBorderColorCurrentColor` branch Chrome ships, "chosen to match
/// WebKit's behavior"). By relative luminance (`color_utils::
/// GetRelativeLuminance4f`): a colour no brighter than `#202020` is
/// lightened once for the shadowed side and twice for the lit one; otherwise
/// the shadowed side is `Color::Dark()`, and the lit side `Color::Light()`
/// unless the colour is brighter than `#ebebeb`, when it is itself.
fn inset_shade(c: Color, shadowed: bool) -> Color {
    // Luminance of rgb(32, 32, 32) and rgb(235, 235, 235), as Blink spells them.
    const BASE_DARK: f32 = 0.014_443_844;
    const BASE_LIGHT: f32 = 0.830_77;
    let luminance = relative_luminance(c);
    match shadowed {
        _ if luminance <= BASE_DARK => {
            if shadowed {
                light(c)
            } else {
                light(light(c))
            }
        }
        true => dark(c),
        false if luminance > BASE_LIGHT => c,
        false => light(c),
    }
}

/// `color_utils::GetRelativeLuminance4f`: WCAG's, over sRGB linearised
/// with the 0.04045 threshold.
fn relative_luminance(c: Color) -> f32 {
    let linear = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
}

/// Chrome's `Color::Dark()`.
fn dark(c: Color) -> Color {
    let v = channels_max(c);
    let multiplier = if v == 0.0 {
        0.0
    } else {
        ((v - 0.33) / v).max(0.0)
    };
    scaled(c, multiplier)
}

/// Chrome's `Color::Light()`.
fn light(c: Color) -> Color {
    let v = channels_max(c);
    if v == 0.0 {
        return Color::rgba(0x54, 0x54, 0x54, c.a());
    }
    scaled(c, (v + 0.33).min(1.0) / v)
}

fn channels_max(c: Color) -> f32 {
    c.r().max(c.g()).max(c.b()) as f32 / 255.0
}

fn scaled(c: Color, multiplier: f32) -> Color {
    // Chrome's `nextafterf(256, 0)`: a full channel maps to 255.
    let channel = |v: u8| ((v as f32 / 255.0) * multiplier * 255.999_98).clamp(0.0, 255.0) as u8;
    Color::rgba(channel(c.r()), channel(c.g()), channel(c.b()), c.a())
}

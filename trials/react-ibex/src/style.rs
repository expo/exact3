//! Translates React CSS-in-JS style objects into Exact3's `ComputedStyle` (LLP 1186)
//! and `exact_scene::Paint` / `TextColour` facts.

use exact_core::style_ir::{Align, ComputedStyle, Display, FlexDirection, StyleValue};
use serde::Deserialize;

/// JSON-deserializable dimension value (`12`, `"12px"`, `"100%"`, `"auto"`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum DimInput {
    Number(f32),
    Text(String),
}

/// JSON-deserializable font weight (`700` or RN string `"700"` / `"bold"`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum FontWeightInput {
    Number(u16),
    Text(String),
}

impl FontWeightInput {
    fn to_u16(&self) -> Option<u16> {
        match self {
            Self::Number(n) if *n > 0 => Some(*n),
            Self::Text(s) => match s.as_str() {
                "bold" => Some(700),
                "normal" => Some(400),
                other => other.parse::<u16>().ok().filter(|&n| n > 0),
            },
            _ => None,
        }
    }
}

/// CSS style subset accepted on React host elements in the prototype.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StyleInput {
    pub display: Option<String>,
    pub position: Option<String>,
    pub top: Option<DimInput>,
    pub right: Option<DimInput>,
    pub bottom: Option<DimInput>,
    pub left: Option<DimInput>,
    pub z_index: Option<i32>,
    pub flex_direction: Option<String>,
    pub flex_wrap: Option<String>,
    pub align_items: Option<String>,
    pub align_self: Option<String>,
    pub justify_content: Option<String>,
    pub flex_grow: Option<f32>,
    pub width: Option<DimInput>,
    pub height: Option<DimInput>,
    pub min_width: Option<DimInput>,
    pub min_height: Option<DimInput>,
    pub max_width: Option<DimInput>,
    pub max_height: Option<DimInput>,
    pub padding: Option<f32>,
    pub padding_top: Option<f32>,
    pub padding_right: Option<f32>,
    pub padding_bottom: Option<f32>,
    pub padding_left: Option<f32>,
    pub margin: Option<f32>,
    pub margin_top: Option<f32>,
    pub margin_right: Option<f32>,
    pub margin_bottom: Option<f32>,
    pub margin_left: Option<f32>,
    pub gap: Option<f32>,
    pub row_gap: Option<f32>,
    pub column_gap: Option<f32>,
    pub background_color: Option<String>,
    pub border_color: Option<String>,
    pub border_top_color: Option<String>,
    pub border_right_color: Option<String>,
    pub border_bottom_color: Option<String>,
    pub border_left_color: Option<String>,
    pub border_width: Option<f32>,
    pub border_top_width: Option<f32>,
    pub border_right_width: Option<f32>,
    pub border_bottom_width: Option<f32>,
    pub border_left_width: Option<f32>,
    pub border_style: Option<String>,
    pub border_radius: Option<f32>,
    pub color: Option<String>,
    pub font_size: Option<f32>,
    pub font_weight: Option<FontWeightInput>,
    pub font_style: Option<String>,
    pub font_family: Option<String>,
    pub text_decoration_line: Option<String>,
    pub text_align: Option<String>,
    pub opacity: Option<f32>,
    pub translate_x: Option<f32>,
    pub translate_y: Option<f32>,
    pub scale_x: Option<f32>,
    pub scale_y: Option<f32>,
    pub rotate_deg: Option<f32>,
    pub shadow_color: Option<String>,
    pub shadow_opacity: Option<f32>,
    pub shadow_radius: Option<f32>,
    pub shadow_offset_x: Option<f32>,
    pub shadow_offset_y: Option<f32>,
    pub elevation: Option<f32>,
}

/// Resolved paint & typography facts published alongside layout geometry in `exact-scene`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaintFacts {
    pub background: Option<u32>,
    pub border_color: Option<u32>,
    pub border_width: f32,
    pub border_widths: [f32; 4],
    pub border_colors: [u32; 4],
    pub border_style: u8, // 0=solid, 1=dashed, 2=dotted
    pub border_radius: f32,
    pub text_color: Option<u32>,
    pub font_size: Option<f32>,
    pub font_weight: Option<u16>,
    pub italic: bool,
    pub font_family: u8,     // 0=system, 1=mono, 2=serif, 3=rounded
    pub text_decoration: u8, // 0=none, 1=underline, 2=line-through
    pub text_align: u8,      // 0=left, 1=center, 2=right
    pub opacity: f32,
    pub translate_x: f32,
    pub translate_y: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub rotate_deg: f32,
    pub shadow_rgba: u32,
    pub shadow_radius: f32,
    pub shadow_ox: f32,
    pub shadow_oy: f32,
    pub z_index: i32,
}

impl Default for PaintFacts {
    fn default() -> Self {
        Self {
            background: None,
            border_color: None,
            border_width: 0.0,
            border_widths: [0.0; 4],
            border_colors: [0; 4],
            border_style: 0,
            border_radius: 0.0,
            text_color: None,
            font_size: None,
            font_weight: None,
            italic: false,
            font_family: 0,
            text_decoration: 0,
            text_align: 0,
            opacity: 1.0,
            translate_x: 0.0,
            translate_y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotate_deg: 0.0,
            shadow_rgba: 0,
            shadow_radius: 0.0,
            shadow_ox: 0.0,
            shadow_oy: 0.0,
            z_index: 0,
        }
    }
}

fn px_to_style_value(px: f32) -> StyleValue {
    let fixed = (f64::from(px) * 64.0).round().clamp(-1e9, 1e9) as i32;
    StyleValue::Length(fixed)
}

fn dim_to_style_value(dim: &DimInput) -> StyleValue {
    match dim {
        DimInput::Number(px) => px_to_style_value(*px),
        DimInput::Text(s) => {
            let trimmed = s.trim();
            if trimmed.eq_ignore_ascii_case("auto") {
                return StyleValue::Auto;
            }
            if let Some(pct) = trimmed.strip_suffix('%') {
                if let Ok(v) = pct.trim().parse::<f32>() {
                    // AuthoredPercentage basis points: 100% -> 10_000 (or 100 * 100).
                    // Check exact-layout convention: basis_points = pct * 100.
                    return StyleValue::Percent((v * 100.0).round() as i32);
                }
            }
            if let Some(px) = trimmed.strip_suffix("px") {
                if let Ok(v) = px.trim().parse::<f32>() {
                    return px_to_style_value(v);
                }
            }
            if let Ok(v) = trimmed.parse::<f32>() {
                return px_to_style_value(v);
            }
            StyleValue::Auto
        }
    }
}

/// Parses CSS hex (`#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA`), `rgb(...)`, `rgba(...)`,
/// and common CSS named colors into packed `0xRRGGBBAA` u32.
pub fn parse_hex_color(input: &str) -> Option<u32> {
    let trimmed = input.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        return match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some(u32::from_be_bytes([r, g, b, 0xff]))
            }
            4 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                let a = u8::from_str_radix(&hex[3..4], 16).ok()? * 17;
                Some(u32::from_be_bytes([r, g, b, a]))
            }
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some(u32::from_be_bytes([r, g, b, 0xff]))
            }
            8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
                Some(u32::from_be_bytes([r, g, b, a]))
            }
            _ => None,
        };
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgba(")
        .or_else(|| lower.strip_prefix("rgb("))
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() == 3 || parts.len() == 4 {
            let r = parts[0].parse::<f32>().ok()?.clamp(0.0, 255.0).round() as u8;
            let g = parts[1].parse::<f32>().ok()?.clamp(0.0, 255.0).round() as u8;
            let b = parts[2].parse::<f32>().ok()?.clamp(0.0, 255.0).round() as u8;
            let a = if parts.len() == 4 {
                (parts[3].parse::<f32>().ok()?.clamp(0.0, 1.0) * 255.0).round() as u8
            } else {
                255
            };
            return Some(u32::from_be_bytes([r, g, b, a]));
        }
    }
    if let Some(inner) = lower
        .strip_prefix("hsla(")
        .or_else(|| lower.strip_prefix("hsl("))
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner
            .split(|c: char| c == ',' || c == '/')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if parts.len() == 3 || parts.len() == 4 {
            let h = parts[0].trim_end_matches("deg").parse::<f32>().ok()?;
            let s = (parts[1].trim_end_matches('%').parse::<f32>().ok()? / 100.0).clamp(0.0, 1.0);
            let l = (parts[2].trim_end_matches('%').parse::<f32>().ok()? / 100.0).clamp(0.0, 1.0);
            let a_f = if parts.len() == 4 {
                if let Some(pct) = parts[3].strip_suffix('%') {
                    (pct.parse::<f32>().ok()? / 100.0).clamp(0.0, 1.0)
                } else {
                    parts[3].parse::<f32>().ok()?.clamp(0.0, 1.0)
                }
            } else {
                1.0
            };
            let h_norm = ((h % 360.0) + 360.0) % 360.0 / 360.0;
            let q = if l < 0.5 {
                l * (1.0 + s)
            } else {
                l + s - l * s
            };
            let p = 2.0 * l - q;
            let hue2rgb = |mut t: f32| -> f32 {
                if t < 0.0 {
                    t += 1.0;
                }
                if t > 1.0 {
                    t -= 1.0;
                }
                if t < 1.0 / 6.0 {
                    return p + (q - p) * 6.0 * t;
                }
                if t < 0.5 {
                    return q;
                }
                if t < 2.0 / 3.0 {
                    return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
                }
                p
            };
            let r = (hue2rgb(h_norm + 1.0 / 3.0) * 255.0).round() as u8;
            let g = (hue2rgb(h_norm) * 255.0).round() as u8;
            let b = (hue2rgb(h_norm - 1.0 / 3.0) * 255.0).round() as u8;
            let a = (a_f * 255.0).round() as u8;
            return Some(u32::from_be_bytes([r, g, b, a]));
        }
    }
    match lower.as_str() {
        "transparent" => Some(0x00000000),
        "white" => Some(0xffffffff),
        "black" => Some(0x000000ff),
        "red" => Some(0xff0000ff),
        "green" => Some(0x008000ff),
        "blue" => Some(0x0000ffff),
        "yellow" => Some(0xffff00ff),
        "orange" => Some(0xffa500ff),
        "purple" => Some(0x800080ff),
        "pink" => Some(0xffc0cbff),
        "cyan" | "aqua" => Some(0x00ffffff),
        "magenta" | "fuchsia" => Some(0xff00ffff),
        "gray" | "grey" => Some(0x808080ff),
        "lightgray" | "lightgrey" => Some(0xd3d3d3ff),
        "darkgray" | "darkgrey" => Some(0xa9a9a9ff),
        "silver" => Some(0xc0c0c0ff),
        "navy" => Some(0x000080ff),
        "teal" => Some(0x008080ff),
        "lime" => Some(0x00ff00ff),
        "maroon" => Some(0x800000ff),
        "olive" => Some(0x808000ff),
        "skyblue" => Some(0x87ceebff),
        "steelblue" => Some(0x4682b4ff),
        "powderblue" => Some(0xb0e0e6ff),
        "lightblue" => Some(0xadd8e6ff),
        "darkblue" => Some(0x00008bff),
        "lightgreen" => Some(0x90ee90ff),
        "darkgreen" => Some(0x006400ff),
        "coral" => Some(0xff7f50ff),
        "tomato" => Some(0xff6347ff),
        "gold" => Some(0xffd700ff),
        "indigo" => Some(0x4b0082ff),
        "violet" => Some(0xee82eeff),
        "plum" => Some(0xdda0ddff),
        "salmon" => Some(0xfa8072ff),
        "brown" => Some(0xa52a2aff),
        "tan" => Some(0xd2b48cff),
        "khaki" => Some(0xf0e68cff),
        "beige" => Some(0xf5f5dcff),
        "ivory" => Some(0xfffff0ff),
        "crimson" => Some(0xdc143cff),
        "turquoise" => Some(0x40e0d0ff),
        _ => None,
    }
}

/// Resolves a React `StyleInput` into `exact_core::style_ir::ComputedStyle` and `PaintFacts`.
pub fn resolve_style(
    input: Option<&StyleInput>,
    parent_font_px: f32,
    is_heading: bool,
    heading_level: u32,
) -> (ComputedStyle, PaintFacts) {
    let mut style = ComputedStyle::default();
    let default_font = if is_heading {
        match heading_level {
            1 => 24.0,
            2 => 20.0,
            _ => 18.0,
        }
    } else {
        parent_font_px
    };
    style.font_size = (default_font * 64.0).round() as i32;

    let mut paint = PaintFacts::default();
    let Some(s) = input else {
        return (style, paint);
    };

    if let Some(d) = &s.display {
        style.display = match d.as_str() {
            "flex" => Display::Flex,
            "grid" => Display::Grid,
            "none" => Display::None,
            _ => Display::Block,
        };
    }
    // React Native views default to `position: 'relative'` so they serve as containing
    // blocks for `position: 'absolute'` children (e.g. RNTTitleBar headerCenter).
    match s.position.as_deref() {
        Some("absolute") => {
            style.position = 2;
            style.relative = false;
        }
        Some("static") => {
            style.position = 0;
            style.relative = false;
        }
        Some("relative") => {
            style.position = 1;
            style.relative = true;
        }
        _ => {
            if matches!(style.display, Display::Flex) {
                style.position = 1;
                style.relative = true;
            }
        }
    }
    if let Some(v) = &s.top {
        style.insets[0] = dim_to_style_value(v);
    }
    if let Some(v) = &s.right {
        style.insets[1] = dim_to_style_value(v);
    }
    if let Some(v) = &s.bottom {
        style.insets[2] = dim_to_style_value(v);
    }
    if let Some(v) = &s.left {
        style.insets[3] = dim_to_style_value(v);
    }
    if let Some(z) = s.z_index {
        paint.z_index = z;
    }
    if let Some(fd) = &s.flex_direction {
        style.flex_direction = match fd.as_str() {
            "column" => FlexDirection::Column,
            _ => FlexDirection::Row,
        };
    }
    if let Some(fw) = &s.flex_wrap {
        style.wrap = match fw.as_str() {
            "wrap" => 1,
            "wrap-reverse" => 2,
            _ => 0,
        };
    }
    if let Some(ai) = &s.align_items {
        style.align = match ai.as_str() {
            "start" => Align::Start,
            "center" => Align::Center,
            "end" => Align::End,
            "flex-start" => Align::FlexStart,
            "flex-end" => Align::FlexEnd,
            "baseline" => Align::Baseline,
            _ => Align::Stretch,
        };
    }
    if let Some(aself) = &s.align_self {
        style.align_self = match aself.as_str() {
            "normal" => 1,
            "start" => 2,
            "end" => 3,
            "center" => 4,
            "flex-start" => 5,
            "flex-end" => 6,
            "stretch" => 7,
            "baseline" => 8,
            _ => 0,
        };
    }
    if let Some(jc) = &s.justify_content {
        style.justify = match jc.as_str() {
            "start" => 1,
            "end" => 2,
            "center" => 3,
            "flex-start" => 4,
            "flex-end" => 5,
            "space-between" => 6,
            "space-around" => 7,
            "space-evenly" => 8,
            "stretch" => 9,
            _ => 0,
        };
    }
    if let Some(w) = &s.width {
        style.width = dim_to_style_value(w);
    }
    if let Some(h) = &s.height {
        style.height = dim_to_style_value(h);
    }
    if s.flex_grow.is_some_and(|g| g > 0.0) {
        // Without mutating pub(crate) grow_bits, give flex-grow items a 100% basis with
        // default shrink=1 and min-size=0 so they fill remaining space without overflowing siblings.
        if !(s.width.is_some() && s.height.is_some()) {
            style.flex_basis = StyleValue::Percent(10_000);
        }
        if s.min_width.is_none() {
            style.limits[0][0] = StyleValue::Length(0);
        }
        if s.min_height.is_none() {
            style.limits[0][1] = StyleValue::Length(0);
        }
    }
    if let Some(v) = &s.min_width {
        style.limits[0][0] = dim_to_style_value(v);
    }
    if let Some(v) = &s.min_height {
        style.limits[0][1] = dim_to_style_value(v);
    }
    if let Some(v) = &s.max_width {
        style.limits[1][0] = dim_to_style_value(v);
    }
    if let Some(v) = &s.max_height {
        style.limits[1][1] = dim_to_style_value(v);
    }

    if let Some(p) = s.padding {
        let v = px_to_style_value(p);
        style.padding = [v; 4];
    }
    if let Some(v) = s.padding_top {
        style.padding[0] = px_to_style_value(v);
    }
    if let Some(v) = s.padding_right {
        style.padding[1] = px_to_style_value(v);
    }
    if let Some(v) = s.padding_bottom {
        style.padding[2] = px_to_style_value(v);
    }
    if let Some(v) = s.padding_left {
        style.padding[3] = px_to_style_value(v);
    }

    if let Some(m) = s.margin {
        let v = px_to_style_value(m);
        style.margin = [v; 4];
    }
    if let Some(v) = s.margin_top {
        style.margin[0] = px_to_style_value(v);
    }
    if let Some(v) = s.margin_right {
        style.margin[1] = px_to_style_value(v);
    }
    if let Some(v) = s.margin_bottom {
        style.margin[2] = px_to_style_value(v);
    }
    if let Some(v) = s.margin_left {
        style.margin[3] = px_to_style_value(v);
    }

    if let Some(g) = s.gap {
        let v = px_to_style_value(g);
        style.gap = [v, v];
    }
    if let Some(g) = s.row_gap {
        style.gap[0] = px_to_style_value(g);
    }
    if let Some(g) = s.column_gap {
        style.gap[1] = px_to_style_value(g);
    }

    if let Some(bw) = s.border_width {
        let bw = bw.max(0.0);
        style.border = px_to_style_value(bw);
        paint.border_width = bw;
        paint.border_widths = [bw; 4];
    }
    if let Some(v) = s.border_top_width {
        paint.border_widths[0] = v.max(0.0);
        paint.border_width = paint.border_width.max(v.max(0.0));
    }
    if let Some(v) = s.border_right_width {
        paint.border_widths[1] = v.max(0.0);
        paint.border_width = paint.border_width.max(v.max(0.0));
    }
    if let Some(v) = s.border_bottom_width {
        paint.border_widths[2] = v.max(0.0);
        paint.border_width = paint.border_width.max(v.max(0.0));
    }
    if let Some(v) = s.border_left_width {
        paint.border_widths[3] = v.max(0.0);
        paint.border_width = paint.border_width.max(v.max(0.0));
    }
    if let Some(bs) = &s.border_style {
        paint.border_style = match bs.as_str() {
            "dashed" => 1,
            "dotted" => 2,
            _ => 0,
        };
    }
    if let Some(br) = s.border_radius {
        paint.border_radius = br.max(0.0);
    }
    if let Some(bg) = &s.background_color {
        paint.background = parse_hex_color(bg);
    }
    if let Some(bc) = &s.border_color {
        if let Some(c) = parse_hex_color(bc) {
            paint.border_color = Some(c);
            paint.border_colors = [c; 4];
        }
    }
    if let Some(c) = s.border_top_color.as_deref().and_then(parse_hex_color) {
        paint.border_colors[0] = c;
        if paint.border_color.is_none() {
            paint.border_color = Some(c);
        }
    }
    if let Some(c) = s.border_right_color.as_deref().and_then(parse_hex_color) {
        paint.border_colors[1] = c;
        if paint.border_color.is_none() {
            paint.border_color = Some(c);
        }
    }
    if let Some(c) = s.border_bottom_color.as_deref().and_then(parse_hex_color) {
        paint.border_colors[2] = c;
        if paint.border_color.is_none() {
            paint.border_color = Some(c);
        }
    }
    if let Some(c) = s.border_left_color.as_deref().and_then(parse_hex_color) {
        paint.border_colors[3] = c;
        if paint.border_color.is_none() {
            paint.border_color = Some(c);
        }
    }
    if let Some(col) = &s.color {
        if let Some(rgba) = parse_hex_color(col) {
            style.color = rgba;
            paint.text_color = Some(rgba);
        }
    }
    if let Some(fs) = s.font_size {
        if fs > 0.0 && fs.is_finite() {
            style.font_size = (fs * 64.0).round() as i32;
            paint.font_size = Some(fs);
        }
    }
    if let Some(fw) = s.font_weight.as_ref().and_then(FontWeightInput::to_u16) {
        style.text.weight = fw;
        paint.font_weight = Some(fw);
    }
    if let Some(fs) = &s.font_style {
        paint.italic = fs == "italic";
    }
    if let Some(ff) = &s.font_family {
        let lower = ff.to_ascii_lowercase();
        paint.font_family = if lower.contains("mono")
            || lower.contains("courier")
            || lower.contains("menlo")
        {
            1
        } else if lower.contains("serif") || lower.contains("georgia") || lower.contains("times") {
            2
        } else if lower.contains("rounded") {
            3
        } else {
            0
        };
    }
    if let Some(td) = &s.text_decoration_line {
        paint.text_decoration = if td.contains("underline") {
            1
        } else if td.contains("line-through") {
            2
        } else {
            0
        };
    }
    if let Some(ta) = &s.text_align {
        let align = match ta.as_str() {
            "center" => 1,
            "right" | "end" => 2,
            _ => 0,
        };
        style.text.alignment = align;
        paint.text_align = align;
    }
    if let Some(op) = s.opacity {
        if op.is_finite() {
            paint.opacity = op.clamp(0.0, 1.0);
        }
    }
    if let Some(v) = s.translate_x {
        paint.translate_x = v;
    }
    if let Some(v) = s.translate_y {
        paint.translate_y = v;
    }
    if let Some(v) = s.scale_x {
        paint.scale_x = v;
    }
    if let Some(v) = s.scale_y {
        paint.scale_y = v;
    }
    if let Some(v) = s.rotate_deg {
        paint.rotate_deg = v;
    }

    let shadow_alpha = s.shadow_opacity.unwrap_or_else(|| {
        if s.elevation.is_some_and(|e| e > 0.0) {
            0.18
        } else {
            0.0
        }
    });
    if shadow_alpha > 0.0 {
        let base = s
            .shadow_color
            .as_deref()
            .and_then(parse_hex_color)
            .unwrap_or(0x000000ff);
        let a = (shadow_alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
        paint.shadow_rgba = (base & 0xffffff00) | a;
        paint.shadow_radius = s
            .shadow_radius
            .unwrap_or_else(|| s.elevation.unwrap_or(4.0));
        paint.shadow_ox = s.shadow_offset_x.unwrap_or(0.0);
        paint.shadow_oy = s.shadow_offset_y.unwrap_or(2.0);
    }

    (style, paint)
}
